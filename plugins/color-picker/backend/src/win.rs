//! Thin Win32 helpers for the color-injection adapters (independent of any
//! specific drawing application): window/process enumeration, foreground
//! activation, keyboard/mouse synthesis and clipboard writes.
//!
//! Everything here is used only after the injection settings explicitly allow
//! it; identification of which software is running is done in `adapters.rs`.

#![allow(unsafe_op_in_unsafe_fn)]

use std::collections::HashMap;
use std::ffi::c_void;

use windows::Win32::Foundation::{CloseHandle, BOOL, HANDLE, HWND, LPARAM};
use windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::System::Ole::CF_UNICODETEXT;
use windows::Win32::System::Threading::{OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_FORMAT, PROCESS_QUERY_LIMITED_INFORMATION};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT, KEYBD_EVENT_FLAGS, KEYEVENTF_KEYUP, KEYEVENTF_UNICODE,
    MOUSEINPUT, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, VIRTUAL_KEY, VK_ESCAPE, VK_MENU, VK_CONTROL, VK_RETURN, VK_SHIFT, VK_TAB,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetClientRect, GetClassNameW, GetForegroundWindow, GetWindowTextLengthW, GetWindowTextW,
    GetWindowThreadProcessId, IsWindow, IsWindowVisible, SetCursorPos, SetForegroundWindow, ShowWindow, SW_RESTORE,
};
use windows::core::PWSTR;
use windows::Win32::Graphics::Gdi::ClientToScreen;

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowInfo {
    pub hwnd: isize,
    pub pid: u32,
    pub exe_name: String,
    pub exe_path: String,
    pub title: String,
    pub class_name: String,
    pub is_foreground: bool,
}

fn wide_to_string(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

fn process_exe(pid: u32) -> String {
    unsafe {
        let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return String::new();
        };
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(h, PROCESS_NAME_FORMAT(0), PWSTR(buf.as_mut_ptr()), &mut len).is_ok();
        let _ = CloseHandle(h);
        if ok && len > 0 {
            String::from_utf16_lossy(&buf[..len as usize])
        } else {
            String::new()
        }
    }
}

fn window_title(hwnd: HWND) -> String {
    unsafe {
        let len = GetWindowTextLengthW(hwnd);
        if len <= 0 {
            return String::new();
        }
        let mut buf = vec![0u16; (len + 1) as usize];
        let n = GetWindowTextW(hwnd, &mut buf);
        wide_to_string(&buf[..n.max(0) as usize])
    }
}

fn window_class(hwnd: HWND) -> String {
    unsafe {
        let mut buf = [0u16; 256];
        let n = GetClassNameW(hwnd, &mut buf);
        wide_to_string(&buf[..n.max(0) as usize])
    }
}

/// Lists top-level visible windows that have a title (the ones a user sees in
/// the taskbar / Alt-Tab). Process image paths are resolved once per PID.
pub fn list_windows() -> Vec<WindowInfo> {
    let mut raw: Vec<(isize, u32, String, String)> = Vec::new();
    unsafe {
        let lparam = LPARAM(&mut raw as *mut _ as isize);
        let _ = EnumWindows(Some(enum_proc), lparam);
    }
    let fg = unsafe { GetForegroundWindow() };
    let fg_raw = fg.0 as isize;
    let mut cache: HashMap<u32, String> = HashMap::new();
    let mut out = Vec::new();
    for (hwnd_raw, pid, title, class_name) in raw {
        if title.trim().is_empty() {
            continue;
        }
        let exe_path = cache.entry(pid).or_insert_with(|| process_exe(pid)).clone();
        let exe_name = exe_path.rsplit(['\\', '/']).next().unwrap_or("").to_string();
        out.push(WindowInfo {
            hwnd: hwnd_raw,
            pid,
            exe_name,
            exe_path,
            title,
            class_name,
            is_foreground: hwnd_raw == fg_raw,
        });
    }
    out
}

unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    if !IsWindowVisible(hwnd).as_bool() {
        return BOOL(1);
    }
    let title = window_title(hwnd);
    if title.trim().is_empty() {
        return BOOL(1);
    }
    let mut pid: u32 = 0;
    GetWindowThreadProcessId(hwnd, Some(&mut pid));
    if pid == 0 {
        return BOOL(1);
    }
    let class_name = window_class(hwnd);
    let vec = &mut *(lparam.0 as *mut Vec<(isize, u32, String, String)>);
    vec.push((hwnd.0 as isize, pid, title, class_name));
    BOOL(1)
}

pub fn foreground_hwnd() -> isize {
    unsafe { GetForegroundWindow().0 as isize }
}

pub fn is_window(hwnd: isize) -> bool {
    unsafe { IsWindow(HWND(hwnd as *mut c_void)).as_bool() }
}

/// Brings `hwnd` to the foreground. Returns whether it is the foreground window afterwards.
pub fn activate_window(hwnd: isize) -> bool {
    unsafe {
        let h = HWND(hwnd as *mut c_void);
        let _ = ShowWindow(h, SW_RESTORE);
        let _ = SetForegroundWindow(h);
    }
    std::thread::sleep(std::time::Duration::from_millis(90));
    foreground_hwnd() == hwnd
}

