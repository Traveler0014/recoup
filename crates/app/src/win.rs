//! 通知弹窗和休息表面。只在 Windows 上编译。
//! 每块屏一个窗口，进程声明 Per-Monitor V2。图片在本进程里画。
//! 本地 HTML 和线上页只在休息打开时创建 WebView2。

use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};
use std::sync::{LazyLock, Mutex, MutexGuard};
use std::time::Instant;

use recoup_triggers::Choice;
use windows::core::{w, BOOL, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CreateCompatibleDC, CreateDIBSection, CreateFontW, CreatePatternBrush,
    CreateSolidBrush, DeleteDC, DeleteObject, DrawTextW, EndPaint, FillRect, GetDC, ReleaseDC,
    SelectObject, SetBkMode, SetBrushOrgEx, SetStretchBltMode, SetTextColor, StretchBlt,
    BITMAPINFO, BITMAPINFOHEADER, BI_RGB, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, DIB_RGB_COLORS,
    DEFAULT_CHARSET, DT_CENTER, DT_NOPREFIX, DT_WORDBREAK, FW_NORMAL, HALFTONE, HDC,
    HFONT, HGDIOBJ, OUT_DEFAULT_PRECIS, PAINTSTRUCT, SRCCOPY, TRANSPARENT,
};
use windows::Win32::System::Console::{SetConsoleCtrlHandler, CTRL_CLOSE_EVENT, CTRL_C_EVENT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, UnregisterHotKey, MOD_NOREPEAT, VK_ESCAPE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetClientRect, GetCursorPos,
    GetMessageW, GetSystemMetrics, GetWindowLongPtrW, KillTimer, LoadCursorW, PostMessageW,
    PostQuitMessage, RegisterClassW, SendMessageW, SetForegroundWindow, SetLayeredWindowAttributes,
    SetTimer, SetWindowLongPtrW, SetWindowPos, ShowWindow, TranslateMessage, BS_PUSHBUTTON,
    CS_HREDRAW, CS_VREDRAW, GWL_EXSTYLE, GWLP_ID, HMENU, HWND_MESSAGE, HWND_TOPMOST, IDC_ARROW,
    LWA_ALPHA,
    LWA_COLORKEY, MSG, SM_CXSCREEN, SM_CYSCREEN, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOSIZE, SW_SHOW, WINDOW_EX_STYLE,
    WINDOW_STYLE, WM_CLOSE, WM_COMMAND, WM_DISPLAYCHANGE, WM_HOTKEY, WM_KEYDOWN, WM_PAINT, WM_SETFONT,
    WM_TIMER, WNDCLASSW, WS_CHILD, WS_CLIPCHILDREN, WS_EX_LAYERED, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP, WS_VISIBLE,
};

use crate::bmp::Raster;
use crate::cue::{
    choice_label, exercise_request, prepare_rest, topmost_lift_order, Args, Fallback, RestMode,
    Show, SurfacePlan,
};
use crate::host::Host;
use crate::layout::{self, Fit, Frame, Monitor, MotionKind, Rect as Px};
use crate::sample;
use crate::webview;

const ID_END: u32 = layout::END_COMMAND;
const HOTKEY_ESC: i32 = 1;
const ID_CHOICE: u32 = 10;
const TIMER_TICK: usize = 1;
const TIMER_MOTION: usize = 2;
const KEY_MAGENTA: u32 = 0x00FF00FF;

static ROOT: AtomicIsize = AtomicIsize::new(0);
static NOTIFY: AtomicIsize = AtomicIsize::new(0);
static EXERCISE: AtomicBool = AtomicBool::new(false);
static TICK: AtomicBool = AtomicBool::new(false);
static REFIT: AtomicBool = AtomicBool::new(false);
static BUSY: AtomicBool = AtomicBool::new(false);
static CMD: AtomicU32 = AtomicU32::new(0);

struct Shell {
    host: Host,
    args: Args,
    exercise: bool,
    started: Instant,
    base_ms: i64,
    notify: Option<isize>,
    buttons: Vec<(u32, Choice)>,
    rest_id: Option<String>,
    data_dir: std::path::PathBuf,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Role {
    Sentence,
    Image,
    Page,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Enter,
    Hold,
    Exit,
}

struct Win {
    hwnd: isize,
    mon: Monitor,
    role: Role,
    result: isize,
}

struct Live {
    text: String,
    edge: bool,
    show: Option<Show>,
    motion: MotionKind,
    motion_ms: u32,
    phase: Phase,
    started: Instant,
    windows: Vec<Win>,
    source: isize,
    brush: isize,
    end_button: isize,
    exercise: bool,
}

static SHELL: Mutex<Option<Shell>> = Mutex::new(None);
static LIVE: LazyLock<Mutex<Live>> = LazyLock::new(|| {
    Mutex::new(Live {
        text: String::new(),
        edge: false,
        show: None,
        motion: MotionKind::Fade,
        motion_ms: layout::DEFAULT_MOTION_MS,
        phase: Phase::Hold,
        started: Instant::now(),
        windows: Vec::new(),
        source: 0,
        brush: 0,
        end_button: 0,
        exercise: false,
    })
});

pub fn run(args: Args) -> Result<(), String> {
    let exercise = args.exercise;
    let data_dir = if exercise.is_some() {
        std::env::temp_dir().join(format!("recoup-exercise-{}", std::process::id()))
    } else {
        args.dir.clone().unwrap_or_else(default_dir)
    };
    if exercise.is_some() {
        let _ = std::fs::remove_dir_all(&data_dir);
    }
    let mut host = Host::open(&data_dir)?;
    if let Some(which) = exercise {
        let req = exercise_request(which);
        println!("{}", req.text);
        host.show_opening(req);
        println!("试看不写日常数据目录。");
    } else {
        sample::start();
        println!("喘息在这台 Windows 上跑着。");
        println!("数据目录 {}", data_dir.display());
        println!(
            "通知：姿势或喝水开口放行时弹出。休息：对焦环或后台满了放行时自动进入（{}）。",
            rest_name(args.rest)
        );
        println!("关掉这个控制台即退出。recoup --help 看休息内容怎么换。");
    }
    let base_ms = host.now();
    EXERCISE.store(exercise.is_some(), Ordering::SeqCst);
    *lock_shell() = Some(Shell {
        host,
        args,
        exercise: exercise.is_some(),
        started: Instant::now(),
        base_ms,
        notify: None,
        buttons: Vec::new(),
        rest_id: None,
        data_dir,
    });
    unsafe { ui() }
}

fn rest_name(mode: RestMode) -> &'static str {
    match mode {
        RestMode::Sentence => "短句和边缘",
        RestMode::Image => "本地图片",
        RestMode::Html => "本地 HTML",
        RestMode::Web => "线上网页",
    }
}

fn default_dir() -> std::path::PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join("recoup-data")))
        .unwrap_or_else(|| std::path::PathBuf::from("recoup-data"))
}

