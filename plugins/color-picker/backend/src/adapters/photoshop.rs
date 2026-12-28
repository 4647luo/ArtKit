//! Adobe Photoshop native adapter (方式 C：官方 ExtendScript 脚本接口).
//!
//! Photoshop exposes a documented scripting API: `app.foregroundColor` can be
//! assigned a `SolidColor`, and `Photoshop.exe -r <script.jsx>` runs a script
//! file (forwarded to the running instance on Windows). The script writes the
//! resulting `app.foregroundColor.rgb.hexValue` back to a receipt file, which
//! lets ArtKit actually verify the foreground color instead of assuming
//! success. Only Photoshop has this adapter; no other target pretends to.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

pub const MODE: &str = "script";

fn js_string_path(p: &std::path::Path) -> String {
    p.to_string_lossy().replace('\\', "\\\\").replace('"', "\\\"")
}

/// Returns `(status, verified, message, detail)`.
pub fn inject_script(exe_path: &str, r: u8, g: u8, b: u8, hex: &str) -> (String, bool, String, Value) {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let dir: PathBuf = std::env::temp_dir().join("artkit-inject");
    if let Err(e) = std::fs::create_dir_all(&dir) {
        return ("failed".into(), false, format!("无法创建注入临时目录：{e}"), json!({}));
    }
    let jsx_path = dir.join(format!("ps-{stamp}.jsx"));
    let receipt_path = dir.join(format!("ps-{stamp}.txt"));
    let receipt_js = js_string_path(&receipt_path);
    let jsx = format!(
        r#"#target photoshop
var receipt = new File("{receipt_js}");
try {{
    var c = new SolidColor();
    c.rgb.red = {r};
    c.rgb.green = {g};
    c.rgb.blue = {b};
    app.foregroundColor = c;
    receipt.open("w");
    receipt.write("OK:" + app.foregroundColor.rgb.hexValue);
    receipt.close();
}} catch (e) {{
    try {{
        receipt.open("w");
        receipt.write("ERR:" + e);
        receipt.close();
    }} catch (e2) {{}}
}}
"#
    );
    if let Err(e) = std::fs::write(&jsx_path, &jsx) {
        return ("failed".into(), false, format!("无法写入 Photoshop 脚本：{e}"), json!({}));
    }
    if exe_path.trim().is_empty() {
        return ("not_running".into(), false, "未找到 Photoshop 可执行文件路径".into(), json!({}));
    }
    let spawned = std::process::Command::new(exe_path).arg("-r").arg(&jsx_path).spawn();
    if let Err(e) = spawned {
        let _ = std::fs::remove_file(&jsx_path);
        return ("failed".into(), false, format!("无法启动 Photoshop 脚本：{e}"), json!({}));
    }

    let want = hex.trim_start_matches('#').to_ascii_uppercase();
    let deadline = Instant::now() + Duration::from_millis(4500);
    let mut outcome: (String, bool, String) = (
        "needs_confirm".into(),
        false,
        "已把前景色脚本提交给 Photoshop，但在 4.5 秒内没有收到校验回执（Photoshop 可能正忙或有对话框阻挡）。请在 Photoshop 中查看前景色确认。".into(),
    );
    loop {
        if let Ok(text) = std::fs::read_to_string(&receipt_path) {
            let t = text.trim().to_string();
            if let Some(got) = t.strip_prefix("OK:") {
                let got_up = got.trim().trim_start_matches('#').to_ascii_uppercase();
                if got_up.eq_ignore_ascii_case(&want) {
                    outcome = (
                        "injected".into(),
                        true,
                        format!("已通过 Photoshop 脚本接口把前景色设置为 #{want}（已读取 Photoshop 回执校验）。"),
                    );
                } else {
                    outcome = (
                        "failed".into(),
                        false,
                        format!("Photoshop 已执行脚本，但回执中的前景色为 #{got_up}，与目标 #{want} 不一致。"),
                    );
                }
                break;
            } else if t.starts_with("ERR:") {
                outcome = ("failed".into(), false, format!("Photoshop 脚本执行出错：{}", &t[4..]));
                break;
            }
        }
        if Instant::now() >= deadline {
            break;
        }
        std::thread::sleep(Duration::from_millis(120));
    }
    let _ = std::fs::remove_file(&jsx_path);
    let _ = std::fs::remove_file(&receipt_path);
    let (status, verified, message) = outcome;
    let detail = json!({ "adapter": "photoshop-extendscript", "requestedHex": format!("#{want}"), "verified": verified });
    (status, verified, message, detail)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn js_string_path_escapes_backslashes() {
        let s = js_string_path(std::path::Path::new(r"C:\Temp\a.txt"));
        assert!(s.contains(r"\\Temp\\"));
    }
}