//! 前台窗口的客户区有没有盖住整块显示器。
//!
//! 最大化窗口会让出标题栏和任务栏，客户区盖不住整块屏幕。
//! Chromium 的 F11 和网页里的视频全屏会把客户区铺到显示器边上。
//! 从已经最大化的窗口进去时，`IsZoomed` 往往仍是真，不能靠这个标记排除。

#[derive(Clone, Copy)]
pub struct Rect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

/// 允许一两像素的舍入。任务栏和标题栏都比这个厚。
const SLACK: i32 = 8;

pub fn client_covers_monitor(client: Rect, monitor: Rect) -> bool {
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
    fn borderless_player_and_browser_fullscreen_cover_the_monitor() {
        // mpv 的无边框窗口，以及 Chromium F11 / 哔哩哔哩全屏的客户区，都铺到显示器边上。
        // 从最大化进去时窗口仍可能被记成 zoomed，判定不看这个标记。
        let client = Rect {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        };
        assert!(client_covers_monitor(client, monitor()));
    }

    #[test]
    fn maximized_browser_leaves_the_taskbar() {
        let client = Rect {
            left: 0,
            top: 32,
            right: 1920,
            bottom: 1040,
        };
        assert!(!client_covers_monitor(client, monitor()));
    }

    #[test]
    fn webpage_fullscreen_stays_inside_the_maximized_window() {
        let client = Rect {
            left: 8,
            top: 80,
            right: 1912,
            bottom: 1000,
        };
        assert!(!client_covers_monitor(client, monitor()));
    }

    #[test]
    fn one_pixel_rounding_still_counts() {
        let client = Rect {
            left: 1,
            top: 1,
            right: 1919,
            bottom: 1079,
        };
        assert!(client_covers_monitor(client, monitor()));
    }
}
