//! 全局按键：低层键盘钩子（`WH_KEYBOARD_LL`）。**只在 Windows 上编译**。
//!
//! 职责：F8 推后、长按 `Space` 结束、`Ctrl+Alt+Shift+X` 应急。
//!
//! 关键决策与为什么：
//! - 钩子回调必须**立刻返回**（它在系统输入链路上），所以这里只写一个原子意图，
//!   真正的判定/记账留给 tick 线程。
//! - 长按用"按下时刻 → 抬起时刻"的差值判定，而不是定时器：抬早了就是没按够，
//!   这也天然支持"按住了但中间松了一下"。
//! - 钩子装不上（权限/异常）只打印一行，不阻止程序运行——休息仍然会被记录，
//!   只是少了手动入口。
//!
//! 契约：`install(hold_ms)` 幂等；意图通过 `crate::shell::PENDING` 传递。

use std::sync::atomic::{AtomicU64, Ordering};

use crate::shell::{INTENT_EMERGENCY, INTENT_HOLD_END, INTENT_POSTPONE, PENDING};

static HOLD_MS: AtomicU64 = AtomicU64::new(1200);
static SPACE_DOWN_AT: AtomicU64 = AtomicU64::new(0);

pub fn install(hold_ms: u64) {
    HOLD_MS.store(hold_ms, Ordering::SeqCst);
    std::thread::spawn(|| {
        if let Err(e) = run_hook() {
            eprintln!("[recoup] 全局按键不可用：{e}（休息仍会被记录，只是少了手动入口）");
        }
    });
}

fn run_hook() -> windows::core::Result<()> {
    use windows::Win32::UI::WindowsAndMessaging::{
        DispatchMessageW, GetMessageW, SetWindowsHookExW, TranslateMessage, MSG, WH_KEYBOARD_LL,
    };
    unsafe {
        let hook = SetWindowsHookExW(WH_KEYBOARD_LL, Some(hook_proc), None, 0)?;
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        let _ = windows::Win32::UI::WindowsAndMessaging::UnhookWindowsHookEx(hook);
    }
    Ok(())
}

unsafe extern "system" fn hook_proc(
    code: i32,
    wparam: windows::Win32::Foundation::WPARAM,
    lparam: windows::Win32::Foundation::LPARAM,
) -> windows::Win32::Foundation::LRESULT {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        GetAsyncKeyState, VK_CONTROL, VK_MENU, VK_SHIFT, VK_SPACE, VK_X,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        CallNextHookEx, KBDLLHOOKSTRUCT, WM_KEYDOWN, WM_KEYUP, WM_SYSKEYDOWN, WM_SYSKEYUP,
    };
    if code >= 0 {
        let kb = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
        let w = wparam.0 as u32;
        let down = w == WM_KEYDOWN || w == WM_SYSKEYDOWN;
        let up = w == WM_KEYUP || w == WM_SYSKEYUP;
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        match kb.vkCode {
            v if v == VK_SPACE.0 as u32 => {
                if down {
                    if SPACE_DOWN_AT.load(Ordering::SeqCst) == 0 {
                        SPACE_DOWN_AT.store(now, Ordering::SeqCst);
                    }
                } else if up {
                    let t0 = SPACE_DOWN_AT.swap(0, Ordering::SeqCst);
                    if t0 > 0 && now.saturating_sub(t0) >= HOLD_MS.load(Ordering::SeqCst) {
                        PENDING.store(INTENT_HOLD_END, Ordering::SeqCst);
                    }
                }
            }
            v if v == 0x77 => {
                // VK_F8
                if down {
                    PENDING.store(INTENT_POSTPONE, Ordering::SeqCst);
                }
            }
            v if v == VK_X.0 as u32 => {
                let ctrl = unsafe { GetAsyncKeyState(VK_CONTROL.0 as i32) } as u16 & 0x8000 != 0;
                let alt = unsafe { GetAsyncKeyState(VK_MENU.0 as i32) } as u16 & 0x8000 != 0;
                let shift = unsafe { GetAsyncKeyState(VK_SHIFT.0 as i32) } as u16 & 0x8000 != 0;
                if down && ctrl && alt && shift {
                    PENDING.store(INTENT_EMERGENCY, Ordering::SeqCst);
                }
            }
            _ => {}
        }
    }
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}
