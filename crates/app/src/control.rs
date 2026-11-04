//! 控制平面：**原生**小窗口（Win32 + GDI）。预告条 / 角落 HUD / credit 实时表住在这里。
//!
//! 为什么不用主题那层 WebView2：
//! - **控制平面不依赖主题运行时**。"不伏击"是机制五原则之一；若预告与主题共用那个
//!   可能崩溃的 WebView，一次崩溃就等于"这一周静默少了预告"——而这正是 M0 要验的东西。
//!   这就是铁律"核心不依赖主题"在渲染层的落地。
//! - **DPI 正确**：跨虚拟屏的窗口在非主屏会被系统按 DPI 拉伸（渐变看不出来，**文字会糊**）。
//!   原生窗口按鼠标所在那块屏定位，没有这个问题。
//! - 零常驻内存、零启动延迟。
//!
//! 代价：存在两条渲染路径。分野是清晰的——**控制平面（核心的：预告/HUD）vs
//! 内容平面（主题的：星空/图片/过场）**，不是"同一件事写两遍"。
//!
//! 关键决策与为什么：
//! - **专用线程 + 消息泵**：窗口消息只在创建它的线程上派发；tick 线程只更新共享状态
//!   并 `PostMessage` 通知重画，绝不阻塞（与"引擎循环不做阻塞工作"同一条纪律）。
//! - **`LWA_ALPHA` 而不是逐像素 alpha**：预告条本来就是"极暗的一条"，整窗固定不透明度
//!   足够，而且省掉 GDI 不写 alpha 的整套 workaround（那是这类窗口最常见的 bug 源）。
//! - **`WS_EX_TRANSPARENT`**：穿透，绝不挡人。`WS_EX_NOACTIVATE`：不抢焦点。
//!
//! 契约：`ControlPlane::start()` 后，`show_bar/hide` 可从任意线程调用；
//! 窗口失败（注册/创建失败）时所有方法都是安全的 no-op——控制平面不可用不该拖垮核心。

use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex};

use recoup_core::layout::{place_on_monitor, Corner, MonitorInfo};

/// 一次绘制请求。
#[derive(Clone, Debug, Default)]
pub struct BarState {
    pub visible: bool,
    /// 顶上那行字。
    pub text: String,
    /// 右端的小字（例如"已达推后上限"）。
    pub hint: String,
    /// 1px 倒计时细线的剩余比例（1.0 = 刚开始，0.0 = 结束）。
    pub frac: f32,
    /// 物理矩形。
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    /// `Some(alpha)` = 这一帧是"纯色压暗面"（dim 主题），alpha 由它决定。
    pub veil_alpha: Option<u8>,
    /// HUD 的整窗 alpha（来自 `[hud].opacity`）。条与 dim 面不用它。
    pub hud_alpha: Option<u8>,
}

struct Shared {
    /// 调试档：不透明纯色块（先证明"窗口能画、位置对"，再调回设计值）。
    fill: bool,
    state: Mutex<BarState>,
    /// 控制线程的窗口句柄（创建后回填）。
    ready: Mutex<Option<isize>>,
}

#[derive(Clone)]
pub struct ControlPlane {
    shared: Arc<Shared>,
    tx: Sender<()>,
}

const WM_RECOUP_REDRAW: u32 = 0x8000 + 1; // WM_APP + 1

impl ControlPlane {
    /// 起控制平面线程；窗口建不起来时返回的句柄依然可用（全部 no-op）。
    pub fn start() -> Self {
        Self::start_with(false)
    }

    /// `fill = true`：画成不透明纯色块（调试"没画 vs 看不见"）。
    pub fn start_with(fill: bool) -> Self {
        let shared = Arc::new(Shared {
            fill,
            state: Mutex::new(BarState::default()),
            ready: Mutex::new(None),
        });
        let (tx, rx) = channel::<()>();
        let shared2 = Arc::clone(&shared);
        std::thread::spawn(move || {
            if let Err(e) = run_window(shared2, rx) {
                eprintln!("[recoup] 控制平面不可用（预告条/HUD 将不显示）：{e}");
            }
        });
        Self { shared, tx }
    }

