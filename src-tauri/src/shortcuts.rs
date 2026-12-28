//! Shortcut string handling.
//!
//! ArtKit notation: `Ctrl+Alt+Shift+<Key>` with the modifiers in that order and
//! the key written like `C`, `1`, `F5`, `Space`, `Up`. The frontend records
//! keyboard events into this notation. `tauri-plugin-global-shortcut` expects
//! W3C `Code` names (`Alt+Shift+KeyC`, `Ctrl+Digit1`, `F5`, `ArrowUp`, …).

pub const MODIFIERS: [&str; 3] = ["Ctrl", "Alt", "Shift"];

fn normalize_key(raw: &str) -> Option<String> {
    let k = raw.trim();
    if k.is_empty() {
        return None;
    }
    let lower = k.to_ascii_lowercase();
    let key = match lower.as_str() {
        "space" | "spacebar" => "Space".to_string(),
        "up" | "arrowup" => "Up".to_string(),
        "down" | "arrowdown" => "Down".to_string(),
        "left" | "arrowleft" => "Left".to_string(),
        "right" | "arrowright" => "Right".to_string(),
        "enter" | "return" => "Enter".to_string(),
        "esc" | "escape" => return None, // reserved for cancelling recording
        "tab" => "Tab".to_string(),
        "insert" | "ins" => "Insert".to_string(),
        "delete" | "del" => "Delete".to_string(),
        "home" => "Home".to_string(),
        "end" => "End".to_string(),
        "pageup" => "PageUp".to_string(),
        "pagedown" => "PageDown".to_string(),
        "backspace" => "Backspace".to_string(),
        "backquote" | "`" => "`".to_string(),
        "minus" | "-" => "-".to_string(),
        "equal" | "=" => "=".to_string(),
        "bracketleft" | "[" => "[".to_string(),
        "bracketright" | "]" => "]".to_string(),
        "backslash" | "\\" => "\\".to_string(),
        "semicolon" | ";" => ";".to_string(),
        "quote" | "'" => "'".to_string(),
        "comma" | "," => ",".to_string(),
        "period" | "." => ".".to_string(),
        "slash" | "/" => "/".to_string(),
        _ => {
            if k.len() == 1 && k.chars().next().map(|c| c.is_ascii_alphanumeric()).unwrap_or(false) {
                k.to_ascii_uppercase()
            } else if let Some(rest) = lower.strip_prefix('f') {
                if let Ok(n) = rest.parse::<u8>() {
                    if (1..=12).contains(&n) {
                        format!("F{n}")
                    } else {
                        return None;
                    }
                } else {
                    return None;
                }
            } else {
                return None;
            }
        }
    };
    Some(key)
}

/// Normalizes user input into ArtKit notation, validating that it contains at
/// least one modifier plus one non-modifier key.
pub fn normalize_shortcut(input: &str) -> Result<String, String> {
    let mut ctrl = false;
    let mut alt = false;
    let mut shift = false;
    let mut key: Option<String> = None;
    for part in input.split('+') {
        let p = part.trim();
        if p.is_empty() {
            if input.trim() == "+" {
                key = Some("+".to_string());
                continue;
            }
            continue;
        }
        match p.to_ascii_lowercase().as_str() {
            "ctrl" | "control" => ctrl = true,
            "alt" | "option" => alt = true,
            "shift" => shift = true,
            "win" | "meta" | "super" | "cmd" => {
                return Err("暂不支持 Win 键作为全局快捷键".into());
            }
            _ => {
                let k = normalize_key(p).ok_or_else(|| format!("无法识别的按键 “{p}”"))?;
                if key.is_some() {
                    return Err("快捷键只能包含一个主按键".into());
                }
                key = Some(k);
            }
        }
    }
    let Some(key) = key else {
        return Err("快捷键缺少主按键（例如 C、F5）".into());
    };
    if !ctrl && !alt && !shift {
        return Err("全局快捷键至少需要 Ctrl、Alt 或 Shift 中的一个修饰键".into());
    }
    let mut parts: Vec<&str> = Vec::new();
    if ctrl {
        parts.push("Ctrl");
    }
    if alt {
        parts.push("Alt");
    }
    if shift {
        parts.push("Shift");
    }
    Ok(format!("{}+{}", parts.join("+"), key))
}

/// Converts ArtKit notation into the format accepted by tauri-plugin-global-shortcut.
pub fn to_tauri_shortcut(canonical: &str) -> String {
    let mut out: Vec<String> = Vec::new();
    for part in canonical.split('+') {
        let p = part.trim();
        if p.is_empty() {
            out.push("Plus".into());
            continue;
        }
        let mapped = match p {
            "Ctrl" | "Alt" | "Shift" => p.to_string(),
            "Space" => "Space".into(),
            "Up" => "ArrowUp".into(),
            "Down" => "ArrowDown".into(),
            "Left" => "ArrowLeft".into(),
            "Right" => "ArrowRight".into(),
            "Enter" => "Enter".into(),
            "Tab" => "Tab".into(),
            "Insert" => "Insert".into(),
            "Delete" => "Delete".into(),
            "Home" => "Home".into(),
            "End" => "End".into(),
            "PageUp" => "PageUp".into(),
            "PageDown" => "PageDown".into(),
            "Backspace" => "Backspace".into(),
            "`" => "Backquote".into(),
            "-" => "Minus".into(),
            "=" => "Equal".into(),
            "[" => "BracketLeft".into(),
            "]" => "BracketRight".into(),
            "\\" => "Backslash".into(),
            ";" => "Semicolon".into(),
            "'" => "Quote".into(),
            "," => "Comma".into(),
            "." => "Period".into(),
            "/" => "Slash".into(),
            other => {
                let mut chars = other.chars();
                let first = chars.next().unwrap_or(' ');
                if other.len() == 1 && first.is_ascii_alphabetic() {
                    format!("Key{}", first.to_ascii_uppercase())
                } else if other.len() == 1 && first.is_ascii_digit() {
                    format!("Digit{first}")
                } else {
                    other.to_string() // F1..F12 etc.
                }
            }
        };
        out.push(mapped);
    }
    out.join("+")
}

/// Normalizes a raw `KeyboardEvent.key` capture (`"C"`, `"F5"`, `"ArrowUp"`, `" "`) into a key token.
pub fn key_from_event_key(key: &str) -> Option<String> {
    if key == " " {
        return Some("Space".into());
    }
    normalize_key(key)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_and_convert() {
        assert_eq!(normalize_shortcut("alt+shift+c").unwrap(), "Alt+Shift+C");
        assert_eq!(normalize_shortcut("Shift+Alt+1").unwrap(), "Alt+Shift+1");
        assert_eq!(to_tauri_shortcut("Alt+Shift+C"), "Alt+Shift+KeyC");
        assert_eq!(to_tauri_shortcut("Ctrl+Alt+Shift+1"), "Ctrl+Alt+Shift+Digit1");
        assert_eq!(to_tauri_shortcut("Alt+F5"), "Alt+F5");
        assert_eq!(to_tauri_shortcut("Ctrl+Alt+Up"), "Ctrl+Alt+ArrowUp");
        assert!(normalize_shortcut("C").is_err());
        assert!(normalize_shortcut("Alt+Shift").is_err());
        assert!(normalize_shortcut("Win+C").is_err());
        assert!(normalize_shortcut("Alt+Shift+Escape").is_err());
    }
}