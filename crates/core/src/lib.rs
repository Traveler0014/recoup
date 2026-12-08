//! 身体模型的机制层。
//!
//! 只负责样本、演进、做功、折叠和事件日志。
//! 不认识窗口，也不决定哪一句先说。

mod body;
mod clock;
mod config;
mod event;
mod fold;
mod sample;
mod sim;
mod store;

pub use body::{Body, Channel, Pulse, Reason, MILLI};
pub use clock::{Clock, Millis, SystemClock, VirtualClock, DAY, HOUR, MIN, SEC};
pub use config::{load_str, Config, ConfigError, Lines, Rates};
pub use event::{Event, EventKind, RepairChannel};
pub use fold::fold;
pub use sample::{presence_from, Presence, Sample};
pub use sim::{act, evolve, Acted, Evolved, Work};
pub use store::{Store, StoreError};