fn lock_shell() -> MutexGuard<'static, Option<Shell>> {
    SHELL.lock().unwrap_or_else(|err| err.into_inner())
}

fn with_shell<R>(f: impl FnOnce(&mut Shell) -> R) -> Option<R> {
    lock_shell().as_mut().map(f)
}

fn live() -> MutexGuard<'static, Live> {
    LIVE.lock().unwrap_or_else(|err| err.into_inner())
}

unsafe fn ui() -> Result<(), String> {
    let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    let instance = GetModuleHandleW(None).map_err(|e| e.to_string())?;
    let cursor = LoadCursorW(None, IDC_ARROW).map_err(|e| e.to_string())?;
    for name in [w!("RecoupRoot"), w!("RecoupNotify"), w!("RecoupRest")] {
        let class = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(wndproc),
            hInstance: instance.into(),
            hCursor: cursor,
            lpszClassName: name,
            ..Default::default()
        };
        if RegisterClassW(&class) == 0 {
            return Err("窗口类注册失败".into());
        }
    }
    let root = CreateWindowExW(
        WINDOW_EX_STYLE(0),
        w!("RecoupRoot"),
        w!("recoup"),
        WINDOW_STYLE(0),
        0,
        0,
        0,
        0,
        Some(HWND_MESSAGE),
        None,
        Some(instance.into()),
        None,
    )
    .map_err(|e| e.to_string())?;
    ROOT.store(root.0 as isize, Ordering::SeqCst);
    SetTimer(Some(root), TIMER_TICK, 1000, None);
    let _ = SetConsoleCtrlHandler(Some(on_ctrl), true);
    sync();
    let mut msg = MSG::default();
    while GetMessageW(&mut msg, None, 0, 0).as_bool() {
        let _ = TranslateMessage(&msg);
        DispatchMessageW(&msg);
        if TICK.swap(false, Ordering::SeqCst) {
            on_tick();
        }
        if REFIT.swap(false, Ordering::SeqCst) {
            refit();
        }
        let cmd = CMD.swap(0, Ordering::SeqCst);
        if cmd != 0 {
            on_command(cmd);
        }
        if webview::take_esc() && EXERCISE.load(Ordering::SeqCst) {
            PostQuitMessage(0);
        }
        match webview::poll() {
            Some(webview::Pulse::Ready) => on_page_ready(),
            Some(webview::Pulse::Failed(msg)) => on_page_failed(msg),
            None => {}
        }
        step_motion();
    }
    hide_rest(true);
    hide_notify();
    Ok(())
}

unsafe extern "system" fn on_ctrl(kind: u32) -> BOOL {
    if kind == CTRL_C_EVENT || kind == CTRL_CLOSE_EVENT {
        let root = ROOT.load(Ordering::SeqCst);
        if root != 0 {
            let _ = PostMessageW(
                Some(HWND(root as *mut core::ffi::c_void)),
                WM_CLOSE,
                WPARAM(0),
                LPARAM(0),
            );
        }
    }
    BOOL(1)
}

