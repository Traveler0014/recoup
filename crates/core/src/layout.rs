//! 显示器几何：物理像素 ⇄ 逻辑像素的换算。**全是纯函数**。
//!
//! 职责：把"这块屏幕多大、缩放多少、窗口该放哪、虹膜焦点在哪"算清楚。
//!
//! 关键决策与为什么：
//! - **正确性必须靠单测，不能靠现场目测**：开发机两屏都是 100%，
//!   125/150/200% 与负坐标副屏只能靠用例守住。
//! - Tauri 的 `position` / `inner_size` 收的是**逻辑**单位（会被窗口所在屏的缩放
//!   再乘一次），而 `monitor.position()/size()` 给的是**物理**单位。
//!   两者混用是 DPI 相关 bug 的唯一来源——所以这里把两边都显式命名，
//!   并提供"我要物理上的右下角"这种意图级的函数。
//! - 逻辑矩形 = 物理矩形 / scale（含负原点的副屏：位移也要除）。
//! - 取整只在最后一步做，中间保持 f64，避免 125% 下的累积误差。
//!
//! 契约：`place_*` 返回**逻辑**坐标（直接喂给 Tauri）；`PhysRect` 一律是物理像素。
//! 参见 docs/explanation/decisions.md「平台与窗口」、docs/explanation/spike-webview-transparent.md。

use serde::{Deserialize, Serialize};

/// 一块显示器的物理矩形 + 缩放比。
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct MonitorInfo {
    /// 物理像素，虚拟桌面坐标（副屏可能是负的）。
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
    /// 缩放比（1.0 = 100%）。
    pub scale: f64,
}

impl MonitorInfo {
    /// 物理矩形。
    pub fn physical(&self) -> PhysRect {
        PhysRect {
            x: self.x,
            y: self.y,
            w: self.w,
            h: self.h,
        }
    }

    /// 逻辑矩形（原点位移与尺寸都除以缩放比）。
    pub fn logical(&self) -> LogicalRect {
        let s = self.scale_or_one();
        LogicalRect {
            x: self.x as f64 / s,
            y: self.y as f64 / s,
            w: self.w as f64 / s,
            h: self.h as f64 / s,
        }
    }

    pub fn right(&self) -> i32 {
        self.x + self.w as i32
    }

    pub fn bottom(&self) -> i32 {
        self.y + self.h as i32
    }

    pub fn scale_or_one(&self) -> f64 {
        if self.scale > 0.0 {
            self.scale
        } else {
            1.0
        }
    }

    /// 中心点（物理像素）——虹膜过场的默认焦点。
    pub fn center_physical(&self) -> (f64, f64) {
        (
            self.x as f64 + self.w as f64 / 2.0,
            self.y as f64 + self.h as f64 / 2.0,
        )
    }

