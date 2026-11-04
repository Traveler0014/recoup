//! 事件：账本唯一的事实来源。
//!
//! 职责：定义 append-only 的事件模型。`events` 表是主，`sessions/breaks/skips/...`
//! 都是它的物化视图（见 `store.rs`）。债曲线可以回放、策略改了可以重算、
//! 验收可以复核——这是放弃「直接写派生表」换来的能力。
//!
//! 关键决策与为什么：
//! - 事件里**只放事实**，不放裁定。`BreakSettled` 记录实际休息/离席/置信度，
//!   信用由 `ledger::reduce` 按当时的 policy 算——这样改 `repay_ratio` 后重算
//!   历史仍然自洽。
//! - 跳过理由在**构造期**就要求非空：`Event::break_skipped` 返回 Result，
//!   空理由根本构造不出事件；数据库层再加 `CHECK(length(reason_id) > 0)` 兜底。
//!   为什么：A3 的口径是「用户可见入口必须选理由」，「理由可以为空」这条路要在类型层面消失。
//! - 系统/应急路径不伪装成用户选择：`SkipReason::Emergency` / `Forced` 会写固定常量，
//!   周报能把「人选的理由」和「系统逼出来的理由」分开看。
//!
//! 契约：`EventKind::name()` 必须与 serde 的 tag 一致（`store.rs` 用它填 `kind` 列）；
//! 事件一旦写入不得修改。参见 docs/explanation/decisions.md「机制与账本」。

use serde::{Deserialize, Serialize};

use crate::clock::Millis;

/// 休息层级。三层不是"三档时长"，而是三种不同的义务（见 BRIEF §2）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tier {
    Micro,
    Short,
    Long,
}

impl Tier {
    pub fn as_str(self) -> &'static str {
        match self {
            Tier::Micro => "micro",
            Tier::Short => "short",
            Tier::Long => "long",
        }
    }
}

/// 该层靠什么才算"休息过了"。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Enforce {
    /// 不遮挡、无按钮：只记账，不阻拦。
    None,
    /// 必须长按才能提前结束。
    HoldKey,
    /// 只在真实离席时走表。
    Away,
}

/// 这次休息最终怎么结束的。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Done,
    Partial,
    Skipped,
}

/// 离席证据的置信度。**定义只有这一句**：
/// `high` ⟺ 强证据（锁屏 / 显示器 off / dimmed）；其余一律 `medium`（屏幕亮着但空闲）。
/// 任何配置项都不得影响它——把"打折"的旋钮去掉，是为了让账本只有一种解释方式。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Confidence {
    High,
    Medium,
}

impl Confidence {
    pub fn as_str(self) -> &'static str {
        match self {
            Confidence::High => "high",
            Confidence::Medium => "medium",
        }
    }
}

/// 系统/应急路径的固定理由常量。它们**不是**用户选的理由。
pub const REASON_EMERGENCY: &str = "emergency";
pub const REASON_FORCED: &str = "forced";
/// 长按结束键提前收工（"我不想等"）。它是**系统常量**，不是用户选的理由——
/// 两者性质不同：一个是"我有原因"，一个是"摩擦太高，我想快点过"。
pub const REASON_HOLD_END: &str = "hold_end";

/// 跳过理由。只有 `User` 带人给的文字，系统路径是编译期常量。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SkipReason {
    /// 用户在可见入口选的（或写的）理由。构造期保证非空。
    User(String),
    /// 应急出口（BRIEF §4）。
    Emergency,
    /// 系统强制（关机、会话结束、被任务管理器结束前能写就写）。
    Forced,
    /// 长按结束键提前收工（≥ min_duration 之前才有意义）。
    HoldEnd,
}

impl SkipReason {
    pub fn id(&self) -> &str {
        match self {
            SkipReason::User(s) => s,
            SkipReason::Emergency => REASON_EMERGENCY,
            SkipReason::Forced => REASON_FORCED,
            SkipReason::HoldEnd => REASON_HOLD_END,
        }
    }

    pub fn source(&self) -> &'static str {
        match self {
            SkipReason::User(_) => "user",
            SkipReason::Emergency => "emergency",
            SkipReason::Forced => "forced",
            SkipReason::HoldEnd => "hold_end",
        }
    }
}

/// 理由非法（空/纯空白）。A3 的防线在类型层。
#[derive(Debug, PartialEq, Eq)]
pub struct EmptyReason;

impl std::fmt::Display for EmptyReason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "跳过理由不能为空（A3：用户可见入口必须选理由）")
    }
}

impl std::error::Error for EmptyReason {}

/// 配置里一个键的变化（`config_reloaded` 的载荷）。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfigChange {
    pub key: String,
    pub old_value: String,
    pub new_value: String,
}

