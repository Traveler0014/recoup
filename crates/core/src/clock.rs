//! 时间来源。
//!
//! 职责：给整个 core 一个可注入的「现在」。
//!
//! 关键决策与为什么：
//! - `Clock` 只暴露毫秒时间戳（i64），不引入 chrono/time 依赖——账本只需要
//!   「两个时刻差多少」，不需要日历；「哪天算今天」由 `LedgerPolicy::utc_offset_min`
//!   显式给出。把日历语义挡在外面，`ledger::reduce` 才能保持纯函数。
//! - `VirtualClock` 用 `Cell` 而不是 `Mutex`：单测要能在 `&self` 上推进时间，
//!   且测试是单线程的，引入锁只会让测试更啰嗦。
//!
//! 契约：生产用 `SystemClock`；`VirtualClock` 的 `set/advance/advance_secs` 仅供
//! 单测与事件回放。参见 docs/explanation/decisions.md「机制与账本」。

/// 毫秒时间戳（Unix epoch）。
pub type Millis = i64;

pub const SEC: Millis = 1_000;
pub const MIN: Millis = 60 * SEC;
pub const HOUR: Millis = 60 * MIN;
pub const DAY: Millis = 24 * HOUR;

pub trait Clock {
    fn now_ms(&self) -> Millis;
}

/// 生产时钟。取不到系统时间时返回 0（宁可账本记 0 也不 panic）。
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

/// 虚拟时钟：单测与回放专用。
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

    /// 秒级推进的语法糖：单测里读起来更接近场景（「又工作了 30 分钟」）。
    pub fn advance_secs(&self, secs: i64) {
        self.advance(secs * SEC);
    }
}

impl Clock for VirtualClock {
    fn now_ms(&self) -> Millis {
        self.now.get()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn virtual_clock_advances() {
        let c = VirtualClock::new(0);
        c.advance_secs(90);
        assert_eq!(c.now_ms(), 90 * SEC);
        c.set(MIN);
        assert_eq!(c.now_ms(), 60_000);
    }
}
