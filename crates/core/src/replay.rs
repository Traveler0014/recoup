//! 回放：把一串历史事件喂给账本 + 调度，打印"决策时间线"。
//!
//! 职责：S3 唯一能自证的手段。没有它，调 `when` / `cooldown` / `escalate` 只能
//! 等一周才知道对不对；有了它，改完参数就能看见"这一天会弹几次、什么时候弹"。
//!
//! 关键决策与为什么：
//! - **回放驱动的是纯函数**（`reduce` + `due`），所以时间线是确定的；
//!   真正的平台信号由 `input_fn` 注入（默认实现只是"一直处在自然停顿点"）。
//! - 回放里一次休息会"占用"它计划的那段时间（`skip_until`），
//!   否则同一秒会连着弹三层——那不是真实行为，也会掩盖优先级 bug。
//! - 步长可配：粗步长看趋势，细步长看边界。
//!
//! 契约：`replay` 不读写任何全局状态；`format_timeline` 的输出可直接贴进报告。
//! 参见 docs/explanation/break-lifecycle.md。

use crate::clock::{Millis, VirtualClock};
use crate::event::Event;
use crate::event::Tier;
use crate::ledger::{reduce, Balance, LedgerPolicy};
use crate::schedule::{due, InputSnapshot, SchedulePolicy, Trigger};

/// 回放时对"这次休息会怎么结束"的显式假设。
///
/// 为什么要有这个旋钮：默认假设（按该层义务造证据）是最乐观的剧本；
/// 调参时必须在最悲观的剧本（每次都跳过）里看一眼，否则阈值只会越调越松。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Assume {
    /// 按该层的义务造证据：away 层假定人真走了，其余假定人在工位停手。
    #[default]
    Done,
    /// 每次都跳过：不产信用、连续段不清零 → 升级加时与自适应都会显形。
    Skip,
    /// 一律假定人真的离开了（强证据），哪怕是被跳过的那层。
    Away,
}

/// 回放参数。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ReplayOptions {
    /// 时间步长（毫秒）。
    pub step_ms: i64,
    /// 回放到什么时候。
    pub until_ms: Millis,
    /// 距上一个事件超过这个时长就认为处在自然停顿点。
    pub natural_pause_after_ms: i64,
    /// 假设这次休息怎么结束。
    pub assume: Assume,
}

impl ReplayOptions {
    pub fn until(until_ms: Millis) -> Self {
        Self {
            step_ms: 30_000,
            until_ms,
            natural_pause_after_ms: 60_000,
            assume: Assume::Done,
        }
    }
}

/// 时间线上的一个决策点。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DecisionPoint {
    pub at_ms: Millis,
    pub tier: Tier,
    pub trigger: Trigger,
    pub planned_s: i64,
    pub escalated_from_s: Option<i64>,
    pub debt_s: i64,
    pub unrested_s: i64,
    pub current_streak_s: i64,
}

/// 回放：从第一个事件到 `until_ms`，按步长问"现在该不该休息"。
///
/// `input_fn` 给出该时刻的环境快照（idle / 自然停顿 / 是否在休息里）。
///
/// **回放会模拟"这次休息被完成了"**：每次决策后注入一条合成的 `BreakSettled`
/// （弱证据：人在工位、只是停手），否则 `unrested` 一直涨，时间线会变成
/// "每 30 秒弹一次"，完全不像真实的一天。合成结算也会触发冷却。
pub fn replay<F>(
    events: &[Event],
    ledger: &LedgerPolicy,
    sched: &SchedulePolicy,
    opts: &ReplayOptions,
    input_fn: F,
) -> Vec<DecisionPoint>
where
    F: Fn(Millis, &Balance) -> InputSnapshot,
{
    let mut out = Vec::new();
    let Some(first) = events.first().map(|e| e.at_ms) else {
        return out;
    };
    let step = opts.step_ms.max(1000);
    let mut t = first;
    let mut busy_until: Millis = 0;
    // 合成事件（"这次休息被完成了"）——回放要模拟后果，否则时间线没有意义
    let mut simulated: Vec<Event> = Vec::new();
    while t <= opts.until_ms {
        if t >= busy_until {
            let clock = VirtualClock::new(t);
            // 只看此刻之前的事件（账本是纯函数，前缀即可）
            let mut upto: Vec<Event> = events.iter().filter(|e| e.at_ms <= t).cloned().collect();
            upto.extend(simulated.iter().filter(|e| e.at_ms <= t).cloned());
            upto.sort_by_key(|e| e.at_ms);
            let bal = reduce(&upto, ledger, &clock);
            let snap = input_fn(t, &bal);
            if let Some(d) = due(&bal, &snap, sched) {
                out.push(DecisionPoint {
                    at_ms: t,
                    tier: d.tier,
                    trigger: d.trigger,
                    planned_s: d.planned_s,
                    escalated_from_s: d.escalated_from_s,
                    debt_s: bal.debt_s,
                    unrested_s: bal.unrested_s,
                    current_streak_s: bal.current_streak_s,
                });
                // 这次休息占用它计划的时长；过场不计（这里也不计）
                let done_at = t + d.planned_s * 1000;
                busy_until = done_at;
                // 合成"这次休息的结局"：默认按该层的义务造证据，也可显式假设跳过/一律离席。
                let enforce = sched
                    .tiers
                    .iter()
                    .find(|r| r.tier == d.tier)
                    .map(|r| r.enforce)
                    .unwrap_or(crate::event::Enforce::None);
                let away = match opts.assume {
                    Assume::Skip => false,
                    Assume::Away => true,
                    Assume::Done => enforce == crate::event::Enforce::Away,
                };
                let simulated_event = if opts.assume == Assume::Skip {
                    Event::break_skipped_user(
                        done_at,
                        format!("replay-{}", out.len()),
                        d.tier,
                        "replay",
                    )
                    .unwrap_or(Event::new(
                        done_at,
                        crate::event::EventKind::ConfigReloaded { changes: vec![] },
                    ))
                } else {
                    Event::new(
                        done_at,
                        crate::event::EventKind::BreakSettled {
                            break_id: format!("replay-{}", out.len()),
                            tier: d.tier,
                            outcome: crate::event::Outcome::Done,
                            actual_s: d.planned_s,
                            away_s: if away { d.planned_s } else { 0 },
                            idle_s: if away { 0 } else { d.planned_s },
                            confidence: if away {
                                crate::event::Confidence::High
                            } else {
                                crate::event::Confidence::Medium
                            },
                        },
                    )
                };
                simulated.push(simulated_event);
            }
        }
        t += step;
    }
    out
}

