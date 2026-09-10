//! `recoup selftest`：这台机器上到底哪些信号可用——**事实依据**，不是猜测。
//!
//! 职责：一条命令输出环境 / 配置来源 / DB 可写 / 各信号是否可取 / WebView2 版本 / 每屏 DPI。
//! 出问题时，"到底是我的配置错了、还是这台机器取不到信号"应该一眼可判。
//!
//! 契约：任何一项失败都只打印 `不可用 + 原因`，绝不让整条命令失败。

use crate::signals::WinSignals;
use crate::{config_path, expand_home};
use recoup_core::config::{self, Severity};
use recoup_core::engine::Signals;
use recoup_core::Store;

pub fn run(args: &[String]) {
    let path = config_path(args);
    println!("== 喘息 / Recoup · selftest ==");
    println!("版本      {}", env!("CARGO_PKG_VERSION"));
    println!("目标      {}", std::env::consts::OS);
    println!();

    // ---------- 配置 ----------
    println!("[配置]");
    println!("  路径        {}", path.display());
    let loaded = config::load_file(&path);
    println!("  来源        {}", loaded.origin);
    println!(
        "  字段        {} 个键，{} 错误，{} 警告",
        loaded.effective.len(),
        loaded.errors(),
        loaded.warnings()
    );
    for key in [
        "ledger.base_interval",
        "ledger.debt_cap",
        "ledger.carry_over",
        "ledger.credit_self_initiated",
        "inputs.idle_threshold",
        "inputs.session_gap",
        "policy.trusted_mode",
        "hud.fields",
    ] {
        if let Some(e) = loaded.effective.get(key) {
            println!(
                "  {:<28} {:<22} ({})",
                key,
                e.value.to_toml(),
                e.source.label()
            );
        }
    }
    for d in &loaded.diagnostics {
        let tag = if d.severity == Severity::Error {
            "错误"
        } else {
            "警告"
        };
        println!("  [{tag}] {}", d.render().replace('\n', "\n        "));
    }
    println!();

    // ---------- DB ----------
    println!("[数据]");
    let dir = expand_home(&loaded.config.general.data_dir);
    // 展示给用户的路径统一成 Windows 风格（功能无关，纯粹是别让人看着别扭）
    println!(
        "  data_dir    {}",
        dir.display()
            .to_string()
            .replace('/', "\\")
            .to_string()
            .replace('/', "\\")
    );
    match std::fs::create_dir_all(&dir) {
        Ok(()) => {}
        Err(e) => println!("  建目录      不可用：{e}"),
    }
    let db = dir.join("recoup.sqlite");
    match Store::open(&db) {
        Ok(s) => match s.write_probe() {
            Ok(()) => println!("  写入探测    可用（{}）", db.display()),
            Err(e) => println!("  写入探测    不可用：{e}"),
        },
        Err(e) => println!("  打开库      不可用：{e}"),
    }
    println!();

    // ---------- 信号 ----------
    println!("[信号]");
    let sig = WinSignals::new();
    let idle = sig.idle_s();
    println!("  idle        {} 秒（GetLastInputInfo）", idle);
    println!("  last_input  {} ms", sig.last_input_at_ms());
    println!("  锁屏        {}", yn(sig.session_locked(), ""));
    println!(
        "  锁屏原始值  {}",
        crate::signals::WinSignals::wts_diagnostics()
    );
    println!(
        "  全屏视频    {}",
        yn(sig.fullscreen_video(), "SHQueryUserNotificationState")
    );
    println!(
        "  显示器电源  {}（RegisterPowerSettingNotification / GUID_CONSOLE_DISPLAY_STATE；         通知可用={}）",
        crate::power::state_name(),
        crate::power::hook_ok()
    );
    println!(
        "  抑制态      {}",
        sig.suppression().unwrap_or("正常（不在全屏/演示）")
    );
    println!("  DDC-CI 亮度 未探测（M2 的 dim_method = hardware 再补）");
    println!();
    println!("[强证据可用性]（只有强证据能清零「连续未有效休息」）");
    println!(
        "  锁屏        {}（WTSConnectState；离开就 Win+L 是最便宜的强证据）",
        if wts_readable() {
            "可用"
        } else {
            "不可用"
        }
    );
    println!(
        "  显示器熄灭  {}（off / dimmed 都按强证据处理）",
        if crate::power::hook_ok() {
            "可用"
        } else {
            "不可用（状态恒为 on）"
        }
    );
    println!("  idle        可用（弱证据：屏幕亮着但人没动，只还债、不清连续段）");
    println!();

    // ---------- 渲染环境 ----------
    println!("[渲染]");
    println!(
        "  WebView2    {}",
        webview2_version().unwrap_or_else(|| "未找到".into())
    );
    for m in monitors() {
        println!(
            "  显示器      {}x{} @ ({},{})  DPI {}x{}",
            m.2, m.3, m.0, m.1, m.4, m.5
        );
    }
    #[cfg(windows)]
    {
        println!("  首帧耗时    {}", measure_first_frame());
        println!("  眨眼层(开)  {}", measure_iris(true));
        println!("  眨眼层(关)  {}", measure_iris(false));
        println!("  显示器唤醒  {}", check_power_requests());
    }
    #[cfg(not(windows))]
    println!("  窗口        仅 Windows");
    println!();

    println!("== 结论 ==");
    println!(
        "  配置：{}；数据：{}；离席信号：idle {} / 锁屏 {}",
        if loaded.has_errors() {
            "有问题"
        } else {
            "可用"
        },
        if db.exists() { "可用" } else { "待验证" },
        if idle >= 0 { "可用" } else { "不可用" },
        yn(sig.session_locked(), ""),
    );
}

