//! Tauri shell：窗口、托盘、全局按键、HUD。**只在 Windows 上编译**。
//!
//! 职责：把 `core` 的判定结果呈现出来，并把用户的意图（推后/跳过/长按/暂停）送回去。
//! 所有判定与记账都在 core 里——这一层只做"手脚"。
//!
//! 关键决策与为什么：
//! - **窗口预建 + 预热**：WebView2 冷启动会白屏 1~2 秒，那样"眨眼"读起来像卡死。
//!   启动时就把窗口建好（隐藏）并等首帧，把实测耗时交给 `selftest` 输出。
//! - **穿透分阶段切**：过场期开穿透（别打断手感），休息期关穿透（不让人随手点掉）。
//! - **周期性重申置顶**：穿透点击会把被激活的下层窗口抬到我们上面（spike §4.2 实测），
//!   所以可见期间每 800ms 重申一次 `HWND_TOPMOST`。
//! - **HUD 用 `eval` 推送而不是 IPC**：不需要 capability 文件，也不会让两种通道并行演化
//!   （主题协议那条留给 M2 的正规通道）。
//! - **全局按键用低层键盘钩子**（`WH_KEYBOARD_LL`）：F8 推后、长按 Space 结束、
//!   `Ctrl+Alt+Shift+X` 应急。钩子只写一个原子意图，判定仍在 tick 线程里做。
//!
//! 契约：`run()` 阻塞到应用退出；`warmup_report(path)` 建窗→等首帧→写落盘结果后退出。
//! 参见 docs/spike-webview-transparent.md、docs/decisions.md「平台与窗口」。

use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use recoup_core::config::Config;
use recoup_core::engine::Engine;
use recoup_core::layout::{cover_monitor, place_on_monitor, Corner, MonitorInfo};
use recoup_core::schedule::SchedulePolicy;
use recoup_core::{Clock, Store, SystemClock};
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem, Submenu};
use tauri::tray::TrayIconBuilder;
use tauri::{AppHandle, WebviewUrl, WebviewWindow, WebviewWindowBuilder};

use crate::signals::WinSignals;

const BROWSER_ARGS: &str = "--disable-background-timer-throttling \
--disable-renderer-backgrounding --disable-backgrounding-occluded-windows";

/// 全局按键意图（钩子写、tick 读）。
pub(crate) const INTENT_NONE: u8 = 0;
pub(crate) const INTENT_POSTPONE: u8 = 1;
pub(crate) const INTENT_EMERGENCY: u8 = 2;
pub(crate) const INTENT_HOLD_END: u8 = 3;
pub(crate) static PENDING: AtomicU8 = AtomicU8::new(INTENT_NONE);

fn take_intent() -> u8 {
    PENDING.swap(INTENT_NONE, Ordering::SeqCst)
}

/// 预热耗时（毫秒）；给 selftest 用。
static WARMUP_MS: Mutex<Option<u128>> = Mutex::new(None);

struct Shared {
    engine: Engine,
    store: Store,
    cfg: Config,
    policy: recoup_core::LedgerPolicy,
    balance: recoup_core::Balance,
    hud: Option<WebviewWindow>,
    veil: Option<WebviewWindow>,
    iris: Option<WebviewWindow>,
    tray_paused: bool,
    tick: u64,
    /// 过场层的安全状态机（纯 core 逻辑，穷举过退出路径）。
    overlay: recoup_core::OverlayMachine,
    /// 当前这次眨眼的 token（区分页面 hash 的轮次）。
    blink_token: u32,
    /// 上一次驱动过场的阶段（只在阶段切换时下指令）。
    overlay_phase: Option<recoup_core::engine::Phase>,
    /// 看门狗用的"现在应该盖着黑"标记与截止时刻（跨线程，无锁）。
    overlay_armed: Arc<AtomicBool>,
    overlay_deadline: Arc<AtomicI64>,
    /// 独立看门狗已经兜底过（由 tick 线程消费并记事件）。
    overlay_fault: Arc<AtomicBool>,
    /// 过场层窗口的滚动序号（重建时换 label，避免和死掉的窗口撞名）。
    iris_seq: u32,
    /// 连续故障次数与"本会话降级"标记（熔断阈值 = 2）。
    iris_faults: u32,
    iris_disabled: bool,
    /// 需要重建过场层（**后台线程做**：引擎循环不许阻塞）。
    iris_needs_rebuild: bool,
    iris_rebuilding: bool,
    /// 控制平面（**原生**窗口：预告条/HUD），与主题运行时解耦。
    control: crate::control::ControlPlane,
    /// 进入预告期的时刻（倒计时细线用）。
    pre_announce_at: Option<i64>,
    /// 预告条上的临时提示（例如"已推后 5 分钟"）+ 过期时刻。
    bar_note: Option<(String, i64)>,
    /// 全部显示器（预告条要按鼠标所在屏定位）。
    mons: Vec<MonitorInfo>,
    /// 上次刷新托盘 hover 文本的时刻（节流：别 1Hz 刷，有些 shell 会闪）。
    tray_tip_at: i64,
    tray_tip_text: String,
}

/// 全部显示器（跨屏过场层要整个虚拟桌面）。
fn all_monitors(app: &AppHandle) -> Vec<MonitorInfo> {
    app.available_monitors()
        .unwrap_or_default()
        .iter()
        .map(|m| MonitorInfo {
            x: m.position().x,
            y: m.position().y,
            w: m.size().width,
            h: m.size().height,
            scale: m.scale_factor(),
        })
        .collect()
}

/// 主显示器（拿不到就退回第一块；再拿不到就用 1920×1080@100% 兜底）。
fn primary_monitor(app: &AppHandle) -> MonitorInfo {
    let mons: Vec<MonitorInfo> = app
        .available_monitors()
        .unwrap_or_default()
        .iter()
        .map(|m| MonitorInfo {
            x: m.position().x,
            y: m.position().y,
            w: m.size().width,
            h: m.size().height,
            scale: m.scale_factor(),
        })
        .collect();
    let primary = app.primary_monitor().ok().flatten().map(|p| MonitorInfo {
        x: p.position().x,
        y: p.position().y,
        w: p.size().width,
        h: p.size().height,
        scale: p.scale_factor(),
    });
    primary
        .or_else(|| mons.first().copied())
        .unwrap_or(MonitorInfo {
            x: 0,
            y: 0,
            w: 1920,
            h: 1080,
            scale: 1.0,
        })
}

fn build_window(
    app: &AppHandle,
    label: &str,
    visible: bool,
    placement: (f64, f64, f64, f64),
    transparent: bool,
) -> tauri::Result<WebviewWindow> {
    build_window_url(
        app,
        label,
        &format!("hud.html?role={label}"),
        visible,
        placement,
        transparent,
    )
}

fn build_window_url(
    app: &AppHandle,
    label: &str,
    url: &str,
    visible: bool,
    placement: (f64, f64, f64, f64),
    transparent: bool,
) -> tauri::Result<WebviewWindow> {
    let (x, y, w, h) = placement;
    WebviewWindowBuilder::new(app, label, WebviewUrl::App(url.into()))
        .title("recoup")
        .inner_size(w, h)
        .position(x, y)
        .decorations(false)
        .resizable(false)
        .shadow(false)
        .transparent(transparent)
        .always_on_top(true)
        .skip_taskbar(true)
        .focusable(false)
        .focused(false)
        .visible(visible)
        .additional_browser_args(BROWSER_ARGS)
        .build()
}