fn is_rest_hwnd(raw: isize) -> bool {
    live().windows.iter().any(|win| win.hwnd == raw)
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let raw = hwnd.0 as isize;
    if msg == WM_CLOSE && raw == ROOT.load(Ordering::SeqCst) {
        PostQuitMessage(0);
        return LRESULT(0);
    }
    if msg == WM_TIMER && raw == ROOT.load(Ordering::SeqCst) {
        if wparam.0 == TIMER_TICK {
            TICK.store(true, Ordering::SeqCst);
        }
        return LRESULT(0);
    }
    if msg == WM_DISPLAYCHANGE {
        REFIT.store(true, Ordering::SeqCst);
    }
    if msg == WM_HOTKEY
        && raw == ROOT.load(Ordering::SeqCst)
        && wparam.0 == HOTKEY_ESC as usize
        && EXERCISE.load(Ordering::SeqCst)
    {
        PostQuitMessage(0);
        return LRESULT(0);
    }
    if msg == WM_COMMAND && (raw == NOTIFY.load(Ordering::SeqCst) || is_rest_hwnd(raw)) {
        let id = layout::command_from_click(
            (wparam.0 & 0xffff) as u32,
            ((wparam.0 >> 16) & 0xffff) as u32,
            lparam.0,
            live().end_button,
        );
        if id != 0 {
            CMD.store(id, Ordering::SeqCst);
        }
        return LRESULT(0);
    }
    if msg == WM_KEYDOWN
        && EXERCISE.load(Ordering::SeqCst)
        && wparam.0 as u16 == VK_ESCAPE.0
        && (is_rest_hwnd(raw) || raw == NOTIFY.load(Ordering::SeqCst))
    {
        PostQuitMessage(0);
        return LRESULT(0);
    }
    if msg == WM_PAINT && raw == NOTIFY.load(Ordering::SeqCst) {
        paint_notify(hwnd);
        return LRESULT(0);
    }
    if msg == WM_PAINT && is_rest_hwnd(raw) {
        paint_rest(hwnd);
        return LRESULT(0);
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

fn on_tick() {
    with_shell(|shell| {
        if shell.exercise {
            return;
        }
        let fact = sample::poll();
        let elapsed = shell.started.elapsed().as_millis() as i64;
        shell.host.observe_sample(
            shell.base_ms.saturating_add(elapsed),
            fact.idle_ms,
            fact.screen_on,
            fact.locked,
            fact.fullscreen,
            sample::own_click_is_latest(),
        );
    });
    sync();
}

enum AfterClick {
    None,
    Quit,
    Hide { exercise: bool },
}

fn on_command(id: u32) {
    sample::note_own_click();
    let after = with_shell(|shell| {
        if id == ID_END {
            return if shell.exercise {
                AfterClick::Quit
            } else {
                AfterClick::None
            };
        }
        let Some((_, choice)) = shell.buttons.iter().find(|(bid, _)| *bid == id).cloned() else {
            return AfterClick::None;
        };
        let label_id = shell
            .host
            .notify()
            .map(|notify| notify.id.clone())
            .unwrap_or_default();
        println!("已记下：{}", choice_label(&label_id, choice));
        shell.host.choose(choice);
        AfterClick::Hide {
            exercise: shell.exercise,
        }
    })
    .unwrap_or(AfterClick::None);
    match after {
        AfterClick::None => {}
        AfterClick::Quit => unsafe { PostQuitMessage(0) },
        AfterClick::Hide { exercise } => {
            hide_notify();
            if exercise {
                unsafe { PostQuitMessage(0) };
            } else {
                sync();
            }
        }
    }
}

fn sync() {
    if BUSY.load(Ordering::SeqCst) {
        return;
    }
    show_pending_notify();
    sync_rest();
    refresh_edge();
    raise();
}

fn show_pending_notify() {
    let Some(notify) = with_shell(|shell| shell.host.take_notify()).flatten() else {
        return;
    };
    println!("通知：{}", notify.text);
    let buttons: Vec<(u32, Choice)> = notify
        .choices
        .iter()
        .enumerate()
        .map(|(i, choice)| (ID_CHOICE + i as u32, *choice))
        .collect();
    let id = notify.id;
    let text = notify.text;
    hide_notify();
    with_shell(|shell| shell.buttons = buttons.clone());
    unsafe { open_notify(&id, &text, &buttons) };
}

enum RestPlan {
    Keep,
    Hide,
    Show { text: String, id: String },
}

fn sync_rest() {
    let plan = with_shell(|shell| match shell.host.rest().cloned() {
        Some(face) if shell.rest_id.as_deref() == Some(face.id.as_str()) && rest_up() => {
            RestPlan::Keep
        }
        Some(face) => RestPlan::Show {
            text: face.text,
            id: face.id,
        },
        None if rest_up() => RestPlan::Hide,
        None => RestPlan::Keep,
    })
    .unwrap_or(RestPlan::Keep);
    match plan {
        RestPlan::Keep => {}
        RestPlan::Hide => {
            let immediate = with_shell(|shell| !shell.host.person_present()).unwrap_or(true);
            hide_rest(immediate);
        }
        RestPlan::Show { text, id } => {
            println!("休息：{text}");
            let (args, dir, exercise) = with_shell(|shell| {
                (shell.args.clone(), shell.data_dir.clone(), shell.exercise)
            })
            .unwrap_or_else(|| (Args::from_env_empty(), std::path::PathBuf::new(), false));
            let prepared = prepare_rest(&args, &text, &dir);
            if let Some(note) = &prepared.note {
                eprintln!("{note}");
            }
            hide_rest(true);
            with_shell(|shell| shell.rest_id = Some(id));
            unsafe { open_plan(prepared, &text, exercise) };
        }
    }
}

fn rest_up() -> bool {
    !live().windows.is_empty()
}

fn refresh_edge() {
    let edge = with_shell(|shell| shell.host.edge_is_clear()).unwrap_or(false);
    let mut state = live();
    if state.edge == edge {
        return;
    }
    state.edge = edge;
    let hwnds: Vec<isize> = state
        .windows
        .iter()
        .filter(|win| win.role == Role::Sentence)
        .map(|win| win.hwnd)
        .collect();
    drop(state);
    unsafe {
        for hwnd in hwnds {
            let _ = windows::Win32::Graphics::Gdi::InvalidateRect(
                Some(HWND(hwnd as *mut core::ffi::c_void)),
                None,
                false,
            );
        }
    }
}

fn raise() {
    unsafe {
        let _ = topmost_lift_order();
        let hwnds: Vec<isize> = live().windows.iter().map(|win| win.hwnd).collect();
        let end = live().end_button;
        for hwnd in hwnds {
            lift(hwnd);
        }
        lift(end);
        let notify = NOTIFY.load(Ordering::SeqCst);
        move_notify(notify);
        lift(notify);
    }
}

unsafe fn lift(raw: isize) {
    if raw == 0 {
        return;
    }
    let _ = SetWindowPos(
        HWND(raw as *mut core::ffi::c_void),
        Some(HWND_TOPMOST),
        0,
        0,
        0,
        0,
        SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE,
    );
}

unsafe fn move_notify(raw: isize) {
    if raw == 0 {
        return;
    }
    let mons = monitors();
    let mon = mons
        .get(cursor_index(&mons))
        .copied()
        .unwrap_or(Monitor { x: 0, y: 0, w: 800, h: 600 });
    let place = layout::notify_rect(&mon);
    let _ = SetWindowPos(
        HWND(raw as *mut core::ffi::c_void),
        Some(HWND_TOPMOST),
        place.x,
        place.y,
        place.w,
        place.h,
        SWP_NOACTIVATE,
    );
}

unsafe fn open_notify(id: &str, text: &str, buttons: &[(u32, Choice)]) {
    let _ = text;
    let instance = match GetModuleHandleW(None) {
        Ok(instance) => instance,
        Err(err) => {
            eprintln!("通知窗口打不开：{err}");
            return;
        }
    };
    let mons = monitors();
    let mon = mons
        .get(cursor_index(&mons))
        .copied()
        .unwrap_or(Monitor { x: 0, y: 0, w: 800, h: 600 });
    let place = layout::notify_rect(&mon);
    let hwnd = match CreateWindowExW(
        WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
        w!("RecoupNotify"),
        w!("喘息"),
        WS_POPUP | WS_CLIPCHILDREN,
        place.x,
        place.y,
        place.w,
        place.h,
        None,
        None,
        Some(instance.into()),
        None,
    ) {
        Ok(hwnd) => hwnd,
        Err(err) => {
            eprintln!("通知窗口打不开：{err}");
            return;
        }
    };
    NOTIFY.store(hwnd.0 as isize, Ordering::SeqCst);
    with_shell(|shell| shell.notify = Some(hwnd.0 as isize));
    *NOTIFY_TEXT.lock().unwrap_or_else(|e| e.into_inner()) = text.to_string();
    let n = buttons.len().max(1) as i32;
    let gap = 8i32;
    let bw = (place.w - 32 - gap * (n - 1)) / n;
    for (i, (bid, choice)) in buttons.iter().enumerate() {
        let label = wide(choice_label(id, *choice));
        if let Ok(btn) = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("BUTTON"),
            PCWSTR(label.as_ptr()),
            WS_CHILD | WS_VISIBLE | WINDOW_STYLE(BS_PUSHBUTTON as u32),
            16 + i as i32 * (bw + gap),
            place.h - 52,
            bw,
            32,
            Some(hwnd),
            Some(HMENU(*bid as usize as *mut core::ffi::c_void)),
            Some(instance.into()),
            None,
        ) {
            send_font(btn);
        }
    }
    let _ = ShowWindow(hwnd, SW_SHOW);
}

static NOTIFY_TEXT: Mutex<String> = Mutex::new(String::new());

fn hide_notify() {
    let raw = NOTIFY.swap(0, Ordering::SeqCst);
    with_shell(|shell| shell.notify = None);
    if raw != 0 {
        unsafe {
            let _ = DestroyWindow(HWND(raw as *mut core::ffi::c_void));
        }
    }
}

unsafe fn open_plan(plan: SurfacePlan, text: &str, exercise: bool) {
    BUSY.store(true, Ordering::SeqCst);
    {
        let mut state = live();
        state.text = text.to_string();
        state.edge = with_shell(|shell| shell.host.edge_is_clear()).unwrap_or(false);
        state.motion = plan.motion;
        state.motion_ms = plan.motion_ms;
        state.exercise = exercise;
        state.show = Some(plan.show.clone());
        state.started = Instant::now();
    }
    let show = plan.show;
    match &show {
        Show::Sentence => {
            place_sentence(&monitors());
            live().phase = Phase::Hold;
        }
        Show::Image { raster, fit } => {
            place_image(&monitors(), raster, *fit, ImageSeat::Begin);
        }
        Show::Page { url, fallback } => {
            let mons = monitors();
            match fallback {
                Fallback::Image { raster, fit } => {
                    place_image(&mons, raster, *fit, ImageSeat::Begin);
                    let hwnds = host_hwnds(Role::Image);
                    let _ = start_page(&hwnds, url, exercise);
                }
                Fallback::Sentence => {
                    place_sentence(&mons);
                    place_page_shells(&mons);
                    let hwnds = host_hwnds(Role::Page);
                    if start_page(&hwnds, url, exercise).is_err() {
                        destroy_role(Role::Page);
                    }
                }
            }
        }
    }
    ensure_end_button();
    listen_for_escape();
    BUSY.store(false, Ordering::SeqCst);
}

fn start_page(hwnds: &[isize], url: &str, exercise: bool) -> Result<(), String> {
    let dir = with_shell(|shell| shell.data_dir.clone()).unwrap_or_else(std::env::temp_dir);
    let profile = dir.join("webview2");
    match webview::start(&profile, hwnds, url, exercise) {
        Ok(()) => Ok(()),
        Err(err) => {
            eprintln!("{err}，改画已经铺上的表面。");
            Err(err)
        }
    }
}

fn host_hwnds(role: Role) -> Vec<isize> {
    live()
        .windows
        .iter()
        .filter(|win| win.role == role)
        .map(|win| win.hwnd)
        .collect()
}

fn on_page_ready() {
    webview::reveal();
    let reveal = layout::page_reveal(live().motion);
    let sentence: Vec<isize> = live()
        .windows
        .iter()
        .filter(|win| win.role == Role::Sentence)
        .map(|win| win.hwnd)
        .collect();
    let pages: Vec<isize> = live()
        .windows
        .iter()
        .filter(|win| win.role == Role::Page)
        .map(|win| win.hwnd)
        .collect();
    if pages.is_empty() {
        return;
    }
    unsafe {
        for hwnd in sentence {
            drop_hwnd(hwnd);
        }
        live().windows.retain(|win| win.role != Role::Sentence);
    }
    if reveal.slides {
        unsafe { apply_frame_positions() };
    }
    unsafe {
        for hwnd in pages {
            clear_click_through(hwnd);
            set_alpha(hwnd, reveal.alpha);
        }
    }
    let mut state = live();
    state.phase = Phase::Enter;
    state.started = Instant::now();
    drop(state);
    arm_motion();
    ensure_end_button();
}

fn on_page_failed(msg: String) {
    eprintln!("{msg}，改画已经铺上的表面。");
    let pages: Vec<isize> = live()
        .windows
        .iter()
        .filter(|win| win.role == Role::Page)
        .map(|win| win.hwnd)
        .collect();
    webview::close_and_wait();
    unsafe {
        for hwnd in pages {
            drop_hwnd(hwnd);
        }
    }
    live().windows.retain(|win| win.role != Role::Page);
    live().phase = Phase::Hold;
    disarm_motion();
}

fn hide_rest(immediate: bool) {
    let (idle, leaving, can_exit) = {
        let state = live();
        (
            state.windows.is_empty() && state.show.is_none(),
            layout::still_exiting(state.phase == Phase::Exit, !state.windows.is_empty()),
            state.motion_ms > 0
                && state.windows.iter().any(|win| win.role != Role::Sentence)
                && matches!(state.phase, Phase::Enter | Phase::Hold),
        )
    };
    if idle {
        return;
    }
    if !immediate && leaving {
        return;
    }
    if !immediate && can_exit {
        begin_exit();
        return;
    }
    destroy_now();
}

fn begin_exit() {
    let fade = live().motion == MotionKind::Fade;
    let hwnds: Vec<isize> = live()
        .windows
        .iter()
        .filter(|win| win.role != Role::Sentence)
        .map(|win| win.hwnd)
        .collect();
    if fade {
        unsafe {
            for hwnd in hwnds {
                set_alpha(hwnd, 255);
            }
        }
    }
    {
        let mut state = live();
        state.phase = Phase::Exit;
        state.started = Instant::now();
    }
    arm_motion();
}

fn destroy_now() {
    BUSY.store(true, Ordering::SeqCst);
    disarm_motion();
    let (hwnds, source, brush, end_button, results) = {
        let mut state = live();
        let hwnds: Vec<isize> = state.windows.iter().map(|win| win.hwnd).collect();
        let results: Vec<isize> = state.windows.iter().map(|win| win.result).collect();
        let source = state.source;
        let brush = state.brush;
        let end_button = state.end_button;
        state.windows.clear();
        state.source = 0;
        state.brush = 0;
        state.end_button = 0;
        state.show = None;
        state.phase = Phase::Hold;
        (hwnds, source, brush, end_button, results)
    };
    silence_escape();
    let pending = webview::begin_close();
    unsafe {
        for hwnd in hwnds {
            drop_hwnd(hwnd);
        }
        drop_hwnd(end_button);
        for result in results {
            drop_gdi(result);
        }
        drop_gdi(brush);
        drop_gdi(source);
    }
    webview::finish_close(pending);
    with_shell(|shell| shell.rest_id = None);
    BUSY.store(false, Ordering::SeqCst);
}

fn refit() {
    if BUSY.load(Ordering::SeqCst) || !rest_up() {
        raise();
        return;
    }
    let mons = monitors();
    let show = live().show.clone();
    let phase = live().phase;
    let Some(show) = show else {
        return;
    };
    if phase == Phase::Exit {
        destroy_now();
        return;
    }
    // 同一张已经解码的图，按新的屏重建窗口。不新开浏览器进程。
    let exercise = live().exercise;
    let text = live().text.clone();
    let motion = live().motion;
    let motion_ms = live().motion_ms;
    let ready = webview::revealed();
    let old = detach_windows();
    unsafe {
        match &show {
            Show::Sentence => place_sentence(&mons),
            Show::Image { raster, fit } => place_image(&mons, raster, *fit, image_seat(phase)),
            Show::Page { url, fallback } => {
                let _ = url;
                match fallback {
                    Fallback::Image { raster, fit } => {
                        place_image(&mons, raster, *fit, image_seat(phase))
                    }
                    Fallback::Sentence => {
                        if !ready {
                            place_sentence(&mons);
                        }
                        place_page_shells(&mons);
                    }
                }
                let hosts = match fallback {
                    Fallback::Image { .. } => host_hwnds(Role::Image),
                    Fallback::Sentence => host_hwnds(Role::Page),
                };
                let old_hwnds: Vec<isize> = old.iter().map(|win| win.hwnd).collect();
                let (bind, _) = layout::refit_pages(&old_hwnds, &hosts);
                if !bind.is_empty() {
                    webview::reparent(&bind);
                }
                if ready && phase != Phase::Enter {
                    show_pages_now();
                }
            }
        }
    }
    match layout::refit_handoff(phase == Phase::Enter) {
        layout::RefitHandoff::ShowThenDrop => {
            if !catch_up_enter() {
                abandon_overrun(old);
                return;
            }
        }
        layout::RefitHandoff::DropOld => {}
    }
    destroy_detached(old);
    {
        let mut state = live();
        state.show = Some(show);
        state.text = text;
        state.motion = motion;
        state.motion_ms = motion_ms;
        state.exercise = exercise;
        if state.phase != Phase::Enter {
            state.phase = Phase::Hold;
        }
    }
    ensure_end_button();
    raise();
}

fn detach_windows() -> Vec<Win> {
    let (old, end) = {
        let mut state = live();
        (
            std::mem::take(&mut state.windows),
            std::mem::replace(&mut state.end_button, 0),
        )
    };
    unsafe { drop_hwnd(end) };
    old
}

fn abandon_overrun(mut old: Vec<Win>) {
    for step in layout::overrun_teardown() {
        match step {
            layout::Teardown::DropTracked => destroy_detached(std::mem::take(&mut old)),
            layout::Teardown::Close => destroy_now(),
        }
    }
}

fn destroy_detached(old: Vec<Win>) {
    unsafe {
        for win in old {
            drop_hwnd(win.hwnd);
            drop_gdi(win.result);
        }
    }
}

fn image_seat(phase: Phase) -> ImageSeat {
    if layout::hold_image_until_frame(phase == Phase::Enter) {
        ImageSeat::HoldBack
    } else {
        ImageSeat::Settle
    }
}

/// 进入还在走时返回 true。超时拆掉窗口时返回 false，调用方不要再把休息装回去。
fn catch_up_enter() -> bool {
    let (started, motion, motion_ms, windows) = {
        let state = live();
        (
            state.started,
            state.motion,
            state.motion_ms,
            state
                .windows
                .iter()
                .map(|win| (win.hwnd, win.mon, win.role))
                .collect::<Vec<_>>(),
        )
    };
    let height = windows
        .iter()
        .find(|(_, _, role)| *role != Role::Sentence)
        .map(|(_, mon, _)| mon.h)
        .unwrap_or(0);
    let elapsed = started.elapsed().as_millis() as u32;
    match layout::refit_while_entering(motion, elapsed, motion_ms, height) {
        layout::RefitMotion::Overrun => false,
        layout::RefitMotion::Finished => {
            unsafe {
                accept_clicks(&windows);
                snap_opaque();
                show_windows();
            }
            live().phase = Phase::Hold;
            disarm_motion();
            reveal_if_ready();
            true
        }
        layout::RefitMotion::Continue { alpha, dy } => {
            let caught = layout::Frame {
                alpha,
                dy,
                done: false,
                overrun: false,
            };
            unsafe {
                // 先挪到这一帧，再变成可见，避免先满屏再跳下去。
                apply_frame(&windows, motion, &caught);
                if motion == MotionKind::Slide {
                    for (hwnd, _, role) in &windows {
                        if *role == Role::Page {
                            set_alpha(*hwnd, alpha);
                        }
                    }
                }
                accept_clicks(&windows);
                show_windows();
            }
            live().phase = Phase::Enter;
            arm_motion();
            reveal_if_ready();
            true
        }
    }
}

fn reveal_if_ready() {
    if layout::reveal_on_refit(webview::revealed()) {
        webview::reveal();
    }
}

unsafe fn accept_clicks(windows: &[(isize, Monitor, Role)]) {
    for (hwnd, _, role) in windows {
        if layout::clear_click_through_on_settle(*role == Role::Sentence) {
            clear_click_through(*hwnd);
        }
    }
}

unsafe fn show_windows() {
    for win in &live().windows {
        let _ = ShowWindow(HWND(win.hwnd as *mut core::ffi::c_void), SW_SHOW);
    }
}

fn show_pages_now() {
    let pages = host_hwnds(Role::Page);
    unsafe {
        for hwnd in pages {
            clear_click_through(hwnd);
            set_alpha(hwnd, 255);
            clear_layered(hwnd);
        }
    }
    webview::reveal();
}

unsafe fn place_sentence(mons: &[Monitor]) {
    for mon in mons {
        if let Some(hwnd) = create_rest_window(mon, sentence_style(), false) {
            let _ = SetLayeredWindowAttributes(
                HWND(hwnd as *mut core::ffi::c_void),
                COLORREF(KEY_MAGENTA),
                0,
                LWA_COLORKEY,
            );
            let _ = ShowWindow(HWND(hwnd as *mut core::ffi::c_void), SW_SHOW);
            live().windows.push(Win {
                hwnd,
                mon: *mon,
                role: Role::Sentence,
                result: 0,
            });
        }
    }
}

unsafe fn place_page_shells(mons: &[Monitor]) {
    for mon in mons {
        if let Some(hwnd) = create_rest_window(mon, page_style(), true) {
            let _ = SetLayeredWindowAttributes(
                HWND(hwnd as *mut core::ffi::c_void),
                COLORREF(0),
                0,
                LWA_ALPHA,
            );
            let _ = ShowWindow(HWND(hwnd as *mut core::ffi::c_void), SW_SHOW);
            live().windows.push(Win {
                hwnd,
                mon: *mon,
                role: Role::Page,
                result: 0,
            });
        }
    }
}

enum ImageSeat {
    Begin,
    Settle,
    HoldBack,
}

unsafe fn place_image(mons: &[Monitor], raster: &Raster, fit: Fit, seat: ImageSeat) {
    ensure_source(raster);
    let motion = live().motion;
    let fade = motion == MotionKind::Fade;
    for mon in mons {
        let Some(hwnd) = create_rest_window(mon, image_style(fade), false) else {
            continue;
        };
        let result = if fit == Fit::Tile {
            0
        } else {
            bake(hwnd, raster, fit)
        };
        if fade && !matches!(seat, ImageSeat::Settle) {
            let _ = SetLayeredWindowAttributes(
                HWND(hwnd as *mut core::ffi::c_void),
                COLORREF(0),
                0,
                LWA_ALPHA,
            );
        }
        if !matches!(seat, ImageSeat::HoldBack) {
            let _ = ShowWindow(HWND(hwnd as *mut core::ffi::c_void), SW_SHOW);
        }
        live().windows.push(Win {
            hwnd,
            mon: *mon,
            role: Role::Image,
            result,
        });
    }
    match seat {
        ImageSeat::Begin => {
            live().phase = Phase::Enter;
            live().started = Instant::now();
            if live().motion == MotionKind::Slide {
                apply_frame_positions();
            }
            arm_motion();
            if let Some(hwnd) = live().windows.first().map(|win| win.hwnd) {
                let _ = SetForegroundWindow(HWND(hwnd as *mut core::ffi::c_void));
            }
        }
        ImageSeat::Settle => {
            live().phase = Phase::Hold;
            snap_opaque();
        }
        ImageSeat::HoldBack => {}
    }
}

fn sentence_style() -> WINDOW_EX_STYLE {
    WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE
}

fn page_style() -> WINDOW_EX_STYLE {
    WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW
}

fn image_style(layered: bool) -> WINDOW_EX_STYLE {
    if layered {
        WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW
    } else {
        WS_EX_TOPMOST | WS_EX_TOOLWINDOW
    }
}

unsafe fn create_rest_window(mon: &Monitor, ex: WINDOW_EX_STYLE, _page: bool) -> Option<isize> {
    let instance = GetModuleHandleW(None).ok()?;
    let rect = layout::window_rect(mon);
    let hwnd = CreateWindowExW(
        ex,
        w!("RecoupRest"),
        w!("休息"),
        WS_POPUP | WS_CLIPCHILDREN,
        rect.x,
        rect.y,
        rect.w.max(1),
        rect.h.max(1),
        None,
        None,
        Some(instance.into()),
        None,
    )
    .ok()?;
    Some(hwnd.0 as isize)
}

unsafe fn clear_click_through(hwnd: isize) {
    let window = HWND(hwnd as *mut core::ffi::c_void);
    let ex = GetWindowLongPtrW(window, GWL_EXSTYLE);
    let _ = SetWindowLongPtrW(
        window,
        GWL_EXSTYLE,
        ex & !(WS_EX_TRANSPARENT.0 as isize),
    );
}

fn arm_motion() {
    unsafe {
        let root = ROOT.load(Ordering::SeqCst);
        if root != 0 {
            SetTimer(Some(HWND(root as *mut core::ffi::c_void)), TIMER_MOTION, 16, None);
        }
    }
}

fn disarm_motion() {
    unsafe {
        let root = ROOT.load(Ordering::SeqCst);
        if root != 0 {
            let _ = KillTimer(Some(HWND(root as *mut core::ffi::c_void)), TIMER_MOTION);
        }
    }
}

fn step_motion() {
    let (phase, started, motion, motion_ms, windows) = {
        let state = live();
        if state.windows.is_empty() || !matches!(state.phase, Phase::Enter | Phase::Exit) {
            return;
        }
        (
            state.phase,
            state.started,
            state.motion,
            state.motion_ms,
            state
                .windows
                .iter()
                .map(|win| (win.hwnd, win.mon, win.role))
                .collect::<Vec<_>>(),
        )
    };
    let elapsed = started.elapsed().as_millis() as u32;
    let sample = windows.iter().find(|(_, _, role)| *role != Role::Sentence);
    let height = sample.map(|(_, mon, _)| mon.h).unwrap_or(0);
    let frame = layout::frame(motion, phase == Phase::Enter, elapsed, motion_ms, height);
    if frame.overrun {
        destroy_now();
        return;
    }
    unsafe { apply_frame(&windows, motion, &frame) };
    if frame.done {
        if phase == Phase::Exit {
            destroy_now();
        } else {
            live().phase = Phase::Hold;
            disarm_motion();
            unsafe { snap_opaque() };
        }
    }
}

unsafe fn apply_frame(windows: &[(isize, Monitor, Role)], motion: MotionKind, frame: &Frame) {
    for (hwnd, mon, role) in windows {
        if *role == Role::Sentence {
            continue;
        }
        let window = HWND(*hwnd as *mut core::ffi::c_void);
        let _ = SetWindowPos(
            window,
            Some(HWND_TOPMOST),
            mon.x,
            mon.y + frame.dy,
            mon.w,
            mon.h,
            SWP_NOACTIVATE,
        );
        if motion == MotionKind::Fade {
            let _ = SetLayeredWindowAttributes(window, COLORREF(0), frame.alpha, LWA_ALPHA);
        }
    }
}

unsafe fn apply_frame_positions() {
    let motion = live().motion;
    let windows = live()
        .windows
        .iter()
        .map(|win| (win.hwnd, win.mon, win.role))
        .collect::<Vec<_>>();
    let height = windows
        .iter()
        .find(|(_, _, role)| *role != Role::Sentence)
        .map(|(_, mon, _)| mon.h)
        .unwrap_or(0);
    let frame = layout::frame(motion, true, 0, 1, height);
    apply_frame(&windows, motion, &frame);
}

unsafe fn snap_opaque() {
    let windows = live()
        .windows
        .iter()
        .map(|win| (win.hwnd, win.mon, win.role))
        .collect::<Vec<_>>();
    for (hwnd, mon, role) in windows {
        if role == Role::Sentence {
            continue;
        }
        let window = HWND(hwnd as *mut core::ffi::c_void);
        let _ = SetWindowPos(
            window,
            Some(HWND_TOPMOST),
            mon.x,
            mon.y,
            mon.w,
            mon.h,
            SWP_NOACTIVATE,
        );
        if layout::snap_clears_layered(live().motion) {
            clear_layered(hwnd);
        }
    }
}

unsafe fn set_alpha(hwnd: isize, alpha: u8) {
    let window = HWND(hwnd as *mut core::ffi::c_void);
    let ex = GetWindowLongPtrW(window, GWL_EXSTYLE);
    let layered = WS_EX_LAYERED.0 as isize;
    if ex & layered == 0 {
        let _ = SetWindowLongPtrW(window, GWL_EXSTYLE, ex | layered);
    }
    let _ = SetLayeredWindowAttributes(window, COLORREF(0), alpha, LWA_ALPHA);
}

unsafe fn clear_layered(hwnd: isize) {
    let window = HWND(hwnd as *mut core::ffi::c_void);
    let ex = GetWindowLongPtrW(window, GWL_EXSTYLE);
    let layered = WS_EX_LAYERED.0 as isize;
    if ex & layered == 0 {
        return;
    }
    let _ = SetLayeredWindowAttributes(window, COLORREF(0), 255, LWA_ALPHA);
    let _ = SetWindowLongPtrW(window, GWL_EXSTYLE, ex & !layered);
    let _ = SetWindowPos(
        window,
        Some(HWND_TOPMOST),
        0,
        0,
        0,
        0,
        SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_FRAMECHANGED,
    );
}

fn listen_for_escape() {
    if !layout::exercise_escape_uses_hotkey(live().exercise) {
        return;
    }
    unsafe {
        let root = ROOT.load(Ordering::SeqCst);
        if root == 0 {
            return;
        }
        let window = HWND(root as *mut core::ffi::c_void);
        let _ = UnregisterHotKey(Some(window), HOTKEY_ESC);
        let _ = RegisterHotKey(Some(window), HOTKEY_ESC, MOD_NOREPEAT, u32::from(VK_ESCAPE.0));
    }
}

fn silence_escape() {
    unsafe {
        let root = ROOT.load(Ordering::SeqCst);
        if root != 0 {
            let _ = UnregisterHotKey(Some(HWND(root as *mut core::ffi::c_void)), HOTKEY_ESC);
        }
    }
}

fn ensure_end_button() {
    let exercise = live().exercise;
    let old = std::mem::replace(&mut live().end_button, 0);
    unsafe { drop_hwnd(old) };
    if !exercise {
        return;
    }
    let mons = monitors();
    let index = cursor_index(&mons);
    let Some(mon) = mons.get(index).copied().or_else(|| mons.first().copied()) else {
        return;
    };
    let parent = {
        let state = live();
        state
            .windows
            .iter()
            .find(|win| win.mon.x == mon.x && win.mon.y == mon.y && win.role != Role::Page)
            .or_else(|| state.windows.first())
            .map(|win| win.hwnd)
            .unwrap_or(0)
    };
    if parent == 0 {
        return;
    }
    unsafe {
        let instance = match GetModuleHandleW(None) {
            Ok(instance) => instance,
            Err(_) => return,
        };
        let label = wide("结束试看");
        let Ok(btn) = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            w!("BUTTON"),
            PCWSTR(label.as_ptr()),
            WS_POPUP | WS_VISIBLE | WINDOW_STYLE(BS_PUSHBUTTON as u32),
            mon.x + mon.w - 140,
            mon.y + 16,
            112,
            32,
            Some(HWND(parent as *mut core::ffi::c_void)),
            Some(HMENU(ID_END as usize as *mut core::ffi::c_void)),
            Some(instance.into()),
            None,
        ) else {
            return;
        };
        let _ = SetWindowLongPtrW(btn, GWLP_ID, ID_END as isize);
        send_font(btn);
        live().end_button = btn.0 as isize;
    }
}