/// 首帧耗时：**另起一个进程**测（Tauri 的 exit() 会直接结束进程，同进程拿不到结果）。
#[cfg(windows)]
fn measure_first_frame() -> String {
    let out = std::env::temp_dir().join("recoup-warmup.txt");
    let _ = std::fs::remove_file(&out);
    let exe = std::env::current_exe().unwrap_or_default();
    let ok = std::process::Command::new(exe)
        .args(["warmup", "--out"])
        .arg(&out)
        .status()
        .is_ok();
    if !ok {
        return "无法启动测量进程".into();
    }
    match std::fs::read_to_string(&out) {
        Ok(v) if v == "timeout" => "失败：10 秒内没有收到页面首帧信号".into(),
        Ok(v) if v == "nogui" => "失败：没有可用的 GUI 会话（WebView2 起不来）".into(),
        Ok(v) => format!("{v} ms（覆盖层/HUD 预建预热后的热路径数字）"),
        Err(_) => "失败：测量进程没有留下结果".into(),
    }
}

/// warm 层**不许把显示器钉醒**：常驻可见 + 置顶的窗口最坏情况是让机器永不熄屏/休眠。
/// 判据是 `powercfg /requests` 里没有我们（以及没有 `ES_DISPLAY_REQUIRED` 一类请求）。
#[cfg(windows)]
fn check_power_requests() -> String {
    let out = match std::process::Command::new("powercfg")
        .arg("/requests")
        .output()
    {
        Ok(o) => o,
        Err(e) => return format!("无法运行 powercfg：{e}（请手动确认）"),
    };
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    // 外部证据：powercfg（需要管理员；普通终端只会说"需要管理员权限"）
    let mine = text.to_lowercase().contains("recoup");
    let external = if mine {
        "⚠ powercfg 里出现了本进程（会让机器不熄屏，必须修）"
    } else if text.contains("管理员") || text.trim().is_empty() {
        "powercfg 需要管理员权限，外部证据不可得"
    } else {
        "powercfg 干净"
    };
    // 内部证据：我们**从不**调用 SetThreadExecutionState / PowerCreateRequest
    // （全仓 grep 可查），所以按构造不可能持有 ES_DISPLAY_REQUIRED / ES_SYSTEM_REQUIRED。
    format!(
        "{external}；源码层面：未调用 SetThreadExecutionState/PowerCreateRequest（按构造不持有）"
    )
}

