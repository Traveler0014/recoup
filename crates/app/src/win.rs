//! 通知弹窗和休息表面。只在 Windows 上编译。

use std::path::PathBuf;
use std::process::{Child, Command};
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::Instant;

use recoup_triggers::Choice;
use windows::core::{w, BOOL, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateFontW, CreateSolidBrush, DeleteObject, DrawTextW, EndPaint, FillRect,
    SelectObject, SetBkMode, SetTextColor, StretchDIBits, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
    CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, DIB_RGB_COLORS, DT_CENTER,
    DT_NOPREFIX, DT_WORDBREAK, FW_NORMAL, HDC, HFONT, HGDIOBJ, OUT_DEFAULT_PRECIS, PAINTSTRUCT,
    SRCCOPY, TRANSPARENT,
};
use windows::Win32::System::Console::{SetConsoleCtrlHandler, CTRL_CLOSE_EVENT, CTRL_C_EVENT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::VK_ESCAPE;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetClientRect, GetMessageW,
    GetSystemMetrics, LoadCursorW, PostMessageW, PostQuitMessage, RegisterClassW, SendMessageW,
    SetForegroundWindow, SetTimer, SetWindowPos, ShowWindow, TranslateMessage, BS_PUSHBUTTON,
    CS_HREDRAW, CS_VREDRAW, HMENU, HWND_MESSAGE, HWND_TOPMOST, IDC_ARROW, MSG, SM_CXSCREEN,
    SM_CXVIRTUALSCREEN, SM_CYSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
    SWP_NOMOVE, SWP_NOSIZE, SW_SHOW, WINDOW_EX_STYLE, WINDOW_STYLE, WM_CLOSE, WM_COMMAND,
    WM_KEYDOWN, WM_PAINT, WM_SETFONT, WM_TIMER, WNDCLASSW, WS_CHILD, WS_CLIPCHILDREN,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP, WS_VISIBLE,
};

use crate::bmp::Bmp;
use crate::cue::{
    browser_args, browser_candidates, choice_label, exercise_request, prepare_rest,
    profile_stop_needles, sweeper_launch_args, sweeper_script, topmost_lift_order, Args,
    PreparedRest, RestMode, TopLayer,
};
use crate::host::Host;
use crate::sample;

const ID_END: u32 = 1;
const ID_CHOICE: u32 = 10;

static ROOT: AtomicIsize = AtomicIsize::new(0);
static NOTIFY: AtomicIsize = AtomicIsize::new(0);
static REST: AtomicIsize = AtomicIsize::new(0);
static EXERCISE: AtomicBool = AtomicBool::new(false);
static TICK: AtomicBool = AtomicBool::new(false);
static CMD: AtomicU32 = AtomicU32::new(0);

struct Draw {
    notify_text: String,
    rest_text: String,
    bmp: Option<Bmp>,
    image: bool,
}

static DRAW: Mutex<Draw> = Mutex::new(Draw {
    notify_text: String::new(),
    rest_text: String::new(),
    bmp: None,
    image: true,
});

struct RestBrowser {
    child: Child,
    profile: PathBuf,
}

struct Shell {
    host: Host,
    args: Args,
    exercise: bool,
    started: Instant,
    base_ms: i64,
    notify: Option<isize>,
    rest: Option<isize>,
    browser: Option<RestBrowser>,
    buttons: Vec<(u32, Choice)>,
    rest_id: Option<String>,
    data_dir: PathBuf,
}

static SHELL: Mutex<Option<Shell>> = Mutex::new(None);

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
        rest: None,
        browser: None,
        buttons: Vec::new(),
        rest_id: None,
        data_dir,
    });
    unsafe { ui() }
}

fn rest_name(mode: RestMode) -> &'static str {
    match mode {
        RestMode::Image => "本地图片",
        RestMode::Html => "本地 HTML",
        RestMode::Web => "线上网页",
    }
}

fn default_dir() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join("recoup-data")))
        .unwrap_or_else(|| PathBuf::from("recoup-data"))
}

fn lock_shell() -> MutexGuard<'static, Option<Shell>> {
    SHELL.lock().unwrap_or_else(|err| err.into_inner())
}

fn with_shell<R>(f: impl FnOnce(&mut Shell) -> R) -> Option<R> {
    lock_shell().as_mut().map(f)
}

