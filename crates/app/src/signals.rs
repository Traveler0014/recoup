//! Windows 信号采集：把 Win32 的"事实"翻译成 `core::engine::Signals`。
//!
//! 职责：S4 采集层唯一的平台相关部分。**只回答事实**，不做任何判定
//! （该不该休息、算不算离席全在 `core`）。
//!
//! 关键决策与为什么：
//! - `GetLastInputInfo` 的空闲是"距最后一次输入多久"，不是"用户在不在"——
//!   判定留给 core，这里只给秒数。
//! - 锁屏用 `WTSQuerySessionInformation(WTSConnectState)`：锁屏时控制台会话是
//!   `WTSDisconnected`。这是"人确实离开了"的**强证据**。
//! - 全屏视频用 `SHQueryUserNotificationState`：它在全屏 D3D / 演示模式下会直接
//!   告诉我们，不需要去猜前台进程。
//! - 显示器电源状态目前**没有可靠的轮询 API**（`SM_MONITORPOWER` 在新系统上不可信），
//!   所以 selftest 会诚实报告"未接线"，而不是假装支持。
//!
//! 契约：本模块不 panic；任何信号取不到就返回保守值（宁可不判离席）。

use recoup_core::engine::Signals;

#[cfg(windows)]
mod win {
    use windows::Win32::System::RemoteDesktop::{
        WTSConnectState, WTSFreeMemory, WTSQuerySessionInformationW, WTS_INFO_CLASS,
    };
    use windows::Win32::System::SystemInformation::GetTickCount;
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
    use windows::Win32::UI::Shell::{SHQueryUserNotificationState, QUNS_PRESENTATION_MODE};

    /// 当前空闲毫秒数；取不到返回 0（= 认为用户在）。
    pub fn idle_ms() -> i64 {
        unsafe {
            let mut li = LASTINPUTINFO {
                cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32,
                dwTime: 0,
            };
            if !GetLastInputInfo(&mut li).as_bool() {
                return 0;
            }
            // LASTINPUTINFO.dwTime 是 32 位 tick，必须用 32 位 GetTickCount 并按 u32 回绕相减。
            // 用 GetTickCount64 减 32 位值会在系统运行 49.7 天后算出巨大的空闲值。
            let now = GetTickCount();
            now.wrapping_sub(li.dwTime) as i64
        }
    }

    /// **本进程所在的会话 id**。
    ///
    /// 为什么不用 `WTS_CURRENT_SESSION`（0xFFFFFFFF）或控制台会话 id：
    /// 前者的语义依赖调用上下文，后者在"用户走 RDP、控制台会话被断开"时会给出
    /// `Disconnected` —— 那会让"锁屏"永远判不出来（而它是长休息的唯一强证据之一）。
    /// 用进程自己的会话 id 最没有歧义。
    pub fn session_id() -> u32 {
        use windows::Win32::System::RemoteDesktop::ProcessIdToSessionId;
        unsafe {
            let mut sid = 0u32;
            let pid = std::process::id();
            if ProcessIdToSessionId(pid, &mut sid).is_ok() {
                sid
            } else {
                0
            }
        }
    }

    /// 查询某个会话的 connect state（原始数值）。
    pub fn session_state(session_id: u32) -> Option<i32> {
        unsafe {
            let mut buf = windows::core::PWSTR::null();
            let mut len = 0u32;
            let r = WTSQuerySessionInformationW(
                None,
                session_id,
                WTS_INFO_CLASS(WTSConnectState.0),
                &mut buf,
                &mut len,
            );
            if r.is_err() || buf.is_null() {
                return None;
            }
            let state = *(buf.0 as *const i32);
            WTSFreeMemory(buf.0 as *mut core::ffi::c_void);
            Some(state)
        }
    }

    /// 会话是否锁屏（`WTSDisconnected` = 4 = 锁屏）。
    pub fn session_locked() -> bool {
        session_state(session_id()) == Some(4)
    }

    /// 原始诊断：本进程 pid/session、查询的 session、枚举出来的所有会话。
    /// 这一条是为了"一眼看出在读哪个会话"，而不是只印一个中文结论。
    pub fn wts_diagnostics() -> String {
        use windows::Win32::System::RemoteDesktop::{
            WTSEnumerateSessionsW, WTS_CURRENT_SERVER_HANDLE, WTS_SESSION_INFOW,
        };
        let pid = std::process::id();
        let sid = session_id();
        let state = session_state(sid)
            .map(|v| v.to_string())
            .unwrap_or_else(|| "查询失败".into());
        let mut out = format!(
            "pid={pid} 本进程 session={sid} 该 session 的 ConnectState={state}（4=Disconnected=锁屏）"
        );
        unsafe {
            let mut p: *mut WTS_SESSION_INFOW = std::ptr::null_mut();
            let mut count = 0u32;
            if WTSEnumerateSessionsW(Some(WTS_CURRENT_SERVER_HANDLE), 0, 1, &mut p, &mut count)
                .is_ok()
                && !p.is_null()
            {
                out.push_str("；枚举会话：");
                for i in 0..count as usize {
                    let s = &*p.add(i);
                    let mut len = 0usize;
                    while len < 32 && *s.pWinStationName.0.add(len) != 0 {
                        len += 1;
                    }
                    let name = String::from_utf16_lossy(std::slice::from_raw_parts(
                        s.pWinStationName.0,
                        len,
                    ));
                    out.push_str(&format!(
                        "[id={} state={} name={}] ",
                        s.SessionId, s.State.0, name
                    ));
                }
                windows::Win32::System::RemoteDesktop::WTSFreeMemory(p as *mut core::ffi::c_void);
            }
        }
        out
    }