fn key_vk(name: &str) -> Option<VIRTUAL_KEY> {
    let k = name.trim().to_ascii_lowercase();
    Some(match k.as_str() {
        "ctrl" | "control" => VK_CONTROL,
        "alt" | "menu" => VK_MENU,
        "shift" => VK_SHIFT,
        "enter" | "return" => VK_RETURN,
        "esc" | "escape" => VK_ESCAPE,
        "tab" => VK_TAB,
        _ => return None,
    })
}

fn key_event(vk: VIRTUAL_KEY, up: bool) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: 0,
                dwFlags: if up { KEYEVENTF_KEYUP } else { KEYBD_EVENT_FLAGS(0) },
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

fn send(inputs: &[INPUT]) {
    unsafe {
        let _ = SendInput(inputs, std::mem::size_of::<INPUT>() as i32);
    }
}

/// Sends a key chord such as `["ctrl", "shift", "s"]` (modifiers first, last = main key),
/// supporting Ctrl/Alt/Shift/Enter/Esc/Tab and single characters.
pub fn send_hotkey(keys: &[String]) -> Result<(), String> {
    if keys.is_empty() {
        return Err("热键序列为空".into());
    }
    let mut vks: Vec<VIRTUAL_KEY> = Vec::new();
    for k in keys {
        if let Some(vk) = key_vk(k) {
            vks.push(vk);
        } else {
            let ch = k.chars().next().ok_or_else(|| format!("无法识别的按键：{k}"))?;
            let upper = ch.to_ascii_uppercase();
            if upper.is_ascii_alphanumeric() {
                vks.push(VIRTUAL_KEY(upper as u16));
            } else {
                return Err(format!("不支持的热键按键：{k}（仅支持 Ctrl/Alt/Shift/Enter/Esc/Tab 与字母数字）"));
            }
        }
    }
    let mut down = Vec::new();
    for vk in &vks {
        down.push(key_event(*vk, false));
    }
    send(&down);
    std::thread::sleep(std::time::Duration::from_millis(35));
    let mut up = Vec::new();
    for vk in vks.iter().rev() {
        up.push(key_event(*vk, true));
    }
    send(&up);
    std::thread::sleep(std::time::Duration::from_millis(60));
    Ok(())
}

/// Types literal text using Unicode key events (layout independent).
pub fn send_text(text: &str) -> Result<(), String> {
    if text.len() > 256 {
        return Err("输入文本过长（上限 256 字符）".into());
    }
    for unit in text.encode_utf16() {
        let down = INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VIRTUAL_KEY(0),
                    wScan: unit,
                    dwFlags: KEYEVENTF_UNICODE,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        };
        let up = INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VIRTUAL_KEY(0),
                    wScan: unit,
                    dwFlags: KEYEVENTF_UNICODE | KEYEVENTF_KEYUP,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        };
        send(&[down, up]);
        std::thread::sleep(std::time::Duration::from_millis(12));
    }
    Ok(())
}

/// Left-clicks at client-area pixel coordinates `(x, y)` of `hwnd`.
pub fn click_client(hwnd: isize, x: i32, y: i32) -> Result<(), String> {
    unsafe {
        let h = HWND(hwnd as *mut c_void);
        let mut rc = windows::Win32::Foundation::RECT::default();
        GetClientRect(h, &mut rc).map_err(|e| format!("读取窗口客户区失败：{e}"))?;
        let mut pt = windows::Win32::Foundation::POINT { x, y };
        let _ = ClientToScreen(h, &mut pt);
        let _ = SetCursorPos(pt.x, pt.y);
        std::thread::sleep(std::time::Duration::from_millis(40));
        let mk = |flags| INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT { dx: 0, dy: 0, mouseData: 0, dwFlags: flags, time: 0, dwExtraInfo: 0 },
            },
        };
        send(&[mk(MOUSEEVENTF_LEFTDOWN)]);
        std::thread::sleep(std::time::Duration::from_millis(45));
        send(&[mk(MOUSEEVENTF_LEFTUP)]);
        std::thread::sleep(std::time::Duration::from_millis(60));
        Ok(())
    }
}

/// Writes `text` to the Windows clipboard (CF_UNICODETEXT).
pub fn set_clipboard_text(text: &str) -> Result<(), String> {
    unsafe {
        let mut opened = false;
        for _ in 0..8 {
            if OpenClipboard(HWND(std::ptr::null_mut())).is_ok() {
                opened = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        if !opened {
            return Err("无法打开系统剪贴板（可能被其他程序占用）".into());
        }
        let result = (|| -> Result<(), String> {
            EmptyClipboard().map_err(|e| format!("清空剪贴板失败：{e}"))?;
            let mut wide: Vec<u16> = text.encode_utf16().collect();
            wide.push(0);
            let bytes = wide.len() * std::mem::size_of::<u16>();
            let h = GlobalAlloc(GMEM_MOVEABLE, bytes).map_err(|e| format!("分配剪贴板内存失败：{e}"))?;
            let ptr = GlobalLock(h) as *mut u16;
            if ptr.is_null() {
                return Err("锁定剪贴板内存失败".into());
            }
            std::ptr::copy_nonoverlapping(wide.as_ptr(), ptr, wide.len());
            let _ = GlobalUnlock(h);
            SetClipboardData(CF_UNICODETEXT.0 as u32, HANDLE(h.0))
                .map_err(|e| format!("写入剪贴板失败：{e}"))?;
            Ok(())
        })();
        let _ = CloseClipboard();
        result
    }
}