fn destroy_role(role: Role) {
    let hwnds: Vec<(isize, isize)> = {
        let mut state = live();
        let mut gone = Vec::new();
        state.windows.retain(|win| {
            if win.role == role {
                gone.push((win.hwnd, win.result));
                false
            } else {
                true
            }
        });
        gone
    };
    unsafe {
        for (hwnd, result) in hwnds {
            drop_hwnd(hwnd);
            drop_gdi(result);
        }
    }
}

unsafe fn ensure_source(raster: &Raster) {
    if live().source != 0 {
        return;
    }
    let Some(bmp) = dib_from_raster(raster) else {
        return;
    };
    let brush = CreatePatternBrush(bmp);
    live().source = bmp.0 as isize;
    live().brush = brush.0 as isize;
}

unsafe fn bake(hwnd: isize, raster: &Raster, fit: Fit) -> isize {
    let window = HWND(hwnd as *mut core::ffi::c_void);
    let mut client = RECT::default();
    let _ = GetClientRect(window, &mut client);
    let cw = client.right - client.left;
    let ch = client.bottom - client.top;
    if cw <= 0 || ch <= 0 {
        return 0;
    }
    let blit = layout::place(fit, raster.width, raster.height, cw, ch);
    if !blit.bakes_result {
        return 0;
    }
    let source = live().source;
    if source == 0 {
        return 0;
    }
    let Some(dest) = empty_dib(cw, ch) else {
        return 0;
    };
    let screen = GetDC(None);
    let mem = CreateCompatibleDC(Some(screen));
    let src = CreateCompatibleDC(Some(screen));
    let old_dest = SelectObject(mem, HGDIOBJ(dest.0 as *mut core::ffi::c_void));
    let old_src = SelectObject(src, HGDIOBJ(source as *mut core::ffi::c_void));
    let brush = CreateSolidBrush(COLORREF(ink()));
    let full = RECT { left: 0, top: 0, right: cw, bottom: ch };
    FillRect(mem, &full, brush);
    let _ = DeleteObject(HGDIOBJ(brush.0));
    let _ = SetStretchBltMode(mem, HALFTONE);
    let _ = SetBrushOrgEx(mem, 0, 0, None);
    let _ = StretchBlt(
        mem,
        blit.dst.x,
        blit.dst.y,
        blit.dst.w.max(1),
        blit.dst.h.max(1),
        Some(src),
        blit.src.x,
        blit.src.y,
        blit.src.w.max(1),
        blit.src.h.max(1),
        SRCCOPY,
    );
    SelectObject(mem, old_dest);
    SelectObject(src, old_src);
    let _ = DeleteDC(mem);
    let _ = DeleteDC(src);
    let _ = ReleaseDC(None, screen);
    dest.0 as isize
}

