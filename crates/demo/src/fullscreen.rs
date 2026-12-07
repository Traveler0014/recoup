//! 前台窗口算不算铺满这块屏幕。
//!
//! 客户区盖住显示器才有可能是全屏。Chromium 把标题栏画在客户区里，
//! 没有任务栏或任务栏自动隐藏时，最大化窗口的客户区也会贴到屏幕边上。
//! 这种窗口仍是最大化，标题栏样式还在。F11 和网页视频全屏会去掉标题栏；
//! 从已经最大化的窗口进去时，`IsZoomed` 往往仍是真，不能单靠它排除。

#[derive(Clone, Copy)]
pub struct Rect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

/// 允许一两像素的舍入。任务栏和标题栏都比这个厚。
const SLACK: i32 = 8;

pub fn is_fullscreen(client: Rect, monitor: Rect, zoomed: bool, caption: bool) -> bool {
    if !client_covers_monitor(client, monitor) {
        return false;
    }
    // 最大化且标题栏样式还在：客户区里画的标题栏也会贴到屏幕边上。
    if zoomed && caption {
        return false;
    }
    true
}

fn client_covers_monitor(client: Rect, monitor: Rect) -> bool {
    let width = monitor.right.saturating_sub(monitor.left);
    let height = monitor.bottom.saturating_sub(monitor.top);
    if width <= 0 || height <= 0 {
        return false;
    }
    client.left <= monitor.left.saturating_add(SLACK)
        && client.top <= monitor.top.saturating_add(SLACK)
        && client.right >= monitor.right.saturating_sub(SLACK)
        && client.bottom >= monitor.bottom.saturating_sub(SLACK)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn monitor() -> Rect {
        Rect {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        }
    }

    #[test]
    fn borderless_player_covers_the_monitor() {
        assert!(is_fullscreen(monitor(), monitor(), false, false));
    }

    #[test]
    fn chromium_fullscreen_from_maximized_drops_the_caption() {
        assert!(is_fullscreen(monitor(), monitor(), true, false));
    }

    #[test]
    fn maximized_chromium_with_no_taskbar_keeps_the_caption() {
        assert!(!is_fullscreen(monitor(), monitor(), true, true));
    }

    #[test]
    fn auto_hide_taskbar_inset_is_still_maximized() {
        let client = Rect {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1079,
        };
        assert!(!is_fullscreen(client, monitor(), true, true));
    }

    #[test]
    fn maximized_browser_leaves_the_taskbar() {
        let client = Rect {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1040,
        };
        assert!(!is_fullscreen(client, monitor(), true, true));
    }

    #[test]
    fn webpage_fullscreen_stays_inside_the_maximized_window() {
        let client = Rect {
            left: 8,
            top: 80,
            right: 1912,
            bottom: 1000,
        };
        assert!(!is_fullscreen(client, monitor(), true, true));
    }

    #[test]
    fn one_pixel_rounding_on_a_borderless_window_still_counts() {
        let client = Rect {
            left: 1,
            top: 1,
            right: 1919,
            bottom: 1079,
        };
        assert!(is_fullscreen(client, monitor(), false, false));
    }
}
