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
//! 参见 docs/explanation/spike-webview-transparent.md、docs/explanation/decisions.md「平台与窗口」。

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use recoup_core::config::Config;
use recoup_core::engine::Engine;
use recoup_core::layout::{cover_monitor, place_on_monitor, Corner, MonitorInfo};
use recoup_core::schedule::SchedulePolicy;
use recoup_core::{Clock, Store, SystemClock};
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem, Submenu};
use tauri::tray::TrayIconBuilder;
use tauri::{AppHandle, Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder};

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
    /// 主显示器（`on_top_all_monitors = false` 时的覆盖范围）。
    primary: MonitorInfo,
    /// 上次刷新托盘 hover 文本的时刻（节流：别 1Hz 刷，有些 shell 会闪）。
    tray_tip_at: i64,
    tray_tip_text: String,
    /// 配置文件路径与上次看到的修改时间（热重载）。
    cfg_path: PathBuf,
    cfg_mtime: Option<SystemTime>,
    /// 上次生效的配置值（只为算“哪些键变了”）。
    effective: BTreeMap<String, recoup_core::config::Effective>,
    /// 进入 enter 阶段的时刻，以及页面报“已全黑”的时刻（生命周期推进用）。
    enter_at_ms: Option<i64>,
    enter_dark_at: Option<i64>,
    /// 退出收尾只做一次。
    shutdown_done: bool,
    /// 今日累计水量（毫升），随 balance 一起刷新。
    water_ml_today: f64,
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

/// 覆盖层要铺哪块区域：`on_top_all_monitors` 决定是整块虚拟桌面还是只铺主屏。
fn cover_for(
    cfg: &Config,
    mons: &[MonitorInfo],
    primary: &MonitorInfo,
) -> recoup_core::layout::Placement {
    if cfg.general.on_top_all_monitors {
        recoup_core::layout::cover_virtual_screen(mons, primary.scale_or_one())
            .unwrap_or_else(|| cover_monitor(primary))
    } else {
        cover_monitor(primary)
    }
}

