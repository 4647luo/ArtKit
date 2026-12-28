//! Clipboard assist adapter (方式 A / D).
//!
//! Writes the color text (HEX / RGB / RGBA / HSL) to the system clipboard.
//! This NEVER reports the foreground color as changed: the result status is
//! always `copied` with a message telling the user to apply it manually in the
//! target software.

use serde_json::{json, Value};

use crate::win;

pub const MODE: &str = "clipboard";

/// Returns `(status, verified, message, detail)`.
pub fn inject(text: &str) -> (String, bool, String, Value) {
    match win::set_clipboard_text(text) {
        Ok(()) => (
            "copied".to_string(),
            false,
            format!("已把 {text} 写入剪贴板，但尚未应用到目标软件；请切换到软件后按对应操作粘贴/输入。"),
            json!({ "text": text, "clipboard": true }),
        ),
        Err(e) => ("failed".to_string(), false, format!("写入剪贴板失败：{e}"), json!({ "text": text })),
    }
}