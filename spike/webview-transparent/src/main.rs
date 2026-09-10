//! WebView2 透明置顶 click-through 窗口 spike（一次性验证工具，不是产品代码）。
//!
//! 职责：在**真实 Windows 桌面**上造出「不透明垫底层 + 透明覆盖层」两层窗口，
//! 并自证三件事：①覆盖层是否真的与桌面做逐像素 alpha 合成；②鼠标是否穿透；
//! ③分层窗口上的 WebView2 是否持续重绘、是否抢焦点。
//!
//! 关键决策与为什么：
//! - 用 Tauri v2（= M2 拟采用的栈）而不是裸 Win32：结论要能直接迁移到产品，
//!   且要顺带验证 `transparent` / `always_on_top` / `focusable(false)` /
//!   `set_ignore_cursor_events` 这几个 Tauri 开关在 Windows 上的真实效果。
//! - 自证而非肉眼：截图用 GetDC(NULL)+BitBlt 取**桌面合成结果**（DWM 合成后的像素，
//!   含分层窗口 alpha），命中测试用 WindowFromPoint+GetAncestor(GA_ROOT)，
//!   click-through 用 SendInput 发**真实鼠标事件**再看垫底层页面有没有收到。
//! - 再加一路 PrintWindow 自拍：区分「WebView2 没画」与「画了但没合成进桌面」——
//!   这两种失败在只看屏幕截图时长得一样，但修法完全不同。
//! - 垫底层用四色象限：采样点颜色可反推 overlay 的混合是否发生（黑底/白底都会露馅）。
//! - 页面→宿主的回传通道用 `location.hash` + `Window::url()`，不用 document.title：
//!   Tauri 不像浏览器那样把 document.title 同步到窗口标题（实测窗口标题恒为初始值），
//!   而读 URL 片段不需要 IPC 权限、不需要 capability 文件。
//! - 采样前把两层都重新 SetWindowPos(HWND_TOPMOST)：别人家的置顶窗口会插到我们上面，
//!   产品里同样需要周期性重申置顶，这里顺手验证「重申即回到最上」成立。
//!
//! 契约：`recoup-spike-webview.exe --case <veil|disc|anim|secondary> --out <windows 目录>`
//! 一次运行写一份 `<out>\report-<case>.json` + `<out>\shot-a|shot-b-<case>.bmp`，然后退出。
//! 参见 docs/spike-webview-transparent.md。

#![cfg(windows)]

use std::ffi::c_void;
use std::fs;
use std::path::PathBuf;
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use tauri::{App, WebviewUrl, WebviewWindow, WebviewWindowBuilder};
use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::Graphics::Gdi::{
    BitBlt, CombineRgn, CreateCompatibleBitmap, CreateCompatibleDC, CreateEllipticRgn,
    CreateRectRgn, DeleteDC, DeleteObject, GetDC, GetDIBits, ReleaseDC, SelectObject, SetWindowRgn,
    BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HGDIOBJ, RGN_DIFF, SRCCOPY,
};
use windows::Win32::Storage::Xps::{PrintWindow, PRINT_WINDOW_FLAGS};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, INPUT_MOUSE, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, MOUSEINPUT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetAncestor, GetClassNameW, GetCursorPos, GetForegroundWindow, GetWindowLongPtrW, GetWindowRect,
    IsWindowVisible, SetCursorPos, SetLayeredWindowAttributes, SetWindowLongPtrW, SetWindowPos,
    WindowFromPoint, GA_ROOT, GWL_EXSTYLE, HWND_TOPMOST, LWA_ALPHA, SWP_FRAMECHANGED,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW,
};

/// 浏览器参数：禁止后台节流，否则窗口未被前台激活时 WebView2 可能不重绘，
/// 会把「不闪」测成「不画」。
const BROWSER_ARGS: &str = "--disable-background-timer-throttling \
--disable-renderer-backgrounding --disable-backgrounding-occluded-windows";