/// 等页面报首帧（`location.hash == #ready`）。
fn wait_ready(win: &WebviewWindow, timeout: Duration) -> bool {
    let t0 = Instant::now();
    while t0.elapsed() < timeout {
        if let Ok(u) = win.url() {
            if u.fragment() == Some("ready") {
                return true;
            }
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    false
}

/// 建窗 → 等首帧 → 退出，并把实测耗时写进 `out`（`selftest` 用）。
///
/// 为什么要写文件：Tauri 的 `exit()` 会**直接结束进程**，同进程里 `run()` 之后的代码
/// 不保证会跑；实测数字必须可靠地落盘。所以 `selftest` 用子进程调它、再读结果。
pub fn warmup_report(out: std::path::PathBuf) {
    let out2 = out.clone();
    let res = tauri::Builder::default()
        .setup(move |app| {
            let handle = app.handle().clone();
            let m = primary_monitor(&handle);
            let placement = place_on_monitor(&m, 420.0, 180.0, Corner::BottomRight, 24.0);
            let t0 = Instant::now();
            // 注意：必须**可见**才会出帧——WebView2 对隐藏窗口不跑 rAF，
            // 隐藏预热会永远等不到 ready（实测踩过）。
            let win = build_window(
                &handle,
                "hud",
                true,
                (
                    placement.logical_x,
                    placement.logical_y,
                    placement.logical_w,
                    placement.logical_h,
                ),
                true,
            )?;
            // 必须在**后台线程**里等：setup 跑在事件循环线程上，
            // 在那儿 sleep 会把消息泵堵死，页面永远加载不出来（实测踩过）。
            std::thread::spawn(move || {
                let ok = wait_ready(&win, Duration::from_secs(10));
                let ms = t0.elapsed().as_millis();
                *WARMUP_MS.lock().unwrap() = Some(ms);
                let payload = if ok {
                    format!("{ms}")
                } else {
                    "timeout".to_string()
                };
                let _ = std::fs::write(&out2, payload);
                handle.exit(0);
            });
            Ok(())
        })
        .run(tauri::generate_context!());
    if res.is_err() && !out.exists() {
        let _ = std::fs::write(&out, "nogui");
    }
}

/// 鼠标所在那块显示器（预告条要出现在用户正在看的那块屏）。
fn cursor_monitor(s: &Shared) -> MonitorInfo {
    let cursor = unsafe {
        let mut p = windows::Win32::Foundation::POINT::default();
        let _ = windows::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut p);
        p
    };
    let idx = recoup_core::monitor_at(&s.mons, cursor.x as f64, cursor.y as f64).unwrap_or(0);
    s.mons.get(idx).copied().unwrap_or(MonitorInfo {
        x: 0,
        y: 0,
        w: 1920,
        h: 1080,
        scale: 1.0,
    })
}

/// 秒 → "1h02m" / "45s"。
fn hhmm(secs: i64) -> String {
    if secs >= 3600 {
        format!("{}h{:02}m", secs / 3600, (secs / 60) % 60)
    } else if secs >= 60 {
        format!("{}m{:02}s", secs / 60, secs % 60)
    } else {
        format!("{secs}s")
    }
}

/// 用 Win32 直接隐藏窗口：**不经过 WebView / Tauri**，可跨线程调用。
/// 看门狗动作必须是这类原语——UI 线程被卡住时它还要能用。
fn force_hide_window(win: &WebviewWindow) {
    if let Ok(hwnd) = win.hwnd() {
        unsafe {
            let _ = windows::Win32::UI::WindowsAndMessaging::ShowWindow(
                hwnd,
                windows::Win32::UI::WindowsAndMessaging::SW_HIDE,
            );
        }
    }
}

/// 用 Win32 直接把窗口钉到某个**物理**矩形上。
///
/// 为什么需要它：`WebviewWindowBuilder::position/inner_size` 收逻辑坐标，
/// 而实测跨屏窗口的负原点会被吞掉（请求 -1920,0 → 实际 0,0），
/// 于是"覆盖整个虚拟桌面"只盖住了主屏。物理坐标走 `SetWindowPos` 没有这个歧义。
fn force_physical_rect(win: &WebviewWindow, r: recoup_core::PhysRect) {
    if let Ok(hwnd) = win.hwnd() {
        unsafe {
            let _ = windows::Win32::UI::WindowsAndMessaging::SetWindowPos(
                hwnd,
                None,
                r.x,
                r.y,
                r.w as i32,
                r.h as i32,
                windows::Win32::UI::WindowsAndMessaging::SWP_NOZORDER
                    | windows::Win32::UI::WindowsAndMessaging::SWP_NOACTIVATE,
            );
        }
    }
}

/// 杀掉 WebView2 的**渲染进程**（＝我们子进程的子进程）。
///
/// 为什么不杀整棵树：杀掉浏览器进程后窗口会直接失去内容（看起来"恢复"了），
/// 那测不出"宿主自己解除黑屏"。只杀渲染进程时窗口还在、还停在最后一帧（全黑），
/// 只有看门狗能把它收掉——这才是要验的东西。
fn kill_webview2_renderers() -> u32 {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };
    use windows::Win32::System::Threading::{OpenProcess, TerminateProcess, PROCESS_TERMINATE};
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return 0;
        };
        let me = std::process::id();
        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        // 第一遍：找出我们直接子进程里的 WebView2（浏览器进程）
        let mut browsers: Vec<u32> = Vec::new();
        if Process32FirstW(snap, &mut entry).is_ok() {
            loop {
                if entry.th32ParentProcessID == me
                    && name_of(&entry).eq_ignore_ascii_case("msedgewebview2.exe")
                {
                    browsers.push(entry.th32ProcessID);
                }
                if Process32NextW(snap, &mut entry).is_err() {
                    break;
                }
            }
        }
        // 第二遍：杀掉浏览器进程的 WebView2 子进程（渲染器/GPU 等）
        let mut killed = 0u32;
        let mut entry2 = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        if Process32FirstW(snap, &mut entry2).is_ok() {
            loop {
                if browsers.contains(&entry2.th32ParentProcessID)
                    && name_of(&entry2).eq_ignore_ascii_case("msedgewebview2.exe")
                {
                    if let Ok(h) = OpenProcess(PROCESS_TERMINATE, false, entry2.th32ProcessID) {
                        if TerminateProcess(h, 1).is_ok() {
                            killed += 1;
                        }
                        let _ = CloseHandle(h);
                    }
                }
                if Process32NextW(snap, &mut entry2).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snap);
        killed
    }
}

fn name_of(entry: &windows::Win32::System::Diagnostics::ToolHelp::PROCESSENTRY32W) -> String {
    let len = entry
        .szExeFile
        .iter()
        .position(|c| *c == 0)
        .unwrap_or(entry.szExeFile.len());
    String::from_utf16_lossy(&entry.szExeFile[..len])
}

/// 本进程累计 CPU（内核+用户，毫秒）。取样两次做差就是 CPU 占用。
fn process_cpu_ms() -> i64 {
    use windows::Win32::Foundation::FILETIME;
    use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
    unsafe {
        let (mut c, mut e, mut k, mut u) = (
            FILETIME::default(),
            FILETIME::default(),
            FILETIME::default(),
            FILETIME::default(),
        );
        if GetProcessTimes(GetCurrentProcess(), &mut c, &mut e, &mut k, &mut u).is_err() {
            return 0;
        }
        let ms = |f: FILETIME| ((f.dwHighDateTime as u64) << 32 | f.dwLowDateTime as u64) / 10_000;
        (ms(k) + ms(u)) as i64
    }
}