/// 一条事件：什么时候 + 发生了什么。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Event {
    pub at_ms: Millis,
    #[serde(flatten)]
    pub kind: EventKind,
}

impl Event {
    pub fn new(at_ms: Millis, kind: EventKind) -> Self {
        Self { at_ms, kind }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum EventKind {
    /// 进入一段"在工位工作"的区间（债从这里开始累积）。
    WorkStarted { session_id: String },
    /// 离开工作区间（锁屏/离席/收工）。
    WorkEnded { session_id: String },
    /// **会话结束**：输入停了至少 `[inputs].session_gap`（睡眠、午休、下班）。
    /// 与 `WorkEnded` 的区别是量级：它意味着"这段连续工作已经真的断了"，
    /// 账本会把 `unrested_s`（连续未有效休息工作时长）归零。
    SessionClosed {
        session_id: String,
        /// 触发这次判定时的空闲秒数（事实，用于回放与周报）。
        after_idle_s: i64,
    },

    /// 决定要弹一次休息（预告之前）。
    BreakScheduled {
        break_id: String,
        tier: Tier,
        planned_s: i64,
    },
    /// 休息期开始计时。**过场不计入**：这个事件在过渡动效结束、进入 rest 稳态时才写。
    BreakRestStarted {
        break_id: String,
        tier: Tier,
        planned_s: i64,
        min_s: i64,
    },
    /// 休息期计时停止（退场过场之前）。
    BreakRestEnded { break_id: String },
    /// 结算：休息期实际秒数 + 两类证据（离席 / 输入已停）+ 离席证据的置信度。
    /// 信用不在这里给——由 `ledger::reduce` 按 policy 算。
    BreakSettled {
        break_id: String,
        tier: Tier,
        outcome: Outcome,
        /// 休息计时器实际走过的秒数（过场不计）。
        actual_s: i64,
        /// 验证到的离席秒数（强信号）。
        away_s: i64,
        /// 休息窗口内"输入已停 ≥ `[inputs].break_idle_threshold`"累计的秒数（弱证据）。
        idle_s: i64,
        /// 离席证据的置信度：有 downrank 信号（音频/全屏视频）时是 medium。
        confidence: Confidence,
    },
    /// **计划外的自发离席**（午休、起身接水、锁屏走开）。
    ///
    /// 为什么要有它：信用永远来自证据，**计划只决定什么时候提示，不决定什么算休息**。
    /// 只在计划窗口里给信用，会出现"你中午出去吃了 40 分钟饭回来，账本说你
    /// 还欠一次长休息"——工具因为"你没按它的按钮"而跟人吵架。
    ///
    /// 采集层保证与休息窗口不重叠；账本侧还有饱和与游标两道保险。
    AwayObserved {
        /// 去重与幂等用（同一段离席只该计一次）。
        occurrence_id: String,
        from_ms: Millis,
        to_ms: Millis,
        /// 离席秒数（强证据）。
        away_s: i64,
        /// 窗口内"输入已停"的秒数（弱证据，**不含**离席那一段）。
        idle_s: i64,
        confidence: Confidence,
        /// 哪个信号触发的（`session_locked` / `display_off` / `idle`），进周报。
        source: String,
        /// **证据强度**：`true` = 锁屏/显示器关闭（人确实离开了，可清零连续段）；
        /// `false` = 屏幕亮着但空闲（可能只是盯着屏幕读文档——只还债，不清连续段）。
        strong: bool,
    },

    /// 提醒被**抑制**（全屏视频/演示/用户暂停）：不是离席，也不清债，
    /// 只是这一刻不弹。留痕是为了周报能解释"今天为什么只提醒了 2 次"。
    BreakSuppressed {
        /// `fullscreen` / `presentation` / `user_paused` / …
        reason: String,
    },

    /// 跳过。构造期已保证 reason 非空。
    BreakSkipped {
        break_id: String,
        tier: Tier,
        reason: SkipReason,
    },
    /// 推后（BRIEF §3 的 `F8 推后 5 分钟`）。
    BreakPostponed {
        break_id: String,
        tier: Tier,
        seconds: i64,
    },

    /// 三项 1-tap 主观评分（0..=5）。
    Rating { eye: u8, neck: u8, energy: u8 },
    /// 喝水记账。
    Hydration { ml: f64 },
    /// 主题超时降级（THEME-AND-CONFIG §2：绝不因主题卡住）。
    ThemeTimeout { break_id: String, theme: String },
    /// 配置热重载。**带 diff**：一周里我们会中途改配置，
    /// "哪天开始变严格"必须能从事件流里读出来，否则前后两半的数据没法解释。
    ConfigReloaded { changes: Vec<ConfigChange> },
}

impl EventKind {
    /// 与 serde tag 一致的短名（`store.rs` 用它在 `events.kind` 列里落一份可读索引）。
    pub fn name(&self) -> &'static str {
        match self {
            EventKind::WorkStarted { .. } => "work_started",
            EventKind::WorkEnded { .. } => "work_ended",
            EventKind::SessionClosed { .. } => "session_closed",
            EventKind::BreakScheduled { .. } => "break_scheduled",
            EventKind::BreakRestStarted { .. } => "break_rest_started",
            EventKind::BreakRestEnded { .. } => "break_rest_ended",
            EventKind::BreakSettled { .. } => "break_settled",
            EventKind::AwayObserved { .. } => "away_observed",
            EventKind::BreakSuppressed { .. } => "break_suppressed",
            EventKind::BreakSkipped { .. } => "break_skipped",
            EventKind::BreakPostponed { .. } => "break_postponed",
            EventKind::Rating { .. } => "rating",
            EventKind::Hydration { .. } => "hydration",
            EventKind::ThemeTimeout { .. } => "theme_timeout",
            EventKind::ConfigReloaded { .. } => "config_reloaded",
        }
    }
}

impl Event {
    /// 用户可见入口的跳过：理由必须是人给的、非空的。
    pub fn break_skipped_user(
        at_ms: Millis,
        break_id: impl Into<String>,
        tier: Tier,
        reason: impl Into<String>,
    ) -> Result<Self, EmptyReason> {
        let reason = reason.into();
        if reason.trim().is_empty() {
            return Err(EmptyReason);
        }
        Ok(Self::new(
            at_ms,
            EventKind::BreakSkipped {
                break_id: break_id.into(),
                tier,
                reason: SkipReason::User(reason),
            },
        ))
    }

