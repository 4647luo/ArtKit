//! Target drawing software definitions and injection-setting types.
//!
//! Each supported application has its own adapter module:
//! - `photoshop.rs` — native ExtendScript (`.jsx`) via `Photoshop.exe -r` + verification receipt
//! - `keyboard.rs`  — user-configured, user-authorized UI automation recipe (all targets)
//! - `clipboard.rs` — clipboard assist (方式 A/D): copies the color, never claims it was applied
//!
//! Adding a new target (e.g. Illustrator, Figma) means adding an entry to
//! `TARGETS` (clipboard-capable by default) and, if a reliable automation path
//! is found, its own adapter module — no changes to the manager or UI logic.

pub mod clipboard;
pub mod keyboard;
pub mod photoshop;

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::win;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TargetDef {
    pub id: &'static str,
    pub name: &'static str,
    /// Lower-case executable file names that identify this target.
    pub exe_names: &'static [&'static str],
    /// Injection modes actually implemented for this target.
    pub modes: &'static [&'static str],
    pub default_mode: &'static str,
    /// Honest one-line description of what the default/available adapters do.
    pub note: &'static str,
}

/// Order matters: more specific entries first (优动漫 PAINT is also CLIPStudioPaint.exe).
pub const TARGETS: &[TargetDef] = &[
    TargetDef {
        id: "photoshop",
        name: "Adobe Photoshop",
        exe_names: &["photoshop.exe"],
        modes: &["script", "keyboard", "clipboard"],
        default_mode: "script",
        note: "原生脚本接口：写入 ExtendScript 并通过 Photoshop.exe -r 执行，设置前景色后回写当前色值用于校验。",
    },
    TargetDef {
        id: "udmpaint",
        name: "优动漫 PAINT",
        exe_names: &["udmpaintpro.exe", "udmpaintex.exe", "clipstudiopaint.exe"],
        modes: &["keyboard", "clipboard"],
        default_mode: "clipboard",
        note: "主力连接为优动漫独立内存适配器（ColorManager 动态定位，见「软件同步」）；这里保留键盘自动化（需授权）与剪贴板辅助作为备用方式。",
    },
    TargetDef {
        id: "csp",
        name: "Clip Studio Paint",
        exe_names: &["clipstudiopaint.exe"],
        modes: &["keyboard", "clipboard"],
        default_mode: "clipboard",
        note: "无公开的前景色设置接口：默认剪贴板辅助；可自行配置并经授权后使用键盘/点击操作步骤。",
    },
    TargetDef {
        id: "sai2",
        name: "PaintTool SAI 2",
        exe_names: &["sai2.exe"],
        modes: &["keyboard", "clipboard"],
        default_mode: "clipboard",
        note: "无脚本接口：默认剪贴板辅助；可自行配置并经授权后使用键盘/点击操作步骤。",
    },
    TargetDef {
        id: "illustrator",
        name: "Adobe Illustrator",
        exe_names: &["illustrator.exe"],
        modes: &["clipboard"],
        default_mode: "clipboard",
        note: "当前仅支持剪贴板辅助（尚未提供画板级自动注入适配器）。",
    },
    TargetDef {
        id: "figma",
        name: "Figma",
        exe_names: &["figma.exe"],
        modes: &["clipboard"],
        default_mode: "clipboard",
        note: "当前仅支持剪贴板辅助（Figma 桌面端/网页版均无前景色概念，可粘贴 HEX）。",
    },
];

pub fn target_def(id: &str) -> Option<&'static TargetDef> {
    TARGETS.iter().find(|t| t.id == id)
}