unsafe fn dib_from_raster(raster: &Raster) -> Option<windows::Win32::Graphics::Gdi::HBITMAP> {
    let mut info = BITMAPINFO::default();
    info.bmiHeader = BITMAPINFOHEADER {
        biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
        biWidth: raster.width,
        biHeight: -raster.height,
        biPlanes: 1,
        biBitCount: 32,
        biCompression: BI_RGB.0,
        ..Default::default()
    };
    let mut bits = std::ptr::null_mut();
    let bmp = CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
    if !bits.is_null() {
        std::ptr::copy_nonoverlapping(raster.bgra.as_ptr(), bits as *mut u8, raster.bgra.len());
    }
    Some(bmp)
}

unsafe fn empty_dib(w: i32, h: i32) -> Option<windows::Win32::Graphics::Gdi::HBITMAP> {
    let mut info = BITMAPINFO::default();
    info.bmiHeader = BITMAPINFOHEADER {
        biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
        biWidth: w,
        biHeight: -h,
        biPlanes: 1,
        biBitCount: 32,
        biCompression: BI_RGB.0,
        ..Default::default()
    };
    let mut bits = std::ptr::null_mut();
    CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0).ok()
}

unsafe fn paint_notify(hwnd: HWND) {
    let mut ps = PAINTSTRUCT::default();
    let hdc = BeginPaint(hwnd, &mut ps);
    let mut rect = RECT::default();
    let _ = GetClientRect(hwnd, &mut rect);
    let brush = CreateSolidBrush(COLORREF(0x00EAF1F4));
    FillRect(hdc, &rect, brush);
    let _ = DeleteObject(HGDIOBJ(brush.0));
    rect.left += 16;
    rect.right -= 16;
    rect.top += 16;
    rect.bottom -= 64;
    let text = NOTIFY_TEXT.lock().unwrap_or_else(|err| err.into_inner()).clone();
    draw_text(hdc, &text, &mut rect, false);
    let _ = EndPaint(hwnd, &ps);
}