/// 把时间线渲染成一行一条的文本（`recoup replay` / 报告用）。
pub fn format_timeline(points: &[DecisionPoint]) -> String {
    let origin = points.first().map(|p| p.at_ms).unwrap_or(0);
    format_timeline_from(points, origin)
}

/// 以 `origin_ms` 为起点渲染（CLI 用会话开始时刻当原点，读起来才是"这一天"）。
pub fn format_timeline_from(points: &[DecisionPoint], origin_ms: Millis) -> String {
    let origin = origin_ms;
    let mut out = String::new();
    for p in points {
        let escalate = match p.escalated_from_s {
            Some(base) => format!(" (加时，原 {base}s)"),
            None => String::new(),
        };
        out.push_str(&format!(
            "{:<9} {:<5} {:<15} 计划 {:<4}s 债 {}s 未有效休息 {}s 连续在工位 {}s{}\n",
            format_offset(p.at_ms - origin),
            p.tier.as_str(),
            trigger_str(p.trigger),
            p.planned_s,
            p.debt_s,
            p.unrested_s,
            p.current_streak_s,
            escalate
        ));
    }
    if out.is_empty() {
        out.push_str("（时间线为空：这段时间里没有任何触发）\n");
    }
    out
}

fn trigger_str(t: Trigger) -> &'static str {
    match t {
        Trigger::Interval => "interval",
        Trigger::WorkContinuous => "work_continuous",
        Trigger::Debt => "debt",
    }
}