/// Maps a running process/window to a target id. Returns `None` for anything
/// that is not a supported drawing application.
pub fn classify(exe_name: &str, exe_path: &str, window_title: &str) -> Option<&'static str> {
    let exe = exe_name.to_ascii_lowercase();
    if exe == "photoshop.exe" {
        return Some("photoshop");
    }
    if exe == "sai2.exe" {
        return Some("sai2");
    }
    if exe == "illustrator.exe" {
        return Some("illustrator");
    }
    if exe == "figma.exe" {
        return Some("figma");
    }
    if exe == "clipstudiopaint.exe" {
        let path_l = exe_path.to_lowercase();
        let title_l = window_title.to_lowercase();
        let is_udm = exe_path.contains("优动漫")
            || path_l.contains("udm")
            || title_l.contains("优动漫")
            || window_title.contains("优动漫");
        return Some(if is_udm { "udmpaint" } else { "csp" });
    }
    None
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowRef {
    pub hwnd: isize,
    pub title: String,
    pub is_foreground: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Instance {
    pub pid: u32,
    pub exe_path: String,
    pub windows: Vec<WindowRef>,
}

/// Maps a running process/window to a target id, additionally using the PE
/// ProductName so legacy 优动漫 builds sharing `CLIPStudioPaint.exe` are not
/// misclassified as Clip Studio Paint (or vice versa).
pub fn classify_with_product(exe_name: &str, exe_path: &str, window_title: &str, product_name: &str) -> Option<&'static str> {
    let exe = exe_name.to_ascii_lowercase();
    if exe == "udmpaintpro.exe" || exe == "udmpaintex.exe" {
        return Some("udmpaint");
    }
    if exe == "clipstudiopaint.exe" {
        let blob = format!("{exe_path}\n{window_title}\n{product_name}").to_lowercase();
        let is_udm = blob.contains("优动漫")
            || blob.contains("udmpaint")
            || blob.contains("udm")
            || (window_title.contains("优动漫"));
        return Some(if is_udm { "udmpaint" } else { "csp" });
    }
    classify(exe_name, exe_path, window_title)
}

/// Finds running instances (processes with at least one titled top-level window) of a target.
pub fn find_instances(target_id: &str) -> Vec<Instance> {
    let mut out: Vec<Instance> = Vec::new();
    let mut product_cache: std::collections::HashMap<String, String> = std::collections::HashMap::new();
    for w in win::list_windows() {
        let is_clip_exe = w.exe_name.eq_ignore_ascii_case("clipstudiopaint.exe");
        let product = if is_clip_exe {
            product_cache
                .entry(w.exe_path.clone())
                .or_insert_with(|| crate::link::winproc::file_product_name(&w.exe_path))
                .clone()
        } else {
            String::new()
        };
        let Some(tid) = classify_with_product(&w.exe_name, &w.exe_path, &w.title, &product) else { continue };
        if tid != target_id {
            continue;
        }
        let wr = WindowRef { hwnd: w.hwnd, title: w.title.clone(), is_foreground: w.is_foreground };
        if let Some(inst) = out.iter_mut().find(|i| i.pid == w.pid) {
            inst.windows.push(wr);
        } else {
            out.push(Instance { pid: w.pid, exe_path: w.exe_path.clone(), windows: vec![wr] });
        }
    }
    out
}

/// Classifies the window that currently has keyboard focus.
pub fn foreground_target() -> Option<(&'static str, Instance)> {
    let fg = win::foreground_hwnd();
    if fg == 0 {
        return None;
    }
    let w = win::list_windows().into_iter().find(|w| w.hwnd == fg)?;
    let product = if w.exe_name.eq_ignore_ascii_case("clipstudiopaint.exe") {
        crate::link::winproc::file_product_name(&w.exe_path)
    } else {
        String::new()
    };
    let tid = classify_with_product(&w.exe_name, &w.exe_path, &w.title, &product)?;
    let inst = Instance {
        pid: w.pid,
        exe_path: w.exe_path,
        windows: vec![WindowRef { hwnd: w.hwnd, title: w.title, is_foreground: true }],
    };
    Some((tid, inst))
}

// ---------- settings ----------

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Step {
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub keys: Vec<String>,
    #[serde(default)]
    pub x: i32,
    #[serde(default)]
    pub y: i32,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub key: String,
    #[serde(default)]
    pub ms: u64,
}