    /// 在鼠标所在那块屏的顶部显示预告条。
    pub fn show_bar(
        &self,
        mon: &MonitorInfo,
        text: impl Into<String>,
        hint: impl Into<String>,
        frac: f32,
    ) {
        let w = (560.0 * mon.scale_or_one()).round() as i32;
        let h = (36.0 * mon.scale_or_one()).round() as i32;
        let place = place_on_monitor(mon, 560.0, 36.0, Corner::TopLeft, 0.0);
        let _ = place;
        let x = mon.x + (mon.w as i32 - w) / 2;
        let y = mon.y + (64.0 * mon.scale_or_one()).round() as i32;
        if let Ok(mut s) = self.shared.state.lock() {
            *s = BarState {
                visible: true,
                text: text.into(),
                hint: hint.into(),
                frac: frac.clamp(0.0, 1.0),
                x,
                y,
                w,
                h,
                veil_alpha: None,
                hud_alpha: None,
            };
        }
        self.notify();
    }

    /// 全屏 dim 面：**声明式主题 `dim` 的原生实现**——一块纯黑窗口，
    /// 整窗 alpha = amount。这样 `dim` 不需要 WebView2（零常驻、零首帧、立即就绪），
    /// 在没装 WebView2 的精简/受管系统上也能跑。
    ///
    /// `amount` = 压暗比例（0.0 = 全透，1.0 = 全黑）。
    pub fn show_veil(&self, cover: recoup_core::PhysRect, amount: f32) {
        let a = (amount.clamp(0.0, 1.0) * 255.0).round() as u8;
        if let Ok(mut s) = self.shared.state.lock() {
            *s = BarState {
                visible: true,
                text: String::new(),
                hint: String::new(),
                frac: 0.0,
                x: cover.x,
                y: cover.y,
                w: cover.w as i32,
                h: cover.h as i32,
                veil_alpha: Some(a),
                hud_alpha: None,
            };
        }
        self.notify();
    }

    /// 角落 HUD（默认只在休息期间显示）。
    pub fn show_hud(
        &self,
        mon: &MonitorInfo,
        text: impl Into<String>,
        frac: f32,
        corner: &str,
        opacity: f64,
    ) {
        let w = (420.0 * mon.scale_or_one()).round() as i32;
        let h = (32.0 * mon.scale_or_one()).round() as i32;
        let margin = (24.0 * mon.scale_or_one()).round() as i32;
        let (x, y) = match corner {
            "bottom-left" => (mon.x + margin, mon.y + mon.h as i32 - h - margin),
            "top-right" => (mon.x + mon.w as i32 - w - margin, mon.y + margin),
            "top-left" => (mon.x + margin, mon.y + margin),
            _ => (
                mon.x + mon.w as i32 - w - margin,
                mon.y + mon.h as i32 - h - margin,
            ),
        };
        let alpha = (opacity.clamp(0.05, 1.0) * 255.0).round() as u8;
        if let Ok(mut s) = self.shared.state.lock() {
            *s = BarState {
                visible: true,
                text: text.into(),
                hint: String::new(),
                frac: frac.clamp(0.0, 1.0),
                x,
                y,
                w,
                h,
                veil_alpha: None,
                hud_alpha: Some(alpha),
            };
        }
        self.notify();
    }

    pub fn hide(&self) {
        if let Ok(mut s) = self.shared.state.lock() {
            s.visible = false;
        }
        self.notify();
    }

    /// 调试档 `--facts`：把窗口的**自述**打出来，与桌面合成像素并排看。
    pub fn facts(&self) -> String {
        use windows::Win32::Foundation::RECT;
        use windows::Win32::UI::WindowsAndMessaging::{
            GetLayeredWindowAttributes, GetWindowLongPtrW, GetWindowRect, IsWindowVisible,
            GWL_EXSTYLE,
        };
        let Some(h) = self.hwnd() else {
            return "窗口尚未创建".into();
        };
        let hwnd = windows::Win32::Foundation::HWND(h as *mut _);
        unsafe {
            let vis = IsWindowVisible(hwnd).as_bool();
            let mut r = RECT::default();
            let _ = GetWindowRect(hwnd, &mut r);
            let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
            let mut key = windows::Win32::Foundation::COLORREF(0);
            let mut alpha = 0u8;
            let mut flags =
                windows::Win32::UI::WindowsAndMessaging::LAYERED_WINDOW_ATTRIBUTES_FLAGS(0);
            let layered = GetLayeredWindowAttributes(
                hwnd,
                Some(&mut key),
                Some(&mut alpha),
                Some(&mut flags),
            )
            .is_ok();
            format!(
                "visible={vis} rect=({},{},{}x{}) ex=0x{ex:08x} layered={layered} alpha={alpha}",
                r.left,
                r.top,
                r.right - r.left,
                r.bottom - r.top
            )
        }
    }