/// 相对时间线起点的偏移（`+3h20m`），比"当天几点"更好读。
fn format_offset(delta_ms: Millis) -> String {
    let s = delta_ms / 1000;
    let (h, m) = (s / 3600, (s / 60) % 60);
    if h == 0 {
        format!("+{m}m")
    } else {
        format!("+{h}h{m:02}m")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Config, WhenCfg};
    use crate::event::{EventKind, Tier};
    use crate::schedule::{SchedulePolicy, TierRule};
    use crate::MIN;

    const T0: Millis = 1_700_000_000_000;

    fn policy() -> SchedulePolicy {
        SchedulePolicy {
            tiers: vec![
                TierRule {
                    tier: Tier::Micro,
                    when: WhenCfg {
                        every_ms: Some(30 * 60_000),
                        work_continuous_ms: None,
                        debt_over_ms: None,
                        natural_pause: false,
                    },
                    planned_s: 30,
                    min_s: 25,
                    enforce: crate::event::Enforce::None,
                },
                TierRule {
                    tier: Tier::Long,
                    when: WhenCfg {
                        every_ms: None,
                        work_continuous_ms: Some(120 * 60_000),
                        debt_over_ms: None,
                        natural_pause: false,
                    },
                    planned_s: 300,
                    min_s: 60,
                    enforce: crate::event::Enforce::Away,
                },
            ],
            cooldown_s: 0,
            threshold_scale: crate::ledger::Ratio::ONE,
            ..SchedulePolicy::from_config(&Config::default())
        }
    }

    fn work_session(from: Millis, secs: i64) -> Vec<Event> {
        vec![Event::new(
            from,
            EventKind::WorkStarted {
                session_id: "s".into(),
            },
        )]
        .into_iter()
        .chain(std::iter::once(Event::new(
            from + secs * 1000,
            EventKind::WorkEnded {
                session_id: "s".into(),
            },
        )))
        .collect()
    }

    #[test]
    fn replay_produces_a_plausible_timeline() {
        // 工作 60 分钟、微休息每 30 分钟：应该只弹一次（第一次之后合成结算会清掉
        // unrested 并触发冷却，否则时间线会变成"每 30 秒弹一次"）。
        let ev = work_session(T0, 60 * 60);
        let opts = ReplayOptions {
            step_ms: 60_000,
            until_ms: T0 + 60 * MIN,
            natural_pause_after_ms: 60_000,
            assume: Assume::Done,
        };
        let points = replay(&ev, &LedgerPolicy::default(), &policy(), &opts, |t, _b| {
            InputSnapshot::at(t)
        });
        assert_eq!(points.len(), 1, "不该刷屏：{:?}", points);
        assert_eq!(points[0].tier, Tier::Micro);
        assert_eq!(points[0].at_ms, T0 + 30 * MIN);
    }

    #[test]
    fn long_tier_fires_when_shorter_tiers_are_absent() {
        // 只有长层时，连续 2 小时才该出现长休息。
        let mut p = policy();
        p.tiers.retain(|r| r.tier == Tier::Long);
        let ev = work_session(T0, 150 * 60);
        let opts = ReplayOptions {
            step_ms: 60_000,
            until_ms: T0 + 150 * MIN,
            natural_pause_after_ms: 60_000,
            assume: Assume::Done,
        };
        let points = replay(&ev, &LedgerPolicy::default(), &p, &opts, |t, _b| {
            InputSnapshot::at(t)
        });
        assert_eq!(points.len(), 1, "{:?}", points);
        assert_eq!(points[0].tier, Tier::Long);
        assert_eq!(points[0].at_ms, T0 + 120 * MIN, "连续 2 小时整触发");
    }

    #[test]
    fn assume_skip_never_repays_debt() {
        // 最悲观的剧本：每次都跳过。连续段不清零 → 提醒越来越频繁（升级加时显形）。
        let ev = work_session(T0, 3 * 60 * 60);
        let opts = ReplayOptions {
            step_ms: 60_000,
            until_ms: T0 + 3 * 60 * MIN,
            natural_pause_after_ms: 60_000,
            assume: Assume::Skip,
        };
        let points = replay(&ev, &LedgerPolicy::default(), &policy(), &opts, |t, _b| {
            InputSnapshot::at(t)
        });
        assert!(points.len() >= 2, "{:?}", points);
        // 一直跳微休息 → 连续段涨到长层的门槛，于是升级成长休息（这正是期望的行为）
        assert!(points.iter().any(|p| p.tier == Tier::Micro), "{:?}", points);
        assert!(
            points.iter().any(|p| p.tier == Tier::Long),
            "跳过短休息应该最终触发长休息：{:?}",
            points
        );
        // 跳过 → unrested 只增不减
        assert!(
            points.windows(2).all(|w| w[1].unrested_s > w[0].unrested_s),
            "跳过时连续段必须单调上升：{:?}",
            points.iter().map(|p| p.unrested_s).collect::<Vec<_>>()
        );
        // 加时在第 2 次之后出现
        assert!(
            points.last().unwrap().escalated_from_s.is_some(),
            "连续跳过应该触发升级加时"
        );
    }

    #[test]
    fn assume_away_credits_even_a_non_away_tier() {
        let mut p = policy();
        p.tiers.retain(|r| r.tier == Tier::Micro);
        let ev = work_session(T0, 3 * 60 * 60);
        let opts = ReplayOptions {
            step_ms: 60_000,
            until_ms: T0 + 3 * 60 * MIN,
            natural_pause_after_ms: 60_000,
            assume: Assume::Away,
        };
        let points = replay(&ev, &LedgerPolicy::default(), &p, &opts, |t, _b| {
            InputSnapshot::at(t)
        });
        // 每次都用强证据还债 + 清连续段 → 间隔稳定在 30 分钟左右
        assert!(points.len() >= 3, "{:?}", points);
        let gaps: Vec<i64> = points.windows(2).map(|w| w[1].at_ms - w[0].at_ms).collect();
        assert!(
            gaps.iter().all(|g| *g >= 29 * 60_000),
            "强证据下间隔稳定：{gaps:?}"
        );
    }

    #[test]
    fn timeline_is_deterministic_and_formattable() {
        let ev = work_session(T0, 40 * 60);
        let opts = ReplayOptions::until(T0 + 40 * MIN);
        let a = replay(&ev, &LedgerPolicy::default(), &policy(), &opts, |t, _| {
            InputSnapshot::at(t)
        });
        let b = replay(&ev, &LedgerPolicy::default(), &policy(), &opts, |t, _| {
            InputSnapshot::at(t)
        });
        assert_eq!(a, b);
        let text = format_timeline(&a);
        assert!(text.contains("micro"), "{text}");
        assert!(text.contains("interval"), "{text}");
        assert!(text.starts_with('+'), "偏移从时间线起点算：{text}");
    }
}
