//! Color Injection orchestrator — the *fallback* injection path (ExtendScript,
//! keyboard recipe, clipboard) that sits beside the primary Software Link
//! adapters (CEP/ActionManager, CSP Companion, 优动漫 ColorManager).
//!
//! 2.1 honesty rules (the previous build violated them):
//! - `ok` / `success` is `true` **only** when the target software actually applied
//!   the colour and the adapter verified it by reading the colour back
//!   (`status = "verified"`, `sent = true`, `applied = true`, `verified = true`).
//! - Clipboard assist is `status = "copied"`, `applied = false`, `success = false`.
//! - Synthesised keyboard input that cannot be read back is
//!   `status = "needs_confirmation"`, `sent = true`, `applied = false`, `verified = false`.
//! - Failures are `status = "failed"` (or the specific refusal such as
//!   `needs_authorization` / `not_running` / `no_target` / `unsupported`) with a
//!   machine-readable `errorCode`; nothing failed ever reports success.
//!
//! Status vocabulary (2.1):
//! `detected`, `connecting`, `connected`, `sent`, `applied`, `verified`,
//! `sent_unverified`, `needs_confirmation`, `copied`, `disconnected`,
//! `unsupported_version`, `permission_denied`, `failed` — plus the specific
//! pre-flight refusals `no_target`, `not_running`, `needs_authorization`,
//! `unsupported` kept for compatibility with existing callers.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::Instant;

use artkit_color_engine::ColorInfo;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::adapters::{self, clipboard, keyboard, photoshop, InjectionSettings, Step, TargetConfig};
use crate::store::now_millis;

static OP_SEQ: AtomicU64 = AtomicU64::new(1);