    /// 控制窗口句柄（调试档 `--facts` 用）。
    pub fn hwnd(&self) -> Option<isize> {
        self.shared.ready.lock().ok().and_then(|g| *g)
    }

    fn notify(&self) {
        if let Ok(guard) = self.shared.ready.lock() {
            if let Some(hwnd) = *guard {
                unsafe {
                    let _ = windows::Win32::UI::WindowsAndMessaging::PostMessageW(
                        Some(windows::Win32::Foundation::HWND(hwnd as *mut _)),
                        WM_RECOUP_REDRAW,
                        windows::Win32::Foundation::WPARAM(0),
                        windows::Win32::Foundation::LPARAM(0),
                    );
                }
            }
        }
        let _ = self.tx.send(());
    }
}

#[cfg(windows)]
fn run_window(
    shared: Arc<Shared>,
    _rx: std::sync::mpsc::Receiver<()>,
) -> windows::core::Result<()> {
    use windows::core::w;
    use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, RegisterClassW,
        SetWindowPos, TranslateMessage, HWND_TOPMOST, MSG, SWP_NOACTIVATE, SWP_NOSIZE,
        SWP_NOZORDER, SWP_SHOWWINDOW, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
        WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
    };

    unsafe extern "system" fn wndproc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        if msg == WM_RECOUP_REDRAW {
            unsafe { apply_state(hwnd) };
            return LRESULT(0);
        }
        if msg == windows::Win32::UI::WindowsAndMessaging::WM_PAINT {
            unsafe { paint(hwnd) };
            return LRESULT(0);
        }
        unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
    }

    /// 只做"窗口层面"的事：位置、可见性、分层属性，然后请求重画。
    /// 绘制不在这里做——`BeginPaint` 只能在 `WM_PAINT` 里用，
    /// 在这里调会拿到一个空的更新区域（画了等于没画，实测踩过）。
    unsafe fn apply_state(hwnd: HWND) {
        use windows::Win32::Graphics::Gdi::InvalidateRect;
        use windows::Win32::UI::WindowsAndMessaging::{
            SetLayeredWindowAttributes, ShowWindow, LWA_ALPHA,
        };
        let Ok(shared) = SHARED.lock() else { return };
        let Some(shared) = shared.as_ref() else {
            return;
        };
        let (visible, x, y, w, h, veil, hud_alpha) = {
            let Ok(s) = shared.state.lock() else { return };
            (s.visible, s.x, s.y, s.w, s.h, s.veil_alpha, s.hud_alpha)
        };
        if !visible {
            let _ = ShowWindow(hwnd, windows::Win32::UI::WindowsAndMessaging::SW_HIDE);
            return;
        }
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            x,
            y,
            w,
            h,
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
        // 分层属性必须在窗口显示之后再设（顺序错时分层窗口不绘制）
        // dim 面：alpha 来自主题的 amount；条/HUD：固定的"极暗的一条"
        let alpha = match veil {
            Some(a) => a,
            None if shared.fill => 255,
            None => hud_alpha.unwrap_or(210),
        };
        let _ = SetLayeredWindowAttributes(
            hwnd,
            windows::Win32::Foundation::COLORREF(0),
            alpha,
            LWA_ALPHA,
        );
        let _ = InvalidateRect(Some(hwnd), None, false);
    }

    // 单窗口：把共享状态放进全局（控制线程内串行访问）
    {
        let mut g = SHARED.lock().unwrap();
        *g = Some(Arc::clone(&shared));
    }

    unsafe {
        let class = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            lpszClassName: w!("RecoupControlPlane"),
            ..Default::default()
        };
        if RegisterClassW(&class) == 0 {
            return Err(windows::core::Error::from_win32());
        }
        let hwnd = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT,
            w!("RecoupControlPlane"),
            w!("recoup-control"),
            WS_POPUP,
            0,
            0,
            10,
            10,
            None,
            None,
            Some(HINSTANCE::default()),
            None,
        )?;
        if let Ok(mut g) = shared.ready.lock() {
            *g = Some(hwnd.0 as isize);
        }
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    let _ = SWP_NOSIZE;
    let _ = SWP_NOZORDER;
    Ok(())
}