    /// 这块屏是否包含某个物理点（左闭右开，避免两屏边界重复命中）。
    pub fn contains(&self, px: f64, py: f64) -> bool {
        px >= self.x as f64
            && py >= self.y as f64
            && px < self.x as f64 + self.w as f64
            && py < self.y as f64 + self.h as f64
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PhysRect {
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
}

impl PhysRect {
    pub fn right(&self) -> i32 {
        self.x + self.w as i32
    }
    pub fn bottom(&self) -> i32 {
        self.y + self.h as i32
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct LogicalRect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Corner {
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
    Center,
}

/// 一个窗口的落位：逻辑坐标（喂 Tauri）+ 换算出来的物理矩形（用于校验/截图）。
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Placement {
    pub logical_x: f64,
    pub logical_y: f64,
    pub logical_w: f64,
    pub logical_h: f64,
    pub physical: PhysRect,
}

/// 逻辑长度 → 物理长度（四舍五入到最近的像素）。
pub fn logical_to_physical(scale: f64, v: f64) -> i32 {
    let s = if scale > 0.0 { scale } else { 1.0 };
    (v * s).round() as i32
}

/// 物理长度 → 逻辑长度。
pub fn physical_to_logical(scale: f64, v: i32) -> f64 {
    let s = if scale > 0.0 { scale } else { 1.0 };
    v as f64 / s
}

/// 把窗口放到指定显示器的某个角上（窗口尺寸与边距都用**逻辑**单位表达）。
///
/// 典型用途：预告条贴右下角、覆盖层铺满一块屏。
pub fn place_on_monitor(
    m: &MonitorInfo,
    win_logical_w: f64,
    win_logical_h: f64,
    corner: Corner,
    margin_logical: f64,
) -> Placement {
    let r = m.logical();
    let (x, y) = match corner {
        Corner::TopLeft => (r.x + margin_logical, r.y + margin_logical),
        Corner::TopRight => (
            r.x + r.w - win_logical_w - margin_logical,
            r.y + margin_logical,
        ),
        Corner::BottomLeft => (
            r.x + margin_logical,
            r.y + r.h - win_logical_h - margin_logical,
        ),
        Corner::BottomRight => (
            r.x + r.w - win_logical_w - margin_logical,
            r.y + r.h - win_logical_h - margin_logical,
        ),
        Corner::Center => (
            r.x + (r.w - win_logical_w) / 2.0,
            r.y + (r.h - win_logical_h) / 2.0,
        ),
    };
    let s = m.scale_or_one();
    Placement {
        logical_x: x,
        logical_y: y,
        logical_w: win_logical_w,
        logical_h: win_logical_h,
        physical: PhysRect {
            x: (x * s).round() as i32,
            y: (y * s).round() as i32,
            w: logical_to_physical(s, win_logical_w).max(0) as u32,
            h: logical_to_physical(s, win_logical_h).max(0) as u32,
        },
    }
}

/// 铺满**整个虚拟桌面**（跨屏一个窗口）。
///
/// 为什么过场层要这么做：常驻的 WebView2 层每屏 ~200MB，三屏就是 600MB，
/// 而它画的是**同一份纯径向渐变**——没有任何理由付 N 份。
/// 代价只有"非主屏上内容被系统按 DPI 拉伸"，而**拉伸对纯渐变不可见**；
/// 所以过场层永远不要放文字（文字会糊）。
///
/// `anchor_scale` 是窗口的初始缩放比（Tauri 的逻辑坐标按窗口所在屏算），
/// 一般给主屏的 scale。
pub fn cover_virtual_screen(mons: &[MonitorInfo], anchor_scale: f64) -> Option<Placement> {
    let vs = virtual_screen(mons)?;
    let s = if anchor_scale > 0.0 {
        anchor_scale
    } else {
        1.0
    };
    Some(Placement {
        logical_x: vs.x as f64 / s,
        logical_y: vs.y as f64 / s,
        logical_w: vs.w as f64 / s,
        logical_h: vs.h as f64 / s,
        physical: vs,
    })
}

/// 铺满整块显示器（覆盖层/休息页）。
pub fn cover_monitor(m: &MonitorInfo) -> Placement {
    let r = m.logical();
    place_on_monitor(m, r.w, r.h, Corner::TopLeft, 0.0)
}

/// 物理点落在哪块屏上。
pub fn monitor_at(mons: &[MonitorInfo], px: f64, py: f64) -> Option<usize> {
    mons.iter().position(|m| m.contains(px, py))
}

/// 虚拟桌面的物理并集（多屏覆盖层 / 截图范围）。
pub fn virtual_screen(mons: &[MonitorInfo]) -> Option<PhysRect> {
    let first = mons.first()?;
    let mut x0 = first.x;
    let mut y0 = first.y;
    let mut x1 = first.right();
    let mut y1 = first.bottom();
    for m in mons.iter().skip(1) {
        x0 = x0.min(m.x);
        y0 = y0.min(m.y);
        x1 = x1.max(m.right());
        y1 = y1.max(m.bottom());
    }
    Some(PhysRect {
        x: x0,
        y: y0,
        w: (x1 - x0).max(0) as u32,
        h: (y1 - y0).max(0) as u32,
    })
}

/// 虹膜过场的焦点（物理像素）：默认屏中心，可指定活动窗口中心。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FocusMode {
    ScreenCenter,
    ActiveWindowCenter,
}

pub fn iris_focus(
    m: &MonitorInfo,
    mode: FocusMode,
    active_window_center: Option<(f64, f64)>,
) -> (f64, f64) {
    match (mode, active_window_center) {
        (FocusMode::ActiveWindowCenter, Some(c)) => c,
        _ => m.center_physical(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mon(scale: f64) -> MonitorInfo {
        MonitorInfo {
            x: 0,
            y: 0,
            w: 1920,
            h: 1080,
            scale,
        }
    }

    #[test]
    fn logical_rect_shrinks_with_scale() {
        let m = mon(1.5);
        let r = m.logical();
        assert_eq!((r.x, r.y), (0.0, 0.0));
        assert!((r.w - 1280.0).abs() < 1e-9);
        assert!((r.h - 720.0).abs() < 1e-9);
    }

    #[test]
    fn negative_origin_secondary_monitor_divides_the_offset_too() {
        // 副屏在左边：物理 x = -1920，150% 缩放后逻辑 x = -1280。
        let m = MonitorInfo {
            x: -1920,
            y: 0,
            w: 1920,
            h: 1080,
            scale: 1.5,
        };
        let r = m.logical();
        assert!((r.x + 1280.0).abs() < 1e-9, "位移也要除缩放比：{}", r.x);
        let p = place_on_monitor(&m, 960.0, 540.0, Corner::BottomRight, 40.0);
        // 逻辑上：右下角内缩 40
        assert!((p.logical_x - (-1280.0 + 1280.0 - 960.0 - 40.0)).abs() < 1e-9);
        assert!((p.logical_y - (720.0 - 540.0 - 40.0)).abs() < 1e-9);
        // 物理上：窗口尺寸 = 逻辑 × 1.5
        assert_eq!(p.physical.w, 1440);
        assert_eq!(p.physical.h, 810);
        assert_eq!(p.physical.right(), -1920 + 1920 - 60, "物理右边距 = 40×1.5");
    }

    #[test]
    fn placement_is_correct_at_100_125_150_200() {
        let cases: [(f64, f64); 4] = [(1.0, 1.0), (1.25, 1.25), (1.5, 1.5), (2.0, 2.0)];
        for (scale, factor) in cases {
            let m = mon(scale);
            let p = place_on_monitor(&m, 960.0, 540.0, Corner::BottomRight, 40.0);
            assert_eq!(
                p.physical.w,
                (960.0 * factor).round() as u32,
                "scale={scale} 时物理宽度"
            );
            assert_eq!(
                p.physical.h,
                (540.0 * factor).round() as u32,
                "scale={scale} 时物理高度"
            );
            // 右下角：右边距与下边距都要是 margin × scale（物理）
            assert_eq!(
                m.right() - p.physical.right(),
                (40.0 * factor).round() as i32,
                "scale={scale} 的物理右边距"
            );
            assert_eq!(
                m.bottom() - p.physical.bottom(),
                (40.0 * factor).round() as i32,
                "scale={scale} 的物理下边距"
            );
            assert_eq!(
                p.physical.x,
                (p.logical_x * factor).round() as i32,
                "scale={scale} 时物理 x = 逻辑 x × 缩放比"
            );
        }
    }

    #[test]
    fn cover_monitor_matches_the_monitor_exactly() {
        for scale in [1.0, 1.25, 1.5, 2.0] {
            let m = mon(scale);
            let p = cover_monitor(&m);
            assert_eq!(
                p.physical,
                m.physical(),
                "scale={scale} 时覆盖层必须严丝合缝"
            );
        }
    }

    #[test]
    fn monitor_at_and_virtual_screen() {
        let mons = vec![
            MonitorInfo {
                x: 0,
                y: 0,
                w: 1920,
                h: 1080,
                scale: 1.0,
            },
            MonitorInfo {
                x: -1920,
                y: 2,
                w: 1920,
                h: 1080,
                scale: 1.25,
            },
        ];
        assert_eq!(monitor_at(&mons, 100.0, 100.0), Some(0));
        assert_eq!(monitor_at(&mons, -100.0, 100.0), Some(1));
        assert_eq!(monitor_at(&mons, 5000.0, 0.0), None);
        assert_eq!(
            virtual_screen(&mons),
            Some(PhysRect {
                x: -1920,
                y: 0,
                w: 3840,
                h: 1082
            })
        );
    }

    #[test]
    fn virtual_screen_cover_is_one_window_for_all_monitors() {
        let mons = vec![
            mon(1.0),
            MonitorInfo {
                x: -1920,
                y: 2,
                w: 1920,
                h: 1080,
                scale: 1.25,
            },
        ];
        let p = cover_virtual_screen(&mons, 1.0).unwrap();
        assert_eq!(p.physical.x, -1920);
        assert_eq!(p.physical.w, 3840);
        assert_eq!(p.physical.h, 1082);
        // 逻辑坐标按锚点屏的缩放比换算（Tauri 收逻辑值）
        assert!((p.logical_x + 1920.0).abs() < 1e-9);
        assert!((p.logical_w - 3840.0).abs() < 1e-9);
        // 单屏时与 cover_monitor 等价
        let one = cover_virtual_screen(&[mon(1.5)], 1.5).unwrap();
        assert_eq!(one.physical, cover_monitor(&mon(1.5)).physical);
        assert_eq!(cover_virtual_screen(&[], 1.0), None);
    }

    #[test]
    fn iris_focus_defaults_to_screen_center() {
        let m = mon(1.0);
        assert_eq!(
            iris_focus(&m, FocusMode::ScreenCenter, None),
            (960.0, 540.0)
        );
        assert_eq!(
            iris_focus(&m, FocusMode::ScreenCenter, Some((10.0, 20.0))),
            (960.0, 540.0),
            "屏中心模式忽略活动窗口"
        );
        assert_eq!(
            iris_focus(&m, FocusMode::ActiveWindowCenter, Some((10.0, 20.0))),
            (10.0, 20.0)
        );
        assert_eq!(
            iris_focus(&m, FocusMode::ActiveWindowCenter, None),
            (960.0, 540.0),
            "拿不到活动窗口时退回屏中心"
        );
    }

    #[test]
    fn degenerate_scale_does_not_panic() {
        let m = MonitorInfo {
            x: 0,
            y: 0,
            w: 800,
            h: 600,
            scale: 0.0,
        };
        let p = cover_monitor(&m);
        assert_eq!(p.physical.w, 800, "scale=0 视为 1，不产生 NaN/0 宽窗口");
    }
}
