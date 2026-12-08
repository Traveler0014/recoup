//! 这台 Windows 上的事实：空闲多久、是否锁屏、显示器是否亮着、前台是否全屏。
//! 只采样，不决定人在不在。判定仍由 core 的 `presence_from` 做。

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

pub struct Fact {
    pub idle_ms: i64,
    pub locked: bool,
    pub screen_on: bool,
    #[allow(dead_code)]
    pub screen_known: bool,
    pub fullscreen: bool,
}

static LOCKED: AtomicBool = AtomicBool::new(false);
/// 收到过锁定或解锁通知之后，查询不能再把锁定清掉。
static LOCK_NOTIFIED: AtomicBool = AtomicBool::new(false);
static SCREEN_ON: AtomicBool = AtomicBool::new(true);
static SCREEN_KNOWN: AtomicBool = AtomicBool::new(false);
/// 壳自己的点击写进系统最后输入之后，记下那个 tick。0 且未记下表示还没有。
static OWN_CLICK_TICK: AtomicU32 = AtomicU32::new(0);
static OWN_CLICK_NOTED: AtomicBool = AtomicBool::new(false);

pub fn start() {
    std::thread::spawn(|| {
        if let Err(err) = window_thread() {
            eprintln!("显示器电源通知没挂上，亮屏先当作亮着：{err}");
        }
    });
}

pub fn poll() -> Fact {
    Fact {
        idle_ms: idle_ms(),
        locked: locked_now(),
        screen_on: SCREEN_ON.load(Ordering::Relaxed),
        screen_known: SCREEN_KNOWN.load(Ordering::Relaxed),
        fullscreen: fullscreen(),
    }
}

