//! 休息打开时才创建的 WebView2。一个用户数据目录、一个环境、每块屏一个控件。
//! 加载器是 NuGet `Microsoft.Web.WebView2` 1.0.2849.39 的 x64 `WebView2Loader.dll`。
//! 运行时不在，或这一次导航失败，由调用方改画自己的表面。

use std::ffi::c_void;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use windows::core::GUID;
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GetClientRect, PeekMessageW, PostQuitMessage, TranslateMessage, MSG,
    PM_REMOVE, WM_QUIT,
};

const IID_ENV5: GUID = GUID::from_u128(0x319e423d_e0d7_4b8d_9254_ae9475de9b17);
const IID_UNKNOWN: GUID = GUID::from_u128(0x00000000_0000_0000_c000_000000000046);
const IID_ENV_DONE: GUID = GUID::from_u128(0x4e8a3389_c9d8_4bd2_b6b5_124fee6cc14d);
const IID_CTRL_DONE: GUID = GUID::from_u128(0x6c4819f3_c9b7_4260_8127_c9f5bde7f68c);
const IID_NAV: GUID = GUID::from_u128(0xd33a35bf_1c49_4f98_93ab_006e0533fe1c);
const IID_EXIT: GUID = GUID::from_u128(0xfa504257_a216_4911_a860_fe8825712861);
const IID_KEY: GUID = GUID::from_u128(0xb29c7e28_fa79_41a8_8e44_65811c76dcb2);

const CREATE_CONTROLLER: usize = 3;
const ADD_BROWSER_EXIT: usize = 12;
const PUT_VISIBLE: usize = 4;
const PUT_BOUNDS: usize = 6;
const ADD_KEY: usize = 19;
const PUT_PARENT: usize = 22;
const CLOSE: usize = 24;
const GET_WEBVIEW: usize = 25;
const NAVIGATE: usize = 5;
const ADD_NAV: usize = 15;
const GET_SUCCESS: usize = 3;
const GET_VKEY: usize = 4;
const PUT_HANDLED: usize = 8;

#[repr(C)]
struct VtblHr {
    qi: unsafe extern "system" fn(*mut Handler, *const GUID, *mut *mut c_void) -> i32,
    add: unsafe extern "system" fn(*mut Handler) -> u32,
    release: unsafe extern "system" fn(*mut Handler) -> u32,
    invoke: unsafe extern "system" fn(*mut Handler, i32, *mut c_void) -> i32,
}

#[repr(C)]
struct VtblPtr {
    qi: unsafe extern "system" fn(*mut Handler, *const GUID, *mut *mut c_void) -> i32,
    add: unsafe extern "system" fn(*mut Handler) -> u32,
    release: unsafe extern "system" fn(*mut Handler) -> u32,
    invoke: unsafe extern "system" fn(*mut Handler, *mut c_void, *mut c_void) -> i32,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Env,
    Ctrl,
    Nav,
    Exit,
    Key,
}

#[repr(C)]
struct Handler {
    vtbl: *const c_void,
    refs: AtomicU32,
    iid: GUID,
    kind: Kind,
    hwnd: isize,
}

struct Web {
    profile: std::path::PathBuf,
    url: Vec<u16>,
    exercise: bool,
    hwnds: Vec<isize>,
    env: *mut c_void,
    controllers: Vec<(*mut c_void, isize)>,
    handlers: Vec<*mut Handler>,
    pending: usize,
    ok: usize,
    failed: Option<String>,
    exited: bool,
    closing: bool,
    reported: bool,
}

// 指针只在创建这次会话的界面线程上碰。
unsafe impl Send for Web {}

static WEB: Mutex<Option<Web>> = Mutex::new(None);
static ESC: AtomicBool = AtomicBool::new(false);
static IN_CLOSE: AtomicBool = AtomicBool::new(false);

