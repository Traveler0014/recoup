//! 调度：此刻该不该休息、该休哪一层。
//!
//! 职责：`due(&Balance, &InputSnapshot, &SchedulePolicy) -> Option<DueDecision>`——
//! **纯函数**，不碰任何平台 API（idle 怎么采、窗口怎么探是 S4 的事），
//! 因此一整天的时间线可以在毫秒内回放。
//!
//! 关键决策与为什么：
//! - **优先级显式且固定：long > short > micro**。同一时刻只允许一次休息；
//!   否则"微休息每 30 分钟"会把长休息的窗口一直挤掉。
//! - **冷却（cooldown）独立于触发条件**：刚结算完就不再立刻触发，
//!   否则"债还清了但 unrested 还挂着"会让用户连吃两次。
//! - **`natural_pause` 是闸门而不是触发器**（`when` 里其余条件是 OR，它是 AND）：
//!   它表达的是"必须落在自然停顿点"，而不是"到了自然停顿点就弹"。
//! - **推后有上限**：连推超过 `postpone_max` 次就忽略推后（强制面对），
//!   但推后**不算跳过**——记账上两者要能分开看。
//! - **升级加时只走 `escalate_*` 这条有界通道**（连续跳过 ≥ 阈值才生效，且有上限），
//!   自适应那条路只降不升。
//!
//! 契约：`InputSnapshot` 由调用方（S4）填；`due` 不得修改任何参数。
//! 参见 docs/explanation/decisions.md、docs/explanation/break-lifecycle.md。

use serde::{Deserialize, Serialize};

use crate::clock::Millis;
use crate::config::{Config, WhenCfg};
use crate::event::{Enforce, Tier};
use crate::ledger::{Balance, Ratio};

/// 此刻的环境快照。**只放事实**，判定全在 `due` 里。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InputSnapshot {
    pub now_ms: Millis,
    /// 当前空闲秒数（0 = 用户正在操作）。
    pub idle_s: i64,
    /// 是否处在自然停顿点（切窗、打字停顿）。
    pub natural_pause: bool,
    /// 是否已经在一次休息里（含过场）。
    pub in_break: bool,
    /// 用户把这次休息推后到了什么时候。
    pub deferred_until_ms: Option<Millis>,
    /// 本轮已经连续推后了几次。
    pub postpone_used: u32,
    /// 当前工作会话是什么时候开始的（用于"刚坐下别伏击"）。
    pub session_started_at_ms: Option<Millis>,
    /// 是否处于抑制态（全屏/演示/用户暂停）：抑制只影响"弹不弹"。
    pub suppressed: bool,
    /// 抑制态是**什么时候结束的**（`None` = 当前不在抑制态、或从未抑制过）。
    /// 用途：退出抑制后给一段 grace，别让"两小时电影刚结束"的人立刻被要求离席。
    pub suppression_ended_at_ms: Option<Millis>,
}

impl InputSnapshot {
    /// 给回放用的朴素快照：空闲与停顿都由调用方给。
    pub fn at(now_ms: Millis) -> Self {
        Self {
            now_ms,
            idle_s: 0,
            natural_pause: true,
            in_break: false,
            deferred_until_ms: None,
            postpone_used: 0,
            session_started_at_ms: None,
            suppressed: false,
            suppression_ended_at_ms: None,
        }
    }
}

/// 一层的触发规则。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TierRule {
    pub tier: Tier,
    pub when: WhenCfg,
    pub planned_s: i64,
    /// 达标门槛（秒）：休息计时到这里才算 done（否则 partial）。
    pub min_s: i64,
    pub enforce: Enforce,
}

/// 调度策略。
#[derive(Clone, Debug, PartialEq)]
pub struct SchedulePolicy {
    pub tiers: Vec<TierRule>,
    /// 结算后的冷却（秒）。
    pub cooldown_s: i64,
    /// 连续推后上限；超过就忽略推后。
    pub postpone_max: u32,
    /// 连续跳过达到这个数才开始加时。
    pub escalate_after: u32,
    /// 每次加时的秒数。
    pub escalate_step_s: i64,
    /// 加时上限（秒）。
    pub escalate_cap_s: i64,
    /// 自适应缩放（≤ 1）：乘在触发阈值上。只降不升。
    pub threshold_scale: Ratio,
    /// 空闲达到这个秒数就认为"人不在"——**不许对着空房间弹提醒**。
    pub away_idle_threshold_s: i64,
    /// 会话开始后的免打扰时间（秒）。
    pub grace_after_session_start_s: i64,
    /// 退出抑制后的免打扰时间（秒）。与"刚坐下别伏击"是同一条理由：
    /// 全屏看片/开完长会，脚刚落地就被要求立刻离席 5 分钟，是最容易导致卸载的失礼。
    pub grace_after_suppression_s: i64,
}

