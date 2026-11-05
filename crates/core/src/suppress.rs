//! 抑制判定：**先排除自己的窗口**，再看是不是全屏/演示。
//!
//! 职责：把"现在该不该弹提醒"这件事从平台 API 里抽出来，做成可单测的纯函数。
//!
//! 关键决策与为什么：
//! - **绝不采信"看见全屏就算抑制"**：我们自己的休息覆盖层就是跨屏、置顶、全屏的窗口。
//!   如果判定把它自己算进去，就会变成：第一次休息之后抑制一直生效 → **从此再也不弹任何
//!   提醒，而且不弹所以用户永远发现不了**——工具静默变砖，数据却看起来"休息得挺好"。
//!   这是最坏的一类失败，所以"前台窗口属于本进程 → 一定不是抑制"是第一优先级。
//! - QUNS（`SHQueryUserNotificationState`）只作**辅助**：它在演示态/全屏 D3D 下确实有用，
//!   但它不知道窗口是谁的，所以不能单独用它做判定。
//! - 判定纯函数化之后，"覆盖层可见期间不得自我抑制"才能是断言而不是祈祷。
//!
//! 契约：`is_suppressed` 只读入参；返回 `Some(原因)` 表示"别打扰"。
//! 参见 docs/explanation/decisions.md「抑制（不是离席、也不是暂停）」。

use crate::layout::PhysRect;

/// 前台窗口的事实（由平台层填）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ForegroundInfo {
    /// 前台窗口所属进程。
    pub pid: u32,
    /// 前台窗口的物理矩形。
    pub rect: PhysRect,
    /// 它所在显示器的物理矩形。
    pub monitor: PhysRect,
    /// QUNS 是否报"演示态"（辅助信号）。
    pub presentation_mode: bool,
    /// 窗口有标题栏/边框，或处于最大化，或它本身就是桌面/任务栏这类 shell 窗口。
    ///
    /// 为什么需要它：`GetWindowRect` 对"最大化"的窗口也会盖满显示器，桌面窗口
    /// （`Progman`/`WorkerW`）同样如此。只看矩形的话，点一下桌面、或者在一个
    /// 最大化的终端里打字，都会被判成"全屏看视频"——提醒于是被无限期抑制。
    /// 现场数据里两天记了 49 次 `fullscreen`，密集时每分钟一次。
    pub framed: bool,
}

impl ForegroundInfo {
    /// 窗口是否盖满它所在的那块显示器（留 2px 容差：最大化窗口常差几像素）。
    pub fn covers_monitor(&self) -> bool {
        const TOL: i32 = 2;
        self.rect.x <= self.monitor.x + TOL
            && self.rect.y <= self.monitor.y + TOL
            && self.rect.right() >= self.monitor.right() - TOL
            && self.rect.bottom() >= self.monitor.bottom() - TOL
    }
}

/// 现在是否处于抑制态。
///
/// 顺序很重要：**先排除本进程**，再看全屏，最后才考虑演示态。
pub fn is_suppressed(info: &ForegroundInfo, our_pid: u32) -> Option<&'static str> {
    if info.pid == our_pid {
        // 我们自己的窗口（预告条/HUD/过场层/休息页）永远不算抑制。
        return None;
    }
    if info.covers_monitor() && !info.framed {
        return Some("fullscreen");
    }
    if info.presentation_mode {
        return Some("presentation");
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mon() -> PhysRect {
        PhysRect {
            x: 0,
            y: 0,
            w: 1920,
            h: 1080,
        }
    }

    fn full() -> PhysRect {
        mon()
    }

    #[test]
    fn overlay_visible_does_not_self_suppress() {
        // 最坏的一类 bug：自己的休息覆盖层是跨屏置顶全屏窗口，
        // 如果它把抑制判成"生效"，第一次休息之后就再也不会弹提醒了——
        // 而且因为不弹，用户永远不会发现。
        let ours = ForegroundInfo {
            pid: 4242,
            rect: full(),
            monitor: mon(),
            presentation_mode: false,
            framed: false,
        };
        assert_eq!(
            is_suppressed(&ours, 4242),
            None,
            "本进程的全屏覆盖层绝不能被当成抑制"
        );
        // 就算 QUNS 同时报演示态，也不能采信
        let ours_demo = ForegroundInfo {
            presentation_mode: true,
            ..ours
        };
        assert_eq!(is_suppressed(&ours_demo, 4242), None);
    }

    #[test]
    fn other_apps_fullscreen_still_suppresses() {
        let other = ForegroundInfo {
            pid: 7,
            rect: full(),
            monitor: mon(),
            presentation_mode: false,
            framed: false,
        };
        assert_eq!(is_suppressed(&other, 4242), Some("fullscreen"));
    }

    #[test]
    fn windowed_and_slightly_offset_windows_do_not_suppress() {
        let windowed = ForegroundInfo {
            pid: 7,
            rect: PhysRect {
                x: 100,
                y: 100,
                w: 800,
                h: 600,
            },
            monitor: mon(),
            presentation_mode: false,
            framed: false,
        };
        assert_eq!(is_suppressed(&windowed, 4242), None);
        // 最大化但不是全屏（任务栏露一点）
        let maximized = ForegroundInfo {
            rect: PhysRect {
                x: 0,
                y: 0,
                w: 1920,
                h: 1040,
            },
            ..windowed
        };
        assert_eq!(
            is_suppressed(&maximized, 4242),
            None,
            "盖不满整块屏就不算全屏"
        );
    }

    #[test]
    fn presentation_mode_is_the_auxiliary_signal() {
        let demo = ForegroundInfo {
            pid: 7,
            rect: PhysRect {
                x: 10,
                y: 10,
                w: 400,
                h: 300,
            },
            monitor: mon(),
            presentation_mode: true,
            framed: true,
        };
        assert_eq!(is_suppressed(&demo, 4242), Some("presentation"));
    }

    #[test]
    fn a_maximized_or_framed_window_is_not_fullscreen() {
        // 最大化窗口与桌面窗口的矩形同样盖满显示器。若只看矩形，
        // 点一下桌面或在一个最大化的终端里打字就会把提醒无限期抑制掉。
        let maximized = ForegroundInfo {
            pid: 7,
            rect: full(),
            monitor: mon(),
            presentation_mode: false,
            framed: true,
        };
        assert_eq!(is_suppressed(&maximized, 4242), None);
    }

    #[test]
    fn secondary_monitor_fullscreen_counts() {
        let second = PhysRect {
            x: -1920,
            y: 0,
            w: 1920,
            h: 1080,
        };
        let other = ForegroundInfo {
            pid: 7,
            rect: second,
            monitor: second,
            presentation_mode: false,
            framed: false,
        };
        assert_eq!(is_suppressed(&other, 4242), Some("fullscreen"));
    }
}