static ENV_VTBL: VtblHr = VtblHr {
    qi,
    add: add_ref,
    release,
    invoke: on_env,
};
static CTRL_VTBL: VtblHr = VtblHr {
    qi,
    add: add_ref,
    release,
    invoke: on_ctrl,
};
static NAV_VTBL: VtblPtr = VtblPtr {
    qi,
    add: add_ref,
    release,
    invoke: on_nav,
};
static EXIT_VTBL: VtblPtr = VtblPtr {
    qi,
    add: add_ref,
    release,
    invoke: on_exit,
};
static KEY_VTBL: VtblPtr = VtblPtr {
    qi,
    add: add_ref,
    release,
    invoke: on_key,
};

pub enum Pulse {
    Ready,
    Failed(String),
}

pub fn take_esc() -> bool {
    ESC.swap(false, Ordering::SeqCst)
}

pub fn start(profile: &Path, hwnds: &[isize], url: &str, exercise: bool) -> Result<(), String> {
    if hwnds.is_empty() {
        return Err("没有可以挂网页的窗口".into());
    }
    let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    let module = load_loader()?;
    let create: CreateEnv = unsafe {
        let proc = GetProcAddress(module, windows::core::s!("CreateCoreWebView2EnvironmentWithOptions"))
            .ok_or("WebView2 加载器没有创建环境的入口")?;
        std::mem::transmute(proc)
    };
    std::fs::create_dir_all(profile).map_err(|e| e.to_string())?;
    let folder = wide_path(profile);
    {
        let mut slot = WEB.lock().unwrap_or_else(|e| e.into_inner());
        *slot = Some(Web {
            profile: profile.to_path_buf(),
            url: wide(url),
            exercise,
            hwnds: hwnds.to_vec(),
            env: std::ptr::null_mut(),
            controllers: Vec::new(),
            handlers: Vec::new(),
            pending: hwnds.len(),
            ok: 0,
            failed: None,
            exited: false,
            closing: false,
            reported: false,
        });
    }
    let handler = leak(Kind::Env, IID_ENV_DONE, &ENV_VTBL as *const VtblHr as *const c_void, 0);
    let hr = unsafe {
        create(
            std::ptr::null(),
            folder.as_ptr(),
            std::ptr::null_mut(),
            handler as *mut c_void,
        )
    };
    if hr < 0 {
        let _ = clear();
        return Err(format!("WebView2 环境创建失败：{hr:#x}"));
    }
    if let Some(msg) = failed_message() {
        close_and_wait();
        return Err(msg);
    }
    Ok(())
}

pub fn poll() -> Option<Pulse> {
    let mut slot = WEB.lock().unwrap_or_else(|e| e.into_inner());
    let web = slot.as_mut()?;
    if web.reported || web.closing {
        return None;
    }
    if let Some(msg) = web.failed.clone() {
        web.reported = true;
        return Some(Pulse::Failed(msg));
    }
    if web.pending > 0 && web.ok >= web.pending {
        web.reported = true;
        return Some(Pulse::Ready);
    }
    None
}

pub fn reveal() {
    let ctrls = {
        let slot = WEB.lock().unwrap_or_else(|e| e.into_inner());
        slot.as_ref()
            .map(|web| web.controllers.clone())
            .unwrap_or_default()
    };
    for (ctrl, hwnd) in ctrls {
        unsafe {
            put_visible(ctrl, true);
            put_bounds(ctrl, hwnd);
        }
    }
}

pub fn revealed() -> bool {
    WEB.lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .is_some_and(|web| web.reported && web.failed.is_none() && !web.closing)
}