impl Default for Step {
    fn default() -> Self {
        Self { kind: String::new(), keys: Vec::new(), x: 0, y: 0, text: String::new(), key: String::new(), ms: 0 }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct TargetConfig {
    /// `script` | `keyboard` | `clipboard`
    pub mode: String,
    /// Explicit user authorization for automation (script / keyboard modes).
    pub authorized: bool,
    /// Clipboard/injection color text: `hex` | `rgb` | `rgba` | `hsl`
    pub color_format: String,
    pub recipe: Vec<Step>,
}

impl Default for TargetConfig {
    fn default() -> Self {
        Self { mode: "clipboard".into(), authorized: false, color_format: "hex".into(), recipe: Vec::new() }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct InjectionSettings {
    /// `auto` (follow foreground window) or a target id.
    pub default_target: String,
    pub targets: BTreeMap<String, TargetConfig>,
}

impl Default for InjectionSettings {
    fn default() -> Self {
        let mut targets = BTreeMap::new();
        for t in TARGETS {
            targets.insert(
                t.id.to_string(),
                TargetConfig { mode: t.default_mode.to_string(), ..TargetConfig::default() },
            );
        }
        Self { default_target: "auto".into(), targets }
    }
}

impl InjectionSettings {
    /// Fills in missing targets and clamps invalid modes/formats.
    pub fn sanitize(&mut self) {
        let def = InjectionSettings::default();
        if self.default_target != "auto" && target_def(&self.default_target).is_none() {
            self.default_target = "auto".into();
        }
        for t in TARGETS {
            let entry = self.targets.entry(t.id.to_string()).or_insert_with(|| def.targets[t.id].clone());
            if !t.modes.contains(&entry.mode.as_str()) {
                entry.mode = t.default_mode.to_string();
            }
            if !["hex", "rgb", "rgba", "hsl"].contains(&entry.color_format.as_str()) {
                entry.color_format = "hex".into();
            }
            if entry.recipe.len() > 24 {
                entry.recipe.truncate(24);
            }
        }
        self.targets.retain(|k, _| target_def(k).is_some());
    }
}

/// Builds the `targets.detect` payload: target definitions + running instances + settings.
pub fn detect_payload(settings: &InjectionSettings) -> Value {
    let mut running: Vec<(String, Instance, bool)> = Vec::new();
    for w in win::list_windows() {
        let product = if w.exe_name.eq_ignore_ascii_case("clipstudiopaint.exe") {
            crate::link::winproc::file_product_name(&w.exe_path)
        } else {
            String::new()
        };
        let Some(tid) = classify_with_product(&w.exe_name, &w.exe_path, &w.title, &product) else { continue };
        let wr = WindowRef { hwnd: w.hwnd, title: w.title.clone(), is_foreground: w.is_foreground };
        if let Some(entry) = running.iter_mut().find(|(t, i, _)| t == tid && i.pid == w.pid) {
            entry.2 |= w.is_foreground;
            entry.1.windows.push(wr);
        } else {
            running.push((
                tid.to_string(),
                Instance { pid: w.pid, exe_path: w.exe_path.clone(), windows: vec![wr] },
                w.is_foreground,
            ));
        }
    }
    let fg_target = running.iter().find(|(_, _, fg)| *fg).map(|(t, _, _)| t.clone());
    let targets: Vec<Value> = TARGETS
        .iter()
        .map(|t| {
            let insts: Vec<&Instance> = running.iter().filter(|(tid, _, _)| tid == t.id).map(|(_, i, _)| i).collect();
            json!({
                "id": t.id,
                "name": t.name,
                "exeNames": t.exe_names,
                "modes": t.modes,
                "defaultMode": t.default_mode,
                "note": t.note,
                "running": !insts.is_empty(),
                "foreground": fg_target.as_deref() == Some(t.id),
                "instances": insts,
                "config": settings.targets.get(t.id),
            })
        })
        .collect();
    json!({
        "targets": targets,
        "foregroundTarget": fg_target,
        "defaultTarget": settings.default_target,
        "settings": settings,
    })
}