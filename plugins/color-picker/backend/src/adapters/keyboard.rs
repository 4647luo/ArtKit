//! Keyboard / UI-automation recipe adapter (方式 B).
//!
//! Runs only when the user explicitly authorized automation for the target
//! software. A recipe is a short list of steps the user configured for that
//! software (open color dialog → type color → confirm). Execution refusals:
//! if the target window cannot be brought to the foreground or focus moves to
//! another process mid-recipe, the adapter aborts and reports `failed`.
//!
//! ArtKit cannot read back the software's internal foreground color after
//! synthesised input, so a completed recipe reports `needs_confirm` — never
//! `injected`.

use std::time::Duration;

use serde_json::{json, Value};
use windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;

use crate::adapters::Step;
use crate::win;

pub const MODE: &str = "keyboard";

fn foreground_pid() -> u32 {
    let fg = win::foreground_hwnd();
    if fg == 0 {
        return 0;
    }
    let mut pid: u32 = 0;
    unsafe {
        GetWindowThreadProcessId(windows::Win32::Foundation::HWND(fg as *mut std::ffi::c_void), Some(&mut pid));
    }
    pid
}

fn expand(text: &str, hex: &str, rgb_text: &str) -> String {
    text.replace("{{color}}", hex).replace("{{rgb}}", rgb_text)
}

/// Returns `(status, verified, message, detail)`.
pub fn run(hwnd: isize, pid: u32, target_name: &str, recipe: &[Step], hex: &str, rgb_text: &str) -> (String, bool, String, Value) {
    if !win::is_window(hwnd) {
        return ("not_running".into(), false, format!("未找到「{target_name}」的窗口，可能已关闭。"), json!({}));
    }
    if recipe.is_empty() {
        return (
            "unsupported".into(),
            false,
            format!("「{target_name}」的键盘注入步骤尚未配置。请在「注入设置」中为该软件填写操作步骤，或改用剪贴板辅助。"),
            json!({}),
        );
    }
    if !win::activate_window(hwnd) {
        return (
            "failed".into(),
            false,
            format!("无法将「{target_name}」窗口切到前台，已中止自动注入（不会向后台窗口发送按键）。"),
            json!({}),
        );
    }
    if foreground_pid() != pid {
        return (
            "failed".into(),
            false,
            format!("前台窗口已不是「{target_name}」，为安全起见已中止自动注入。"),
            json!({}),
        );
    }

    let mut executed = 0usize;
    for (i, step) in recipe.iter().enumerate() {
        let res: Result<(), String> = match step.kind.as_str() {
            "wait" => {
                std::thread::sleep(Duration::from_millis(step.ms.min(3000)));
                Ok(())
            }
            "hotkey" => win::send_hotkey(&step.keys),
            "key" => win::send_hotkey(std::slice::from_ref(&step.key)),
            "type" => win::send_text(&expand(&step.text, hex, rgb_text)),
            "click" => {
                let r = win::click_client(hwnd, step.x, step.y);
                std::thread::sleep(Duration::from_millis(80));
                r
            }
            other => Err(format!("未知步骤类型：{other}")),
        };
        if let Err(e) = res {
            return (
                "failed".into(),
                false,
                format!("自动注入在第 {} 步失败：{e}", i + 1),
                json!({ "executed": executed, "failedStep": i + 1 }),
            );
        }
        executed += 1;
        if foreground_pid() != pid {
            return (
                "failed".into(),
                false,
                format!("执行第 {} 步后前台窗口离开了「{target_name}」，已中止后续步骤（可能弹出了对话框到其他进程）。", i + 1),
                json!({ "executed": executed, "abortedAtStep": i + 1 }),
            );
        }
    }
    (
        "needs_confirm".into(),
        false,
        format!(
            "已向「{target_name}」发送 {executed} 步界面操作。ArtKit 无法读取该软件内部的前景色，请查看软件中的颜色显示确认是否已生效。"
        ),
        json!({ "executed": executed, "steps": recipe.len() }),
    )
}