pub fn reparent(hwnds: &[isize]) {
    let (env, existing) = {
        let mut slot = WEB.lock().unwrap_or_else(|e| e.into_inner());
        let Some(web) = slot.as_mut() else {
            return;
        };
        if web.closing {
            return;
        }
        let old = web.hwnds.clone();
        for handler in &web.handlers {
            let handler = unsafe { &mut **handler };
            if handler.kind == Kind::Ctrl {
                if let Some(index) = old.iter().position(|hwnd| *hwnd == handler.hwnd) {
                    if let Some(parent) = hwnds.get(index) {
                        handler.hwnd = *parent;
                    }
                }
            }
        }
        web.hwnds = hwnds.to_vec();
        (web.env, web.controllers.clone())
    };
    if env.is_null() {
        return;
    }
    for (i, hwnd) in hwnds.iter().enumerate() {
        if let Some((ctrl, _)) = existing.get(i).copied() {
            unsafe {
                put_parent(ctrl, *hwnd);
                put_bounds(ctrl, *hwnd);
            }
            let mut slot = WEB.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(web) = slot.as_mut() {
                if let Some(found) = web.controllers.iter_mut().find(|item| item.0 == ctrl) {
                    found.1 = *hwnd;
                }
            }
        } else {
            unsafe { create_controller(env, *hwnd) };
        }
    }
    if existing.len() > hwnds.len() {
        for (ctrl, _) in existing.iter().skip(hwnds.len()).copied() {
            unsafe { close_one(ctrl) };
            let mut slot = WEB.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(web) = slot.as_mut() {
                web.controllers.retain(|item| item.0 != ctrl);
            }
        }
    }
}

pub struct PendingClose {
    wait: bool,
}

/// 先关掉控件，窗口还可以接着拆。等浏览器退出放到 `finish_close`。
pub fn begin_close() -> Option<PendingClose> {
    if IN_CLOSE.swap(true, Ordering::SeqCst) {
        return None;
    }
    let (controllers, has_env) = {
        let mut slot = WEB.lock().unwrap_or_else(|e| e.into_inner());
        let Some(web) = slot.as_mut() else {
            IN_CLOSE.store(false, Ordering::SeqCst);
            return None;
        };
        web.closing = true;
        let ctrls: Vec<*mut c_void> = web.controllers.drain(..).map(|item| item.0).collect();
        (ctrls, !web.env.is_null())
    };
    unsafe {
        for ctrl in controllers {
            close_one(ctrl);
        }
    }
    Some(PendingClose { wait: has_env })
}

pub fn finish_close(pending: Option<PendingClose>) {
    let Some(pending) = pending else {
        return;
    };
    if pending.wait {
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(3) {
            match pump_once() {
                crate::layout::PumpStep::Quit => break,
                crate::layout::PumpStep::Empty => {
                    if exited() {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(15));
                }
                crate::layout::PumpStep::Message => {}
            }
        }
    }
    while crate::layout::continue_pump(pump_once()) {}
    close_arrived();
    let still_open = open_controllers();
    if let Some(web) = clear() {
        if crate::layout::may_delete_profile(still_open) {
            let _ = std::fs::remove_dir_all(&web.profile);
        }
    }
    IN_CLOSE.store(false, Ordering::SeqCst);
}

fn open_controllers() -> usize {
    WEB.lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .map(|web| web.controllers.len())
        .unwrap_or(0)
}

fn close_arrived() {
    let ctrls: Vec<*mut c_void> = {
        let mut slot = WEB.lock().unwrap_or_else(|e| e.into_inner());
        let Some(web) = slot.as_mut() else {
            return;
        };
        web.controllers.drain(..).map(|item| item.0).collect()
    };
    unsafe {
        for ctrl in ctrls {
            close_one(ctrl);
        }
    }
}

pub fn close_and_wait() {
    let pending = begin_close();
    finish_close(pending);
}

fn failed_message() -> Option<String> {
    WEB.lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .and_then(|web| web.failed.clone())
}

fn exited() -> bool {
    WEB.lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .is_some_and(|web| web.exited)
}

fn clear() -> Option<Web> {
    let mut web = WEB.lock().unwrap_or_else(|e| e.into_inner()).take()?;
    unsafe {
        if !web.env.is_null() {
            com_release(web.env);
        }
        for (ctrl, _) in &web.controllers {
            com_release(*ctrl);
        }
        let handlers = std::mem::take(&mut web.handlers);
        for handler in handlers {
            release(handler);
        }
    }
    Some(web)
}