unsafe fn paint_rest(hwnd: HWND) {
    let raw = hwnd.0 as isize;
    let role = live()
        .windows
        .iter()
        .find(|win| win.hwnd == raw)
        .map(|win| (win.role, win.result));
    let Some((role, result)) = role else {
        let mut ps = PAINTSTRUCT::default();
        let _ = BeginPaint(hwnd, &mut ps);
        let _ = EndPaint(hwnd, &ps);
        return;
    };
    let mut ps = PAINTSTRUCT::default();
    let hdc = BeginPaint(hwnd, &mut ps);
    let mut rect = RECT::default();
    let _ = GetClientRect(hwnd, &mut rect);
    match role {
        Role::Sentence => paint_sentence(hdc, &rect),
        Role::Image => paint_image(hdc, &rect, result),
        Role::Page => {
            let brush = CreateSolidBrush(COLORREF(ink()));
            FillRect(hdc, &rect, brush);
            let _ = DeleteObject(HGDIOBJ(brush.0));
        }
    }
    let _ = EndPaint(hwnd, &ps);
}

unsafe fn paint_sentence(hdc: HDC, rect: &RECT) {
    let key = CreateSolidBrush(COLORREF(KEY_MAGENTA));
    FillRect(hdc, rect, key);
    let _ = DeleteObject(HGDIOBJ(key.0));
    let edge = if live().edge {
        rgb(layout::EDGE_CLEAR_RGB)
    } else {
        rgb(layout::EDGE_WAITING_RGB)
    };
    let brush = CreateSolidBrush(COLORREF(edge));
    let w = rect.right - rect.left;
    let h = rect.bottom - rect.top;
    let t = layout::EDGE_PX.min(h);
    let band = layout::SENTENCE_BAND.min(h);
    fill_band(hdc, brush, 0, 0, w, t);
    fill_band(hdc, brush, 0, 0, t, h);
    fill_band(hdc, brush, w - t, 0, t, h);
    fill_band(hdc, brush, 0, h - band, w, band);
    let _ = DeleteObject(HGDIOBJ(brush.0));
    let mut text_rect = RECT {
        left: 24,
        top: h - band,
        right: w - 24,
        bottom: h,
    };
    let text = live().text.clone();
    draw_text(hdc, &text, &mut text_rect, true);
}