    /// 前台是否在全屏（视频/游戏/演示）。
    pub fn fullscreen() -> bool {
        suppression_reason().is_some()
    }

    /// 抑制原因（`None` = 正常）。用于留痕与 selftest。
    ///
    /// **先排除我们自己的窗口**：休息覆盖层本身就是跨屏置顶全屏窗口；
    /// 若不排除，第一次休息之后就会永久自我抑制（工具静默变砖）。
    /// QUNS 只作辅助信号。
    pub fn suppression_reason() -> Option<&'static str> {
        use windows::Win32::Foundation::RECT;
        use windows::Win32::Graphics::Gdi::{
            GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST,
        };
        use windows::Win32::UI::WindowsAndMessaging::{
            GetForegroundWindow, GetWindowRect, GetWindowThreadProcessId,
        };
        unsafe {
            let hwnd = GetForegroundWindow();
            if hwnd.0.is_null() {
                return None;
            }
            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            let mut wr = RECT::default();
            let _ = GetWindowRect(hwnd, &mut wr);
            let mon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
            let mut mi = MONITORINFO {
                cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            let _ = GetMonitorInfoW(mon, &mut mi);
            let info = recoup_core::ForegroundInfo {
                pid,
                rect: recoup_core::PhysRect {
                    x: wr.left,
                    y: wr.top,
                    w: (wr.right - wr.left).max(0) as u32,
                    h: (wr.bottom - wr.top).max(0) as u32,
                },
                monitor: recoup_core::PhysRect {
                    x: mi.rcMonitor.left,
                    y: mi.rcMonitor.top,
                    w: (mi.rcMonitor.right - mi.rcMonitor.left).max(0) as u32,
                    h: (mi.rcMonitor.bottom - mi.rcMonitor.top).max(0) as u32,
                },
                // 演示态是辅助信号，但"是不是我们的窗口"优先
                presentation_mode: matches!(
                    SHQueryUserNotificationState(),
                    Ok(QUNS_PRESENTATION_MODE)
                ),
                // 有标题栏 / 最大化 / 最小化 / 桌面壳窗口 → 不是"全屏抑制"。
                // 最大化窗口与 `Progman`/`WorkerW` 的矩形同样盖满显示器，
                // 只看矩形会把"点一下桌面"判成"在全屏看视频"。
                framed: is_framed(hwnd),
            };
            let our_pid = std::process::id();
            if info.pid == our_pid {
                return None;
            }
            recoup_core::is_suppressed(&info, our_pid)
        }
    }

    /// 窗口是不是"有壳的普通窗口"（标题栏、最大化、最小化）或桌面/任务栏。
    ///
    /// 这些窗口的矩形也会盖满显示器，但它们不是"全屏播放/演示"，
    /// 不能用来抑制提醒。
    unsafe fn is_framed(hwnd: windows::Win32::Foundation::HWND) -> bool {
        use windows::Win32::UI::WindowsAndMessaging::{
            GetClassNameW, GetWindowLongW, IsIconic, IsZoomed, GWL_STYLE, WS_CAPTION,
        };
        if IsIconic(hwnd).as_bool() || IsZoomed(hwnd).as_bool() {
            return true;
        }
        let style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
        if style & WS_CAPTION.0 != 0 {
            return true;
        }
        let mut buf = [0u16; 64];
        let n = GetClassNameW(hwnd, &mut buf);
        if n <= 0 {
            return false;
        }
        let class = String::from_utf16_lossy(&buf[..n as usize]);
        matches!(
            class.as_str(),
            "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd" | "SysListView32"
        )
    }
}

/// 生产用的信号源。
pub struct WinSignals;

impl WinSignals {
    pub fn new() -> Self {
        Self
    }
}

impl Default for WinSignals {
    fn default() -> Self {
        Self::new()
    }
}

impl WinSignals {
    /// 锁屏检测的**原始诊断**（selftest 用）：一眼看出在读哪个会话，
    /// 而不是只给一个中文结论——"正在被使用的机器报 Disconnected"必须能自证。
    pub fn wts_diagnostics() -> String {
        #[cfg(windows)]
        {
            win::wts_diagnostics()
        }
        #[cfg(not(windows))]
        {
            "仅 Windows".into()
        }
    }
}

impl Signals for WinSignals {
    fn now_ms(&self) -> i64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0)
    }

    fn idle_s(&self) -> i64 {
        #[cfg(windows)]
        {
            win::idle_ms() / 1000
        }
        #[cfg(not(windows))]
        {
            0
        }
    }

    fn session_locked(&self) -> bool {
        #[cfg(windows)]
        {
            win::session_locked()
        }
        #[cfg(not(windows))]
        {
            false
        }
    }

    fn display_off(&self) -> bool {
        crate::power::display_off()
    }

    fn suppression(&self) -> Option<&'static str> {
        #[cfg(windows)]
        {
            win::suppression_reason()
        }
        #[cfg(not(windows))]
        {
            None
        }
    }

    fn fullscreen_video(&self) -> bool {
        #[cfg(windows)]
        {
            win::fullscreen()
        }
        #[cfg(not(windows))]
        {
            false
        }
    }

    fn last_input_at_ms(&self) -> i64 {
        self.now_ms() - self.idle_s() * 1000
    }
}
