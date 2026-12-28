//! 自动保存插件后端：识别六款绘画软件 + 自定义进程，在设定间隔模拟按下保存快捷键（默认 Ctrl+S）。

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use artkit_plugin_api::guest::{ok_json, Emit};
use artkit_plugin_api::protocol::RpcError;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

#[path = "win.rs"]
mod win;
use win::*;


pub const PLUGIN_ID: &str = "com.artkit.auto-save";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveTarget {
    pub id: String,
    pub name: String,
    /// 进程名（含 .exe）或完整 exe 路径；自定义目标可填写任意程序的 exe 名称。
    pub exe: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_shortcut")]
    pub shortcut: String,
    #[serde(default)]
    pub builtin: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AutoSaveSettings {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_interval")]
    pub interval_minutes: u32,
    /// 是否在即将自动保存前，于右下角弹出提醒。
    #[serde(default = "default_true")]
    pub remind_before_save: bool,
    /// 提前多少分钟提醒（1–60）。
    #[serde(default = "default_remind_minutes")]
    pub remind_minutes: u32,
    #[serde(default = "default_targets")]
    pub targets: Vec<SaveTarget>,
}

fn default_remind_minutes() -> u32 {
    2
}

fn default_true() -> bool {
    true
}
fn default_shortcut() -> String {
    "Ctrl+S".into()
}
fn default_interval() -> u32 {
    10
}

fn default_targets() -> Vec<SaveTarget> {
    let mut v = vec![
        t("photoshop", "Photoshop", "Photoshop.exe"),
        t("csp", "Clip Studio Paint", "CLIPStudioPaint.exe"),
        t("udm", "优动漫 PAINT", "UDMPaintPRO.exe"),
        t("sai2", "PaintTool SAI 2", "sai2.exe"),
        t("krita", "Krita", "krita.exe"),
        t("hsjpro", "画世界 Pro", "hsjpro.exe"),
    ];
    // 优动漫 PAINT 也有 EX 版进程名，用同一目标匹配多个候选进程。
    v[2].exe = "UDMPaintPRO.exe|UDMPaintEX.exe".into();
    v
}

fn t(id: &str, name: &str, exe: &str) -> SaveTarget {
    SaveTarget { id: id.into(), name: name.into(), exe: exe.into(), enabled: true, shortcut: default_shortcut(), builtin: true }
}

impl Default for AutoSaveSettings {
    fn default() -> Self {
        Self { enabled: false, interval_minutes: 10, remind_before_save: true, remind_minutes: 2, targets: default_targets() }
    }
}

impl AutoSaveSettings {
    /// 补全新版本新增的内置目标（老配置文件里没有时自动追加），并把自定义目标保留下来。
    fn normalize(mut self) -> Self {
        let mut out = default_targets();
        for t in &self.targets {
            if let Some(slot) = out.iter_mut().find(|d| d.id == t.id) {
                slot.enabled = t.enabled;
                slot.shortcut = if t.shortcut.trim().is_empty() { default_shortcut() } else { t.shortcut.clone() };
                slot.exe = t.exe.clone();
                slot.name = t.name.clone();
            } else if t.id.starts_with("custom-") {
                out.push(t.clone());
            }
        }
        self.targets = out;
        if self.interval_minutes == 0 {
            self.interval_minutes = 1;
        }
        self.remind_minutes = self.remind_minutes.clamp(1, 60);
        self
    }

    fn target_for_exe(&self, exe_name: &str, exe_path: &str) -> Option<&SaveTarget> {
        let name = exe_name.to_ascii_lowercase();
        let path = exe_path.to_ascii_lowercase();
        self.targets.iter().find(|t| {
            if !t.enabled {
                return false;
            }
            let raw = t.exe.trim().to_ascii_lowercase();
            if raw.is_empty() {
                return false;
            }
            raw.split('|').any(|cand| {
                let cand = cand.trim();
                if cand.is_empty() {
                    return false;
                }
                if cand.contains('\\') || cand.contains('/') {
                    path == cand || path.ends_with(&format!("\\{cand}"))
                } else {
                    let c = if cand.ends_with(".exe") { cand.to_string() } else { format!("{cand}.exe") };
                    name == c
                }
            })
        })
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct LastSave {
    time: String,
    target_id: String,
    target_name: String,
    shortcut: String,
    window_title: String,
    ok: bool,
    message: String,
}

struct Core {
    data_dir: PathBuf,
    settings: AutoSaveSettings,
    last_save_at: Instant,
    last_save: Option<LastSave>,
    last_error: String,
    last_checked_at: String,
}

impl Core {
    fn settings_path(&self) -> PathBuf {
        self.data_dir.join("settings.json")
    }
    fn save_settings(&self) -> Result<(), String> {
        let text = serde_json::to_string_pretty(&self.settings).map_err(|e| e.to_string())?;
        std::fs::create_dir_all(&self.data_dir).map_err(|e| e.to_string())?;
        std::fs::write(self.settings_path(), text).map_err(|e| e.to_string())
    }
}

fn now_text() -> String {
    // 不引入 chrono，使用系统时间格式化成本地可读文本由前端自行格式化，这里给 ISO 近似即可。
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    secs.to_string()
}

fn do_save(core: &mut Core, fg: &ForegroundInfo, target: &SaveTarget, manual: bool) -> Result<LastSave, String> {
    if !manual && !looks_like_document(&fg.title, target) {
        return Err("当前窗口看起来不是文档编辑窗口，跳过自动保存".into());
    }
    if manual && !looks_like_document(&fg.title, target) {
        return Err(format!("{} 当前不是文档窗口（可能停留在首页），请先打开画布", target.name));
    }
    let res = send_shortcut(&target.shortcut);
    let time = now_text();
    let rec = LastSave {
        time: time.clone(),
        target_id: target.id.clone(),
        target_name: target.name.clone(),
        shortcut: target.shortcut.clone(),
        window_title: fg.title.clone(),
        ok: res.is_ok(),
        message: match &res {
            Ok(()) => format!("已向 {} 发送 {}", target.name, target.shortcut),
            Err(e) => format!("模拟 {} 失败：{e}", target.shortcut),
        },
    };
    core.last_save = Some(rec.clone());
    core.last_save_at = Instant::now();
    if let Err(e) = res {
        core.last_error = e.clone();
        return Err(e);
    }
    core.last_error.clear();
    Ok(rec)
}

pub struct Plugin {
    core: Arc<Mutex<Core>>,
    started_at: Instant,
}

impl Plugin {
    pub fn new(data_dir: PathBuf) -> Result<Self, String> {
        std::fs::create_dir_all(&data_dir).map_err(|e| e.to_string())?;
        let path = data_dir.join("settings.json");
        let settings = std::fs::read_to_string(&path)
            .ok()
            .and_then(|t| serde_json::from_str::<AutoSaveSettings>(&t).ok())
            .unwrap_or_default()
            .normalize();
        let core = Arc::new(Mutex::new(Core {
            data_dir,
            settings,
            last_save_at: Instant::now(),
            last_save: None,
            last_error: String::new(),
            last_checked_at: String::new(),
        }));
        let bg = Arc::clone(&core);
        std::thread::Builder::new()
            .name("artkit-autosave".into())
            .spawn(move || loop {
                std::thread::sleep(Duration::from_millis(400));
                let mut c = bg.lock().unwrap_or_else(|e| e.into_inner());
                c.last_checked_at = now_text();
                let settings = c.settings.clone();
                if !settings.enabled {
                    continue;
                }
                let interval = Duration::from_secs(settings.interval_minutes.max(1) as u64 * 60);
                if c.last_save_at.elapsed() < interval {
                    continue;
                }
                let Some(fg) = foreground_info() else { continue };
                let Some(target) = settings.target_for_exe(&fg.exe_name, &fg.exe_path).cloned() else { continue };
                // 自动保存只在目标软件位于前台且像文档窗口时触发，不抢焦点、不打扰其他软件。
                if let Err(e) = do_save(&mut c, &fg, &target, false) {
                    c.last_error = e;
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(Self { core, started_at: Instant::now() })
    }

    fn running_apps(&self) -> Vec<Value> {
        let c = self.core.lock().unwrap_or_else(|e| e.into_inner());
        let fg = foreground_info();
        let procs = running_processes();
        let mut out = Vec::new();
        let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
        for (pid, exe_name, exe_path) in procs {
            let Some(t) = c.settings.target_for_exe(&exe_name, &exe_path) else { continue };
            let key = format!("{}:{}", t.id, pid);
            if !seen.insert(key) {
                continue;
            }
            let is_fg = fg.as_ref().map(|f| f.pid == pid).unwrap_or(false);
            out.push(json!({
                "pid": pid,
                "targetId": t.id,
                "targetName": t.name,
                "exeName": exe_name,
                "exePath": exe_path,
                "enabled": t.enabled,
                "shortcut": t.shortcut,
                "isForeground": is_fg,
                "windowTitle": if is_fg { fg.as_ref().map(|f| f.title.clone()).unwrap_or_default() } else { String::new() },
            }));
        }
        out
    }

    fn state_value(&self) -> Value {
        let (settings, last_save, last_error, last_checked_at) = {
            let c = self.core.lock().unwrap_or_else(|e| e.into_inner());
            (c.settings.clone(), c.last_save.clone(), c.last_error.clone(), c.last_checked_at.clone())
        };
        // 计算下一次自动保存倒计时与“是否需要弹右下角提醒”，供主界面全局轮询展示。
        let interval_secs = settings.interval_minutes.max(1) as u64 * 60;
        let elapsed_secs = {
            let c = self.core.lock().unwrap_or_else(|e| e.into_inner());
            c.last_save_at.elapsed().as_secs()
        };
        let remaining_secs = interval_secs.saturating_sub(elapsed_secs);
        let remind_secs = settings.remind_minutes.clamp(1, 60) as u64 * 60;
        let running = self.running_apps();
        let has_enabled_target = running.iter().any(|r| r["enabled"].as_bool().unwrap_or(false));
        let reminder_due = settings.enabled
            && settings.remind_before_save
            && has_enabled_target
            && remaining_secs > 0
            && remaining_secs <= remind_secs;
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        let next_save_epoch_ms = now_ms + remaining_secs * 1000;
        json!({
            "ok": true,
            "plugin": PLUGIN_ID,
            "version": VERSION,
            "settings": settings,
            "running": running,
            "lastSave": last_save,
            "lastError": last_error,
            "lastCheckedAt": last_checked_at,
            "nextSaveInSeconds": remaining_secs,
            "nextSaveEpochMs": next_save_epoch_ms,
            "reminderDue": reminder_due,
            "remindSeconds": remind_secs,
            "hint": "自动保存会向目标软件窗口发送其保存快捷键（默认 Ctrl+S，等同于用户手动按下）；只在目标软件位于前台且打开了文档时触发。",
        })
    }

    fn apply_settings(&self, params: Value) -> Result<Value, String> {
        let mut c = self.core.lock().unwrap_or_else(|e| e.into_inner());
        let next: AutoSaveSettings = serde_json::from_value(params).map_err(|e| format!("设置参数无效：{e}"))?;
        for t in &next.targets {
            parse_shortcut(&t.shortcut)?;
        }
        let normalized = next.normalize();
        c.settings = normalized;
        c.save_settings()?;
        // 设置变更后重新计时，避免刚开启就立即触发一次保存。
        c.last_save_at = Instant::now();
        drop(c);
        Ok(self.state_value())
    }

    fn save_now(&self, params: &Value) -> Result<Value, String> {
        let wanted = params.get("targetId").and_then(|v| v.as_str()).unwrap_or("");
        let mut c = self.core.lock().unwrap_or_else(|e| e.into_inner());
        let settings = c.settings.clone();
        let Some(fg) = foreground_info() else { return Err("当前没有前台窗口".into()) };
        let Some(target) = settings.target_for_exe(&fg.exe_name, &fg.exe_path).cloned() else {
            return Err("当前前台窗口不是已启用的自动保存目标；请先切换到要保存的绘画软件".into());
        };
        if !wanted.is_empty() && target.id != wanted {
            return Err(format!("当前前台是 {}，不是请求的 {}；请先切换到目标软件", target.name, wanted));
        }
        let rec = do_save(&mut c, &fg, &target, true)?;
        drop(c);
        Ok(json!({ "ok": true, "save": rec, "state": self.state_value() }))
    }

    pub fn handle(&self, method: &str, params: Value, _emit: &Emit<'_>) -> Result<Value, RpcError> {
        match method {
            "lifecycle.activate" => Ok(json!({
                "ok": true,
                "plugin": PLUGIN_ID,
                "version": VERSION,
                "apiVersion": artkit_plugin_api::SUPPORTED_API_VERSION,
            })),
            "lifecycle.configure" => Ok(json!({ "ok": true })),
            "lifecycle.deactivate" => Ok(json!({ "ok": true })),
            "lifecycle.health" => Ok(json!({
                "ok": true,
                "plugin": PLUGIN_ID,
                "version": VERSION,
                "uptimeMs": self.started_at.elapsed().as_millis() as u64,
            })),
            "autosave.state" => Ok(ok_json(&self.state_value())?),
            "autosave.settings.set" => Ok(ok_json(&self.apply_settings(params).map_err(RpcError::invalid_params)?)?),
            "autosave.saveNow" => Ok(ok_json(&self.save_now(&params).map_err(RpcError::internal)?)?),
            "autosave.targets" => {
                let c = self.core.lock().unwrap_or_else(|e| e.into_inner());
                let settings = c.settings.clone();
                drop(c);
                Ok(ok_json(&json!({ "ok": true, "targets": settings.targets, "running": self.running_apps() }))?)
            }
            other => Err(RpcError::method_not_found(other)),
        }
    }

    pub fn on_event(&self, _event: &str, _data: Value, _emit: &Emit<'_>) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_shortcut_accepts_common_save_hotkeys() {
        assert_eq!(parse_shortcut("Ctrl+S").unwrap(), vec![0x11, 0x53]);
        assert_eq!(parse_shortcut("Ctrl+Shift+S").unwrap(), vec![0x11, 0x10, 0x53]);
        assert_eq!(parse_shortcut("Alt+F4").unwrap(), vec![0x12, 0x73]);
        assert!(parse_shortcut("S+Ctrl").is_err());
        assert!(parse_shortcut("Ctrl+Shift").is_err());
        assert!(parse_shortcut("Hyper+S").is_err());
    }

    #[test]
    fn target_matching_supports_builtin_alias_and_custom() {
        let mut s = AutoSaveSettings::default();
        s.targets.push(SaveTarget {
            id: "custom-1".into(),
            name: "其他绘画软件".into(),
            exe: r"C:\Apps\Paint.exe".into(),
            enabled: true,
            shortcut: "Ctrl+S".into(),
            builtin: false,
        });
        assert_eq!(s.target_for_exe("udmpaintex.exe", "C:\\UDM\\UDMPaintEX.exe").unwrap().id, "udm");
        assert_eq!(s.target_for_exe("CLIPStudioPaint.exe", "C:\\CELSYS\\CLIPStudioPaint.exe").unwrap().id, "csp");
        assert_eq!(s.target_for_exe("Paint.exe", "C:\\Apps\\Paint.exe").unwrap().id, "custom-1");
        assert!(s.target_for_exe("notepad.exe", "C:\\Windows\\notepad.exe").is_none());
    }

    #[test]
    fn home_titles_are_skipped() {
        let t = t("hsjpro", "画世界 Pro", "hsjpro.exe");
        assert!(!looks_like_document("画世界 Pro 首页", &t));
        assert!(!looks_like_document("Welcome", &t));
        assert!(!looks_like_document("", &t));
        assert!(looks_like_document("插画练习.psd @ 50% (RGB/8)", &t));
    }
}