/// 眨眼延迟分布 + 常驻层开销（另起子进程跑 10 次）。
#[cfg(windows)]
fn measure_iris(with_layer: bool) -> String {
    let out = std::env::temp_dir().join(if with_layer {
        "recoup-bench-on.json"
    } else {
        "recoup-bench-off.json"
    });
    let _ = std::fs::remove_file(&out);
    let exe = std::env::current_exe().unwrap_or_default();
    let mut cmd = std::process::Command::new(exe);
    cmd.args(["bench", "--runs", "10", "--out"]).arg(&out);
    if !with_layer {
        cmd.args(["--layer", "off"]);
    }
    if cmd.status().is_err() {
        return "无法启动基准进程".into();
    }
    match std::fs::read_to_string(&out) {
        Ok(v) if v.contains("nogui") => "失败：没有可用的 GUI 会话".into(),
        Ok(v) => {
            let g = |k: &str| -> String {
                v.split(&format!("\"{k}\":"))
                    .nth(1)
                    .and_then(|s| s.split([',', '}']).next())
                    .unwrap_or("?")
                    .to_string()
            };
            if !with_layer {
                return format!(
                    "不建常驻层：空闲 CPU {}% · 内存 宿主 {}MB（对照用）",
                    g("idle_cpu_pct"),
                    g("working_set_mb")
                );
            }
            format!(
                "跨屏 {} 块 · p50 {}ms / p95 {}ms（{} 次采样；得到指令→首个绘制帧，不含合成器呈现）\n\
                     稳态空闲 CPU {}% · 内存 宿主 {}MB + WebView2 树 {}MB",
                g("screens"),
                g("blink_p50_ms"),
                g("blink_p95_ms"),
                g("samples"),
                g("idle_cpu_pct"),
                g("working_set_mb"),
                g("webview2_mem_mb")
            )
        }
        Err(_) => "失败：基准进程没有留下结果".into(),
    }
}

/// WTS 会话状态是否读得到（锁屏检测的前提）。
fn wts_readable() -> bool {
    #[cfg(windows)]
    {
        use windows::Win32::System::RemoteDesktop::{
            WTSConnectState, WTSFreeMemory, WTSQuerySessionInformationW, WTS_CURRENT_SESSION,
            WTS_INFO_CLASS,
        };
        unsafe {
            let mut buf = windows::core::PWSTR::null();
            let mut len = 0u32;
            let r = WTSQuerySessionInformationW(
                None,
                WTS_CURRENT_SESSION,
                WTS_INFO_CLASS(WTSConnectState.0),
                &mut buf,
                &mut len,
            );
            let ok = r.is_ok() && !buf.is_null();
            if ok {
                WTSFreeMemory(buf.0 as *mut core::ffi::c_void);
            }
            ok
        }
    }
    #[cfg(not(windows))]
    {
        false
    }
}

fn yn(v: bool, note: &str) -> String {
    if note.is_empty() {
        if v {
            "是".into()
        } else {
            "否".into()
        }
    } else if v {
        format!("是（{note}）")
    } else {
        format!("否（{note}）")
    }
}

#[cfg(windows)]
fn webview2_version() -> Option<String> {
    use windows::core::w;
    use windows::Win32::System::Registry::{RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ};
    const KEY: &str =
        r"SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}";
    let key: Vec<u16> = KEY.encode_utf16().chain(std::iter::once(0)).collect();
    let mut buf = [0u16; 128];
    let mut size = (buf.len() * 2) as u32;
    let rc = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            windows::core::PCWSTR(key.as_ptr()),
            w!("pv"),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr() as *mut core::ffi::c_void),
            Some(&mut size),
        )
    };
    if rc.is_err() {
        return None;
    }
    let n = (size as usize / 2).saturating_sub(1);
    Some(String::from_utf16_lossy(&buf[..n.min(buf.len())]))
}

#[cfg(not(windows))]
fn webview2_version() -> Option<String> {
    None
}

#[cfg(windows)]
fn monitors() -> Vec<(i32, i32, i32, i32, u32, u32)> {
    use windows::core::BOOL;
    use windows::Win32::Foundation::{LPARAM, RECT, TRUE};
    use windows::Win32::Graphics::Gdi::{
        EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO,
    };
    use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};

    unsafe extern "system" fn cb(
        hmon: HMONITOR,
        _hdc: HDC,
        _clip: *mut RECT,
        data: LPARAM,
    ) -> BOOL {
        let out = unsafe { &mut *(data.0 as *mut Vec<(i32, i32, i32, i32, u32, u32)>) };
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if unsafe { GetMonitorInfoW(hmon, &mut mi) }.as_bool() {
            let (mut dx, mut dy) = (0u32, 0u32);
            let _ = unsafe { GetDpiForMonitor(hmon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy) };
            out.push((
                mi.rcMonitor.left,
                mi.rcMonitor.top,
                mi.rcMonitor.right - mi.rcMonitor.left,
                mi.rcMonitor.bottom - mi.rcMonitor.top,
                dx,
                dy,
            ));
        }
        TRUE
    }

    let mut out: Vec<(i32, i32, i32, i32, u32, u32)> = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(cb), LPARAM(&mut out as *mut _ as isize));
    }
    out
}

#[cfg(not(windows))]
fn monitors() -> Vec<(i32, i32, i32, i32, u32, u32)> {
    Vec::new()
}
