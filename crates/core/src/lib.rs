//! 喘息 / Recoup · core
//!
//! 职责：机制层。账本（债的累积与偿还）、事件模型、存储、离席验证、调度策略。
//! **不依赖任何 UI、窗口、WebView2 类型**——它必须在没有图形界面的机器上单测与回放
//! （包括 CI 里的 Linux）。
//!
//! 关键决策与为什么：
//! - core / app 拆 workspace：机制是唯一有风险的假设（BRIEF §9），窗口层才需要
//!   交叉编译与真机；把两者分开，账本的行为就能在毫秒级测试里锁死。
//! - `events` 是唯一事实来源，派生表可重建：策略会变，历史必须能按新规矩重算。
//! - `reduce` 是纯函数（`Clock` 注入）：30 分钟的债曲线要能在毫秒内单测。
//!
//! 契约：core 不认识"窗口""主题""托盘"；app 层只能通过本 crate 的公开 API 记账。
//! 参见 `docs/explanation/decisions.md`、`docs/explanation/break-lifecycle.md`。

pub mod clock;
pub mod config;
pub mod engine;
pub mod event;
pub mod layout;
pub mod ledger;
pub mod overlay;
pub mod policy;
pub mod recover;
pub mod replay;
pub mod report;
pub mod schedule;
pub mod store;
pub mod suppress;
pub mod theme;

pub use clock::{Clock, Millis, SystemClock, VirtualClock, DAY, HOUR, MIN, SEC};
pub use event::{
    Confidence, EmptyReason, Enforce, Event, EventKind, Outcome, SkipReason, Tier,
    REASON_EMERGENCY, REASON_FORCED,
};
pub use layout::{
    iris_focus, monitor_at, place_on_monitor, virtual_screen, Corner, FocusMode, MonitorInfo,
    PhysRect, Placement,
};
pub use ledger::{
    credit_for, is_effective_rest, reduce, Balance, LedgerPolicy, Ratio, RestFacts, TierPolicy,
    Tiers,
};
pub use overlay::{OverlayAction, OverlayMachine, OverlayState};
pub use policy::{adapt, AdaptPolicy, AdaptResult};
pub use replay::{
    format_timeline, format_timeline_from, replay, Assume, DecisionPoint, ReplayOptions,
};
pub use report::{build as build_report, render as render_report, Mode, Report};
pub use schedule::{due, DueDecision, InputSnapshot, SchedulePolicy, TierRule, Trigger};
pub use store::Store;
pub use suppress::{is_suppressed, ForegroundInfo};
pub use theme::{decide as trough_decide, percentile, OpenDecision, TroughPlan, TroughStats};