unsafe fn fill_band(hdc: HDC, brush: windows::Win32::Graphics::Gdi::HBRUSH, x: i32, y: i32, w: i32, h: i32) {
    if w <= 0 || h <= 0 {
        return;
    }
    let rect = RECT { left: x, top: y, right: x + w, bottom: y + h };
    FillRect(hdc, &rect, brush);
}

unsafe fn paint_image(hdc: HDC, rect: &RECT, result: isize) {
    if result != 0 {
        let mem = CreateCompatibleDC(Some(hdc));
        let old = SelectObject(mem, HGDIOBJ(result as *mut core::ffi::c_void));
        let _ = BitBlt(hdc, 0, 0, rect.right, rect.bottom, Some(mem), 0, 0, SRCCOPY);
        SelectObject(mem, old);
        let _ = DeleteDC(mem);
        return;
    }
    let brush_handle = live().brush;
    if brush_handle != 0 {
        let _ = SetBrushOrgEx(hdc, 0, 0, None);
        FillRect(
            hdc,
            rect,
            windows::Win32::Graphics::Gdi::HBRUSH(brush_handle as *mut core::ffi::c_void),
        );
        return;
    }
    let brush = CreateSolidBrush(COLORREF(ink()));
    FillRect(hdc, rect, brush);
    let _ = DeleteObject(HGDIOBJ(brush.0));
}