/// 覆盖层里实心圆的半径，须与 web/overlay.html 保持一致。
const DISC_RADIUS: f64 = 180.0;

/// PW_RENDERFULLCONTENT：windows-rs 只生成了 PW_CLIENTONLY，这里按 SDK 定义补一个。
const PW_RENDERFULLCONTENT: PRINT_WINDOW_FLAGS = PRINT_WINDOW_FLAGS(2);

/// WS_EX_LAYERED：tao 为 click-through 会同时加 TRANSPARENT + LAYERED，
/// 而分层窗口不合成子窗口内容——这正是本 spike 要证伪的那条路。
const WS_EX_LAYERED_BIT: u32 = 0x0008_0000;

struct CaseCfg {
    /// 覆盖层页面画什么：veil | disc | anim | ring
    mode: &'static str,
    click_through: bool,
    /// set_ignore_cursor_events 之后去掉 WS_EX_LAYERED（候选修法 A）
    strip_layered: bool,
    /// 不透明窗口 + SetWindowRgn 挖洞（候选退路 B：洞内透出桌面且点击穿透）
    region_hole: bool,
    /// 给分层窗口补 SetLayeredWindowAttributes(LWA_ALPHA)，看能否救回渲染（候选 C）
    lwa: bool,
    /// 不透明覆盖层（BRIEF §6.3 退路：黑 → 星空 → 黑）
    opaque: bool,
    hide_overlay: bool,
}

fn case_cfg(case: &str) -> CaseCfg {
    let base = CaseCfg {
        mode: "veil",
        click_through: false,
        strip_layered: false,
        region_hole: false,
        lwa: false,
        opaque: false,
        hide_overlay: false,
    };
    match case {
        "veil" => base,
        "veil_ct" => CaseCfg { click_through: true, ..base },
        "disc" => CaseCfg { mode: "disc", click_through: true, ..base },
        "disc_nolayered" => CaseCfg { mode: "disc", click_through: true, strip_layered: true, ..base },
        "anim" => CaseCfg { mode: "anim", click_through: true, ..base },
        "anim_nolayered" => CaseCfg { mode: "anim", click_through: true, strip_layered: true, ..base },
        "baseonly" => CaseCfg { hide_overlay: true, ..base },
        "secondary" => CaseCfg { click_through: true, ..base },
        "opaque" => CaseCfg { opaque: true, ..base },
        "opaque_ct" => CaseCfg { opaque: true, click_through: true, ..base },
        "layer_lwa" => CaseCfg { mode: "disc", click_through: true, lwa: true, ..base },
        "ring_region" => CaseCfg { mode: "ring", region_hole: true, opaque: true, ..base },
        _ => base,
    }
}
#[derive(Clone)]
struct Layout {
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    monitor: String,
    scale: f64,
}

struct Args {
    case: String,
    out: PathBuf,
}

fn parse_args() -> Args {
    let mut case = "veil".to_string();
    let mut out = PathBuf::from(std::env::var("RECOUP_SPIKE_OUT").unwrap_or_else(|_| "recoup-spike-out".into()));
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        match a.as_str() {
            "--case" => case = it.next().unwrap_or(case),
            "--out" => out = PathBuf::from(it.next().unwrap_or_default()),
            _ => {}
        }
    }
    Args { case, out }
}