static SHARED: Mutex<Option<Arc<Shared>>> = Mutex::new(None);

/// `WM_PAINT` 的实现：GDI 画条。
unsafe fn paint(hwnd: windows::Win32::Foundation::HWND) {
    let Ok(g) = SHARED.lock() else { return };
    let Some(shared) = g.as_ref() else { return };
    let fill = shared.fill;
    let Ok(s) = shared.state.lock() else { return };
    if !s.visible {
        return;
    }
    paint_bar(hwnd, shared, &s, fill);
}

/// 用 GDI 画到窗口 DC 上（只在 `WM_PAINT` 里调）。
fn paint_bar(
    hwnd: windows::Win32::Foundation::HWND,
    shared: &Arc<Shared>,
    s: &BarState,
    fill: bool,
) {
    use windows::Win32::Graphics::Gdi::{
        BeginPaint, CreateFontW, CreateSolidBrush, DeleteObject, EndPaint, FillRect,
        GetStockObject, SelectObject, SetBkMode, SetTextColor, TextOutW, CLEARTYPE_QUALITY,
        CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, FF_MODERN, FW_NORMAL, HGDIOBJ, NULL_BRUSH,
        OUT_DEFAULT_PRECIS, PAINTSTRUCT, TRANSPARENT,
    };
    let _ = shared;
    unsafe {
        let mut ps = PAINTSTRUCT::default();
        let hdc = BeginPaint(hwnd, &mut ps);
        // 背景：极暗（亮度预算：条也应该是屏幕上最暗的东西之一）。
        // `--fill` 调试档用不透明洋红：先证明"窗口能画、位置对、尺寸对"。
        let bg = CreateSolidBrush(windows::Win32::Foundation::COLORREF(if fill {
            0x00FF00FF
        } else {
            0x000C0A0A
        }));
        let rect = windows::Win32::Foundation::RECT {
            left: 0,
            top: 0,
            right: s.w,
            bottom: s.h,
        };
        FillRect(hdc, &rect, bg);
        let _ = DeleteObject(HGDIOBJ(bg.0));
        let _ = SetBkMode(hdc, TRANSPARENT);
        let _ = SelectObject(hdc, GetStockObject(NULL_BRUSH));

        let height = -((13.0 * (s.h as f32 / 36.0)).round() as i32);
        let font = CreateFontW(
            height,
            0,
            0,
            0,
            FW_NORMAL.0 as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            CLEARTYPE_QUALITY,
            FF_MODERN.0 as u32,
            windows::core::w!("Maple Mono CN"),
        );
        let old = SelectObject(hdc, HGDIOBJ(font.0));
        let _ = SetTextColor(hdc, windows::Win32::Foundation::COLORREF(0x00909090));
        let wide: Vec<u16> = s.text.encode_utf16().collect();
        let tr = windows::Win32::Foundation::RECT {
            left: 14,
            top: 8,
            right: s.w - 14,
            bottom: s.h - 8,
        };
        let _ = TextOutW(hdc, 14, 9, &wide);
        // 倒计时细线（1px）
        let lw = ((s.w - 28) as f32 * s.frac).max(0.0) as i32;
        let line = CreateSolidBrush(windows::Win32::Foundation::COLORREF(0x003C3C3C));
        let lr = windows::Win32::Foundation::RECT {
            left: 14,
            top: s.h - 6,
            right: 14 + lw,
            bottom: s.h - 5,
        };
        FillRect(hdc, &lr, line);
        let _ = DeleteObject(HGDIOBJ(line.0));
        // 右端小字（推后上限提示）
        if !s.hint.is_empty() {
            let hwide: Vec<u16> = s.hint.encode_utf16().collect();
            let hw = (hwide.len() as i32) * 8;
            let _ = SetTextColor(hdc, windows::Win32::Foundation::COLORREF(0x003C4CC4));
            let _ = TextOutW(hdc, s.w - 14 - hw, 9, &hwide);
        }
        let _ = tr;
        let _ = rect;
        SelectObject(hdc, old);
        let _ = DeleteObject(HGDIOBJ(font.0));
        let _ = EndPaint(hwnd, &ps);
    }
}
