// 自动保存 Win32 辅助：前台窗口/进程枚举、快捷键解析与 SendInput 发送。

use std::time::Duration;

use super::SaveTarget;

use windows::core::PWSTR;
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_FORMAT, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYBD_EVENT_FLAGS, KEYEVENTF_KEYUP, VIRTUAL_KEY,
};
use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId};

#[derive(Clone, Debug, Default)]
pub(super) struct ForegroundInfo {    pub(super) pid: u32,
    pub(super) exe_name: String,
    pub(super) exe_path: String,
    pub(super) title: String,
}

pub(super) fn from_wide(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

pub(super) fn process_path(pid: u32) -> Option<String> {
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = vec![0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(h, PROCESS_NAME_FORMAT(0), PWSTR(buf.as_mut_ptr()), &mut len).is_ok();
        let _ = CloseHandle(h);
        if ok {
            Some(String::from_utf16_lossy(&buf[..len as usize]))
        } else {
            None
        }
    }
}

pub(super) fn foreground_info() -> Option<ForegroundInfo> {
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.0.is_null() {
            return None;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == 0 {
            return None;
        }
        let len = GetWindowTextLengthW(hwnd);
        let title = if len > 0 {
            let mut buf = vec![0u16; len as usize + 2];
            let n = GetWindowTextW(hwnd, &mut buf);
            from_wide(&buf[..n.max(0) as usize])
        } else {
            String::new()
        };
        let path = process_path(pid).unwrap_or_default();
        let exe_name = std::path::Path::new(&path)
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_default();
        Some(ForegroundInfo { pid, exe_name, exe_path: path, title })
    }
}

pub(super) fn running_processes() -> Vec<(u32, String, String)> {
    let mut out = Vec::new();
    unsafe {
        if let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) {
            let mut pe = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
            let mut ok = Process32FirstW(snap, &mut pe).is_ok();
            while ok {
                let exe_name = from_wide(&pe.szExeFile);
                let path = process_path(pe.th32ProcessID).unwrap_or_default();
                out.push((pe.th32ProcessID, exe_name, path));
                ok = Process32NextW(snap, &mut pe).is_ok();
            }
            let _ = CloseHandle(snap);
        }
    }
    out
}

pub(super) fn key_event(vk: u16, up: bool) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(vk),
                wScan: 0,
                dwFlags: if up { KEYEVENTF_KEYUP } else { KEYBD_EVENT_FLAGS(0) },
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

pub(super) fn send(inputs: &[INPUT]) -> Result<(), String> {
    if inputs.is_empty() {
        return Ok(());
    }
    let sent = unsafe { SendInput(inputs, std::mem::size_of::<INPUT>() as i32) };
    if sent as usize == inputs.len() {
        Ok(())
    } else {
        Err(format!(
            "系统未接收模拟按键（{sent}/{} 个事件），请确认目标软件没有以管理员权限运行且未被安全软件拦截",
            inputs.len()
        ))
    }
}

/// 解析 "Ctrl+S"、"Ctrl+Shift+S"、"Alt+F4" 这种快捷键；只接受常用修饰键 + 字母/数字/F1-F12/Enter/Esc/Tab/Space。
pub(super) fn parse_shortcut(text: &str) -> Result<Vec<u16>, String> {
    let parts: Vec<String> = text.split('+').map(|s| s.trim().to_string()).collect();
    if parts.is_empty() || parts.iter().any(|p| p.is_empty()) {
        return Err("快捷键格式无效（示例：Ctrl+S）".into());
    }
    let mut vks: Vec<u16> = Vec::new();
    let last = parts.len() - 1;
    for (i, raw) in parts.iter().enumerate() {
        let p = raw.to_ascii_lowercase();
        let vk = match p.as_str() {
            "ctrl" | "control" => 0x11,
            "alt" | "menu" => 0x12,
            "shift" => 0x10,
            "win" | "meta" => 0x5B,
            "enter" | "return" => 0x0D,
            "esc" | "escape" => 0x1B,
            "tab" => 0x09,
            "space" => 0x20,
            _ if p.len() == 1 => {
                let ch = p.chars().next().unwrap().to_ascii_uppercase();
                if ch.is_ascii_alphanumeric() {
                    ch as u16
                } else {
                    return Err(format!("不支持的按键：{raw}"));
                }
            }
            _ if p.len() >= 2 && p.starts_with('f') => {
                let n: u16 = p[1..].parse().map_err(|_| format!("不支持的功能键：{raw}"))?;
                if (1..=12).contains(&n) {
                    0x70 + (n - 1)
                } else {
                    return Err(format!("功能键只支持 F1–F12：{raw}"));
                }
            }
            _ => return Err(format!("不支持的按键：{raw}")),
        };
        if i < last && !matches!(vk, 0x10 | 0x11 | 0x12 | 0x5B) {
            return Err(format!("修饰键必须写在主按键前面：{text}"));
        }
        vks.push(vk);
    }
    if matches!(vks.last(), Some(0x10 | 0x11 | 0x12 | 0x5B)) {
        return Err(format!("缺少主按键（示例：Ctrl+S）：{text}"));
    }
    Ok(vks)
}

pub(super) fn send_shortcut(text: &str) -> Result<(), String> {
    let vks = parse_shortcut(text)?;
    let down: Vec<INPUT> = vks.iter().map(|v| key_event(*v, false)).collect();
    let up: Vec<INPUT> = vks.iter().rev().map(|v| key_event(*v, true)).collect();
    if let Err(e) = send(&down) {
        // 按下阶段可能只注入了一部分事件，尽力补发抬起，避免修饰键卡住。
        let _ = send(&up);
        return Err(e);
    }
    std::thread::sleep(Duration::from_millis(35));
    let up_result = send(&up);
    std::thread::sleep(Duration::from_millis(60));
    up_result
}

/// 判断当前前台窗口是否像“打开了文档”的编辑窗口，避免在软件首页/课堂页按 Ctrl+S 弹出保存对话框。
pub(super) fn looks_like_document(title: &str, target: &SaveTarget) -> bool {
    let t = title.trim();
    if t.is_empty() {
        return false;
    }
    let lower = t.to_ascii_lowercase();
    const HOME_WORDS: &[&str] = &["welcome", "欢迎", "首页", "主页", "课堂", "开始", "home", "new document", "新建文档"];
    if HOME_WORDS.iter().any(|w| lower.contains(w)) {
        return false;
    }
    if lower == target.name.to_ascii_lowercase() {
        return false;
    }
    true
}