impl Default for SchedulePolicy {
    fn default() -> Self {
        let cfg = Config::default();
        Self::from_config(&cfg)
    }
}

impl SchedulePolicy {
    /// 从配置构建。自适应缩放由 `policy::adapt` 单独算出来再塞进 `threshold_scale`。
    pub fn from_config(cfg: &Config) -> Self {
        Self {
            tiers: cfg
                .breaks
                .iter()
                .map(|b| TierRule {
                    tier: b.tier,
                    when: b.when,
                    planned_s: b.duration_ms / 1000,
                    min_s: b.min_ms / 1000,
                    enforce: b.enforce,
                })
                .collect(),
            cooldown_s: 5 * 60,
            postpone_max: cfg.interaction.postpone_max.max(0) as u32,
            escalate_after: cfg.policy.escalate_after.max(0) as u32,
            escalate_step_s: cfg.policy.escalate_step_ms / 1000,
            escalate_cap_s: cfg.policy.escalate_cap_ms / 1000,
            threshold_scale: Ratio::ONE,
            away_idle_threshold_s: cfg.inputs.idle_threshold_ms / 1000,
            grace_after_session_start_s: cfg.policy.grace_after_session_start_ms / 1000,
            grace_after_suppression_s: cfg.policy.grace_after_suppression_ms / 1000,
        }
    }

    /// 按优先级排序后的层（long > short > micro）。
    fn ordered(&self) -> Vec<&TierRule> {
        let rank = |t: Tier| match t {
            Tier::Long => 0,
            Tier::Short => 1,
            Tier::Micro => 2,
        };
        let mut v: Vec<&TierRule> = self.tiers.iter().collect();
        v.sort_by_key(|r| rank(r.tier));
        v
    }
}

/// 触发原因（周报里"跳过热点"要按它分组）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Trigger {
    /// 距上次有效休息已经连续工作够久
    Interval,
    /// 连续在工位够久
    WorkContinuous,
    /// 债超过阈值
    Debt,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DueDecision {
    pub tier: Tier,
    pub trigger: Trigger,
    /// 这次实际计划的时长（秒），含升级加时。
    pub planned_s: i64,
    /// 被加时前的原始时长（没加时就是 None）。
    pub escalated_from_s: Option<i64>,
    /// 这次是否让"推后"失效（连推超限）。
    pub postponed_override: bool,
}

/// 触发阈值乘以自适应缩放（缩放 ≤ 1 → 间隔变短）。
fn scaled(ms: Option<i64>, scale: Ratio) -> Option<i64> {
    ms.map(|v| scale.apply(v))
}

/// 这一层现在满足条件吗？返回触发原因。
fn satisfied(rule: &TierRule, bal: &Balance, scale: Ratio) -> Option<Trigger> {
    let w = &rule.when;
    if let Some(v) = scaled(w.every_ms, scale) {
        if bal.unrested_s * 1000 >= v {
            return Some(Trigger::Interval);
        }
    }
    if let Some(v) = scaled(w.work_continuous_ms, scale) {
        if bal.current_streak_s * 1000 >= v {
            return Some(Trigger::WorkContinuous);
        }
    }
    if let Some(v) = scaled(w.debt_over_ms, scale) {
        if bal.debt_s * 1000 >= v {
            return Some(Trigger::Debt);
        }
    }
    None
}

/// 升级加时：连续跳过 ≥ `escalate_after` 后，每多跳一次加一档，有上限。
pub fn escalated_duration(
    policy: &SchedulePolicy,
    base_s: i64,
    skip_streak: u32,
) -> (i64, Option<i64>) {
    if policy.escalate_after == 0 || skip_streak < policy.escalate_after {
        return (base_s, None);
    }
    let steps = (skip_streak - policy.escalate_after + 1) as i64;
    let add = (steps * policy.escalate_step_s).min(policy.escalate_cap_s);
    (base_s + add, Some(base_s))
}

