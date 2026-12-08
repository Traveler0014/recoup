//! 事件是身体的唯一事实来源。

use serde::{Deserialize, Serialize};

use crate::body::Channel;
use crate::sample::Presence;

/// 可被修复开关控制的通道。坐坨了不在其中。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RepairChannel {
    Film,
    Cramp,
    Stuck,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum EventKind {
    Presence(Presence),
    Heartbeat,
    ProcessStopped,
    ProcessStarted,
    Drank {
        micro_ml: i64,
    },
    Voided {
        micro_ml: i64,
    },
    RepairSet {
        channel: RepairChannel,
        on: bool,
    },
    Prompted {
        trigger: String,
    },
    /// 点切换或离席达标后的点完成。点数是这次要减的量，折叠时再减到 0 为止。
    Eased {
        channel: Channel,
        amount: i64,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Event {
    pub at_ms: i64,
    pub kind: EventKind,
}

impl Event {
    pub fn new(at_ms: i64, kind: EventKind) -> Self {
        Self { at_ms, kind }
    }
}