    /// 系统/应急路径的跳过：写固定常量理由，永远不可能为空。
    pub fn break_skipped_system(
        at_ms: Millis,
        break_id: impl Into<String>,
        tier: Tier,
        reason: SkipReason,
    ) -> Self {
        debug_assert!(
            matches!(
                reason,
                SkipReason::Emergency | SkipReason::Forced | SkipReason::HoldEnd
            ),
            "系统路径只能用 Emergency/Forced 常量；用户理由走 break_skipped_user"
        );
        Self::new(
            at_ms,
            EventKind::BreakSkipped {
                break_id: break_id.into(),
                tier,
                reason,
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn user_skip_requires_non_empty_reason() {
        assert_eq!(
            Event::break_skipped_user(0, "b1", Tier::Short, "  "),
            Err(EmptyReason)
        );
        let ev = Event::break_skipped_user(0, "b1", Tier::Short, "开会").unwrap();
        match ev.kind {
            EventKind::BreakSkipped { reason, .. } => {
                assert_eq!(reason.id(), "开会");
                assert_eq!(reason.source(), "user");
            }
            _ => panic!("wrong kind"),
        }
    }

    #[test]
    fn system_skip_uses_constant_reason() {
        let ev = Event::break_skipped_system(0, "b1", Tier::Long, SkipReason::Emergency);
        match ev.kind {
            EventKind::BreakSkipped { reason, .. } => {
                assert_eq!(reason.id(), REASON_EMERGENCY);
                assert_eq!(reason.source(), "emergency");
            }
            _ => panic!("wrong kind"),
        }
    }

    #[test]
    fn event_kind_name_matches_serde_tag() {
        // kind 列与 payload_json 里的 tag 必须一致，否则重建派生表会对不上号。
        let kinds = [
            EventKind::WorkStarted {
                session_id: "s".into(),
            },
            EventKind::SessionClosed {
                session_id: "s".into(),
                after_idle_s: 1800,
            },
            EventKind::BreakSuppressed {
                reason: "fullscreen".into(),
            },
            EventKind::AwayObserved {
                occurrence_id: "o".into(),
                from_ms: 0,
                to_ms: 60_000,
                away_s: 60,
                idle_s: 0,
                confidence: Confidence::High,
                source: "session_locked".into(),
                strong: true,
            },
            EventKind::BreakRestStarted {
                break_id: "b".into(),
                tier: Tier::Micro,
                planned_s: 30,
                min_s: 0,
            },
            EventKind::BreakSettled {
                break_id: "b".into(),
                tier: Tier::Long,
                outcome: Outcome::Done,
                actual_s: 300,
                away_s: 290,
                idle_s: 0,
                confidence: Confidence::High,
            },
            EventKind::ConfigReloaded { changes: vec![] },
        ];
        for k in kinds {
            let json = serde_json::to_value(&k).unwrap();
            assert_eq!(json["kind"], k.name());
        }
    }
}