fn pump_once() -> crate::layout::PumpStep {
    unsafe {
        let mut msg = MSG::default();
        if !PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
            return crate::layout::PumpStep::Empty;
        }
        if msg.message == WM_QUIT {
            PostQuitMessage(msg.wParam.0 as i32);
            return crate::layout::PumpStep::Quit;
        }
        let _ = TranslateMessage(&msg);
        DispatchMessageW(&msg);
        crate::layout::PumpStep::Message
    }
}

type CreateEnv = unsafe extern "system" fn(
    *const u16,
    *const u16,
    *mut c_void,
    *mut c_void,
) -> i32;

fn load_loader() -> Result<windows::Win32::Foundation::HMODULE, String> {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let beside = dir.join("WebView2Loader.dll");
            if beside.is_file() {
                if let Some(module) = load_wide(&beside) {
                    return Ok(module);
                }
            }
        }
    }
    let dir = std::env::temp_dir().join("recoup-webview2-loader");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let path = dir.join("WebView2Loader.dll");
    if !path.is_file() {
        std::fs::write(&path, include_bytes!("../assets/WebView2Loader.dll"))
            .map_err(|e| e.to_string())?;
    }
    load_wide(&path).ok_or_else(|| "WebView2 加载器打不开".into())
}

fn load_wide(path: &Path) -> Option<windows::Win32::Foundation::HMODULE> {
    let wide = wide_path(path);
    unsafe { LoadLibraryW(windows::core::PCWSTR(wide.as_ptr())).ok() }
}

fn leak(kind: Kind, iid: GUID, vtbl: *const c_void, hwnd: isize) -> *mut Handler {
    let ptr = Box::into_raw(Box::new(Handler {
        vtbl,
        refs: AtomicU32::new(1),
        iid,
        kind,
        hwnd,
    }));
    if let Some(web) = WEB.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        web.handlers.push(ptr);
    }
    ptr
}

