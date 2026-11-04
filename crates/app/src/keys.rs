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

use std::sync::atomic::{AtomicU32, AtomicU64, AtomicU8, Ordering};

use crate::shell::{INTENT_EMERGENCY, INTENT_HOLD_END, INTENT_POSTPONE, PENDING};

static HOLD_MS: AtomicU64 = AtomicU64::new(1200);
static HOLD_DOWN_AT: AtomicU64 = AtomicU64::new(0);
/// 虚拟键码（未配置时用默认值）。
static HOLD_VK: AtomicU32 = AtomicU32::new(0x20); // Space
static POSTPONE_VK: AtomicU32 = AtomicU32::new(0x77); // F8
static EMERGENCY_VK: AtomicU32 = AtomicU32::new(0x58); // X
/// 修饰键掩码：1 = Ctrl，2 = Alt，4 = Shift。
static EMERGENCY_MODS: AtomicU8 = AtomicU8::new(1 | 2 | 4);

/// 把 `"F8"` / `"Space"` / `"X"` 解析成虚拟键码。解析失败返回 `None`。
fn parse_key(s: &str) -> Option<u32> {
    let up = s.trim().to_ascii_uppercase();
    if up.is_empty() {
        return None;
    }
    let named = match up.as_str() {
        "SPACE" => Some(0x20),
        "TAB" => Some(0x09),
        "ENTER" | "RETURN" => Some(0x0D),
        "ESC" | "ESCAPE" => Some(0x1B),
        "BACKSPACE" => Some(0x08),
        _ => None,
    };
    if named.is_some() {
        return named;
    }
    if let Some(n) = up.strip_prefix('F') {
        if let Ok(v) = n.parse::<u32>() {
            if (1..=24).contains(&v) {
                return Some(0x70 + v - 1);
            }
        }
    }
    let mut chars = up.chars();
    let c = chars.next()?;
    if chars.next().is_some() {
        return None;
    }
    if c.is_ascii_alphanumeric() {
        Some(c as u32)
    } else {
        None
    }
}

/// 解析 `"Ctrl+Alt+Shift+X"`：返回 (键码, 修饰键掩码)。
fn parse_combo(s: &str) -> Option<(u32, u8)> {
    let mut mods = 0u8;
    let parts: Vec<&str> = s
        .split('+')
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .collect();
    let (last, rest) = parts.split_last()?;
    for m in rest {
        match m.to_ascii_uppercase().as_str() {
            "CTRL" | "CONTROL" => mods |= 1,
            "ALT" => mods |= 2,
            "SHIFT" => mods |= 4,
            "WIN" | "META" => {}
            _ => return None,
        }
    }
    Some((parse_key(last)?, mods))
}

pub fn install(hold_ms: u64, hold_key: &str, postpone_key: &str, emergency: &str) {
    HOLD_MS.store(hold_ms, Ordering::SeqCst);
    if let Some(vk) = parse_key(hold_key) {
        HOLD_VK.store(vk, Ordering::SeqCst);
    } else {
        eprintln!("[recoup] hold_dismiss.key = {hold_key:?} 无法解析，用 Space");
    }
    if let Some(vk) = parse_key(postpone_key) {
        POSTPONE_VK.store(vk, Ordering::SeqCst);
    } else {
        eprintln!("[recoup] postpone.key = {postpone_key:?} 无法解析，用 F8");
    }
    if let Some((vk, mods)) = parse_combo(emergency) {
        EMERGENCY_VK.store(vk, Ordering::SeqCst);
        EMERGENCY_MODS.store(mods, Ordering::SeqCst);
    } else {
        eprintln!("[recoup] emergency = {emergency:?} 无法解析，用 Ctrl+Alt+Shift+X");
    }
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
        GetAsyncKeyState, VK_CONTROL, VK_MENU, VK_SHIFT,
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
        let vk = kb.vkCode;
        if vk == HOLD_VK.load(Ordering::SeqCst) {
            if down {
                if HOLD_DOWN_AT.load(Ordering::SeqCst) == 0 {
                    HOLD_DOWN_AT.store(now, Ordering::SeqCst);
                }
            } else if up {
                let t0 = HOLD_DOWN_AT.swap(0, Ordering::SeqCst);
                if t0 > 0 && now.saturating_sub(t0) >= HOLD_MS.load(Ordering::SeqCst) {
                    PENDING.store(INTENT_HOLD_END, Ordering::SeqCst);
                }
            }
        } else if vk == POSTPONE_VK.load(Ordering::SeqCst) {
            if down {
                PENDING.store(INTENT_POSTPONE, Ordering::SeqCst);
            }
        } else if vk == EMERGENCY_VK.load(Ordering::SeqCst) {
            let ctrl = unsafe { GetAsyncKeyState(VK_CONTROL.0 as i32) } as u16 & 0x8000 != 0;
            let alt = unsafe { GetAsyncKeyState(VK_MENU.0 as i32) } as u16 & 0x8000 != 0;
            let shift = unsafe { GetAsyncKeyState(VK_SHIFT.0 as i32) } as u16 & 0x8000 != 0;
            let mask = EMERGENCY_MODS.load(Ordering::SeqCst);
            let ok = (mask & 1 == 0 || ctrl) && (mask & 2 == 0 || alt) && (mask & 4 == 0 || shift);
            if down && ok {
                PENDING.store(INTENT_EMERGENCY, Ordering::SeqCst);
            }
        }
    }
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}