/// 原生 dim 面要盖的范围（`on_top_all_monitors` 决定）。
fn cover_phys(s: &Shared) -> Option<recoup_core::PhysRect> {
    if s.cfg.general.on_top_all_monitors {
        recoup_core::virtual_screen(&s.mons)
    } else {
        Some(recoup_core::PhysRect {
            x: s.primary.x,
            y: s.primary.y,
            w: s.primary.w,
            h: s.primary.h,
        })
    }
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
            let p = cover_for(&cfg, &mons, &m);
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
                    let _ = win.eval(format!(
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
pub fn iris_fault_bench(out: std::path::PathBuf, stall: bool, cfg: Config) {
    let out2 = out.clone();
    let res = tauri::Builder::default()
        .setup(move |app| {
            let handle = app.handle().clone();
            let m = primary_monitor(&handle);
            let mons = all_monitors(&handle);
            let cover = cover_for(&cfg, &mons, &m);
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
                let mut machine = recoup_core::OverlayMachine::new(cfg.transitions.max_trough_extension_ms);
                let t0 = Instant::now();
                let _ = win.eval(format!(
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
pub fn preview(cfg: Config, kind: String, seconds: u64, fill: bool, facts: bool) {
    let res = tauri::Builder::default()
        .setup(move |app| {
            let handle = app.handle().clone();
            let m = primary_monitor(&handle);
            let mons = all_monitors(&handle);
            let control = crate::control::ControlPlane::start_with(fill);
            let iris = if kind == "blink" || kind == "full" {
                create_iris(&handle, 0, &cfg)
            } else {
                None
            };
            let seconds = seconds.clamp(3, 120);
            std::thread::spawn(move || {
                let mon = mons.first().copied().unwrap_or(m);
                let t0 = Instant::now();
                let mut machine = recoup_core::OverlayMachine::new(
                    cfg.transitions.max_trough_extension_ms.max(0),
                );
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
                            let _ = w.eval(format!("window.iris.blink(600,2200,900,{blinks})"));
                        }
                    }
                    if kind == "dim" {
                        let cover = cover_for(&cfg, &mons, &mon);
                        control.show_veil(cover.physical, 0.85);
                    }
                    if kind == "hud" {
                        control.show_hud(
                            &mon,
                            "已获得休息 12s / 20s · 离席 0s · 债 40s".to_string(),
                            0.6,
                            &cfg.hud.corner,
                            cfg.hud.opacity,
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
pub fn run(cfg: Config, db_path: std::path::PathBuf, cfg_path: std::path::PathBuf) {
    let policy = cfg.ledger;
    let mut store = match Store::open(&db_path) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("打开数据库失败 {db_path:?}: {e}");
            return;
        }
    };
    // 上一次进程如果没正常退出，事件流里会留下"开着"的会话/休息。
    // 不补收尾的话，账本会把关机的那段时间整段记成工作。
    close_dangling(&mut store, &policy);
    let balance = store.balance(&policy, &SystemClock).unwrap_or_default();
    let sched = SchedulePolicy::from_config(&cfg);
    let mut engine = Engine::new(&cfg, sched);
    engine.set_run_token(SystemClock.now_ms());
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
        overlay: recoup_core::OverlayMachine::new(cfg.transitions.max_trough_extension_ms),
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
        primary: MonitorInfo {
            x: 0,
            y: 0,
            w: 1920,
            h: 1080,
            scale: 1.0,
        },
        tray_tip_at: 0,
        tray_tip_text: String::new(),
        cfg_mtime: std::fs::metadata(&cfg_path).and_then(|m| m.modified()).ok(),
        effective: recoup_core::config::load_file(&cfg_path).effective,
        cfg_path,
        enter_at_ms: None,
        enter_dark_at: None,
        shutdown_done: false,
        water_ml_today: 0.0,
    }));

    {
        let mut g = shared.lock().unwrap();
        refresh_adapt(&mut g);
    }
    let state_for_setup = shared.clone();
    let res = tauri::Builder::default()
        .manage(shared.clone())
        .setup(move |app| {
            let handle = app.handle().clone();
            let m = primary_monitor(&handle);

            {
                let mut st = state_for_setup.lock().unwrap();
                st.mons = all_monitors(&handle);
                st.primary = m;
            }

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
            // 在后台线程里建：`wait_ready` 会等页面首帧，放在 setup 里会阻塞消息泵
            // （warmup_report 已经踩过同一个坑）。第一次休息前有 30 分钟余量。
            {
                let mut s = state_for_setup.lock().unwrap();
                // HUD 由原生控制平面绘制；不再建第二个 WebView HUD，
                // 避免两块文字叠在同一个角落，也省一个渲染进程。
                s.hud = None;
                s.veil = Some(veil.clone());
                s.iris = None;
            }
            if cfg.transitions.enabled {
                let h = handle.clone();
                let sh = state_for_setup.clone();
                let cfg2 = cfg.clone();
                std::thread::spawn(move || {
                    let w = create_iris(&h, 0, &cfg2);
                    if let Ok(mut s) = sh.lock() {
                        s.iris = w;
                    }
                });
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
            crate::keys::install(
                cfg.interaction.hold_ms.max(200) as u64,
                &cfg.interaction.hold_key,
                &cfg.interaction.postpone_key,
                &cfg.interaction.emergency,
            );
            spawn_tick_thread(handle.clone(), state_for_setup.clone());
            spawn_topmost_keeper(state_for_setup.clone());
            Ok(())
        })
        .build(tauri::generate_context!());
    match res {
        Ok(app) => app.run(|app, event| {
            if matches!(
                event,
                tauri::RunEvent::ExitRequested { .. } | tauri::RunEvent::Exit
            ) {
                settle_on_exit(app);
            }
        }),
        Err(e) => eprintln!("tauri 运行失败: {e}"),
    }
}

/// 启动时把上一次进程留下的半截会话/休息收尾（`Ctrl+C`、任务管理器、蓝屏）。
fn close_dangling(store: &mut Store, policy: &recoup_core::LedgerPolicy) {
    let Ok(events) = store.events() else {
        return;
    };
    for ev in recoup_core::recover::close_dangling(&events) {
        if let Err(e) = store.append(&ev, policy) {
            eprintln!("补写收尾事件失败: {e}");
        }
    }
}

/// 退出前把进行中的休息与会话写成事件。`Ctrl+C` 直接杀进程时不保证执行。
fn settle_on_exit(app: &AppHandle) {
    let Some(state) = app.try_state::<Arc<Mutex<Shared>>>() else {
        return;
    };
    let Ok(mut s) = state.lock() else { return };
    if s.shutdown_done {
        return;
    }
    s.shutdown_done = true;
    let now = SystemClock.now_ms();
    s.engine.shutdown(now);
    let events = s.engine.drain();
    let policy = s.policy;
    for e in &events {
        let _ = s.store.append(e, &policy);
    }
}

fn build_tray(app: &AppHandle, cfg: &Config, shared: &Arc<Mutex<Shared>>) -> tauri::Result<()> {
    let pause = MenuItem::with_id(app, "pause", "暂停（仍记账）", true, None::<&str>)?;
    let postpone_label = format!(
        "推后 {}",
        recoup_core::config::format_duration(cfg.interaction.postpone_duration_ms)
    );
    let postpone = MenuItem::with_id(app, "postpone", postpone_label, true, None::<&str>)?;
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
            if id == "quit" {
                // 先退出再让回调去锁：避免在持锁时同步触发 ExitRequested 造成死锁。
                app.exit(0);
                return;
            }
            let mut s = shared.lock().unwrap();
            match id.as_str() {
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

/// 本地日起点（毫秒）。
fn day_start_ms(now_ms: i64, utc_offset_min: i32) -> i64 {
    const DAY: i64 = 24 * 60 * 60 * 1000;
    let off = i64::from(utc_offset_min) * 60 * 1000;
    ((now_ms + off).div_euclid(DAY)) * DAY - off
}

/// 按最近 24 小时的跳过率重算阈值缩放。只降不升；`on_high_skip = "hold"` 时不降。
fn refresh_adapt(s: &mut Shared) {
    if !s.cfg.policy.adapt {
        return;
    }
    let mut sched = SchedulePolicy::from_config(&s.cfg);
    if s.cfg.policy.on_high_skip == "shorten" {
        if let Ok(events) = s.store.events() {
            let r = recoup_core::policy::adapt(
                &events,
                &recoup_core::policy::AdaptPolicy::default(),
                SystemClock.now_ms(),
            );
            sched.threshold_scale = r.scale;
        }
    }
    s.engine.set_schedule(sched);
}

/// 配置热重载：文件变了就重新加载；有错误保留旧配置。
fn reload_config(s: &mut Shared) {
    let mtime = std::fs::metadata(&s.cfg_path)
        .and_then(|m| m.modified())
        .ok();
    if mtime == s.cfg_mtime {
        return;
    }
    s.cfg_mtime = mtime;
    let loaded = recoup_core::config::load_file(&s.cfg_path);
    if loaded.has_errors() {
        eprintln!("[recoup] 配置文件有错误，保留旧配置（recoup config check 查看位置）");
        return;
    }
    let changes: Vec<recoup_core::event::ConfigChange> = loaded
        .effective
        .iter()
        .filter_map(|(k, new)| {
            let old = s.effective.get(k)?;
            (old.value != new.value).then(|| recoup_core::event::ConfigChange {
                key: k.clone(),
                old_value: old.value.to_toml(),
                new_value: new.value.to_toml(),
            })
        })
        .collect();
    s.effective = loaded.effective;
    if changes.is_empty() {
        return;
    }
    let cfg = loaded.config.clone();
    s.cfg = cfg.clone();
    s.policy = cfg.ledger;
    s.engine.apply_config(&cfg);
    s.engine.set_schedule(SchedulePolicy::from_config(&cfg));
    let n = changes.len();
    let ev = recoup_core::Event::new(
        SystemClock.now_ms(),
        recoup_core::EventKind::ConfigReloaded { changes },
    );
    let policy = s.policy;
    let _ = s.store.append(&ev, &policy);
    if s.cfg.policy.trusted_mode {
        // 切到信任模式时立刻睁眼，不把已经压下去的画面留在屏幕上。
        try_open(s, SystemClock.now_ms());
    }
    eprintln!("[recoup] 配置已热更新：{n} 个键");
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
                let now = SystemClock.now_ms();
                let start = day_start_ms(now, s.policy.utc_offset_min);
                s.water_ml_today = s.store.water_ml_since(start).unwrap_or(s.water_ml_today);
            }
            // 自适应：每 5 分钟按最近 24 小时的跳过率重算一次（只降不升）。
            if s.tick % 300 == 0 {
                refresh_adapt(&mut s);
            }
            // 热重载：每 20 秒看一次文件修改时间。有错就保留旧配置，不让运行中的会话变砖。
            if s.tick % 20 == 0 {
                reload_config(&mut s);
            }

            // 全局按键意图（钩子只写原子）。
            // 每个被接受的动作都要在屏幕上留一句：静默接受等于没有反馈，
            // 用户会以为键没生效，然后一直按。
            let now = SystemClock.now_ms();
            match take_intent() {
                INTENT_POSTPONE => {
                    if s.engine.intent_postpone(now) {
                        let dur = recoup_core::config::format_duration(
                            s.cfg.interaction.postpone_duration_ms,
                        );
                        s.bar_note = Some((format!("已推后 {dur}"), now + 3_000));
                    } else if s.engine.in_break() {
                        s.bar_note = Some(("推后次数已用完，这次得休息".into(), now + 3_000));
                    }
                }
                INTENT_EMERGENCY => {
                    if s.engine.in_break() {
                        s.engine.intent_emergency(now);
                        s.bar_note = Some(("应急出口：这次记为系统跳过".into(), now + 3_000));
                    }
                }
                INTENT_HOLD_END => {
                    use recoup_core::engine::Phase as P;
                    let before = s.engine.phase();
                    s.engine.intent_hold_end(now);
                    let after = s.engine.phase();
                    s.bar_note = if after != before {
                        // 达标前长按 = 记为跳过；达标后长按 = 正常收尾。
                        let what = if s.engine.in_break() {
                            "进入收尾"
                        } else {
                            "记为跳过"
                        };
                        Some((format!("长按结束：{what}"), now + 3_000))
                    } else {
                        match after {
                            // 预告期还没开始计时，长按没有意义——说清楚现在能按什么。
                            P::PreAnnounce => Some((
                                format!(
                                    "预告期：{} 推后 · {} 应急",
                                    s.cfg.interaction.postpone_key, s.cfg.interaction.emergency
                                ),
                                now + 3_000,
                            )),
                            _ => None,
                        }
                    };
                }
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
            let mut phase = s.engine.phase();
            let mut running = s.engine.running_state();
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
                let cfg2 = s.cfg.clone();
                std::thread::spawn(move || {
                    let w = create_iris(&handle2, seq, &cfg2);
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
                if in_rest && !s.cfg.policy.trusted_mode {
                    let theme = s.cfg.themes.get(&present);
                    // 内置 `dim` 不需要写 `[themes.dim]`：按层取 0.25 / 0.85。
                    let (kind, default_amount) = match theme {
                        Some(t) => (t.kind.as_str(), 0.85),
                        None if present == "dim" => (
                            "dim",
                            if running.map(|r| r.tier) == Some(recoup_core::Tier::Micro) {
                                0.25
                            } else {
                                0.85
                            },
                        ),
                        None => ("none", 0.0),
                    };
                    if kind == "dim" {
                        let amount = theme
                            .and_then(|t| t.params.get("amount"))
                            .and_then(|v| match v {
                                recoup_core::config::Value::Float(f) => Some(*f as f32),
                                recoup_core::config::Value::Int(i) => Some(*i as f32),
                                _ => None,
                            })
                            .unwrap_or(default_amount);
                        if let Some(cover) = cover_phys(&s) {
                            s.control.show_veil(cover, amount);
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
                    // 信用按证据算，和结算时同一套公式（`credit_for`）。
                    // 不能显示"计时器走了多久"：人在键鼠前时计时器会停或为空，
                    // 而"已获得休息 90/90"让人以为自己休息过了，实际信用是 0。
                    let tier_policy = *s.policy.tiers.get(r.tier);
                    let credit = recoup_core::credit_for(
                        &tier_policy,
                        recoup_core::RestFacts {
                            outcome: recoup_core::Outcome::Done,
                            actual_s: r.rest_ms / 1000,
                            away_s: r.away_ms / 1000,
                            idle_s: r.idle_ms / 1000,
                            confidence: if r.away_ms > 0 {
                                recoup_core::Confidence::High
                            } else {
                                recoup_core::Confidence::Medium
                            },
                        },
                        &s.policy,
                    );
                    let f = &s.cfg.hud.fields;
                    let mut parts = Vec::new();
                    if f.iter().any(|x| x == "credit") {
                        parts.push(format!(
                            "已计入 {} / 需 {}",
                            hhmm(credit),
                            hhmm(tier_policy.min_credit_s.max(r.planned_ms / 1000))
                        ));
                    }
                    if r.paused {
                        parts.push("在键鼠前，不计入".to_string());
                    }
                    if f.iter().any(|x| x == "away") {
                        parts.push(format!("离席 {}", hhmm(r.away_ms / 1000)));
                    }
                    if f.iter().any(|x| x == "debt") {
                        parts.push(format!("债 {}", hhmm(s.balance.debt_s)));
                    }
                    if f.iter().any(|x| x == "water") {
                        let goal = s
                            .cfg
                            .breaks
                            .iter()
                            .find(|b| Some(b.tier) == running.map(|r| r.tier))
                            .and_then(|b| b.hydrate)
                            .map(|(_, g)| g)
                            .unwrap_or(8);
                        let cups = (s.water_ml_today / 250.0).floor() as i64;
                        parts.push(format!("喝水 {cups}/{goal}"));
                    }
                    let text = if parts.is_empty() {
                        format!("已计入 {}", hhmm(credit))
                    } else {
                        parts.join(" · ")
                    };
                    let mon = cursor_monitor(&s);
                    s.control
                        .show_hud(&mon, text, frac, &s.cfg.hud.corner, s.cfg.hud.opacity);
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
                    let hint = if left <= 0 {
                        format!("已达推后上限 · {} 应急", s.cfg.interaction.emergency)
                    } else {
                        format!(
                            "{} 推后 · {:.0}s 后开始",
                            s.cfg.interaction.postpone_key,
                            (total - elapsed).max(0) as f64 / 1000.0
                        )
                    };
                    let text = format!(
                        "{} 连续 · 债 {}",
                        hhmm(s.balance.unrested_s),
                        hhmm(s.balance.debt_s)
                    );
                    let mon = cursor_monitor(&s);
                    s.control.show_bar(&mon, text, hint, frac);
                } else if s.cfg.hud.enabled && s.cfg.hud.during_work {
                    // 工作期间常驻是可选项（默认关）：常驻会变成装饰，三天后就看不见了
                    let f = &s.cfg.hud.fields;
                    let mut parts = Vec::new();
                    if f.iter().any(|x| x == "debt") {
                        parts.push(format!("债 {}", hhmm(s.balance.debt_s)));
                    }
                    if f.iter().any(|x| x == "unrested") {
                        parts.push(format!("连续未有效休息 {}", hhmm(s.balance.unrested_s)));
                    }
                    if f.iter().any(|x| x == "water") {
                        let cups = (s.water_ml_today / 250.0).floor() as i64;
                        parts.push(format!("喝水 {cups}/8"));
                    }
                    let text = if parts.is_empty() {
                        format!("债 {}", hhmm(s.balance.debt_s))
                    } else {
                        parts.join(" · ")
                    };
                    let mon = cursor_monitor(&s);
                    s.control
                        .show_hud(&mon, text, 0.0, &s.cfg.hud.corner, s.cfg.hud.opacity);
                } else {
                    s.control.hide();
                }
            }

            // ——— 过场层：状态机负责“不把屏幕留在黑屏”；生命周期由时钟兜底 ———
            let prev_overlay_phase = s.overlay_phase;
            let mut fault: Option<String> = None;

            let tier_cfg = |s: &Shared, r: Option<recoup_core::engine::RunningState>| {
                s.cfg
                    .breaks
                    .iter()
                    .find(|b| r.map(|x| x.tier) == Some(b.tier))
                    .cloned()
            };

            // 页面回报：`dark:<token>:<epoch>` / `done:<token>`
            if let Some(iris) = s.iris.clone() {
                if let Ok(u) = iris.url() {
                    if let Some(f) = u.fragment() {
                        if f.starts_with("dark:") {
                            let trough = running
                                .map(|r| (r.planned_ms - r.rest_ms).max(0))
                                .unwrap_or(0);
                            let extra = s.cfg.transitions.max_trough_extension_ms;
                            s.overlay.on_dark(now_ms, trough, extra);
                            s.overlay_armed.store(false, Ordering::SeqCst);
                            s.enter_dark_at = Some(now_ms);
                        } else if f.starts_with("done:") {
                            s.overlay.on_opened();
                        }
                    }
                }
            }

            match phase {
                recoup_core::engine::Phase::Enter if prev_overlay_phase != Some(phase) => {
                    s.enter_at_ms = Some(now_ms);
                    s.enter_dark_at = None;
                    let no_transition = s.cfg.policy.trusted_mode
                        || tier_cfg(&s, running)
                            .map(|b| b.transition_in == "none")
                            .unwrap_or(true)
                        || s.iris.is_none();
                    if !no_transition {
                        s.blink_token = s.blink_token.wrapping_add(1);
                        let token = s.blink_token;
                        if s.overlay.start_blink(now_ms, blink_ms)
                            == recoup_core::OverlayAction::StartBlink
                        {
                            s.overlay_armed.store(true, Ordering::SeqCst);
                            s.overlay_deadline.store(
                                now_ms + blink_ms + s.cfg.transitions.max_trough_extension_ms + 500,
                                Ordering::SeqCst,
                            );
                            if let Some(iris) = s.iris.clone() {
                                // `hold()` 让画面停在谷底，直到宿主调 `open()`。
                                // 不 hold 的话页面会按自己的时间线提前睁眼，与结算时钟打架。
                                let _ = iris.eval(format!(
                                    "window.iris.blink({blink_ms},0,900,{token});window.iris.hold()"
                                ));
                            }
                        }
                    }
                }
                recoup_core::engine::Phase::Exit if prev_overlay_phase != Some(phase) => {
                    try_open(&mut s, now_ms);
                }
                recoup_core::engine::Phase::Idle if prev_overlay_phase != Some(phase) => {
                    // 任何回到 Idle 的路径都必须保证已经睁过眼（幂等）
                    try_open(&mut s, now_ms);
                    s.enter_at_ms = None;
                    s.enter_dark_at = None;
                }
                _ => {}
            }

            // 独立看门狗线程已经兜过底 → 这里只负责清状态 + 记事件
            if s.overlay_fault.swap(false, Ordering::SeqCst) {
                let _ = s.overlay.tick(now_ms + 1_000_000); // 让状态机回到 Idle
                s.iris_faults += 1;
                if s.iris_faults >= 2 {
                    // 熔断：连续两次失败 → 本会话降级，并留痕
                    s.iris_disabled = true;
                    s.iris = None;
                    fault = Some("iris_disabled_for_session".to_string());
                } else {
                    // 重建交给后台线程（引擎循环不许阻塞）
                    s.iris = None;
                    s.iris_needs_rebuild = true;
                    fault = Some("iris_watchdog".to_string());
                }
            }
            // 本线程的看门狗：覆盖“睁眼卡住”这类进程内可见的异常
            if s.overlay.tick(now_ms) == recoup_core::OverlayAction::ForceHide {
                if let Some(iris) = s.iris.clone() {
                    let _ = iris.eval("window.iris.reset()");
                }
                fault = Some("iris_watchdog".to_string());
            }

            // ——— 生命周期推进：不依赖页面/主题也能走完 Enter → Rest → Exit → Idle ———
            if s.engine.phase() == recoup_core::engine::Phase::Enter {
                let no_transition = s.cfg.policy.trusted_mode
                    || tier_cfg(&s, running)
                        .map(|b| b.transition_in == "none")
                        .unwrap_or(true)
                    || s.iris.is_none();
                // `dark` 是首个暗帧，收拢还没走完。等收拢结束再进 Rest，
                // 保证「过场不计入休息时长」。
                let dark_done = s
                    .enter_dark_at
                    .map(|t| now_ms - t >= blink_ms)
                    .unwrap_or(false);
                let overtime = s
                    .enter_at_ms
                    .map(|t| {
                        now_ms - t >= blink_ms + s.cfg.transitions.max_trough_extension_ms + 200
                    })
                    .unwrap_or(false);
                if no_transition || dark_done || overtime {
                    if overtime && s.enter_dark_at.is_none() {
                        fault = Some("iris_enter_timeout".to_string());
                    }
                    s.engine.notify_enter_done(now_ms);
                }
            }
            if s.engine.phase() == recoup_core::engine::Phase::Exit {
                let no_transition = s.cfg.policy.trusted_mode
                    || tier_cfg(&s, running)
                        .map(|b| b.transition_out == "none")
                        .unwrap_or(true)
                    || s.iris.is_none();
                let opened = matches!(s.overlay.state, recoup_core::OverlayState::Idle);
                if no_transition || opened {
                    s.engine.notify_exit_done(now_ms);
                }
            }

            // notify 可能刚改过阶段：重新取一次给呈现用
            phase = s.engine.phase();
            running = s.engine.running_state();
            s.overlay_phase = if matches!(phase, recoup_core::engine::Phase::Idle) {
                None
            } else {
                Some(phase)
            };

            // 覆盖层只在“会遮挡且不在信任模式”时可见；否则一律藏起来。
            let present = s
                .cfg
                .breaks
                .iter()
                .find(|b| running.map(|r| r.tier) == Some(b.tier))
                .map(|b| b.present.clone())
                .unwrap_or_default();
            let present_kind = s
                .cfg
                .themes
                .get(&present)
                .map(|t| t.kind.as_str())
                .unwrap_or(if present == "dim" { "dim" } else { "none" });
            let blocking = !s.cfg.policy.trusted_mode;
            let in_rest = matches!(
                phase,
                recoup_core::engine::Phase::Enter
                    | recoup_core::engine::Phase::Rest
                    | recoup_core::engine::Phase::Exit
            );
            let use_native_dim = blocking && in_rest && present_kind == "dim";
            let has_content = !present.is_empty() && present != "none";
            let visible = blocking
                && has_content
                && !use_native_dim
                && (in_rest || s.overlay.covers_screen());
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
            let hud_active = s.cfg.hud.enabled
                && (s.cfg.hud.during_work || !matches!(phase, recoup_core::engine::Phase::Idle));
            if let Some(hud) = s.hud.clone() {
                if hud_active {
                    let _ = hud.eval(format!("window.recoup({json})"));
                } else {
                    let _ = hud.eval("window.recoupHidden()");
                }
            }
            if let Some(veil) = s.veil.clone() {
                if visible {
                    let _ = veil.eval(format!("window.recoup({json})"));
                }
            }
            let _ = app;
        }
    });
}

/// 建一个覆盖整个虚拟桌面的常驻过场窗口（滚动 label：重建时不与死窗口撞名）。
fn create_iris(app: &AppHandle, seq: u32, cfg: &Config) -> Option<WebviewWindow> {
    let m = primary_monitor(app);
    let mons = all_monitors(app);
    let cover = cover_for(cfg, &mons, &m);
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
    // 冷启动要等首帧（这就是预热存在的理由）。
    // 超时由 `general.theme_ready_timeout` 决定；超时也不丢弃窗口：
    // 第一次眨眼会降级为无过场，但后续仍可用。
    let timeout = Duration::from_millis(cfg.general.theme_ready_timeout_ms.max(200) as u64);
    let _ = wait_ready(&w, timeout);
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
    // `credit_s` 是**按证据算出的信用**，与结算同一个公式；不是计时器读数。
    let credit_s = match running {
        Some(r) => {
            let tier_policy = *s.policy.tiers.get(r.tier);
            recoup_core::credit_for(
                &tier_policy,
                recoup_core::RestFacts {
                    outcome: recoup_core::Outcome::Done,
                    actual_s: r.rest_ms / 1000,
                    away_s: r.away_ms / 1000,
                    idle_s: r.idle_ms / 1000,
                    confidence: if r.away_ms > 0 {
                        recoup_core::Confidence::High
                    } else {
                        recoup_core::Confidence::Medium
                    },
                },
                &s.policy,
            )
        }
        None => 0,
    };
    let (tier, required_s, away_s, idle_s, paused, pause_reason) = match running {
        Some(r) => (
            serde_json::to_string(r.tier.as_str()).unwrap_or("null".into()),
            s.balance.debt_s.max(0),
            r.away_ms / 1000,
            r.idle_ms / 1000,
            r.paused,
            r.pause_reason,
        ),
        None => ("null".to_string(), 0, 0, 0, false, None),
    };
    let brk = s
        .cfg
        .breaks
        .iter()
        .find(|b| running.map(|r| r.tier) == Some(b.tier));
    let required = brk.map(|b| b.duration_ms / 1000).unwrap_or(required_s);
    let water_goal = brk
        .and_then(|b| b.hydrate)
        .map(|(_, goal)| goal)
        .unwrap_or(8);
    let water = (s.water_ml_today / 250.0).floor() as i64;
    format!(
        "{{\"phase\":\"{phase_name}\",\"tier\":{tier},\"credit_s\":{credit_s},\"required_s\":{required},\
          \"away_s\":{away_s},\"idle_s\":{idle_s},\"paused\":{paused},\"pause_reason\":{pr},\
          \"debt_s\":{debt},\"unrested_s\":{unrested},\"suppressed\":{sup},\
          \"hud_fields\":{fields},\"water\":{water},\"water_goal\":{water_goal}}}",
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