unsafe extern "system" fn qi(
    this: *mut Handler,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> i32 {
    if this.is_null() || iid.is_null() || out.is_null() {
        return 0x8000_4003u32 as i32;
    }
    let want = *iid;
    let mine = (*this).iid;
    if want == mine || want == IID_UNKNOWN {
        (*this).refs.fetch_add(1, Ordering::Relaxed);
        *out = this as *mut c_void;
        0
    } else {
        *out = std::ptr::null_mut();
        0x8000_4002u32 as i32
    }
}

unsafe extern "system" fn add_ref(this: *mut Handler) -> u32 {
    (*this).refs.fetch_add(1, Ordering::Relaxed) + 1
}

unsafe extern "system" fn release(this: *mut Handler) -> u32 {
    let left = (*this).refs.fetch_sub(1, Ordering::Release) - 1;
    if left == 0 {
        drop(Box::from_raw(this));
    }
    left
}

unsafe extern "system" fn on_env(this: *mut Handler, hr: i32, env: *mut c_void) -> i32 {
    let _ = this;
    if hr < 0 || env.is_null() {
        fail(format!("WebView2 运行时不可用：{hr:#x}"));
        return 0;
    }
    com_add(env);
    let env5 = com_query(env, IID_ENV5);
    let hwnds = {
        let mut slot = WEB.lock().unwrap_or_else(|e| e.into_inner());
        let Some(web) = slot.as_mut() else {
            com_release(env);
            if !env5.is_null() {
                com_release(env5);
            }
            return 0;
        };
        web.env = env;
        if web.closing {
            return 0;
        }
        web.hwnds.clone()
    };
    if !env5.is_null() {
        let handler = leak(Kind::Exit, IID_EXIT, &EXIT_VTBL as *const VtblPtr as *const c_void, 0);
        let mut token = 0i64;
        let _ = com_call2(env5, ADD_BROWSER_EXIT, handler as *mut c_void, &mut token);
        com_release(env5);
    }
    for hwnd in hwnds {
        create_controller(env, hwnd);
    }
    0
}

unsafe fn create_controller(env: *mut c_void, hwnd: isize) {
    if env.is_null() || hwnd == 0 {
        fail("WebView2 没有父窗口".into());
        return;
    }
    let handler = leak(Kind::Ctrl, IID_CTRL_DONE, &CTRL_VTBL as *const VtblHr as *const c_void, hwnd);
    let vt = *(env as *const *const usize);
    let f: unsafe extern "system" fn(*mut c_void, HWND, *mut c_void) -> i32 =
        std::mem::transmute(*vt.add(CREATE_CONTROLLER));
    let hr = f(
        env,
        HWND(hwnd as *mut c_void),
        handler as *mut c_void,
    );
    if hr < 0 {
        fail(format!("WebView2 控件创建失败：{hr:#x}"));
    }
}

unsafe extern "system" fn on_ctrl(this: *mut Handler, hr: i32, ctrl: *mut c_void) -> i32 {
    let _ = this;
    if hr < 0 || ctrl.is_null() {
        fail(format!("WebView2 控件没有起来：{hr:#x}"));
        return 0;
    }
    com_add(ctrl);
    let carried = unsafe { (*this).hwnd };
    let (url, exercise, hwnd) = {
        let mut slot = WEB.lock().unwrap_or_else(|e| e.into_inner());
        let Some(web) = slot.as_mut() else {
            let must_close = crate::layout::late_controller_must_close(false, false);
            drop(slot);
            if must_close {
                close_one(ctrl);
            }
            return 0;
        };
        let closing = web.closing;
        if crate::layout::late_controller_must_close(true, closing) {
            drop(slot);
            close_one(ctrl);
            return 0;
        }
        let hwnd = crate::layout::parent_for_completion(carried, web.controllers.len(), &web.hwnds);
        web.controllers.push((ctrl, hwnd));
        (web.url.clone(), web.exercise, hwnd)
    };
    if hwnd == 0 {
        fail("WebView2 控件没有父窗口".into());
        return 0;
    }
    put_bounds(ctrl, hwnd);
    put_visible(ctrl, false);
    if exercise {
        let handler = leak(Kind::Key, IID_KEY, &KEY_VTBL as *const VtblPtr as *const c_void, 0);
        let mut token = 0i64;
        let _ = com_call2(ctrl, ADD_KEY, handler as *mut c_void, &mut token);
    }
    let mut view = std::ptr::null_mut();
    if com_call_ptr(ctrl, GET_WEBVIEW, &mut view) < 0 || view.is_null() {
        fail("WebView2 没有页面对象".into());
        return 0;
    }
    let handler = leak(Kind::Nav, IID_NAV, &NAV_VTBL as *const VtblPtr as *const c_void, 0);
    let mut token = 0i64;
    let _ = com_call2(view, ADD_NAV, handler as *mut c_void, &mut token);
    let vt = *(view as *const *const usize);
    let navigate: unsafe extern "system" fn(*mut c_void, *const u16) -> i32 =
        std::mem::transmute(*vt.add(NAVIGATE));
    let hr = navigate(view, url.as_ptr());
    com_release(view);
    if hr < 0 {
        fail(format!("网页导航失败：{hr:#x}"));
    }
    0
}

unsafe extern "system" fn on_nav(this: *mut Handler, _sender: *mut c_void, args: *mut c_void) -> i32 {
    let _ = this;
    let mut success = 0i32;
    if args.is_null() || com_call_out(args, GET_SUCCESS, &mut success) < 0 || success == 0 {
        fail("这一次网页没有打开".into());
        return 0;
    }
    let mut slot = WEB.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(web) = slot.as_mut() {
        web.ok = web.ok.saturating_add(1);
    }
    0
}

unsafe extern "system" fn on_exit(this: *mut Handler, _: *mut c_void, _: *mut c_void) -> i32 {
    let _ = this;
    if let Some(web) = WEB.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        web.exited = true;
    }
    0
}

unsafe extern "system" fn on_key(this: *mut Handler, _: *mut c_void, args: *mut c_void) -> i32 {
    let _ = this;
    if args.is_null() {
        return 0;
    }
    let mut key = 0u32;
    let vt = *(args as *const *const usize);
    let get: unsafe extern "system" fn(*mut c_void, *mut u32) -> i32 =
        std::mem::transmute(*vt.add(GET_VKEY));
    if get(args, &mut key) >= 0 && key == 0x1B {
        ESC.store(true, Ordering::SeqCst);
        let put: unsafe extern "system" fn(*mut c_void, i32) -> i32 =
            std::mem::transmute(*vt.add(PUT_HANDLED));
        let _ = put(args, 1);
    }
    0
}