unsafe fn ui() -> Result<(), String> {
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
    SetTimer(Some(root), 1, 1000, None);
    let _ = SetConsoleCtrlHandler(Some(on_ctrl), true);
    sync();
    let mut msg = MSG::default();
    while GetMessageW(&mut msg, None, 0, 0).as_bool() {
        let _ = TranslateMessage(&msg);
        DispatchMessageW(&msg);
        if TICK.swap(false, Ordering::SeqCst) {
            on_tick();
        }
        let cmd = CMD.swap(0, Ordering::SeqCst);
        if cmd != 0 {
            on_command(cmd);
        }
    }
    hide_rest();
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

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let raw = hwnd.0 as isize;
    if msg == WM_CLOSE && raw == ROOT.load(Ordering::SeqCst) {
        PostQuitMessage(0);
        return LRESULT(0);
    }
    if msg == WM_TIMER && raw == ROOT.load(Ordering::SeqCst) {
        TICK.store(true, Ordering::SeqCst);
        return LRESULT(0);
    }
    if msg == WM_COMMAND
        && (raw == NOTIFY.load(Ordering::SeqCst) || raw == REST.load(Ordering::SeqCst))
    {
        CMD.store((wparam.0 & 0xffff) as u32, Ordering::SeqCst);
        return LRESULT(0);
    }
    if msg == WM_KEYDOWN
        && raw == REST.load(Ordering::SeqCst)
        && EXERCISE.load(Ordering::SeqCst)
        && wparam.0 as u16 == VK_ESCAPE.0
    {
        PostQuitMessage(0);
        return LRESULT(0);
    }
    if msg == WM_PAINT && raw == NOTIFY.load(Ordering::SeqCst) {
        paint_notify(hwnd);
        return LRESULT(0);
    }
    if msg == WM_PAINT && raw == REST.load(Ordering::SeqCst) {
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
    show_pending_notify();
    sync_rest();
    raise();
}

fn show_pending_notify() {
    let Some(notify) = with_shell(|shell| shell.host.take_notify()).flatten() else {
        return;
    };
    println!("通知：{}", notify.text);
    {
        let mut draw = DRAW.lock().unwrap_or_else(|err| err.into_inner());
        draw.notify_text = notify.text;
    }
    let buttons: Vec<(u32, Choice)> = notify
        .choices
        .iter()
        .enumerate()
        .map(|(i, choice)| (ID_CHOICE + i as u32, *choice))
        .collect();
    let id = notify.id;
    hide_notify();
    with_shell(|shell| shell.buttons = buttons.clone());
    unsafe { open_notify(&id, &buttons) };
}

enum RestPlan {
    Keep,
    Hide,
    Show {
        text: String,
        id: String,
        args: Args,
        dir: PathBuf,
        exercise: bool,
    },
}

fn sync_rest() {
    let plan = with_shell(|shell| match shell.host.rest().cloned() {
        Some(face)
            if shell.rest_id.as_deref() == Some(face.id.as_str())
                && (shell.rest.is_some() || shell.browser.is_some()) =>
        {
            RestPlan::Keep
        }
        Some(face) => RestPlan::Show {
            text: face.text,
            id: face.id,
            args: shell.args.clone(),
            dir: shell.data_dir.clone(),
            exercise: shell.exercise,
        },
        None if shell.rest.is_some() || shell.browser.is_some() => RestPlan::Hide,
        None => RestPlan::Keep,
    })
    .unwrap_or(RestPlan::Keep);
    match plan {
        RestPlan::Keep => {}
        RestPlan::Hide => hide_rest(),
        RestPlan::Show {
            text,
            id,
            args,
            dir,
            exercise,
        } => {
            println!("休息：{text}");
            let prepared = match prepare_rest(&args, &text, &dir) {
                Ok(prepared) => prepared,
                Err(err) => {
                    eprintln!("{err}");
                    return;
                }
            };
            hide_rest();
            with_shell(|shell| shell.rest_id = Some(id));
            unsafe { open_rest(&text, exercise, prepared) };
        }
    }
}

fn raise() {
    unsafe {
        for layer in topmost_lift_order() {
            let raw = match layer {
                TopLayer::Rest => REST.load(Ordering::SeqCst),
                TopLayer::Notify => NOTIFY.load(Ordering::SeqCst),
            };
            if raw != 0 {
                let _ = SetWindowPos(
                    HWND(raw as *mut core::ffi::c_void),
                    Some(HWND_TOPMOST),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE,
                );
            }
        }
    }
}

unsafe fn open_notify(id: &str, buttons: &[(u32, Choice)]) {
    let instance = match GetModuleHandleW(None) {
        Ok(instance) => instance,
        Err(err) => {
            eprintln!("通知窗口打不开：{err}");
            return;
        }
    };
    let sw = GetSystemMetrics(SM_CXSCREEN);
    let sh = GetSystemMetrics(SM_CYSCREEN);
    let width = 480;
    let height = 200;
    let hwnd = match CreateWindowExW(
        WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
        w!("RecoupNotify"),
        w!("喘息"),
        WS_POPUP | WS_CLIPCHILDREN,
        sw - width - 24,
        sh - height - 72,
        width,
        height,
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
    let n = buttons.len().max(1) as i32;
    let gap = 8i32;
    let bw = (width - 32 - gap * (n - 1)) / n;
    for (i, (bid, choice)) in buttons.iter().enumerate() {
        let label = wide(choice_label(id, *choice));
        if let Ok(btn) = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("BUTTON"),
            PCWSTR(label.as_ptr()),
            WS_CHILD | WS_VISIBLE | WINDOW_STYLE(BS_PUSHBUTTON as u32),
            16 + i as i32 * (bw + gap),
            height - 52,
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
    let _ = SetForegroundWindow(hwnd);
}

unsafe fn open_rest(text: &str, exercise: bool, prepared: PreparedRest) {
    let (bmp, image) = match prepared {
        PreparedRest::Image { bmp } => (Some(bmp), true),
        PreparedRest::Page { url } => {
            if spawn_page(&url) {
                (None, false)
            } else {
                eprintln!("没有找到 Edge 或 Chrome，休息改用本地图片。");
                (Some(crate::bmp::bundled()), true)
            }
        }
    };
    {
        let mut draw = DRAW.lock().unwrap_or_else(|err| err.into_inner());
        draw.rest_text = text.to_string();
        draw.bmp = bmp;
        draw.image = image;
    }
    place_rest(image, exercise);
}

fn spawn_page(url: &str) -> bool {
    let Some(browser) = find_browser() else {
        return false;
    };
    let Some(dir) = with_shell(|shell| shell.data_dir.clone()) else {
        return false;
    };
    let profile = dir.join(format!(
        "rest-profile-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    if std::fs::create_dir_all(&profile).is_err() {
        return false;
    }
    match Command::new(&browser)
        .args(browser_args(url, &profile))
        .spawn()
    {
        Ok(child) => {
            with_shell(|shell| {
                shell.browser = Some(RestBrowser {
                    child,
                    profile: profile.clone(),
                });
            });
            true
        }
        Err(err) => {
            eprintln!("打不开浏览器：{err}");
            let _ = std::fs::remove_dir_all(&profile);
            false
        }
    }
}

fn find_browser() -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = browser_candidates().iter().map(PathBuf::from).collect();
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        candidates.push(PathBuf::from(local).join(r"Microsoft\Edge\Application\msedge.exe"));
    }
    candidates.into_iter().find(|path| path.is_file())
}

unsafe fn place_rest(image: bool, exercise: bool) {
    let Ok(instance) = GetModuleHandleW(None) else {
        return;
    };
    let x = GetSystemMetrics(SM_XVIRTUALSCREEN);
    let y = GetSystemMetrics(SM_YVIRTUALSCREEN);
    let w = GetSystemMetrics(SM_CXVIRTUALSCREEN).max(GetSystemMetrics(SM_CXSCREEN));
    let h = if image {
        GetSystemMetrics(SM_CYVIRTUALSCREEN).max(GetSystemMetrics(SM_CYSCREEN))
    } else {
        96
    };
    let hwnd = match CreateWindowExW(
        WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
        w!("RecoupRest"),
        w!("休息"),
        WS_POPUP | WS_CLIPCHILDREN,
        x,
        y,
        w,
        h,
        None,
        None,
        Some(instance.into()),
        None,
    ) {
        Ok(hwnd) => hwnd,
        Err(err) => {
            eprintln!("休息窗口打不开：{err}");
            return;
        }
    };
    REST.store(hwnd.0 as isize, Ordering::SeqCst);
    with_shell(|shell| shell.rest = Some(hwnd.0 as isize));
    if exercise {
        let label = wide("结束试看");
        if let Ok(btn) = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("BUTTON"),
            PCWSTR(label.as_ptr()),
            WS_CHILD | WS_VISIBLE | WINDOW_STYLE(BS_PUSHBUTTON as u32),
            w - 140,
            16,
            112,
            32,
            Some(hwnd),
            Some(HMENU(ID_END as usize as *mut core::ffi::c_void)),
            Some(instance.into()),
            None,
        ) {
            send_font(btn);
        }
    }
    let _ = ShowWindow(hwnd, SW_SHOW);
    let _ = SetForegroundWindow(hwnd);
}

fn hide_notify() {
    let raw = NOTIFY.swap(0, Ordering::SeqCst);
    with_shell(|shell| shell.notify = None);
    if raw != 0 {
        unsafe {
            let _ = DestroyWindow(HWND(raw as *mut core::ffi::c_void));
        }
    }
}

fn hide_rest() {
    let raw = REST.swap(0, Ordering::SeqCst);
    let child = with_shell(|shell| {
        shell.rest = None;
        shell.rest_id = None;
        shell.browser.take()
    });
    if let Some(mut child) = child.flatten() {
        stop_browser(&mut child);
    }
    if raw != 0 {
        unsafe {
            let _ = DestroyWindow(HWND(raw as *mut core::ffi::c_void));
        }
    }
}

fn stop_browser(browser: &mut RestBrowser) {
    let _ = browser.child.kill();
    let _ = browser.child.wait();
    // 只结束命令行里带这块配置目录的进程。不按 PID 树杀，免得拆掉用户自己的窗口。
    stop_private_profile(&browser.profile);
    let _ = std::fs::remove_dir_all(&browser.profile);
}

fn stop_private_profile(profile: &PathBuf) {
    let Some(dir) = profile.parent() else {
        return;
    };
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let script_path = dir.join(format!("rest-stop-{stamp}.ps1"));
    let mut bytes = vec![0xEF, 0xBB, 0xBF];
    bytes.extend(sweeper_script(&profile_stop_needles(profile)).into_bytes());
    if std::fs::write(&script_path, bytes).is_err() {
        return;
    }
    match Command::new("powershell.exe")
        .args(sweeper_launch_args(&script_path))
        .output()
    {
        Ok(out) if out.status.success() => {}
        Ok(out) => {
            let err = String::from_utf8_lossy(&out.stderr);
            eprintln!("休息窗口的浏览器没停干净：{err}");
        }
        Err(err) => eprintln!("休息窗口的浏览器没停干净：{err}"),
    }
    let _ = std::fs::remove_file(&script_path);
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
    let text = DRAW
        .lock()
        .unwrap_or_else(|err| err.into_inner())
        .notify_text
        .clone();
    draw_text(hdc, &text, &mut rect, false);
    let _ = EndPaint(hwnd, &ps);
}

unsafe fn paint_rest(hwnd: HWND) {
    let mut ps = PAINTSTRUCT::default();
    let hdc = BeginPaint(hwnd, &mut ps);
    let mut rect = RECT::default();
    let _ = GetClientRect(hwnd, &mut rect);
    let draw = DRAW.lock().unwrap_or_else(|err| err.into_inner());
    let image = draw.image;
    let text = draw.rest_text.clone();
    if image {
        if let Some(bmp) = draw.bmp.as_ref() {
            blit(hdc, rect, bmp);
        }
    }
    drop(draw);
    if image {
        let mut bar = rect;
        bar.top = rect.bottom - 88;
        let brush = CreateSolidBrush(COLORREF(0x00282017));
        FillRect(hdc, &bar, brush);
        let _ = DeleteObject(HGDIOBJ(brush.0));
        rect = bar;
    } else {
        let brush = CreateSolidBrush(COLORREF(0x00282017));
        FillRect(hdc, &rect, brush);
        let _ = DeleteObject(HGDIOBJ(brush.0));
    }
    rect.left += 24;
    rect.right -= if EXERCISE.load(Ordering::SeqCst) {
        160
    } else {
        24
    };
    draw_text(hdc, &text, &mut rect, true);
    let _ = EndPaint(hwnd, &ps);
}

unsafe fn blit(hdc: HDC, rect: RECT, bmp: &Bmp) {
    let mut info = BITMAPINFO::default();
    info.bmiHeader = BITMAPINFOHEADER {
        biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
        biWidth: bmp.width,
        biHeight: bmp.height,
        biPlanes: 1,
        biBitCount: 24,
        biCompression: BI_RGB.0,
        ..Default::default()
    };
    StretchDIBits(
        hdc,
        0,
        0,
        rect.right - rect.left,
        rect.bottom - rect.top,
        0,
        0,
        bmp.width,
        bmp.height,
        Some(bmp.bgr.as_ptr() as *const core::ffi::c_void),
        &info,
        DIB_RGB_COLORS,
        SRCCOPY,
    );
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