fn main() {
    let args = parse_args();
    let case = args.case.clone();
    let out = args.out.clone();
    tauri::Builder::default()
        .setup(move |app| {
            let cfg = case_cfg(&case);
            let layout = layout_for(app, &case);
            let base = build_base(app, &layout, cfg.hide_overlay)?;
            let overlay = build_overlay(app, &layout, &case, &cfg)?;

            // click-through 关闭的对照组：veil 故意不穿透；其余走 Tauri API。
            if cfg.click_through {
                overlay.set_ignore_cursor_events(true)?;
            }
            // 候选修法 A：只保留 WS_EX_TRANSPARENT（穿透），剥掉 WS_EX_LAYERED（杀渲染）。
            if cfg.strip_layered {
                let _ = strip_layered(overlay.hwnd().ok());
            }
            // 候选 C：给分层窗口补上分层属性，看能否把内容救回来。
            if cfg.lwa {
                if let Ok(h) = overlay.hwnd() {
                    let _ = unsafe {
                        SetLayeredWindowAttributes(h, windows::Win32::Foundation::COLORREF(0), 255, LWA_ALPHA)
                    };
                }
            }


            let case2 = case.clone();
            let out2 = out.clone();
            let cfg2 = case_cfg(&case);
            thread::spawn(move || {
                let report = run_case(&case2, &cfg2, &base, &overlay, &layout, &out2);
                let _ = fs::create_dir_all(&out2);
                let _ = fs::write(
                    out2.join(format!("report-{case2}.json")),
                    serde_json::to_string_pretty(&report).unwrap_or_default(),
                );
                std::process::exit(0);
            });
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("tauri run failed");
}

fn layout_for(app: &App, case: &str) -> Layout {
    let monitors = app.available_monitors().unwrap_or_default();
    let primary = app.primary_monitor().unwrap_or(None);
    let primary_pos = primary.as_ref().map(|m| (m.position().x, m.position().y));
    let secondary = monitors
        .iter()
        .find(|m| Some((m.position().x, m.position().y)) != primary_pos);

    if case == "secondary" {
        if let Some(m) = secondary {
            return Layout {
                x: m.position().x + 100,
                y: m.position().y + 100,
                w: 800,
                h: 600,
                monitor: m.name().cloned().unwrap_or_default(),
                scale: m.scale_factor(),
            };
        }
    }
    let m = primary.or_else(|| monitors.first().cloned());
    let (mx, my, mw, mh, name, scale) = match m {
        Some(m) => (
            m.position().x,
            m.position().y,
            m.size().width as i32,
            m.size().height as i32,
            m.name().cloned().unwrap_or_default(),
            m.scale_factor(),
        ),
        None => (0, 0, 1920, 1080, String::new(), 1.0),
    };
    let (w, h) = (960, 540);
    Layout {
        x: mx + mw - w - 40,
        y: my + mh - h - 40,
        w,
        h,
        monitor: name,
        scale,
    }
}

fn build_base(app: &App, l: &Layout, hide_overlay: bool) -> tauri::Result<WebviewWindow> {
    let _ = hide_overlay;
    WebviewWindowBuilder::new(app, "base", WebviewUrl::App("base.html".into()))
        .title("recoup-spike-base")
        .inner_size(l.w as f64, l.h as f64)
        .position(l.x as f64, l.y as f64)
        .decorations(false)
        .resizable(false)
        .shadow(false)
        .always_on_top(true)
        .focused(true)
        .additional_browser_args(BROWSER_ARGS)
        .build()
}

fn build_overlay(app: &App, l: &Layout, case: &str, cfg: &CaseCfg) -> tauri::Result<WebviewWindow> {
    WebviewWindowBuilder::new(
        app,
        "overlay",
        WebviewUrl::App(format!("overlay.html?case={}", cfg.mode).into()),
    )
    .title("recoup-spike-overlay")
    .inner_size(l.w as f64, l.h as f64)
    .position(l.x as f64, l.y as f64)
    .decorations(false)
    .resizable(false)
    .shadow(false)
    .transparent(!cfg.opaque)
    .always_on_top(true)
    .skip_taskbar(true)
    .focusable(false)
    .focused(false)
    .visible(!cfg.hide_overlay)
    .additional_browser_args(BROWSER_ARGS)
    .build()
}

/// 剥掉 WS_EX_LAYERED、保留 WS_EX_TRANSPARENT（鼠标穿透由此单独成立）。
fn strip_layered(h: Option<HWND>) -> Value {
    let Some(h) = h else { return json!(null) };
    let before = unsafe { GetWindowLongPtrW(h, GWL_EXSTYLE) } as u32;
    let after = before & !WS_EX_LAYERED_BIT;
    unsafe { SetWindowLongPtrW(h, GWL_EXSTYLE, after as isize) };
    let _ = unsafe {
        SetWindowPos(
            h,
            None,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
        )
    };
    json!({ "before": format!("0x{before:08x}"), "after": format!("0x{after:08x}") })
}

/// 候选 B：窗口可见区 = 整块矩形 **减去** 中心椭圆 → 中心是一个真洞。
/// 洞内既露出桌面，也不属于本窗口（点击自然落到下面的窗口）。
fn make_hole(h: Option<HWND>, l: &Layout) -> Value {
    let Some(h) = h else { return json!(null) };
    unsafe {
        let full = CreateRectRgn(0, 0, l.w, l.h);
        let hole = CreateEllipticRgn(
            l.w / 2 - DISC_RADIUS as i32,
            l.h / 2 - DISC_RADIUS as i32,
            l.w / 2 + DISC_RADIUS as i32,
            l.h / 2 + DISC_RADIUS as i32,
        );
        let dest = CreateRectRgn(0, 0, 1, 1);
        let kind = CombineRgn(Some(dest), Some(full), Some(hole), RGN_DIFF);
        let ok = SetWindowRgn(h, Some(dest), true) != 0;
        let _ = DeleteObject(HGDIOBJ(full.0));
        let _ = DeleteObject(HGDIOBJ(hole.0));
        json!({ "combine": kind.0, "set_window_rgn_ok": ok })
    }
}

fn window_rect(h: HWND) -> Value {
    let mut r = windows::Win32::Foundation::RECT::default();
    let ok = unsafe { GetWindowRect(h, &mut r) }.is_ok();
    json!({ "ok": ok, "rect": [r.left, r.top, r.right, r.bottom] })
}

/// 读页面的 `#fragment`（页面用它当「我准备好了 / 我收到点击了」的信号）。
fn frag(w: &WebviewWindow) -> String {
    w.url()
        .ok()
        .and_then(|u| u.fragment().map(|s| s.to_string()))
        .unwrap_or_default()
}

// ---------------------------------------------------------------- 主流程

fn run_case(
    case: &str,
    cfg: &CaseCfg,
    base: &WebviewWindow,
    overlay: &WebviewWindow,
    l: &Layout,
    out_dir: &PathBuf,
) -> Value {
    // 候选 B：不透明窗口 + 挖一个椭圆洞（洞内是桌面，且点击穿透）。
    let region_info = if cfg.region_hole {
        make_hole(overlay.hwnd().ok(), l)
    } else {
        json!(null)
    };
    // 1) 等两个页面都报「首帧已绘制」
    let wait0 = Instant::now();
    let mut base_frag = String::new();
    let mut overlay_frag = String::new();
    let mut wait_ms = 0u128;
    while wait0.elapsed() < Duration::from_secs(20) {
        base_frag = frag(base);
        overlay_frag = frag(overlay);
        if base_frag.contains("loaded") && overlay_frag.contains("ready") {
            break;
        }
        thread::sleep(Duration::from_millis(100));
    }
    wait_ms = wait0.elapsed().as_millis();
    thread::sleep(Duration::from_millis(1200)); // 再等一拍，确保 DWM 已合成

    let base_hwnd = base.hwnd().ok();
    let overlay_hwnd = overlay.hwnd().ok();
    let (base_h, overlay_h) = (hwnd_num(base_hwnd), hwnd_num(overlay_hwnd));

    // 2) 重申置顶（别人家的置顶窗口会插到我们上面）
    let raised = raise_topmost(base_hwnd);
    thread::sleep(Duration::from_millis(120));
    // hide_overlay 的对照组不能重申置顶：SWP_SHOWWINDOW 会把隐藏窗口显示出来。
    let raised_overlay = if cfg.hide_overlay {
        false
    } else {
        raise_topmost(overlay_hwnd)
    };
    thread::sleep(Duration::from_millis(350));

    let cx = l.x + l.w / 2;
    let cy = l.y + l.h / 2;

    // 3) 命中测试：中心点 + overlay 外侧一点
    let hit_center = hit_test(POINT { x: cx, y: cy }, base_h, overlay_h);
    let hit_outside = hit_test(
        POINT {
            x: l.x - 40,
            y: cy,
        },
        base_h,
        overlay_h,
    );

    // 4) 像素取证**必须在真实点击之前**：点击一旦穿透到垫底层，Windows 会把垫底层
    //    激活并抬到同为 topmost 的覆盖层之上（实测），此后再截图就只剩垫底层，
    //    会把「能渲染」误判成「不能渲染」。
    let shot_a = capture_screen(l.x, l.y, l.w, l.h);
    let self_shot = overlay_hwnd.and_then(|h| capture_window(h, l.w, l.h));
    thread::sleep(Duration::from_millis(300));
    let shot_b = capture_screen(l.x, l.y, l.w, l.h);

    // 5) 真实鼠标点击：穿透成立 → 垫底层页面收到 clicked=1
    let fg_before = format!("{:?}", unsafe { GetForegroundWindow() }.0);
    let click = click_test(cx, cy, base);
    let fg_after = format!("{:?}", unsafe { GetForegroundWindow() }.0);

    // 6) 点击后的第三帧：用来观察「穿透会不会把下层窗口抬到覆盖层之上」
    thread::sleep(Duration::from_millis(250));
    let shot_c = capture_screen(l.x, l.y, l.w, l.h);
    if let Some(s) = &shot_a {
        let _ = fs::write(out_dir.join(format!("shot-a-{case}.bmp")), bmp_bytes(s));
    }
    if let Some(s) = &shot_b {
        let _ = fs::write(out_dir.join(format!("shot-b-{case}.bmp")), bmp_bytes(s));
    }
    if let Some(s) = &self_shot {
        let _ = fs::write(out_dir.join(format!("self-{case}.bmp")), bmp_bytes(s));
    }

    // 采样点刻意避开象限分界线（x/y = 0.5）与圆心，避免「边界像素算谁的」歧义。
    // OUT_*：距圆心 275px > 半径 180，位于圆外的透明区。
    // IN_* ：距圆心 ≈100px < 半径 180，位于实心圆内。
    let points: Vec<(&str, f64, f64)> = vec![
        ("OUT_TL", 0.25, 0.25),
        ("OUT_TR", 0.75, 0.25),
        ("OUT_BL", 0.25, 0.75),
        ("OUT_BR", 0.75, 0.75),
        ("IN_TL", 0.40, 0.45),
        ("IN_BR", 0.60, 0.55),
    ];
    let rgbs = |s: &Option<Shot>| -> Vec<[u8; 3]> {
        points
            .iter()
            .map(|(_, fx, fy)| {
                s.as_ref()
                    .and_then(|s| sample(s, *fx, *fy))
                    .map(|(r, g, b)| [r, g, b])
                    .unwrap_or([0, 0, 0])
            })
            .collect()
    };
    let ra = rgbs(&shot_a);
    let rb = rgbs(&shot_b);
    let rs = rgbs(&self_shot);
    let rc = rgbs(&shot_c);
    let post_click_screen_equals_base = rc
        .iter()
        .enumerate()
        .filter(|(i, v)| {
            let gt = [
                [255, 32, 25],
                [68, 0, 246],
                [248, 255, 79],
                [255, 255, 255],
                [255, 32, 25],
                [255, 255, 255],
            ][*i];
            **v == gt
        })
        .count();
    let screen_frame_changed = ra != rb;
    let self_frame_visible = self_shot.is_some();

    let mut pixels = serde_json::Map::new();
    for (i, (name, fx, fy)) in points.iter().enumerate() {
        pixels.insert(
            name.to_string(),
            json!({
                "xy": [l.x + (l.w as f64 * fx) as i32, l.y + (l.h as f64 * fy) as i32],
                "screen_a": ra[i],
                "screen_b": rb[i],
                "self": rs[i],
                "inside_disc": dist_to_center(*fx, *fy, l) <= DISC_RADIUS,
            }),
        );
    }

    json!({
        "case": case,
        "cfg": {
            "mode": cfg.mode,
            "click_through": cfg.click_through,
            "strip_layered": cfg.strip_layered,
            "region_hole": cfg.region_hole,
            "lwa": cfg.lwa,
            "opaque": cfg.opaque,
            "hide_overlay": cfg.hide_overlay,
        },
        "layout": { "x": l.x, "y": l.y, "w": l.w, "h": l.h, "monitor": l.monitor, "scale": l.scale },
        "hwnd": { "base": base_h, "overlay": overlay_h },
        "region_hole": region_info,
        "window_rect": {
            "base": base_hwnd.map(window_rect).unwrap_or(json!(null)),
            "overlay": overlay_hwnd.map(window_rect).unwrap_or(json!(null)),
        },
        "class": {
            "base": base_hwnd.map(class_name).unwrap_or_default(),
            "overlay": overlay_hwnd.map(class_name).unwrap_or_default(),
        },
        "visible": {
            "base": base_hwnd.map(is_visible).unwrap_or(false),
            "overlay": overlay_hwnd.map(is_visible).unwrap_or(false),
        },
        "overlay_exstyle": overlay_hwnd.map(ex_style).unwrap_or_default(),
        "ready_wait_ms": wait_ms,
        "fragments": { "base": base_frag, "overlay": overlay_frag },
        "topmost_reasserted": { "base": raised, "overlay": raised_overlay },
        "hit_test": { "center": hit_center, "outside": hit_outside },
        "click": click,
        "foreground": { "before": fg_before, "after": fg_after },
        "pixels": pixels,
        "screen_frame_changed": screen_frame_changed,
        "self_capture_ok": self_frame_visible,
        "post_click": {
            "screen_c": rc,
            "screen_c_matches_base_points": post_click_screen_equals_base,
            "screen_changed_by_click": rc != ra,
        },
        "shot_size": shot_a.as_ref().map(|s| json!([s.w, s.h])),
    })
}

fn hwnd_num(h: Option<HWND>) -> Option<i64> {
    h.map(|h| h.0 as i64)
}

fn is_visible(h: HWND) -> bool {
    unsafe { IsWindowVisible(h).as_bool() }
}

fn raise_topmost(h: Option<HWND>) -> bool {
    match h {
        Some(h) => unsafe {
            SetWindowPos(
                h,
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
            )
            .is_ok()
        },
        None => false,
    }
}

fn class_name(h: HWND) -> String {
    let mut buf = [0u16; 256];
    let n = unsafe { GetClassNameW(h, &mut buf) };
    if n <= 0 {
        return String::new();
    }
    String::from_utf16_lossy(&buf[..n as usize])
}

fn ex_style(h: HWND) -> Value {
    let ex = unsafe { GetWindowLongPtrW(h, GWL_EXSTYLE) } as u32;
    json!({
        "raw": format!("0x{ex:08x}"),
        "LAYERED": ex & 0x00080000 != 0,
        "TRANSPARENT": ex & 0x00000020 != 0,
        "TOOLWINDOW": ex & 0x00000080 != 0,
        "NOACTIVATE": ex & 0x08000000 != 0,
        "TOPMOST_bit": ex & 0x00000008 != 0,
    })
}

fn hit_test(p: POINT, base_h: Option<i64>, overlay_h: Option<i64>) -> Value {
    let hwnd = unsafe { WindowFromPoint(p) };
    let root = if hwnd.0.is_null() {
        HWND::default()
    } else {
        unsafe { GetAncestor(hwnd, GA_ROOT) }
    };
    json!({
        "point": [p.x, p.y],
        "hwnd": hwnd.0 as i64,
        "class": if hwnd.0.is_null() { String::new() } else { class_name(hwnd) },
        "root": root.0 as i64,
        "root_is_overlay": overlay_h == Some(root.0 as i64),
        "root_is_base": base_h == Some(root.0 as i64),
    })
}

fn click_test(cx: i32, cy: i32, base: &WebviewWindow) -> Value {
    let mut saved = POINT::default();
    let cursor_ok = unsafe { GetCursorPos(&mut saved) }.is_ok();
    let set_ok = unsafe { SetCursorPos(cx, cy) }.is_ok();
    thread::sleep(Duration::from_millis(120));
    let before = frag(base);
    let sent = unsafe {
        let down = INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT {
                    dx: 0,
                    dy: 0,
                    mouseData: 0,
                    dwFlags: MOUSEEVENTF_LEFTDOWN,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        };
        let up = INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT {
                    dx: 0,
                    dy: 0,
                    mouseData: 0,
                    dwFlags: MOUSEEVENTF_LEFTUP,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        };
        SendInput(&[down, up], std::mem::size_of::<INPUT>() as i32)
    };
    thread::sleep(Duration::from_millis(450));
    let after = frag(base);
    if cursor_ok {
        let _ = unsafe { SetCursorPos(saved.x, saved.y) };
    }
    json!({
        "cursor_saved": cursor_ok,
        "cursor_set": set_ok,
        "sendinput_count": sent,
        "base_frag_before": before,
        "base_frag_after": after,
        "base_received_click": after.contains("clicked="),
    })
}

// ---------------------------------------------------------------- 像素

struct Shot {
    w: i32,
    h: i32,
    rgb: Vec<u8>,
}

/// 桌面合成结果（DWM 之后的像素），坐标为虚拟桌面绝对坐标。
fn capture_screen(x: i32, y: i32, w: i32, h: i32) -> Option<Shot> {
    unsafe {
        let screen = GetDC(None);
        if screen.is_invalid() {
            return None;
        }
        let mem = CreateCompatibleDC(Some(screen));
        let bmp = CreateCompatibleBitmap(screen, w, h);
        let old = SelectObject(mem, HGDIOBJ(bmp.0));
        let blt_ok = BitBlt(mem, 0, 0, w, h, Some(screen), x, y, SRCCOPY).is_ok();

        let mut bi = BITMAPINFO::default();
        bi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
        bi.bmiHeader.biWidth = w;
        bi.bmiHeader.biHeight = -h;
        bi.bmiHeader.biPlanes = 1;
        bi.bmiHeader.biBitCount = 32;
        bi.bmiHeader.biCompression = BI_RGB.0;
        let mut buf = vec![0u8; (w * h * 4) as usize];
        let lines = GetDIBits(
            mem,
            bmp,
            0,
            h as u32,
            Some(buf.as_mut_ptr() as *mut c_void),
            &mut bi,
            DIB_RGB_COLORS,
        );
        SelectObject(mem, old);
        let _ = DeleteObject(HGDIOBJ(bmp.0));
        let _ = DeleteDC(mem);
        ReleaseDC(None, screen);

        if !blt_ok || lines == 0 {
            return None;
        }
        let mut rgb = vec![0u8; (w * h * 3) as usize];
        for i in 0..(w * h) as usize {
            rgb[i * 3] = buf[i * 4 + 2];
            rgb[i * 3 + 1] = buf[i * 4 + 1];
            rgb[i * 3 + 2] = buf[i * 4];
        }
        Some(Shot { w, h, rgb })
    }
}

/// 覆盖层自拍：PrintWindow(PW_RENDERFULLCONTENT) 抓窗口自己的内容，
/// 不看桌面合成——把「WebView2 没画」和「画了但没合成」分开。
fn capture_window(hwnd: HWND, w: i32, h: i32) -> Option<Shot> {
    unsafe {
        let screen = GetDC(None);
        if screen.is_invalid() {
            return None;
        }
        let mem = CreateCompatibleDC(Some(screen));
        let bmp = CreateCompatibleBitmap(screen, w, h);
        let old = SelectObject(mem, HGDIOBJ(bmp.0));
        let ok = PrintWindow(hwnd, mem, PW_RENDERFULLCONTENT).as_bool();

        let mut bi = BITMAPINFO::default();
        bi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
        bi.bmiHeader.biWidth = w;
        bi.bmiHeader.biHeight = -h;
        bi.bmiHeader.biPlanes = 1;
        bi.bmiHeader.biBitCount = 32;
        bi.bmiHeader.biCompression = BI_RGB.0;
        let mut buf = vec![0u8; (w * h * 4) as usize];
        let lines = GetDIBits(
            mem,
            bmp,
            0,
            h as u32,
            Some(buf.as_mut_ptr() as *mut c_void),
            &mut bi,
            DIB_RGB_COLORS,
        );
        SelectObject(mem, old);
        let _ = DeleteObject(HGDIOBJ(bmp.0));
        let _ = DeleteDC(mem);
        ReleaseDC(None, screen);

        if !ok || lines == 0 {
            return None;
        }
        let mut rgb = vec![0u8; (w * h * 3) as usize];
        for i in 0..(w * h) as usize {
            rgb[i * 3] = buf[i * 4 + 2];
            rgb[i * 3 + 1] = buf[i * 4 + 1];
            rgb[i * 3 + 2] = buf[i * 4];
        }
        Some(Shot { w, h, rgb })
    }
}

fn sample(s: &Shot, fx: f64, fy: f64) -> Option<(u8, u8, u8)> {
    let x = ((s.w as f64) * fx) as i32;
    let y = ((s.h as f64) * fy) as i32;
    if x < 0 || y < 0 || x >= s.w || y >= s.h {
        return None;
    }
    let i = ((y * s.w + x) * 3) as usize;
    Some((s.rgb[i], s.rgb[i + 1], s.rgb[i + 2]))
}

fn dist_to_center(fx: f64, fy: f64, l: &Layout) -> f64 {
    let dx = (fx - 0.5) * l.w as f64;
    let dy = (fy - 0.5) * l.h as f64;
    (dx * dx + dy * dy).sqrt()
}

/// 24-bit 自底向上 BMP（只为留证；分析用 JSON 里的采样点）。
fn bmp_bytes(s: &Shot) -> Vec<u8> {
    let row_raw = s.w * 3;
    let pad = (4 - row_raw % 4) % 4;
    let row = row_raw + pad;
    let data_len = row * s.h;
    let mut out = Vec::with_capacity(54 + data_len as usize);
    let file_len = 54 + data_len;
    out.extend_from_slice(b"BM");
    out.extend_from_slice(&file_len.to_le_bytes());
    out.extend_from_slice(&[0u8; 4]);
    out.extend_from_slice(&54u32.to_le_bytes());
    out.extend_from_slice(&40u32.to_le_bytes());
    out.extend_from_slice(&s.w.to_le_bytes());
    out.extend_from_slice(&s.h.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&24u16.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&data_len.to_le_bytes());
    out.extend_from_slice(&[0u8; 16]);
    for y in (0..s.h).rev() {
        for x in 0..s.w {
            let i = ((y * s.w + x) * 3) as usize;
            out.push(s.rgb[i + 2]);
            out.push(s.rgb[i + 1]);
            out.push(s.rgb[i]);
        }
        out.extend(std::iter::repeat(0u8).take(pad as usize));
    }
    out
}