fn fail(msg: String) {
    if let Some(web) = WEB.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        if web.failed.is_none() {
            web.failed = Some(msg);
        }
    }
}

unsafe fn put_visible(ctrl: *mut c_void, on: bool) {
    let vt = *(ctrl as *const *const usize);
    let f: unsafe extern "system" fn(*mut c_void, i32) -> i32 = std::mem::transmute(*vt.add(PUT_VISIBLE));
    let _ = f(ctrl, i32::from(on));
}

unsafe fn put_parent(ctrl: *mut c_void, hwnd: isize) {
    if hwnd == 0 {
        return;
    }
    let vt = *(ctrl as *const *const usize);
    let f: unsafe extern "system" fn(*mut c_void, HWND) -> i32 = std::mem::transmute(*vt.add(PUT_PARENT));
    let _ = f(ctrl, HWND(hwnd as *mut c_void));
}

unsafe fn put_bounds(ctrl: *mut c_void, hwnd: isize) {
    if hwnd == 0 {
        return;
    }
    let mut rect = RECT::default();
    let _ = GetClientRect(HWND(hwnd as *mut c_void), &mut rect);
    if rect.right <= 0 || rect.bottom <= 0 {
        return;
    }
    let vt = *(ctrl as *const *const usize);
    let f: unsafe extern "system" fn(*mut c_void, RECT) -> i32 = std::mem::transmute(*vt.add(PUT_BOUNDS));
    let _ = f(ctrl, rect);
}

unsafe fn close_one(ctrl: *mut c_void) {
    if ctrl.is_null() {
        return;
    }
    let vt = *(ctrl as *const *const usize);
    let f: unsafe extern "system" fn(*mut c_void) -> i32 = std::mem::transmute(*vt.add(CLOSE));
    let _ = f(ctrl);
    com_release(ctrl);
}

unsafe fn com_add(p: *mut c_void) {
    let vt = *(p as *const *const usize);
    let f: unsafe extern "system" fn(*mut c_void) -> u32 = std::mem::transmute(*vt.add(1));
    f(p);
}

unsafe fn com_release(p: *mut c_void) {
    if p.is_null() {
        return;
    }
    let vt = *(p as *const *const usize);
    let f: unsafe extern "system" fn(*mut c_void) -> u32 = std::mem::transmute(*vt.add(2));
    f(p);
}

unsafe fn com_query(p: *mut c_void, iid: GUID) -> *mut c_void {
    let vt = *(p as *const *const usize);
    let f: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> i32 =
        std::mem::transmute(*vt);
    let mut out = std::ptr::null_mut();
    if f(p, &iid, &mut out) >= 0 {
        out
    } else {
        std::ptr::null_mut()
    }
}

unsafe fn com_call2(p: *mut c_void, index: usize, a: *mut c_void, token: *mut i64) -> i32 {
    let vt = *(p as *const *const usize);
    let f: unsafe extern "system" fn(*mut c_void, *mut c_void, *mut i64) -> i32 =
        std::mem::transmute(*vt.add(index));
    f(p, a, token)
}

unsafe fn com_call_ptr(p: *mut c_void, index: usize, out: *mut *mut c_void) -> i32 {
    let vt = *(p as *const *const usize);
    let f: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> i32 =
        std::mem::transmute(*vt.add(index));
    f(p, out)
}

unsafe fn com_call_out(p: *mut c_void, index: usize, out: *mut i32) -> i32 {
    let vt = *(p as *const *const usize);
    let f: unsafe extern "system" fn(*mut c_void, *mut i32) -> i32 = std::mem::transmute(*vt.add(index));
    f(p, out)
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn wide_path(path: &Path) -> Vec<u16> {
    wide(&path.display().to_string())
}