pub fn next_operation_id(prefix: &str) -> String {
    let n = OP_SEQ.fetch_add(1, Ordering::Relaxed);
    format!("{prefix}-{}-{n}", now_millis())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InjectionResult {
    /// Strict success flag: only `true` when applied AND verified.
    pub ok: bool,
    pub operation_id: String,
    pub adapter_id: String,
    pub status: String,
    /// Alias of `ok` (2.1 explicit field).
    pub success: bool,
    /// An instruction / script / key sequence / clipboard write was delivered.
    pub sent: bool,
    /// The target software actually changed its colour (or was observed changed).
    pub applied: bool,
    /// The change was read back from the software and matched the target colour.
    pub verified: bool,
    pub target_id: Option<String>,
    pub target_name: Option<String>,
    pub target_pid: Option<u32>,
    pub mode: String,
    pub color: String,
    pub slot: String,
    pub latency_ms: u64,
    pub timestamp: i64,
    pub error_code: Option<String>,
    pub message: String,
    pub formatted: String,
    pub hex: String,
    pub at: i64,
    pub detail: Value,
}

impl InjectionResult {
    /// True only for a read-back verified, applied injection. This is the single
    /// gate used before broadcasting `COLOR_INJECTION_COMPLETED`.
    pub fn is_verified_applied(&self) -> bool {
        self.verified && self.applied && self.success && self.status == "verified"
    }
}

pub struct Injector {
    dir: PathBuf,
    settings: Mutex<InjectionSettings>,
    log: Mutex<Vec<InjectionResult>>,
}

fn format_color(color: &ColorInfo, fmt: &str) -> String {
    match fmt {
        "rgb" => format!("rgb({}, {}, {})", color.r, color.g, color.b),
        "rgba" => format!("rgba({}, {}, {}, {:.2})", color.r, color.g, color.b, color.a as f64 / 255.0),
        "hsl" => color.hsl.clone(),
        _ => color.hex.clone(),
    }
}

fn rgb_text(color: &ColorInfo) -> String {
    format!("{}, {}, {}", color.r, color.g, color.b)
}

/// Canonical mapping from an adapter's raw outcome to the 2.1 status plus the
/// honest boolean triplet `(sent, applied, verified)`.
pub fn normalize_outcome(mode: &str, raw_status: &str, raw_verified: bool) -> (String, bool, bool, bool, Option<String>) {
    let (status, sent, applied, verified, code): (&str, bool, bool, bool, Option<String>) = match (mode, raw_status) {
        ("clipboard", "copied") => ("copied", false, false, false, None),
        ("clipboard", "failed") => ("failed", false, false, false, Some("clipboard_failed".into())),
        ("script", "injected") if raw_verified => ("verified", true, true, true, None),
        ("script", "injected") => ("sent_unverified", true, false, false, Some("receipt_unverified".into())),
        ("script", "needs_confirm") => ("needs_confirmation", true, false, false, Some("receipt_timeout".into())),
        ("script", "not_running") => ("not_running", false, false, false, Some("not_running".into())),
        ("script", "failed") => ("failed", true, false, false, Some("script_failed".into())),
        ("keyboard", "needs_confirm") => ("needs_confirmation", true, false, false, Some("manual_confirmation_required".into())),
        ("keyboard", "failed") => ("failed", true, false, false, Some("automation_failed".into())),
        ("keyboard", "not_running") => ("not_running", false, false, false, Some("not_running".into())),
        ("keyboard", "unsupported") => ("unsupported", false, false, false, Some("recipe_not_configured".into())),
        (_, "needs_authorization") => ("needs_authorization", false, false, false, Some("permission_denied".into())),
        (_, "no_target") => ("no_target", false, false, false, Some("no_target".into())),
        (_, "not_running") => ("not_running", false, false, false, Some("not_running".into())),
        (_, "unsupported") => ("unsupported", false, false, false, Some("unsupported".into())),
        (_, other) => ("failed", false, false, false, Some(format!("adapter:{other}"))),
    };
    (status.to_string(), sent, applied, verified, code)
}

impl Injector {
    pub fn new(data_dir: &std::path::Path) -> Self {
        let dir = data_dir.to_path_buf();
        let settings = std::fs::read_to_string(dir.join("injection.json"))
            .ok()
            .and_then(|t| serde_json::from_str::<InjectionSettings>(&t).ok())
            .map(|mut s| {
                s.sanitize();
                s
            })
            .unwrap_or_default();
        let log: Vec<InjectionResult> = std::fs::read_to_string(dir.join("injection-log.json"))
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default();
        Self { dir, settings: Mutex::new(settings), log: Mutex::new(log) }
    }

    pub fn settings(&self) -> InjectionSettings {
        self.settings.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn save_settings(&self, s: &InjectionSettings) {
        if let Ok(text) = serde_json::to_string_pretty(s) {
            let _ = std::fs::write(self.dir.join("injection.json"), text);
        }
    }

    pub fn update_settings(&self, incoming: Value) -> Result<InjectionSettings, String> {
        let mut next: InjectionSettings = serde_json::from_value(incoming).map_err(|e| format!("注入设置格式无效：{e}"))?;
        // Guard: recipe steps must be well-formed.
        for (tid, cfg) in next.targets.iter_mut() {
            for (i, step) in cfg.recipe.iter().enumerate() {
                if !["hotkey", "key", "type", "click", "wait"].contains(&step.kind.as_str()) {
                    return Err(format!("目标 {tid} 的第 {} 步类型无效：{}", i + 1, step.kind));
                }
                if step.kind == "hotkey" && step.keys.is_empty() {
                    return Err(format!("目标 {tid} 的第 {} 步 hotkey 缺少 keys", i + 1));
                }
            }
        }
        next.sanitize();
        self.save_settings(&next);
        *self.settings.lock().unwrap_or_else(|e| e.into_inner()) = next.clone();
        Ok(next)
    }

    pub fn log(&self) -> Vec<InjectionResult> {
        self.log.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn push_log(&self, r: &InjectionResult) {
        let mut log = self.log.lock().unwrap_or_else(|e| e.into_inner());
        log.insert(0, r.clone());
        log.truncate(30);
        if let Ok(text) = serde_json::to_string_pretty(&*log) {
            let _ = std::fs::write(self.dir.join("injection-log.json"), text);
        }
    }

    fn finish(&self, r: InjectionResult) -> InjectionResult {
        self.push_log(&r);
        r
    }

    #[allow(clippy::too_many_arguments)]
    fn fail(&self, status: &str, error_code: &str, target_id: Option<&str>, target_name: Option<&str>, mode: &str, message: String, hex: &str, started: Instant) -> InjectionResult {
        let at = now_millis();
        let adapter = target_id.map(|t| adapter_name(t, mode)).unwrap_or("none").to_string();
        self.finish(InjectionResult {
            ok: false,
            operation_id: next_operation_id("inject"),
            adapter_id: adapter,
            status: status.to_string(),
            success: false,
            sent: false,
            applied: false,
            verified: false,
            target_id: target_id.map(|s| s.to_string()),
            target_name: target_name.map(|s| s.to_string()),
            target_pid: None,
            mode: mode.to_string(),
            color: hex.to_string(),
            slot: "fg".into(),
            latency_ms: started.elapsed().as_millis() as u64,
            timestamp: at,
            error_code: Some(error_code.to_string()),
            message,
            formatted: String::new(),
            hex: hex.to_string(),
            at,
            detail: Value::Null,
        })
    }

    pub fn detect(&self) -> Value {
        adapters::detect_payload(&self.settings())
    }

    /// Non-destructive connection test: verifies the target is running and
    /// which adapter/mode would be used. Never sends input or launches scripts.
    pub fn test(&self, target_id: &str) -> Value {
        let settings = self.settings();
        let Some(def) = adapters::target_def(target_id) else {
            return json!({ "ok": false, "message": format!("未知的目标软件：{target_id}") });
        };
        let instances = adapters::find_instances(target_id);
        let cfg = settings.targets.get(target_id).cloned().unwrap_or_default();
        let running = !instances.is_empty();
        let needs_auth = cfg.mode != clipboard::MODE;
        let mode_ok = def.modes.contains(&cfg.mode.as_str());
        let recipe_ok = cfg.mode != keyboard::MODE || !cfg.recipe.is_empty();
        let (ok, message) = if !running {
            (false, format!("未检测到运行中的「{}」窗口，请先启动软件。", def.name))
        } else if !mode_ok {
            (false, format!("「{}」不支持 {} 模式。", def.name, cfg.mode))
        } else if needs_auth && !cfg.authorized {
            (false, format!("「{}」已检测到（{} 个实例），但 {} 模式尚未授权。请先在下方开启自动化授权。", def.name, instances.len(), cfg.mode))
        } else if !recipe_ok {
            (false, format!("「{}」的键盘注入步骤尚未配置。", def.name))
        } else {
            (true, format!("「{}」已检测到（{} 个实例），{} 模式就绪。", def.name, instances.len(), cfg.mode))
        };
        json!({
            "ok": ok,
            "message": message,
            "targetId": target_id,
            "targetName": def.name,
            "running": running,
            "instances": instances,
            "mode": cfg.mode,
            "authorized": cfg.authorized,
            "needsAuthorization": needs_auth,
            "recipeSteps": cfg.recipe.len(),
            "adapter": adapter_name(target_id, &cfg.mode),
        })
    }

    /// Applies `color` to the resolved target. `target_id = None` follows the
    /// configured default (`auto` → foreground window classification).
    pub fn apply(&self, color: &ColorInfo, target_id: Option<&str>, mode_override: Option<&str>) -> InjectionResult {
        let started = Instant::now();
        let settings = self.settings();
        let hex = color.hex.clone();

        // 1) resolve target
        let resolved: Option<(String, Vec<adapters::Instance>, Option<&'static str>)> = match target_id.filter(|s| !s.is_empty()) {
            Some(tid) => Some((tid.to_string(), adapters::find_instances(tid), None)),
            None => {
                if settings.default_target != "auto" {
                    let tid = settings.default_target.clone();
                    Some((tid.clone(), adapters::find_instances(&tid), None))
                } else if let Some((tid, inst)) = adapters::foreground_target() {
                    Some((tid.to_string(), vec![inst], Some("foreground")))
                } else {
                    None
                }
            }
        };
        let Some((tid, instances, _source)) = resolved else {
            return self.fail(
                "no_target",
                "no_target",
                None,
                None,
                "none",
                "当前前台窗口不是已识别的绘画软件，未发送任何操作。请在「注入设置」中选择默认目标软件，或把绘画软件切到前台后重试。".into(),
                &hex,
                started,
            );
        };
        let Some(def) = adapters::target_def(&tid) else {
            return self.fail("unsupported", "unsupported_target", Some(&tid), None, "none", format!("未知的目标软件：{tid}"), &hex, started);
        };
        if instances.is_empty() {
            return self.fail("not_running", "not_running", Some(&tid), Some(def.name), "none", format!("未检测到运行中的「{}」窗口，请先启动软件。", def.name), &hex, started);
        }
        let cfg: TargetConfig = settings.targets.get(&tid).cloned().unwrap_or_default();
        let mode = mode_override.filter(|m| !m.is_empty()).unwrap_or(&cfg.mode).to_string();
        if !def.modes.contains(&mode.as_str()) {
            return self.fail("unsupported", "unsupported_mode", Some(&tid), Some(def.name), &mode, format!("「{}」没有 {} 注入适配器。", def.name, mode), &hex, started);
        }
        let text = format_color(color, &cfg.color_format);

        // 2) run the adapter for this mode
        let mut target_pid: Option<u32> = None;
        let (raw_status, raw_verified, message, detail): (String, bool, String, Value) = match mode.as_str() {
            "clipboard" => {
                let (s, v, m, d) = clipboard::inject(&text);
                (s, v, format!("{m}（目标：{}）", def.name), d)
            }
            "script" => {
                if !cfg.authorized {
                    (
                        "needs_authorization".into(),
                        false,
                        format!("尚未授权对「{}」执行脚本/自动化操作。请到「注入设置」开启该软件的自动化授权后再试。", def.name),
                        Value::Null,
                    )
                } else if tid != "photoshop" {
                    ("unsupported".into(), false, format!("「{}」没有可用的原生脚本接口。", def.name), Value::Null)
                } else {
                    let inst = instances.iter().find(|i| i.windows.iter().any(|w| w.is_foreground)).or(instances.first());
                    target_pid = inst.map(|i| i.pid);
                    let exe_path = inst.map(|i| i.exe_path.clone()).unwrap_or_default();
                    photoshop::inject_script(&exe_path, color.r, color.g, color.b, &hex)
                }
            }
            "keyboard" => {
                if !cfg.authorized {
                    (
                        "needs_authorization".into(),
                        false,
                        format!("尚未授权对「{}」执行键盘/界面自动化。请到「注入设置」开启该软件的自动化授权后再试。", def.name),
                        Value::Null,
                    )
                } else {
                    // Prefer the foreground instance, then the first titled window.
                    let inst = instances.iter().find(|i| i.windows.iter().any(|w| w.is_foreground)).or(instances.first());
                    let win_ref = inst
                        .and_then(|i| i.windows.iter().find(|w| w.is_foreground).or(i.windows.first()))
                        .cloned();
                    match (inst, win_ref) {
                        (Some(inst), Some(w)) => {
                            target_pid = Some(inst.pid);
                            let rgb = rgb_text(color);
                            let steps: Vec<Step> = cfg.recipe.clone();
                            keyboard::run(w.hwnd, inst.pid, def.name, &steps, &hex, &rgb)
                        }
                        _ => ("not_running".into(), false, format!("「{}」没有可用窗口。", def.name), Value::Null),
                    }
                }
            }
            other => ("unsupported".into(), false, format!("未知的注入方式：{other}"), Value::Null),
        };

        let (status, sent, applied, verified, error_code) = normalize_outcome(&mode, &raw_status, raw_verified);
        let success = verified && applied;
        let at = now_millis();
        let result = InjectionResult {
            ok: success,
            operation_id: next_operation_id("inject"),
            adapter_id: adapter_name(&tid, &mode).to_string(),
            status,
            success,
            sent,
            applied,
            verified,
            target_id: Some(tid.clone()),
            target_name: Some(def.name.to_string()),
            target_pid,
            mode: mode.clone(),
            color: hex.clone(),
            slot: "fg".into(),
            latency_ms: started.elapsed().as_millis() as u64,
            timestamp: at,
            error_code,
            message,
            formatted: text,
            hex: hex.clone(),
            at,
            detail,
        };
        self.finish(result)
    }
}

pub fn adapter_name(target_id: &str, mode: &str) -> &'static str {
    match mode {
        "script" if target_id == "photoshop" => "photoshop-extendscript",
        "keyboard" => "keyboard-recipe",
        "clipboard" => "clipboard-assist",
        _ => "none",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copied_and_needs_confirmation_are_never_success() {
        let (st, sent, applied, verified, code) = normalize_outcome("clipboard", "copied", false);
        assert_eq!(st, "copied");
        assert!(!sent && !applied && !verified && code.is_none());

        let (st, sent, applied, verified, _) = normalize_outcome("keyboard", "needs_confirm", false);
        assert_eq!(st, "needs_confirmation");
        assert!(sent && !applied && !verified);

        let (st, sent, applied, verified, _) = normalize_outcome("script", "needs_confirm", false);
        assert_eq!(st, "needs_confirmation");
        assert!(sent && !applied && !verified);
    }

    #[test]
    fn only_verified_script_is_success() {
        let (st, sent, applied, verified, code) = normalize_outcome("script", "injected", true);
        assert_eq!(st, "verified");
        assert!(sent && applied && verified && code.is_none());

        // Adapter claimed "injected" without verification: must not be reported as verified.
        let (st, _, applied, verified, _) = normalize_outcome("script", "injected", false);
        assert_eq!(st, "sent_unverified");
        assert!(!applied && !verified);
    }

    #[test]
    fn operation_ids_are_unique() {
        let a = next_operation_id("inject");
        let b = next_operation_id("inject");
        assert_ne!(a, b);
    }
}