//! 可注入的毫秒时钟。生产用系统时间，测试用虚拟时钟。

/// 毫秒时间戳（Unix epoch）。
pub type Millis = i64;

pub const SEC: Millis = 1_000;
pub const MIN: Millis = 60 * SEC;
pub const HOUR: Millis = 60 * MIN;
pub const DAY: Millis = 24 * HOUR;

pub trait Clock {
    fn now_ms(&self) -> Millis;
}

#[derive(Debug, Default, Clone, Copy)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now_ms(&self) -> Millis {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as Millis)
            .unwrap_or(0)
    }
}

#[derive(Debug)]
pub struct VirtualClock {
    now: std::cell::Cell<Millis>,
}

impl VirtualClock {
    pub fn new(now_ms: Millis) -> Self {
        Self {
            now: std::cell::Cell::new(now_ms),
        }
    }

    pub fn set(&self, now_ms: Millis) {
        self.now.set(now_ms);
    }

    pub fn advance(&self, delta_ms: Millis) {
        self.now.set(self.now.get() + delta_ms);
    }
}

impl Clock for VirtualClock {
    fn now_ms(&self) -> Millis {
        self.now.get()
    }
}