fn ink() -> u32 {
    rgb(layout::LETTERBOX_RGB)
}

fn rgb(px: [u8; 3]) -> u32 {
    u32::from(px[2]) << 16 | u32::from(px[1]) << 8 | u32::from(px[0])
}

fn monitors() -> Vec<Monitor> {
    use windows::Win32::Graphics::Gdi::{EnumDisplayMonitors, GetMonitorInfoW, MONITORINFO};
    use windows::Win32::UI::WindowsAndMessaging::MONITORINFOF_PRIMARY;
    unsafe extern "system" fn cb(
        hmon: windows::Win32::Graphics::Gdi::HMONITOR,
        _hdc: windows::Win32::Graphics::Gdi::HDC,
        _clip: *mut RECT,
        data: LPARAM,
    ) -> BOOL {
        let out = unsafe { &mut *(data.0 as *mut Vec<(Monitor, bool)>) };
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if unsafe { GetMonitorInfoW(hmon, &mut info) }.as_bool() {
            let r = info.rcMonitor;
            out.push((
                Monitor {
                    x: r.left,
                    y: r.top,
                    w: r.right - r.left,
                    h: r.bottom - r.top,
                },
                info.dwFlags & MONITORINFOF_PRIMARY != 0,
            ));
        }
        BOOL(1)
    }
    let mut raw: Vec<(Monitor, bool)> = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(cb), LPARAM(&mut raw as *mut _ as isize));
    }
    raw.sort_by_key(|(_, primary)| !primary);
    let mons: Vec<Monitor> = raw.into_iter().map(|(mon, _)| mon).filter(|m| m.w > 0 && m.h > 0).collect();
    if !mons.is_empty() {
        return mons;
    }
    unsafe {
        vec![Monitor {
            x: 0,
            y: 0,
            w: GetSystemMetrics(SM_CXSCREEN).max(1),
            h: GetSystemMetrics(SM_CYSCREEN).max(1),
        }]
    }
}

fn cursor_index(mons: &[Monitor]) -> usize {
    let mut pt = POINT::default();
    let ok = unsafe { GetCursorPos(&mut pt) };
    if ok.is_ok() {
        layout::monitor_index(pt.x, pt.y, mons)
    } else {
        0
    }
}

unsafe fn drop_hwnd(raw: isize) {
    if raw != 0 {
        let _ = DestroyWindow(HWND(raw as *mut core::ffi::c_void));
    }
}

unsafe fn drop_gdi(raw: isize) {
    if raw != 0 {
        let _ = DeleteObject(HGDIOBJ(raw as *mut core::ffi::c_void));
    }
}

unsafe fn draw_text(hdc: HDC, text: &str, rect: &mut RECT, light: bool) {
    let font = ui_font();
    let old = SelectObject(hdc, HGDIOBJ(font.0));
    SetBkMode(hdc, TRANSPARENT);
    SetTextColor(hdc, COLORREF(if light { 0x00F4EEE7 } else { 0x001F1C1A }));
    let mut wide = text.encode_utf16().collect::<Vec<_>>();
    if wide.is_empty() {
        wide.push(0);
    }
    DrawTextW(hdc, &mut wide, rect, DT_WORDBREAK | DT_CENTER | DT_NOPREFIX);
    SelectObject(hdc, old);
    let _ = DeleteObject(HGDIOBJ(font.0));
}

unsafe fn ui_font() -> HFONT {
    CreateFontW(
        -20,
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
        0,
        w!("Microsoft YaHei"),
    )
}

unsafe fn send_font(hwnd: HWND) {
    let font = ui_font();
    let _ = SendMessageW(
        hwnd,
        WM_SETFONT,
        Some(WPARAM(font.0 as usize)),
        Some(LPARAM(1)),
    );
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

impl Args {
    fn from_env_empty() -> Self {
        Self {
            rest: RestMode::Sentence,
            file: None,
            url: None,
            image: None,
            fit: Fit::Crop,
            motion: MotionKind::Fade,
            motion_ms: layout::DEFAULT_MOTION_MS,
            exercise: None,
            dir: None,
        }
    }
}

#[allow(dead_code)]
fn _px(rect: Px) -> Px {
    rect
}