fn window_thread() -> Result<(), String> {
    use windows::core::w;
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::System::Power::RegisterPowerSettingNotification;
    use windows::Win32::System::RemoteDesktop::{
        WTSRegisterSessionNotification, NOTIFY_FOR_THIS_SESSION,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, RegisterClassW,
        TranslateMessage, DEVICE_NOTIFY_WINDOW_HANDLE, HWND_MESSAGE, MSG, PBT_POWERSETTINGCHANGE,
        WINDOW_EX_STYLE, WM_POWERBROADCAST, WM_WTSSESSION_CHANGE, WNDCLASSW, WS_OVERLAPPED,
        WTS_SESSION_LOCK, WTS_SESSION_UNLOCK,
    };

    unsafe extern "system" fn wndproc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        unsafe {
            if msg == WM_POWERBROADCAST && wparam.0 == PBT_POWERSETTINGCHANGE as usize {
                if let Some(on) = display_on(lparam) {
                    SCREEN_ON.store(on, Ordering::Relaxed);
                    SCREEN_KNOWN.store(true, Ordering::Relaxed);
                }
                return LRESULT(1);
            }
            if msg == WM_WTSSESSION_CHANGE {
                match wparam.0 as u32 {
                    WTS_SESSION_LOCK => {
                        LOCKED.store(true, Ordering::Relaxed);
                        LOCK_NOTIFIED.store(true, Ordering::Relaxed);
                    }
                    WTS_SESSION_UNLOCK => {
                        LOCKED.store(false, Ordering::Relaxed);
                        LOCK_NOTIFIED.store(true, Ordering::Relaxed);
                    }
                    _ => {}
                }
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
    }

    unsafe {
        let instance = GetModuleHandleW(None).map_err(|e| e.to_string())?;
        let class = w!("RecoupShellHost");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: instance.into(),
            lpszClassName: class,
            ..Default::default()
        };
        if RegisterClassW(&wc) == 0 {
            return Err("窗口类注册失败".into());
        }
        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class,
            w!("recoup"),
            WS_OVERLAPPED,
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
        if WTSRegisterSessionNotification(hwnd, NOTIFY_FOR_THIS_SESSION).is_err() {
            eprintln!("锁屏通知没挂上，改为每秒查询会话状态");
        }
        // GUID_CONSOLE_DISPLAY_STATE：0 关，1 开，2 变暗。变暗仍算亮着。
        let guid = windows::core::GUID::from_u128(0x6FE69556_704A_47A0_8F24_C28D936FDA47);
        if RegisterPowerSettingNotification(hwnd.into(), &guid, DEVICE_NOTIFY_WINDOW_HANDLE)
            .is_err()
        {
            return Err("RegisterPowerSettingNotification 失败".into());
        }
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    Ok(())
}

fn display_on(lparam: windows::Win32::Foundation::LPARAM) -> Option<bool> {
    use windows::Win32::System::Power::POWERBROADCAST_SETTING;
    unsafe {
        if lparam.0 == 0 {
            return None;
        }
        let setting = &*(lparam.0 as *const POWERBROADCAST_SETTING);
        if setting.DataLength < 4 {
            return None;
        }
        let state = std::ptr::read_unaligned(setting.Data.as_ptr() as *const u32);
        Some(state != 0)
    }
}

/// 按钮已经点下去。这一下不算回到工作。
pub fn note_own_click() {
    if let Some(tick) = last_input_tick() {
        OWN_CLICK_TICK.store(tick, Ordering::Relaxed);
        OWN_CLICK_NOTED.store(true, Ordering::Relaxed);
    }
}

/// 系统最近一次输入仍是刚才那个点击。
pub fn own_click_is_latest() -> bool {
    if !OWN_CLICK_NOTED.load(Ordering::Relaxed) {
        return false;
    }
    last_input_tick() == Some(OWN_CLICK_TICK.load(Ordering::Relaxed))
}

fn last_input_tick() -> Option<u32> {
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
    unsafe {
        let mut info = LASTINPUTINFO {
            cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32,
            dwTime: 0,
        };
        if !GetLastInputInfo(&mut info).as_bool() {
            return None;
        }
        Some(info.dwTime)
    }
}

fn idle_ms() -> i64 {
    use windows::Win32::System::SystemInformation::GetTickCount;
    let Some(tick) = last_input_tick() else {
        return 0;
    };
    unsafe { GetTickCount().wrapping_sub(tick) as i64 }
}

struct SessionQuery {
    /// `WTSSessionInfoEx` 的锁定标志。未知时为 `None`。
    lock_flag: Option<bool>,
    /// 会话已断开。本机 Win+L 不会走到这里，会话仍是 Active。
    disconnected: bool,
}

fn locked_now() -> bool {
    let session = query_session();
    let locked = if LOCK_NOTIFIED.load(Ordering::Relaxed) {
        LOCKED.load(Ordering::Relaxed)
    } else {
        session.as_ref().and_then(|s| s.lock_flag).unwrap_or(false)
    };
    locked || session.is_some_and(|s| s.disconnected)
}

fn query_session() -> Option<SessionQuery> {
    use windows::Win32::System::RemoteDesktop::{
        ProcessIdToSessionId, WTSDisconnected, WTSFreeMemory, WTSQuerySessionInformationW,
        WTSSessionInfoEx, WTSINFOEXW, WTS_SESSIONSTATE_LOCK, WTS_SESSIONSTATE_UNLOCK,
    };
    unsafe {
        let mut sid = 0u32;
        if ProcessIdToSessionId(std::process::id(), &mut sid).is_err() {
            return None;
        }
        let mut buf = windows::core::PWSTR::null();
        let mut len = 0u32;
        if WTSQuerySessionInformationW(None, sid, WTSSessionInfoEx, &mut buf, &mut len).is_err()
            || buf.is_null()
            || (len as usize) < std::mem::size_of::<WTSINFOEXW>()
        {
            if !buf.is_null() {
                WTSFreeMemory(buf.0 as *mut core::ffi::c_void);
            }
            return None;
        }
        let info = *(buf.0 as *const WTSINFOEXW);
        WTSFreeMemory(buf.0 as *mut core::ffi::c_void);
        if info.Level != 1 {
            return None;
        }
        let level = info.Data.WTSInfoExLevel1;
        // Windows 8 及以后：0 锁定，1 解锁。Windows 7 这两个值是反的，这里不照顾。
        let lock_flag = match level.SessionFlags as u32 {
            WTS_SESSIONSTATE_LOCK => Some(true),
            WTS_SESSIONSTATE_UNLOCK => Some(false),
            _ => None,
        };
        Some(SessionQuery {
            lock_flag,
            disconnected: level.SessionState == WTSDisconnected,
        })
    }
}

fn fullscreen() -> bool {
    use windows::Win32::Foundation::{POINT, RECT};
    use windows::Win32::Graphics::Gdi::{
        ClientToScreen, GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST,
    };
    use windows::Win32::UI::Shell::{
        SHQueryUserNotificationState, QUNS_PRESENTATION_MODE, QUNS_RUNNING_D3D_FULL_SCREEN,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        GetClassNameW, GetClientRect, GetForegroundWindow, GetWindowLongW,
        GetWindowThreadProcessId, IsIconic, IsZoomed, GWL_STYLE, WS_CAPTION,
    };
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.0.is_null() {
            return false;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == std::process::id() {
            return false;
        }
        if IsIconic(hwnd).as_bool() {
            return false;
        }
        let mut buf = [0u16; 64];
        let n = GetClassNameW(hwnd, &mut buf);
        if n > 0 {
            let class = String::from_utf16_lossy(&buf[..n as usize]);
            if matches!(
                class.as_str(),
                "Progman"
                    | "WorkerW"
                    | "Shell_TrayWnd"
                    | "Shell_SecondaryTrayWnd"
                    | "SysListView32"
            ) {
                return false;
            }
        }
        if matches!(
            SHQueryUserNotificationState(),
            Ok(QUNS_PRESENTATION_MODE) | Ok(QUNS_RUNNING_D3D_FULL_SCREEN)
        ) {
            return true;
        }
        let mut client = RECT::default();
        if GetClientRect(hwnd, &mut client).is_err() {
            return false;
        }
        let mut origin = POINT::default();
        if !ClientToScreen(hwnd, &mut origin).as_bool() {
            return false;
        }
        let width = client.right - client.left;
        let height = client.bottom - client.top;
        let mon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !GetMonitorInfoW(mon, &mut mi).as_bool() {
            return false;
        }
        let style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
        crate::fullscreen::is_fullscreen(
            crate::fullscreen::Rect {
                left: origin.x,
                top: origin.y,
                right: origin.x + width,
                bottom: origin.y + height,
            },
            crate::fullscreen::Rect {
                left: mi.rcMonitor.left,
                top: mi.rcMonitor.top,
                right: mi.rcMonitor.right,
                bottom: mi.rcMonitor.bottom,
            },
            IsZoomed(hwnd).as_bool(),
            style & WS_CAPTION.0 != 0,
        )
    }
}