/// 现在该不该休息。纯函数：同样的 (Balance, InputSnapshot, SchedulePolicy) 永远同样结果。
pub fn due(bal: &Balance, input: &InputSnapshot, policy: &SchedulePolicy) -> Option<DueDecision> {
    // 已经在休息里：不叠加
    if input.in_break {
        return None;
    }
    // 抑制态：全屏视频/演示/用户暂停时**不要弹**（避免在最不该打扰的时候打扰）。
    // 抑制不是离席、不清债，只是不打扰——所以它只影响这一个返回值。
    if input.suppressed {
        return None;
    }
    // 刚退出抑制：同一条"别伏击"的理由——全屏看片/长会结束后不该立刻被要求离席
    if policy.grace_after_suppression_s > 0 {
        if let Some(end) = input.suppression_ended_at_ms {
            if input.now_ms - end < policy.grace_after_suppression_s * 1000 {
                return None;
            }
        }
    }
    // 空房间：人不在，提醒弹出来只会被记成"跳过"，污染数据
    if policy.away_idle_threshold_s > 0 && input.idle_s >= policy.away_idle_threshold_s {
        return None;
    }
    // 刚坐下：给人 `grace_after_session_start` 的缓冲。人一坐下就被伏击最容易导致卸载。
    if policy.grace_after_session_start_s > 0 {
        if let Some(start) = input.session_started_at_ms {
            if input.now_ms - start < policy.grace_after_session_start_s * 1000 {
                return None;
            }
        }
    }
    // 冷却：刚结算完
    if let Some(t) = bal.last_settled_at_ms {
        if input.now_ms - t < policy.cooldown_s * 1000 {
            return None;
        }
    }
    // 推后：超过上限就忽略推后（强制），但不改账
    let postpone_exhausted = input.postpone_used >= policy.postpone_max;
    let mut postponed_override = false;
    if !postpone_exhausted {
        if let Some(until) = input.deferred_until_ms {
            if input.now_ms < until {
                return None;
            }
        }
    } else if input.deferred_until_ms.is_some() {
        postponed_override = true;
    }

    for rule in policy.ordered() {
        let Some(trigger) = satisfied(rule, bal, policy.threshold_scale) else {
            continue;
        };
        // natural_pause 是闸门：要求落在自然停顿点
        if rule.when.natural_pause && !input.natural_pause {
            continue;
        }
        let (planned, from) = escalated_duration(policy, rule.planned_s, bal.skip_streak);
        return Some(DueDecision {
            tier: rule.tier,
            trigger,
            planned_s: planned,
            escalated_from_s: from,
            postponed_override,
        });
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clock::MIN;

    fn rule(tier: Tier, when: WhenCfg, planned_s: i64) -> TierRule {
        TierRule {
            tier,
            when,
            planned_s,
            min_s: 0,
            enforce: Enforce::None,
        }
    }

    fn when_every(ms: i64) -> WhenCfg {
        WhenCfg {
            every_ms: Some(ms),
            work_continuous_ms: None,
            debt_over_ms: None,
            natural_pause: false,
        }
    }

    #[test]
    fn short_still_triggers_when_micro_keeps_unrested_low() {
        // 微休息会把 unrested_s 清零，但不清 current_streak_s。
        // 因此 short 的 work_continuous 仍然能到达阈值。
        let p = policy_three();
        let b = Balance {
            unrested_s: 0,
            current_streak_s: 50 * 60,
            debt_s: 0,
            ..Balance::default()
        };
        let snap = InputSnapshot::at(60 * MIN);
        let d = due(&b, &snap, &p).expect("应该触发 short");
        assert_eq!(d.tier, Tier::Short);
        assert_eq!(d.trigger, Trigger::WorkContinuous);
    }

    #[test]
    fn suppression_blocks_the_reminder_without_touching_the_account() {
        let p = policy_three();
        let b = bal(60 * 60, 60 * 60, 500);
        let mut snap = InputSnapshot::at(60 * MIN);
        assert!(due(&b, &snap, &p).is_some());
        snap.suppressed = true;
        assert_eq!(due(&b, &snap, &p), None, "抑制态不弹");
        assert_eq!(b.debt_s, 500, "抑制不清债");
        assert_eq!(b.unrested_s, 3600, "抑制不停记账");
    }

    fn policy_three() -> SchedulePolicy {
        SchedulePolicy {
            tiers: vec![
                rule(Tier::Micro, when_every(30 * 60_000), 30),
                rule(
                    Tier::Short,
                    WhenCfg {
                        every_ms: None,
                        work_continuous_ms: Some(50 * 60_000),
                        debt_over_ms: None,
                        natural_pause: false,
                    },
                    90,
                ),
                rule(
                    Tier::Long,
                    WhenCfg {
                        every_ms: None,
                        work_continuous_ms: None,
                        debt_over_ms: Some(5 * 60_000),
                        natural_pause: true,
                    },
                    300,
                ),
            ],
            cooldown_s: 5 * 60,
            postpone_max: 3,
            escalate_after: 2,
            escalate_step_s: 15,
            escalate_cap_s: 60,
            threshold_scale: Ratio::ONE,
            away_idle_threshold_s: 15,
            grace_after_session_start_s: 0,
            grace_after_suppression_s: 0,
        }
    }

    fn bal(unrested_s: i64, streak_s: i64, debt_s: i64) -> Balance {
        Balance {
            unrested_s,
            current_streak_s: streak_s,
            debt_s,
            ..Balance::default()
        }
    }

    #[test]
    fn nothing_due_at_the_start() {
        let p = policy_three();
        assert_eq!(due(&bal(0, 0, 0), &InputSnapshot::at(0), &p), None);
    }

    #[test]
    fn micro_fires_on_interval() {
        let p = policy_three();
        let d = due(
            &bal(30 * 60, 30 * 60, 30),
            &InputSnapshot::at(30 * 60_000),
            &p,
        )
        .unwrap();
        assert_eq!(d.tier, Tier::Micro);
        assert_eq!(d.trigger, Trigger::Interval);
    }

    #[test]
    fn long_beats_short_and_micro() {
        // 三层的条件同时满足时，只允许长休息：微休息不该把长休息的窗口一直挤掉。
        let p = policy_three();
        let d = due(
            &bal(60 * 60, 60 * 60, 5 * 60),
            &InputSnapshot::at(60 * MIN),
            &p,
        )
        .unwrap();
        assert_eq!(d.tier, Tier::Long);
        assert_eq!(d.trigger, Trigger::Debt);
    }

    #[test]
    fn natural_pause_is_a_gate_not_a_trigger() {
        let p = policy_three();
        let mut snap = InputSnapshot::at(60 * MIN);
        snap.natural_pause = false;
        // 长层要求自然停顿 → 被跳过，继续往下找；短层条件也满足 → 退到短层
        let d = due(&bal(60 * 60, 60 * 60, 5 * 60), &snap, &p).unwrap();
        assert_eq!(d.tier, Tier::Short, "长层被自然停顿闸门挡住");
        snap.natural_pause = true;
        assert_eq!(
            due(&bal(60 * 60, 60 * 60, 5 * 60), &snap, &p).unwrap().tier,
            Tier::Long
        );
    }

    #[test]
    fn no_second_break_while_in_break() {
        let p = policy_three();
        let mut snap = InputSnapshot::at(60 * MIN);
        snap.in_break = true;
        assert_eq!(due(&bal(60 * 60, 60 * 60, 500), &snap, &p), None);
    }

    #[test]
    fn cooldown_blocks_right_after_settle() {
        let p = policy_three();
        let mut b = bal(60 * 60, 60 * 60, 500);
        b.last_settled_at_ms = Some(60 * MIN);
        // 结算后 1 分钟：冷却中
        assert_eq!(due(&b, &InputSnapshot::at(61 * MIN), &p), None);
        // 冷却过后：可以再来
        assert!(due(&b, &InputSnapshot::at(66 * MIN), &p).is_some());
    }

    #[test]
    fn postpone_defers_then_forces_after_max() {
        let p = policy_three();
        let b = bal(60 * 60, 60 * 60, 500);
        let mut snap = InputSnapshot::at(60 * MIN);
        snap.deferred_until_ms = Some(70 * MIN);
        assert_eq!(due(&b, &snap, &p), None, "推后生效");
        snap.now_ms = 71 * MIN;
        assert!(due(&b, &snap, &p).is_some(), "推后到期");

        // 连推超过上限：忽略推后，强制面对
        snap.now_ms = 60 * MIN;
        snap.postpone_used = 3;
        let d = due(&b, &snap, &p).unwrap();
        assert!(d.postponed_override, "超过上限后推后失效");
    }

    #[test]
    fn escalation_only_after_threshold_and_capped() {
        let p = policy_three();
        assert_eq!(escalated_duration(&p, 30, 0), (30, None));
        assert_eq!(escalated_duration(&p, 30, 1), (30, None));
        assert_eq!(
            escalated_duration(&p, 30, 2),
            (45, Some(30)),
            "第一次加 15s"
        );
        assert_eq!(escalated_duration(&p, 30, 3), (60, Some(30)));
        assert_eq!(
            escalated_duration(&p, 30, 99),
            (90, Some(30)),
            "加时封顶 60s"
        );
        // 加时通过 due 体现
        let mut b = bal(30 * 60, 30 * 60, 30);
        b.skip_streak = 2;
        let d = due(&b, &InputSnapshot::at(30 * MIN), &p).unwrap();
        assert_eq!(d.planned_s, 45);
    }

    #[test]
    fn threshold_scale_only_shortens() {
        let mut p = policy_three();
        p.threshold_scale = Ratio::new(1, 2);
        // 15 分钟的未休息工作就触发（原本要 30 分钟）
        assert!(due(&bal(15 * 60, 0, 0), &InputSnapshot::at(15 * MIN), &p).is_some());
        // 缩放不会把阈值变长
        p.threshold_scale = Ratio::new(2, 1);
        assert_eq!(
            due(&bal(30 * 60, 0, 0), &InputSnapshot::at(30 * MIN), &p),
            None
        );
        let d = due(&bal(60 * 60, 0, 0), &InputSnapshot::at(60 * MIN), &p).unwrap();
        assert_eq!(d.tier, Tier::Micro);
    }

    #[test]
    fn no_reminder_to_an_empty_room() {
        // 人已经离开 10 分钟：`due` 必须什么都不返回。
        let p = policy_three();
        let mut snap = InputSnapshot::at(60 * MIN);
        snap.idle_s = 600;
        assert_eq!(due(&bal(60 * 60, 60 * 60, 500), &snap, &p), None);
        snap.idle_s = 5; // 短暂停手不算离席
        assert!(due(&bal(60 * 60, 60 * 60, 500), &snap, &p).is_some());
    }

    #[test]
    fn grace_after_session_start() {
        let mut p = policy_three();
        p.grace_after_session_start_s = 60;
        let mut snap = InputSnapshot::at(30 * MIN);
        snap.session_started_at_ms = Some(30 * MIN);
        assert_eq!(
            due(&bal(30 * 60, 30 * 60, 30), &snap, &p),
            None,
            "刚坐下 0 秒不该被伏击"
        );
        snap.session_started_at_ms = Some(30 * MIN - 61_000);
        assert!(due(&bal(30 * 60, 30 * 60, 30), &snap, &p).is_some());
    }

    #[test]
    fn grace_after_suppression_exits() {
        // 全屏看片两小时、刚退出抑制：不该立刻被要求离席。
        let mut p = policy_three();
        p.grace_after_suppression_s = 60;
        let b = bal(60 * 60 * 60, 60 * 60 * 60, 500);
        let mut snap = InputSnapshot::at(60 * 60 * MIN);
        snap.suppression_ended_at_ms = Some(60 * 60 * MIN);
        assert_eq!(due(&b, &snap, &p), None, "刚退出抑制要等 grace");
        snap.now_ms += 61 * 1000;
        assert!(due(&b, &snap, &p).is_some(), "grace 过后恢复");
    }

    #[test]
    fn due_is_pure() {
        let p = policy_three();
        let b = bal(45 * 60, 45 * 60, 45);
        let s = InputSnapshot::at(45 * MIN);
        assert_eq!(due(&b, &s, &p), due(&b, &s, &p));
        assert_eq!(b.unrested_s, 45 * 60, "due 不得改参数");
    }
}
