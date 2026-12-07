//! 离散在场。`idle_ms` 只留在样本里，不进事件。

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Presence {
    pub active_input: bool,
    pub screen_on: bool,
    pub locked: bool,
    pub fullscreen: bool,
    pub away: bool,
}

impl Presence {
    pub fn present(self) -> bool {
        self.screen_on && !self.away
    }

    pub fn away_boot() -> Self {
        Self {
            active_input: false,
            screen_on: false,
            locked: false,
            fullscreen: false,
            away: true,
        }
    }
}

/// app 采集到的原始样本。`idle_ms` 不进事件。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sample {
    pub at_ms: i64,
    pub screen_on: bool,
    pub locked: bool,
    pub fullscreen: bool,
    pub idle_ms: i64,
}

pub fn presence_from(sample: &Sample, input_window_ms: i64, session_gap_ms: i64) -> Presence {
    Presence {
        active_input: sample.idle_ms < input_window_ms,
        screen_on: sample.screen_on,
        locked: sample.locked,
        fullscreen: sample.fullscreen,
        away: sample.locked || !sample.screen_on || sample.idle_ms >= session_gap_ms,
    }
}