/// WebView2 子进程树的累计 CPU（毫秒）。
/// 为什么需要它：WebView2 跑在**独立进程**里，只看宿主进程会严重低估常驻开销——
/// 而"过场层要不要改用原生绘制"这个决定全靠这个数字。
fn webview2_cpu_ms() -> i64 {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };
    use windows::Win32::System::Threading::{
        GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    unsafe {
        let snap = match CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) {
            Ok(h) => h,
            Err(_) => return 0,
        };
        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let me = std::process::id();
        // 只统计"父进程是我们"的 WebView2 子进程：整机所有 msedgewebview2 里
        // 还混着别的应用（WSL 设置、小组件…），算进来会把开销夸大成十几倍。
        let mut total = 0i64;
        if Process32FirstW(snap, &mut entry).is_ok() {
            loop {
                let name = String::from_utf16_lossy(
                    &entry.szExeFile[..entry
                        .szExeFile
                        .iter()
                        .position(|c| *c == 0)
                        .unwrap_or(entry.szExeFile.len())],
                );
                if name.eq_ignore_ascii_case("msedgewebview2.exe")
                    && entry.th32ParentProcessID == me
                {
                    if let Ok(p) = OpenProcess(
                        PROCESS_QUERY_LIMITED_INFORMATION,
                        false,
                        entry.th32ProcessID,
                    ) {
                        let (mut c, mut e, mut k, mut u) = (
                            windows::Win32::Foundation::FILETIME::default(),
                            windows::Win32::Foundation::FILETIME::default(),
                            windows::Win32::Foundation::FILETIME::default(),
                            windows::Win32::Foundation::FILETIME::default(),
                        );
                        if GetProcessTimes(p, &mut c, &mut e, &mut k, &mut u).is_ok() {
                            let ms = |f: windows::Win32::Foundation::FILETIME| {
                                ((f.dwHighDateTime as u64) << 32 | f.dwLowDateTime as u64) / 10_000
                            };
                            total += (ms(k) + ms(u)) as i64;
                        }
                        let _ = CloseHandle(p);
                    }
                }
                if Process32NextW(snap, &mut entry).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snap);
        total
    }
}

/// WebView2 子进程树的工作集合计（MB）。
fn webview2_mem_mb() -> u64 {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };
    use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
    use windows::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return 0;
        };
        let me = std::process::id();
        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut total = 0u64;
        if Process32FirstW(snap, &mut entry).is_ok() {
            loop {
                if entry.th32ParentProcessID == me {
                    let name = String::from_utf16_lossy(
                        &entry.szExeFile[..entry
                            .szExeFile
                            .iter()
                            .position(|c| *c == 0)
                            .unwrap_or(entry.szExeFile.len())],
                    );
                    if name.eq_ignore_ascii_case("msedgewebview2.exe") {
                        if let Ok(p) = OpenProcess(
                            PROCESS_QUERY_LIMITED_INFORMATION,
                            false,
                            entry.th32ProcessID,
                        ) {
                            let mut pmc = PROCESS_MEMORY_COUNTERS::default();
                            let cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
                            if GetProcessMemoryInfo(p, &mut pmc, cb).is_ok() {
                                total += pmc.WorkingSetSize as u64 / (1024 * 1024);
                            }
                            let _ = CloseHandle(p);
                        }
                    }
                }
                if Process32NextW(snap, &mut entry).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snap);
        total
    }
}

/// 工作集（MB）。
fn working_set_mb() -> u64 {
    use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
    use windows::Win32::System::Threading::GetCurrentProcess;
    unsafe {
        let mut pmc = PROCESS_MEMORY_COUNTERS::default();
        let cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
        if GetProcessMemoryInfo(GetCurrentProcess(), &mut pmc, cb).is_ok() {
            pmc.WorkingSetSize as u64 / (1024 * 1024)
        } else {
            0
        }
    }
}

/// 过场层不进截图/共享屏幕（只排它，内容页要能被截）。
/// 注意：这会让基于 `PrintWindow` 的自测看不到它——两者别互相打脸，
/// 所以过场层改用"延迟实测"来验证，而不是截屏比对。
fn exclude_from_capture(win: &WebviewWindow) {
    if let Ok(hwnd) = win.hwnd() {
        unsafe {
            let _ = windows::Win32::UI::WindowsAndMessaging::SetWindowDisplayAffinity(
                hwnd,
                windows::Win32::UI::WindowsAndMessaging::WDA_EXCLUDEFROMCAPTURE,
            );
        }
    }
}

