//! 显示器电源状态：**通知**，不是轮询。
//!
//! 职责：把 `WM_POWERBROADCAST` / `PBT_POWERSETTINGCHANGE` 里的
//! `GUID_CONSOLE_DISPLAY_STATE` 变成一个可读的三态，供 `Signals::display_off()` 使用。
//!
//! 关键决策与为什么：
//! - 新系统上没有可靠的**轮询** API（`SM_MONITORPOWER` 不可信），但**通知**一直有。
//!   所以这里起一个只跑消息循环的线程 + 一个 message-only window，
//!   注册 `GUID_CONSOLE_DISPLAY_STATE`，把状态写进 `AtomicU8`。
//! - 映射：`off` = 强证据（人确实离开了）；`dimmed` **也按强证据处理**——
//!   屏幕暗到读不了内容，人不太可能还在读。
//! - 通知线程失败（注册不上）时状态恒为 `On`：**宁可不判离席，也不误判**。
//!
//! 契约：`spawn()` 幂等；`state()` 任何线程可读，不阻塞。

use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};

/// 0 = off / 1 = on / 2 = dimmed。
static DISPLAY_STATE: AtomicU8 = AtomicU8::new(1);
static HOOK_OK: AtomicBool = AtomicBool::new(false);
#[cfg_attr(not(windows), allow(dead_code))]
static SPAWNED: AtomicBool = AtomicBool::new(false);

/// 显示器是否熄了（off 或 dimmed）。
pub fn display_off() -> bool {
    matches!(DISPLAY_STATE.load(Ordering::Relaxed), 0 | 2)
}

/// 当前状态的可读名字（selftest 用）。
pub fn state_name() -> &'static str {
    match DISPLAY_STATE.load(Ordering::Relaxed) {
        0 => "off",
        2 => "dimmed",
        _ => "on",
    }
}

/// 通知钩子是否注册成功。
pub fn hook_ok() -> bool {
    HOOK_OK.load(Ordering::Relaxed)
}

#[cfg(windows)]
pub fn spawn() {
    if SPAWNED.swap(true, Ordering::SeqCst) {
        return;
    }
    std::thread::spawn(|| {
        if let Err(e) = run_message_loop() {
            eprintln!("[recoup] 显示器电源通知不可用：{e}（按电源常亮处理）");
        }
    });
}

#[cfg(not(windows))]
pub fn spawn() {}

#[cfg(windows)]
fn run_message_loop() -> windows::core::Result<()> {
    use windows::core::w;
    use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::System::Power::{RegisterPowerSettingNotification, POWERBROADCAST_SETTING};
    use windows::Win32::System::SystemServices::GUID_CONSOLE_DISPLAY_STATE;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, RegisterClassW,
        TranslateMessage, HWND_MESSAGE, MSG, PBT_POWERSETTINGCHANGE, WINDOW_EX_STYLE, WINDOW_STYLE,
        WM_POWERBROADCAST, WNDCLASSW, WS_OVERLAPPED,
    };

    unsafe extern "system" fn wndproc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        if msg == WM_POWERBROADCAST && wparam.0 as u32 == PBT_POWERSETTINGCHANGE {
            let s = &*(lparam.0 as *const POWERBROADCAST_SETTING);
            if s.PowerSetting == GUID_CONSOLE_DISPLAY_STATE && s.DataLength >= 1 {
                DISPLAY_STATE.store(s.Data[0], Ordering::Relaxed);
            }
        }
        unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
    }

    unsafe {
        let hinstance = HINSTANCE::default();
        let class = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            lpszClassName: w!("RecoupPowerNotify"),
            ..Default::default()
        };
        if RegisterClassW(&class) == 0 {
            return Err(windows::core::Error::from_win32());
        }
        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("RecoupPowerNotify"),
            w!("recoup-power"),
            WINDOW_STYLE(WS_OVERLAPPED.0),
            0,
            0,
            0,
            0,
            Some(HWND_MESSAGE),
            None,
            Some(hinstance),
            None,
        )?;
        let _notify = RegisterPowerSettingNotification(
            windows::Win32::Foundation::HANDLE(hwnd.0),
            &GUID_CONSOLE_DISPLAY_STATE,
            windows::Win32::UI::WindowsAndMessaging::DEVICE_NOTIFY_WINDOW_HANDLE,
        )?;
        HOOK_OK.store(true, Ordering::Relaxed);
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    Ok(())
}