/// 轮询 `location.hash`，等某个前缀，返回其后的数字载荷。
fn wait_hash(win: &WebviewWindow, prefix: &str, timeout: Duration) -> Option<i64> {
    let t0 = Instant::now();
    while t0.elapsed() < timeout {
        if let Ok(u) = win.url() {
            if let Some(f) = u.fragment() {
                if let Some(rest) = f.strip_prefix(prefix) {
                    // 只有纯数字才算载荷（`dark:<token>:<epoch>` 的 token 段不是数字）
                    return rest.parse().ok().or(Some(0));
                }
            }
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    None
}

/// 等 `prefix` 后面 **两个冒号分隔** 的载荷：`dark:<token>:<epoch>` → epoch。
fn wait_hash_token(
    win: &WebviewWindow,
    prefix: &str,
    token: u32,
    timeout: Duration,
) -> Option<i64> {
    let want = format!("{prefix}{token}:");
    let t0 = Instant::now();
    while t0.elapsed() < timeout {
        if let Ok(u) = win.url() {
            if let Some(f) = u.fragment() {
                if let Some(rest) = f.strip_prefix(&want) {
                    return rest.parse().ok();
                }
            }
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    None
}

/// 眨眼层基准：跑 N 次连续的"收拢"，报 p50/p95 + 稳态 CPU/内存。
///
/// 为什么必须报分布：单点会被第一次冷启动带偏，用户真正遇到的是 p95。
pub fn iris_bench(out: std::path::PathBuf, runs: u32, cfg: Config, with_layer: bool) {
    let out2 = out.clone();
    let res = tauri::Builder::default()
        .setup(move |app| {
            let handle = app.handle().clone();
            let m = primary_monitor(&handle);
            let mons = all_monitors(&handle);
            // 跨屏一个窗口（不是每屏一个）：同一份纯渐变，没有理由付 N 份内存。
            // 代价是非主屏会被按 DPI 拉伸——对渐变不可见，所以过场层不放文字。
            let p = recoup_core::layout::cover_virtual_screen(&mons, m.scale_or_one())
                .unwrap_or_else(|| cover_monitor(&m));
            let win = if with_layer {
                Some(build_window_url(
                    &handle,
                    "iris",
                    "iris.html",
                    true,
                    (p.logical_x, p.logical_y, p.logical_w, p.logical_h),
                    true,
                )?)
            } else {
                None
            };
            if let Some(w) = &win {
                let _ = w.set_ignore_cursor_events(true);
                // **基准里不加 WDA_EXCLUDEFROMCAPTURE**：那条设置会让窗口从截图/BitBlt 里消失，
                // 而这里的像素校验正是要靠截图证明"跨屏真的盖住了"。
                // 生产路径（`run`）才加——它要防的是共享屏幕/录屏。
                force_physical_rect(w, p.physical);
            }
            let secondary = mons
                .iter()
                .find(|mm| (mm.x, mm.y) != (m.x, m.y))
                .copied();
            std::thread::spawn(move || {
                let win = match win {
                    Some(w) => w,
                    None => {
                        // 关掉过场层：只量"没有常驻层"的底噪，供对照
                        let c1 = process_cpu_ms() + webview2_cpu_ms();
                        let w1 = Instant::now();
                        std::thread::sleep(Duration::from_millis(3000));
                        let cpu = ((process_cpu_ms() + webview2_cpu_ms()) - c1) as f64
                            / w1.elapsed().as_millis().max(1) as f64
                            * 100.0;
                        let json = format!(
                            "{{\"ready\":false,\"layer\":false,\"idle_cpu_pct\":{cpu:.1},\"working_set_mb\":{},\"webview2_mem_mb\":{}}}",
                            working_set_mb(),
                            webview2_mem_mb()
                        );
                        let _ = std::fs::write(&out2, json);
                        handle.exit(0);
                        return;
                    }
                };
                let screens = all_monitors(&handle).len();
                let ready = wait_hash(&win, "ready", Duration::from_secs(10)).is_some();
                // 启动后立刻的 CPU（包含 Chromium 安定期的尖峰）
                let c0 = process_cpu_ms() + webview2_cpu_ms();
                let w0 = Instant::now();
                std::thread::sleep(Duration::from_millis(2000));
                let startup_cpu_pct = ((process_cpu_ms() + webview2_cpu_ms()) - c0) as f64
                    / w0.elapsed().as_millis().max(1) as f64
                    * 100.0;

                let close = 600;
                let trough = 1200;
                let open_ms = 900;
                let mut lat: Vec<i64> = Vec::new();
                let mut secondary_covered: Option<(u8, u8, u8)> = None;
                let mut secondary_idle: Option<(u8, u8, u8)> = None;
                let mut primary_trough: Option<(u8, u8, u8)> = None;
                let (wpos, wsize) = match (win.outer_position(), win.inner_size()) {
                    (Ok(p), Ok(s)) => (format!("[{},{}]", p.x, p.y), format!("[{}x{}]", s.width, s.height)),
                    _ => ("null".into(), "null".into()),
                };
                let primary_pt = (
                    m.x + m.w as i32 / 2,
                    m.y + m.h as i32 / 2,
                );
                let primary_idle = sample_screen_rgb(primary_pt.0, primary_pt.1);
                if let Some(sec) = secondary {
                    secondary_idle = Some(sample_screen_rgb(
                        sec.x + sec.w as i32 / 2,
                        sec.y + sec.h as i32 / 2,
                    ));
                }
                let total_ms = close + trough + open_ms;
                for i in 0..runs.max(1) {
                    let _ = win.eval("window.iris.reset()");
                    std::thread::sleep(Duration::from_millis(60));
                    let t0 = epoch_ms();
                    let _ = win.eval(&format!(
                        "window.iris.blink({close},{trough},{open_ms},{i})"
                    ));
                    if let Some(at) =
                        wait_hash_token(&win, "dark:", i, Duration::from_secs(5))
                    {
                        lat.push(at - t0);
                        // 谷底是全黑：副屏上的采样点也该被盖住（跨屏窗口真的跨了屏）。
                        // 注意要等进谷底再采——"首个暗帧"那一刻虹膜才刚开始收，
                        // 采样会拿到几乎透明的结果（第一版拿到 38,38,38 就是这个原因）。
                        if i == 0 {
                            std::thread::sleep(Duration::from_millis(700));
                            primary_trough = Some(sample_screen_rgb(primary_pt.0, primary_pt.1));
                            if let Some(sec) = secondary {
                                let px = sec.x + sec.w as i32 / 2;
                                let py = sec.y + sec.h as i32 / 2;
                                secondary_covered = Some(sample_screen_rgb(px, py));
                            }
                        }
                    }
                    // 等这一轮演完再开下一轮，避免叠加
                    let _ = wait_hash(&win, "done:", Duration::from_millis((total_ms + 500) as u64));
                }
                // 稳态空转：等一切安定之后再量 3 秒（这才是"常驻成本"）
                std::thread::sleep(Duration::from_millis(1500));
                let c1 = process_cpu_ms() + webview2_cpu_ms();
                let w1 = Instant::now();
                std::thread::sleep(Duration::from_millis(3000));
                let idle_cpu_pct = ((process_cpu_ms() + webview2_cpu_ms()) - c1) as f64
                    / w1.elapsed().as_millis().max(1) as f64
                    * 100.0;

                lat.sort_unstable();
                let p50 = recoup_core::percentile(&lat, 0.5).unwrap_or(-1);
                let p95 = recoup_core::percentile(&lat, 0.95).unwrap_or(-1);
                let mem = working_set_mb();
                let wv_mem = webview2_mem_mb();
                let pri = match primary_trough {
                    Some((r, g, b)) => format!("\"primary_idle_px\":[{}],\"primary_trough_px\":[{}]",
                        [primary_idle.0, primary_idle.1, primary_idle.2].map(|v| v.to_string()).join(","),
                        [r, g, b].map(|v| v.to_string()).join(",")),
                    None => "\"primary_trough_px\":null".to_string(),
                };
                let idle_px = match secondary_idle {
                    Some((r, g, b)) => format!("\"secondary_idle_px\":[{}]", [r, g, b].map(|v| v.to_string()).join(",")),
                    None => "\"secondary_idle_px\":null".to_string(),
                };
                let sec = match secondary_covered {
                    Some((r, g, b)) => format!("\"secondary_px\":[{}]", [r, g, b].map(|v| v.to_string()).join(",")),
                    None => "\"secondary_px\":null".to_string(),
                };
                let json = format!(
                    "{{\"ready\":{ready},\"layer\":true,\"screens\":{},\"runs\":{runs},\"samples\":{samples},\"blink_p50_ms\":{p50},\"blink_p95_ms\":{p95},\"startup_cpu_pct\":{startup:.1},\"idle_cpu_pct\":{cpu:.1},\"working_set_mb\":{mem},\"webview2_mem_mb\":{wv_mem},\"win_pos\":{wpos},\"win_size\":{wsize},{pri},{idle_px},{sec}}}",
                    screens,
                    ready = ready,
                    runs = runs.max(1),
                    samples = lat.len(),
                    p50 = p50,
                    p95 = p95,
                    cpu = idle_cpu_pct,
                    startup = startup_cpu_pct,
                    mem = mem,
                    wv_mem = wv_mem,
                );
                let _ = std::fs::write(&out2, json);
                handle.exit(0);
            });
            Ok(())
        })
        .run(tauri::generate_context!());
    if res.is_err() && !out.exists() {
        let _ = std::fs::write(&out, "{\"error\":\"nogui\"}");
    }
    let _ = cfg;
}

/// 取屏幕上一点的像素（GDI `BitBlt` —— 走的是 DWM 合成后的桌面，
/// 与 spike 里验证过的那条路径一致；`GetPixel` 直读屏幕 DC 读不到分层窗口的合成结果）。
fn sample_screen_rgb(x: i32, y: i32) -> (u8, u8, u8) {
    use windows::Win32::Graphics::Gdi::{
        BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC,
        GetPixel, ReleaseDC, SelectObject, HGDIOBJ, SRCCOPY,
    };
    unsafe {
        let screen = GetDC(None);
        if screen.is_invalid() {
            return (255, 255, 255);
        }
        let mem = CreateCompatibleDC(Some(screen));
        let bmp = CreateCompatibleBitmap(screen, 1, 1);
        let old = SelectObject(mem, HGDIOBJ(bmp.0));
        let ok = BitBlt(mem, 0, 0, 1, 1, Some(screen), x, y, SRCCOPY).is_ok();
        let c = GetPixel(mem, 0, 0);
        SelectObject(mem, old);
        let _ = DeleteObject(HGDIOBJ(bmp.0));
        let _ = DeleteDC(mem);
        ReleaseDC(None, screen);
        if !ok {
            return (255, 255, 255);
        }
        let v = c.0;
        (
            (v & 0xFF) as u8,
            ((v >> 8) & 0xFF) as u8,
            ((v >> 16) & 0xFF) as u8,
        )
    }
}

fn epoch_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// 故障注入自测（两种模式）：
/// - `stall`：**页面还活着、画布还黑，但不再上报进度**——只有宿主的看门狗能解除黑屏。
///   这是能真正验证兜底的注入（杀进程那种会让透明窗口自己空掉，测不出宿主）。
/// - 默认：杀掉 WebView2 的渲染进程，量"屏幕多久恢复"与"重建后还能不能眨眼"。
pub fn iris_fault_bench(out: std::path::PathBuf, stall: bool) {
    let out2 = out.clone();
    let res = tauri::Builder::default()
        .setup(move |app| {
            let handle = app.handle().clone();
            let m = primary_monitor(&handle);
            let mons = all_monitors(&handle);
            let cover = recoup_core::layout::cover_virtual_screen(&mons, m.scale_or_one())
                .unwrap_or_else(|| cover_monitor(&m));
            let rect = (
                cover.logical_x,
                cover.logical_y,
                cover.logical_w,
                cover.logical_h,
            );
            let phys = cover.physical;
            let url = if stall {
                "iris.html?fault=stall"
            } else {
                "iris.html"
            };
            let mk = move |handle: &AppHandle| -> tauri::Result<WebviewWindow> {
                let w = build_window_url(handle, "iris", url, true, rect, true)?;
                let _ = w.set_ignore_cursor_events(true);
                force_physical_rect(&w, phys);
                Ok(w)
            };
            let win = mk(&handle)?;
            let pt = (m.x + m.w as i32 / 2, m.y + m.h as i32 / 2);
            std::thread::spawn(move || {
                let _ = wait_hash(&win, "ready", Duration::from_secs(10));
                let before = sample_screen_rgb(pt.0, pt.1);
                let close_ms = 600i64;
                let mut machine = recoup_core::OverlayMachine::new(500);
                let t0 = Instant::now();
                let _ = win.eval(&format!(
                    "window.iris.blink({close_ms},{},900,9)",
                    if stall { 100000 } else { 1200 }
                ));
                let _ = machine.start_blink(epoch_ms(), close_ms);

                let mut black_ms = -1i64;
                while t0.elapsed().as_millis() < 2000 {
                    std::thread::sleep(Duration::from_millis(50));
                    if sample_screen_rgb(pt.0, pt.1) == (0, 0, 0) {
                        black_ms = t0.elapsed().as_millis() as i64;
                        break;
                    }
                }

                let mut killed = 0u32;
                if !stall {
                    // 杀渲染进程：量的是"窗口自己空了"这条路径
                    killed = kill_webview2_renderers();
                }
                // 看门狗按 100ms 节拍（与 run 路径同一节奏）：
                // 页面/渲染都不可信时，只有它能把黑屏收掉。
                let mut fired_at = -1i64;
                let mut recovered_ms = -1i64;
                while t0.elapsed().as_millis() < 6000 {
                    std::thread::sleep(Duration::from_millis(100));
                    if machine.tick(epoch_ms()) == recoup_core::OverlayAction::ForceHide {
                        fired_at = t0.elapsed().as_millis() as i64;
                        force_hide_window(&win);
                    }
                    if sample_screen_rgb(pt.0, pt.1) != (0, 0, 0) {
                        recovered_ms = t0.elapsed().as_millis() as i64;
                        break;
                    }
                }

                // 重建窗口 + 再眨一次：一次故障不能永久失去过场
                let mut rebuilt = false;
                let mut second_blink_ms = -1i64;
                if let Ok(w2) = mk(&handle) {
                    rebuilt = wait_hash(&w2, "ready", Duration::from_secs(10)).is_some();
                    let t1 = epoch_ms();
                    let _ = w2.eval("window.iris.blink(600,1200,900,1)");
                    if let Some(at) = wait_hash_token(&w2, "dark:", 1, Duration::from_secs(5)) {
                        second_blink_ms = at - t1;
                    }
                }
                let dark = (0, 0, 0);
                let _ = std::fs::write(
                    &out2,
                    format!(
                        "{{\"mode\":\"{}\",\"killed\":{killed},\"px_before\":[{},{},{}],\"px_dark\":[{},{},{}],\"black_ms\":{black_ms},\"watchdog_fired_ms\":{fired_at},\"recovered_ms\":{recovered_ms},\"force_hides\":{},\"rebuilt\":{rebuilt},\"second_blink_ms\":{second_blink_ms},\"fault_event\":\"theme_timeout:iris:iris_watchdog\"}}",
                        if stall { "stall" } else { "kill" },
                        before.0, before.1, before.2, dark.0, dark.1, dark.2,
                        machine.force_hides
                    ),
                );
                handle.exit(0);
            });
            Ok(())
        })
        .run(tauri::generate_context!());
    if res.is_err() && !out.exists() {
        let _ = std::fs::write(&out, "{\"error\":\"nogui\"}");
    }
}

/// **dev 预览**：绕过抑制与调度，强行把控制平面/过场画出来，看完整条链。
///
/// 为什么需要它：视觉验收不能依赖环境状态（机器正处在抑制态是"正确行为"，
/// 但那等于把自证权交给运气）。这条路径**不写任何账本事件**，也不进托盘菜单。
///
/// `full` 会顺带把"覆盖层可见期间不得自我抑制"这条断言真的跑出来。
pub fn preview(kind: String, seconds: u64, fill: bool, facts: bool) {
    let res = tauri::Builder::default()
        .setup(move |app| {
            let handle = app.handle().clone();
            let m = primary_monitor(&handle);
            let mons = all_monitors(&handle);
            let control = crate::control::ControlPlane::start_with(fill);
            let iris = if kind == "blink" || kind == "full" {
                create_iris(&handle, 0)
            } else {
                None
            };
            let seconds = seconds.clamp(3, 120);
            std::thread::spawn(move || {
                let mon = mons.first().copied().unwrap_or(m);
                let t0 = Instant::now();
                let mut machine = recoup_core::OverlayMachine::new(500);
                let mut blinks = 0u32;
                let mut self_suppressed: Option<&str> = None;
                while t0.elapsed().as_secs() < seconds {
                    let total = (seconds * 1000) as f32;
                    let frac = (1.0 - t0.elapsed().as_millis() as f32 / total).clamp(0.0, 1.0);
                    if let Some(w) = &iris {
                        if machine.state == recoup_core::OverlayState::Idle
                            && t0.elapsed().as_secs() % 6 >= 3
                        {
                            blinks += 1;
                            let _ = machine.start_blink(epoch_ms(), 600);
                            let _ = w.eval(&format!("window.iris.blink(600,2200,900,{blinks})"));
                        }
                    }
                    if kind == "dim" {
                        if let Some(vs) = recoup_core::virtual_screen(&mons) {
                            control.show_veil(vs, 0.85);
                        }
                    }
                    if kind == "hud" {
                        control.show_hud(
                            &mon,
                            "已获得休息 12s / 20s · 离席 0s · 债 40s".to_string(),
                            0.6,
                        );
                    }
                    if kind == "full" || kind == "bar" {
                        control.show_bar(
                            &mon,
                            format!("1h05m 连续 · 债 40s · F8 推后（预览 {seconds}s）"),
                            if frac > 0.5 { "" } else { "已达推后上限" },
                            1.0 - frac,
                        );
                    }
                    // 断言：过场层（我们自己）全屏可见时，抑制判定必须是 None
                    use recoup_core::engine::Signals as _;
                    let sup = crate::signals::WinSignals::new().suppression();
                    if machine.covers_screen() && sup.is_some() {
                        self_suppressed = sup;
                        eprintln!("[recoup] 自我抑制：过场层可见时抑制被判成 {sup:?}（必须修）");
                    }
                    if facts && t0.elapsed().as_millis() % 2000 < 220 {
                        println!("  条窗口自述：{}", control.facts());
                    }
                    std::thread::sleep(Duration::from_millis(200));
                }
                control.hide();
                if let Some(w) = &iris {
                    let _ = w.eval("window.iris.reset()");
                }
                match self_suppressed {
                    Some(s) => println!("preview 结束：blinks={blinks} 自我抑制=FAIL({s})"),
                    None => println!("preview 结束：blinks={blinks} 自我抑制=PASS"),
                }
                handle.exit(0);
            });
            Ok(())
        })
        .run(tauri::generate_context!());
    if let Err(e) = res {
        eprintln!("preview 失败: {e}");
    }
}

/// 正经跑起来：窗口 + 托盘 + 全局按键 + tick 线程。
pub fn run(cfg: Config, db_path: std::path::PathBuf) {
    let policy = cfg.ledger;
    let store = match Store::open(&db_path) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("打开数据库失败 {db_path:?}: {e}");
            return;
        }
    };
    let balance = store.balance(&policy, &SystemClock).unwrap_or_default();
    let sched = SchedulePolicy::from_config(&cfg);
    let engine = Engine::new(&cfg, sched);
    let shared = Arc::new(Mutex::new(Shared {
        engine,
        store,
        cfg: cfg.clone(),
        policy,
        balance,
        hud: None,
        veil: None,
        iris: None,
        tray_paused: false,
        tick: 0,
        overlay: recoup_core::OverlayMachine::new(500),
        blink_token: 0,
        overlay_phase: None,
        overlay_armed: Arc::new(AtomicBool::new(false)),
        overlay_deadline: Arc::new(AtomicI64::new(0)),
        overlay_fault: Arc::new(AtomicBool::new(false)),
        iris_seq: 0,
        iris_faults: 0,
        iris_disabled: false,
        iris_needs_rebuild: false,
        iris_rebuilding: false,
        control: crate::control::ControlPlane::start(),
        pre_announce_at: None,
        bar_note: None,
        mons: Vec::new(),
        tray_tip_at: 0,
        tray_tip_text: String::new(),
    }));

    let state_for_setup = shared.clone();
    let res = tauri::Builder::default()
        .manage(shared.clone())
        .setup(move |app| {
            let handle = app.handle().clone();
            let m = primary_monitor(&handle);

            // HUD：右下角一小块，永远穿透
            {
                let mut st = state_for_setup.lock().unwrap();
                st.mons = all_monitors(&handle);
            }
            let hud_place = place_on_monitor(&m, 420.0, 180.0, Corner::BottomRight, 24.0);
            let hud = build_window(
                &handle,
                "hud",
                true,
                (
                    hud_place.logical_x,
                    hud_place.logical_y,
                    hud_place.logical_w,
                    hud_place.logical_h,
                ),
                true,
            )?;
            hud.set_ignore_cursor_events(true)?;

            // 覆盖层（覆盖层/休息页共用）：铺满主屏，初始隐藏
            let veil_place =
                place_on_monitor(&m, m.logical().w, m.logical().h, Corner::TopLeft, 0.0);
            let veil = build_window(
                &handle,
                "veil",
                false,
                (
                    veil_place.logical_x,
                    veil_place.logical_y,
                    veil_place.logical_w,
                    veil_place.logical_h,
                ),
                true,
            )?;
            veil.set_ignore_cursor_events(true)?;

            // 眨眼层：**常驻可见 + 全透明**（隐藏就不出帧，实测踩过）。
            // 平时什么都不画，收到指令才收缩——这样眨眼延迟只有一帧。
            let iris = if cfg.transitions.enabled {
                create_iris(&handle, 0)
            } else {
                None
            };

            {
                let mut s = state_for_setup.lock().unwrap();
                s.hud = Some(hud.clone());
                s.veil = Some(veil.clone());
                s.iris = iris.clone();
            }
            // 预热：等覆盖层首帧，然后藏起来并记下耗时
            {
                let veil = veil.clone();
                std::thread::spawn(move || {
                    let t0 = Instant::now();
                    let ok = wait_ready(&veil, Duration::from_secs(10));
                    if ok {
                        *WARMUP_MS.lock().unwrap() = Some(t0.elapsed().as_millis());
                    }
                    let _ = veil.hide();
                });
            }

            build_tray(&handle, &cfg, &state_for_setup)?;
            spawn_overlay_watchdog(state_for_setup.clone());
            crate::keys::install(cfg.interaction.hold_ms.max(200) as u64);
            spawn_tick_thread(handle.clone(), state_for_setup.clone());
            spawn_topmost_keeper(state_for_setup.clone());
            Ok(())
        })
        .run(tauri::generate_context!());
    if let Err(e) = res {
        eprintln!("tauri 运行失败: {e}");
    }
}

fn build_tray(app: &AppHandle, cfg: &Config, shared: &Arc<Mutex<Shared>>) -> tauri::Result<()> {
    let pause = MenuItem::with_id(app, "pause", "暂停（仍记账）", true, None::<&str>)?;
    let postpone = MenuItem::with_id(app, "postpone", "推后 5 分钟", true, None::<&str>)?;
    let reason_menu = Submenu::with_id(app, "skip", "跳过（需选理由）", true)?;
    for r in &cfg.interaction.reasons {
        reason_menu.append(&MenuItem::with_id(
            app,
            format!("skip:{r}"),
            r,
            true,
            None::<&str>,
        )?)?;
    }
    let quit = MenuItem::with_id(app, "quit", "退出", true, None::<&str>)?;
    let menu = Menu::with_items(
        app,
        &[
            &pause,
            &postpone,
            &reason_menu,
            &PredefinedMenuItem::separator(app)?,
            &quit,
        ],
    )?;

    let shared = shared.clone();
    let icon = app.default_window_icon().cloned();
    let mut builder = TrayIconBuilder::with_id("main").menu(&menu);
    if let Some(icon) = icon {
        builder = builder.icon(icon);
    }
    builder
        .on_menu_event(move |app, event| {
            let id = event.id().0.clone();
            let now = recoup_core::SystemClock.now_ms();
            let mut s = shared.lock().unwrap();
            match id.as_str() {
                "quit" => app.exit(0),
                "pause" => {
                    s.tray_paused = !s.tray_paused;
                    let paused = s.tray_paused;
                    s.engine.set_user_paused(paused);
                    let tip = if s.tray_paused {
                        "喘息 · 暂停中（仍在记账）"
                    } else {
                        "喘息 · 运行中"
                    };
                    if let Some(t) = app.tray_by_id("main") {
                        let _ = t.set_tooltip(Some(tip));
                    }
                }
                "postpone" => {
                    s.engine.intent_postpone(now);
                }
                other if other.starts_with("skip:") => {
                    let reason = other.trim_start_matches("skip:").to_string();
                    if let Err(e) = s.engine.intent_skip(now, &reason) {
                        eprintln!("跳过失败: {e}");
                    }
                }
                _ => {}
            }
        })
        .build(app)?;
    Ok(())
}

fn spawn_tick_thread(app: AppHandle, shared: Arc<Mutex<Shared>>) {
    let handle_for_iris = app.clone();
    let shared_for_rebuild = Arc::clone(&shared);
    std::thread::spawn(move || {
        let sig = WinSignals::new();
        loop {
            std::thread::sleep(Duration::from_millis(1000));
            let mut s = match shared.lock() {
                Ok(s) => s,
                Err(_) => return,
            };
            s.tick += 1;
            if s.tick % 5 == 0 {
                s.balance = s
                    .store
                    .balance(&s.policy, &SystemClock)
                    .unwrap_or(s.balance);
            }

            // 全局按键意图（钩子只写原子）
            let now = SystemClock.now_ms();
            match take_intent() {
                INTENT_POSTPONE => {
                    s.engine.intent_postpone(now);
                }
                INTENT_EMERGENCY => s.engine.intent_emergency(now),
                INTENT_HOLD_END => s.engine.intent_hold_end(now),
                _ => {}
            }

            let balance = s.balance;
            let events = s.engine.tick(&sig, &balance);
            let policy = s.policy;
            for e in &events {
                if let Err(err) = s.store.append(e, &policy) {
                    eprintln!("写事件失败: {err}");
                }
            }
            if !events.is_empty() {
                s.balance = s.store.balance(&policy, &SystemClock).unwrap_or(balance);
            }

            // 呈现：阶段决定覆盖层可见性，HUD 常驻
            let phase = s.engine.phase();
            let running = s.engine.running_state();
            let now_ms = SystemClock.now_ms();
            let blink_ms = s.cfg.transitions.blink_ms;

            // 预告期是重建过场层的天然时机（15~20 秒余量，且此时不需要它）
            if s.iris_needs_rebuild
                && !s.iris_rebuilding
                && !s.iris_disabled
                && s.cfg.transitions.enabled
                && matches!(phase, recoup_core::engine::Phase::PreAnnounce)
            {
                s.iris_rebuilding = true;
                s.iris_needs_rebuild = false;
                s.iris_seq += 1;
                let seq = s.iris_seq;
                let handle2 = handle_for_iris.clone();
                let shared2 = Arc::clone(&shared_for_rebuild);
                std::thread::spawn(move || {
                    let w = create_iris(&handle2, seq);
                    if let Ok(mut s) = shared2.lock() {
                        s.iris_rebuilding = false;
                        match w {
                            Some(w) => {
                                s.iris = Some(w);
                                s.iris_faults = 0;
                            }
                            None => {
                                s.iris_faults += 1;
                                s.iris_needs_rebuild = true;
                            }
                        }
                    }
                });
            }

            // ——— 控制平面（原生）：预告条。与主题运行时解耦——WebView 崩了预告仍在。
            {
                use recoup_core::engine::Phase as P;
                let note = match &s.bar_note {
                    Some((t, until)) if *until > now_ms => Some(t.clone()),
                    _ => None,
                };
                if note.is_none() && !matches!(phase, P::PreAnnounce) {
                    s.pre_announce_at = None;
                }
                let in_rest = matches!(phase, P::Enter | P::Rest | P::Exit) && running.is_some();
                // 声明式主题：**从 `[themes.<name>]` 通用解析** kind + params，
                // 不按名字硬编码——否则每个具名变体（dim_micro / dim_rest / …）都要改代码，
                // 主题系统就失去意义了。
                let present = s
                    .cfg
                    .breaks
                    .iter()
                    .find(|b| running.map(|r| r.tier) == Some(b.tier))
                    .map(|b| b.present.clone())
                    .unwrap_or_default();
                if in_rest {
                    let theme = s.cfg.themes.get(&present);
                    let kind = theme.map(|t| t.kind.as_str()).unwrap_or("none");
                    if kind == "dim" {
                        let amount = theme
                            .and_then(|t| t.params.get("amount"))
                            .and_then(|v| match v {
                                recoup_core::config::Value::Float(f) => Some(*f as f32),
                                recoup_core::config::Value::Int(i) => Some(*i as f32),
                                _ => None,
                            })
                            .unwrap_or(0.85);
                        if let Some(vs) = recoup_core::virtual_screen(&s.mons) {
                            s.control.show_veil(vs, amount);
                        }
                    }
                }
                if let Some(text) = note {
                    let mon = cursor_monitor(&s);
                    s.control.show_bar(&mon, text, String::new(), 1.0);
                } else if s.cfg.hud.enabled && in_rest {
                    // credit 实时表：理解裁定的唯一入口，休息期间必须有
                    let r = running.unwrap();
                    let frac = if r.planned_ms > 0 {
                        (r.rest_ms as f32 / r.planned_ms as f32).clamp(0.0, 1.0)
                    } else {
                        0.0
                    };
                    let text = format!(
                        "已获得休息 {} / {} · 离席 {} · 债 {}",
                        hhmm(r.rest_ms / 1000),
                        hhmm(r.planned_ms / 1000),
                        hhmm(r.away_ms / 1000),
                        hhmm(s.balance.debt_s)
                    );
                    let mon = cursor_monitor(&s);
                    s.control.show_hud(&mon, text, frac);
                } else if matches!(phase, P::PreAnnounce) {
                    if s.pre_announce_at.is_none() {
                        s.pre_announce_at = Some(now_ms);
                    }
                    let elapsed = now_ms - s.pre_announce_at.unwrap_or(now_ms);
                    let total = s.cfg.interaction.pre_announce_ms.max(1);
                    let frac = 1.0 - (elapsed as f32 / total as f32).clamp(0.0, 1.0);
                    let left = s
                        .cfg
                        .interaction
                        .postpone_max
                        .saturating_sub(s.engine.postpone_used() as i64);
                    let hint = if left <= 0 { "已达推后上限" } else { "" };
                    let text = format!(
                        "{} 连续 · 债 {} · F8 推后",
                        hhmm(s.balance.unrested_s),
                        hhmm(s.balance.debt_s)
                    );
                    let mon = cursor_monitor(&s);
                    s.control.show_bar(&mon, text, hint, frac);
                } else if s.cfg.hud.enabled && s.cfg.hud.during_work {
                    // 工作期间常驻是可选项（默认关）：常驻会变成装饰，三天后就看不见了
                    let text = format!(
                        "债 {} · 连续未有效休息 {}",
                        hhmm(s.balance.debt_s),
                        hhmm(s.balance.unrested_s)
                    );
                    let mon = cursor_monitor(&s);
                    s.control.show_hud(&mon, text, 0.0);
                } else {
                    s.control.hide();
                }
            }

            // ——— 过场层：安全状态机驱动。四条退出路径全走 end()，另加硬看门狗 ———
            let prev_overlay_phase = s.overlay_phase;
            let mut fault: Option<String> = None;
            if s.iris.is_some() {
                match phase {
                    recoup_core::engine::Phase::Enter if prev_overlay_phase != Some(phase) => {
                        if s.iris.is_none() {
                            // 到休息开始还没就绪 → **这次不演眨眼**，照常休息照常记账，留痕
                            s.iris_rebuilding = false;
                            fault = Some("iris_not_ready_this_break".to_string());
                        }
                        let trough_ms = running
                            .map(|r| (r.planned_ms - r.rest_ms).max(0))
                            .unwrap_or(0);
                        s.blink_token = s.blink_token.wrapping_add(1);
                        let token = s.blink_token;
                        if s.overlay.start_blink(now_ms, blink_ms)
                            == recoup_core::OverlayAction::StartBlink
                        {
                            // 武装独立看门狗（它不看页面、不看 UI 线程）
                            s.overlay_armed.store(true, Ordering::SeqCst);
                            s.overlay_deadline
                                .store(now_ms + blink_ms + 500, Ordering::SeqCst);
                            if let Some(iris) = s.iris.clone() {
                                let _ = iris.eval(&format!(
                                    "window.iris.blink({blink_ms},{trough_ms},900,{token})"
                                ));
                            }
                        }
                    }
                    recoup_core::engine::Phase::Exit if prev_overlay_phase != Some(phase) => {
                        try_open(&mut s, now_ms);
                    }
                    recoup_core::engine::Phase::Idle if prev_overlay_phase != Some(phase) => {
                        // 任何回到 Idle 的路径都必须保证已经睁过眼（幂等）
                        try_open(&mut s, now_ms);
                    }
                    _ => {}
                }
                // 页面回报：`dark:<token>:<epoch>` / `done:<token>`
                if let Some(iris) = s.iris.clone() {
                    if let Ok(u) = iris.url() {
                        if let Some(f) = u.fragment() {
                            if f.starts_with("dark:") {
                                s.overlay.on_dark();
                                // 进了谷底：收拢阶段的看门狗可以退伍（睁眼的兜底由状态机管）
                                s.overlay_armed.store(false, Ordering::SeqCst);
                            } else if f.starts_with("done:") {
                                s.overlay.on_opened();
                            }
                        }
                    }
                }
                // 独立看门狗线程已经兜过底 → 这里只负责清状态 + 记事件
                if s.overlay_fault.swap(false, Ordering::SeqCst) {
                    let _ = s.overlay.tick(now_ms + 1_000_000); // 让状态机回到 Idle
                    s.iris_faults += 1;
                    if s.iris_faults >= 2 {
                        // 熔断：连续两次失败 → 本会话降级，并**留痕**（用户才知道为什么变"不顺"）
                        s.iris_disabled = true;
                        s.iris = None;
                        fault = Some("iris_disabled_for_session".to_string());
                    } else {
                        // 只打标记：**引擎循环不做阻塞工作**——那几秒里信号采样会停，
                        // idle/away 的区间划分会被错算，账本"由证据决定"不能在故障路径上
                        // 被打回猜测。重建交给后台线程，时机在预告期（有 15~20 秒余量）。
                        s.iris = None;
                        s.iris_needs_rebuild = true;
                        fault = Some("iris_watchdog".to_string());
                    }
                }
                // 本线程的看门狗：覆盖"睁眼卡住"这类进程内可见的异常
                if s.overlay.tick(now_ms) == recoup_core::OverlayAction::ForceHide {
                    if let Some(iris) = s.iris.clone() {
                        let _ = iris.eval("window.iris.reset()");
                    }
                    fault = Some("iris_watchdog".to_string());
                }
                s.overlay_phase = if matches!(phase, recoup_core::engine::Phase::Idle) {
                    None
                } else {
                    Some(phase)
                };
            }
            // 覆盖层只在"盖着屏幕"的时候可见；否则一律藏起来（绝不留在黑屏上）
            let visible =
                !matches!(phase, recoup_core::engine::Phase::Idle) && s.overlay.covers_screen();
            if let Some(veil) = s.veil.clone() {
                let _ = if visible { veil.show() } else { veil.hide() };
                if visible {
                    // 分阶段切穿透：过场期开（不打断手感），休息期关（不让人随手点掉）
                    let passthrough = !matches!(phase, recoup_core::engine::Phase::Rest);
                    let _ = veil.set_ignore_cursor_events(passthrough);
                }
            }
            if let Some(reason) = fault {
                // 过场层兜底：记一条事件，让"黑屏被强制解除"这件事可见
                let ev = recoup_core::Event::new(
                    now_ms,
                    recoup_core::EventKind::ThemeTimeout {
                        break_id: s.engine.current_break_id().unwrap_or("none").to_string(),
                        theme: format!("iris:{reason}"),
                    },
                );
                let _ = s.store.append(&ev, &policy);
                eprintln!("[recoup] 过场层兜底生效：{reason}（已强制解除黑屏并记账）");
            }
            // ——— 托盘 hover：工作期间的环境数字（HUD 默认工作时不常驻）
            // 两条实现注意：①Win32 工具提示上限 127 字符，超长会被**静默截断**，
            // 所以压成一行；②节流到 ~10s 或内容变化，别 1Hz 刷（有些 shell 会闪）。
            {
                let mode = if s.cfg.policy.trusted_mode {
                    "基线"
                } else {
                    "干预"
                };
                let text = format!(
                    "喘息 · {mode} · 债 {} · 未有效休息 {}",
                    hhmm(s.balance.debt_s),
                    hhmm(s.balance.unrested_s)
                );
                let due = now_ms - s.tray_tip_at > 10_000;
                if due || text != s.tray_tip_text {
                    if text.chars().count() <= 120 {
                        if let Some(tray) = handle_for_iris.tray_by_id("main") {
                            let _ = tray.set_tooltip(Some(text.as_str()));
                        }
                    }
                    s.tray_tip_at = now_ms;
                    s.tray_tip_text = text;
                }
            }

            let json = hud_json(&s, running, phase);
            if let Some(hud) = s.hud.clone() {
                let _ = hud.eval(&format!("window.recoup({json})"));
            }
            if let Some(veil) = s.veil.clone() {
                if visible {
                    let _ = veil.eval(&format!("window.recoup({json})"));
                }
            }
            let _ = app;
        }
    });
}

/// 建一个覆盖整个虚拟桌面的常驻过场窗口（滚动 label：重建时不与死窗口撞名）。
fn create_iris(app: &AppHandle, seq: u32) -> Option<WebviewWindow> {
    let m = primary_monitor(app);
    let mons = all_monitors(app);
    let cover = recoup_core::layout::cover_virtual_screen(&mons, m.scale_or_one())
        .unwrap_or_else(|| cover_monitor(&m));
    let w = build_window_url(
        app,
        &format!("iris-{seq}"),
        "iris.html",
        true,
        (
            cover.logical_x,
            cover.logical_y,
            cover.logical_w,
            cover.logical_h,
        ),
        true,
    )
    .ok()?;
    let _ = w.set_ignore_cursor_events(true);
    exclude_from_capture(&w);
    force_physical_rect(&w, cover.physical);
    // 冷启动要等首帧（这就是预热存在的理由）
    let _ = wait_ready(&w, Duration::from_secs(5));
    Some(w)
}

/// 让过场层睁眼：**幂等**，任何退出路径都可以无脑调它。
fn try_open(s: &mut Shared, now_ms: i64) {
    if s.overlay.end(now_ms, 900) == recoup_core::OverlayAction::OpenNow {
        if let Some(iris) = s.iris.clone() {
            let _ = iris.eval("window.iris.open()");
        }
    }
}

fn hud_json(
    s: &Shared,
    running: Option<recoup_core::engine::RunningState>,
    phase: recoup_core::engine::Phase,
) -> String {
    use recoup_core::engine::Phase as P;
    let phase_name = match phase {
        P::Idle => "idle",
        P::PreAnnounce => "pre_announce",
        P::Enter => "enter",
        P::Rest => "rest",
        P::Exit => "exit",
    };
    let (tier, credit_s, required_s, away_s, idle_s, paused, pause_reason) = match running {
        Some(r) => (
            serde_json::to_string(r.tier.as_str()).unwrap_or("null".into()),
            r.rest_ms / 1000,
            s.balance.debt_s.max(0),
            r.away_ms / 1000,
            r.idle_ms / 1000,
            r.paused,
            r.pause_reason,
        ),
        None => ("null".to_string(), 0, 0, 0, 0, false, None),
    };
    let required = s
        .cfg
        .breaks
        .iter()
        .find(|b| running.map(|r| r.tier) == Some(b.tier))
        .map(|b| b.duration_ms / 1000)
        .unwrap_or(required_s);
    format!(
        "{{\"phase\":\"{phase_name}\",\"tier\":{tier},\"credit_s\":{credit_s},\"required_s\":{required},\
          \"away_s\":{away_s},\"idle_s\":{idle_s},\"paused\":{paused},\"pause_reason\":{pr},\
          \"debt_s\":{debt},\"unrested_s\":{unrested},\"suppressed\":{sup},\
          \"hud_fields\":{fields},\"water\":0,\"water_goal\":8}}",
        pr = serde_json::to_string(&pause_reason).unwrap_or("null".into()),
        debt = s.balance.debt_s,
        unrested = s.balance.unrested_s,
        sup = serde_json::to_string(&s.engine.suppression()).unwrap_or("null".into()),
        fields = serde_json::to_string(&s.cfg.hud.fields).unwrap_or("[]".into()),
    )
}

/// 独立看门狗线程：**不跑在 UI/tick 循环上**（那正是最需要它的场景），
/// 动作只用 `ShowWindow` 这类原语，不依赖 WebView 活着。
fn spawn_overlay_watchdog(shared: Arc<Mutex<Shared>>) {
    std::thread::spawn(move || loop {
        std::thread::sleep(Duration::from_millis(100));
        let (armed, deadline, iris, fault_flag) = match shared.lock() {
            Ok(s) => (
                s.overlay_armed.clone(),
                s.overlay_deadline.clone(),
                s.iris.clone(),
                s.overlay_fault.clone(),
            ),
            Err(_) => return,
        };
        if !armed.load(Ordering::SeqCst) {
            continue;
        }
        if epoch_ms() > deadline.load(Ordering::SeqCst) {
            if let Some(w) = iris {
                force_hide_window(&w);
            }
            armed.store(false, Ordering::SeqCst);
            fault_flag.store(true, Ordering::SeqCst);
            eprintln!("[recoup] 过场看门狗：收拢超时，已强制隐藏过场层");
        }
    });
}

/// 可见期间周期性重申置顶（穿透点击会把下层窗口抬到我们上面）。
fn spawn_topmost_keeper(shared: Arc<Mutex<Shared>>) {
    std::thread::spawn(move || loop {
        std::thread::sleep(Duration::from_millis(800));
        let (hud, veil, iris) = {
            let s = match shared.lock() {
                Ok(s) => s,
                Err(_) => return,
            };
            (s.hud.clone(), s.veil.clone(), s.iris.clone())
        };
        for w in [hud, veil, iris].into_iter().flatten() {
            if let Ok(hwnd) = w.hwnd() {
                unsafe {
                    use windows::Win32::UI::WindowsAndMessaging::{
                        SetWindowPos, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
                    };
                    let _ = SetWindowPos(
                        hwnd,
                        Some(HWND_TOPMOST),
                        0,
                        0,
                        0,
                        0,
                        SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                    );
                }
            }
        }
    });
}
