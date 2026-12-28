//! Unified ProcessDetector — one place that identifies running drawing software.
//!
//! Before 2.1, `adapters/mod.rs` (window based) and the four link adapters (process
//! based) each had their own detection rules, which drifted apart (UDMPaintPRO/EX
//! were missing from the injection targets, CSP and 优动漫 were split only by path
//! text). This module enumerates every candidate process once and reports the
//! facts the UI and the adapters need: exe name, full path, PID, product name,
//! file version, PE architecture, window title, creation time, foreground state,
//! whether a window exists and whether an adapter is currently attached.
//!
//! Detection never trusts a single signal: UDM is identified by its own exe name
//! (`UDMPaintPRO.exe` / `UDMPaintEX.exe`) and, for the legacy shared
//! `CLIPStudioPaint.exe`, by product name / install path / window title. A user
//! supplied `typeOverrides` map (`pid -> adapterId`) always wins so a
//! misidentification can be corrected manually.

use std::collections::HashMap;

use serde::Serialize;

use super::pe::{arch_name, pe_machine_of};
use super::winproc;
use crate::win;

pub const CANDIDATE_EXES: &[&str] = &[
    "Photoshop.exe",
    "CLIPStudioPaint.exe",
    "UDMPaintPRO.exe",
    "UDMPaintEX.exe",
    "sai2.exe",
    "sai.exe",
    "krita.exe",
    "hsjpro.exe",
    "Illustrator.exe",
    "Figma.exe",
];

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DetectedProcess {
    pub pid: u32,
    pub exe_name: String,
    pub exe_path: String,
    pub product_name: String,
    /// Adapter id: photoshop | csp | udmpaint | sai2 | sai1 | illustrator | figma
    pub adapter_id: String,
    /// Link adapter id when one exists (photoshop | csp | udm | sai2), else empty.
    pub link_id: String,
    pub file_version: String,
    pub arch: String,
    pub window_title: String,
    pub has_window: bool,
    pub is_foreground: bool,
    pub creation_time: Option<u64>,
    pub adapter_connected: bool,
    pub manually_overridden: bool,
    pub self_elevated: bool,
}

/// Classification from facts (pure function, unit-tested).
pub fn classify_facts(exe_name: &str, exe_path: &str, product_name: &str, window_title: &str) -> Option<&'static str> {
    let exe = exe_name.to_ascii_lowercase();
    match exe.as_str() {
        "photoshop.exe" => Some("photoshop"),
        "sai2.exe" => Some("sai2"),
        "sai.exe" => Some("sai1"),
        "krita.exe" => Some("krita"),
        "hsjpro.exe" => Some("hsjpro"),
        "illustrator.exe" => Some("illustrator"),
        "figma.exe" => Some("figma"),
        "udmpaintpro.exe" | "udmpaintex.exe" => Some("udmpaint"),
        "clipstudiopaint.exe" => {
            let blob = format!("{exe_path}\n{product_name}\n{window_title}").to_lowercase();
            let is_udm = blob.contains("优动漫") || blob.contains("udmpaint") || blob.contains("udm");
            Some(if is_udm { "udmpaint" } else { "csp" })
        }
        _ => None,
    }
}

pub fn link_id_for(adapter_id: &str) -> &'static str {
    match adapter_id {
        "photoshop" => "photoshop",
        "csp" => "csp",
        "udmpaint" => "udm",
        "sai2" => "sai2",
        "krita" => "krita",
        "hsjpro" => "hsjpro",
        "sai1" => "sai1",
        _ => "",
    }
}

/// Enumerate all recognised drawing-software processes.
/// `connected_links` holds the link ids whose adapter currently reports a live connection.
pub fn detect_all(connected_links: &[String], type_overrides: &HashMap<String, String>) -> Vec<DetectedProcess> {
    let procs = winproc::all_processes_by_names(CANDIDATE_EXES);
    let windows = win::list_windows();
    let fg_pid = winproc::foreground_pid();
    let self_elevated = winproc::is_self_elevated();
    let mut meta_cache: HashMap<String, (String, String, String)> = HashMap::new();
    let mut out = Vec::new();
    for p in procs {
        let key = p.exe_path.to_lowercase();
        let (version, product, arch) = meta_cache
            .entry(key)
            .or_insert_with(|| {
                let version = if p.exe_path.is_empty() { String::new() } else { winproc::file_version(&p.exe_path) };
                let product = if p.exe_path.is_empty() { String::new() } else { winproc::file_product_name(&p.exe_path) };
                let arch = if p.exe_path.is_empty() {
                    String::new()
                } else {
                    pe_machine_of(std::path::Path::new(&p.exe_path)).map(arch_name).unwrap_or("").to_string()
                };
                (version, product, arch)
            })
            .clone();
        let pid_windows: Vec<&win::WindowInfo> = windows.iter().filter(|w| w.pid == p.pid).collect();
        let is_foreground = fg_pid == p.pid || pid_windows.iter().any(|w| w.is_foreground);
        let window_title = pid_windows
            .iter()
            .find(|w| w.is_foreground)
            .or_else(|| pid_windows.first())
            .map(|w| w.title.clone())
            .unwrap_or_default();
        let mut adapter_id = classify_facts(&p.exe_name, &p.exe_path, &product, &window_title).unwrap_or("").to_string();
        let mut overridden = false;
        if let Some(forced) = type_overrides.get(&p.pid.to_string()) {
            if matches!(forced.as_str(), "photoshop" | "csp" | "udmpaint" | "sai2" | "sai1" | "krita" | "hsjpro" | "illustrator" | "figma") {
                adapter_id = forced.clone();
                overridden = true;
            }
        }
        if adapter_id.is_empty() {
            continue;
        }
        let link_id = link_id_for(&adapter_id).to_string();
        let adapter_connected = !link_id.is_empty() && connected_links.iter().any(|c| c == &link_id);
        out.push(DetectedProcess {
            pid: p.pid,
            exe_name: p.exe_name,
            exe_path: p.exe_path,
            product_name: product,
            adapter_id,
            link_id,
            file_version: version,
            arch,
            window_title,
            has_window: !pid_windows.is_empty(),
            is_foreground,
            creation_time: winproc::process_creation_time(p.pid),
            adapter_connected,
            manually_overridden: overridden,
            self_elevated,
        });
    }
    out.sort_by_key(|p| (p.adapter_id.clone(), p.pid));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classify_facts_distinguishes_udm_from_csp() {
        assert_eq!(classify_facts("UDMPaintPRO.exe", r"D:\Apps\UDMPaintPRO.exe", "", ""), Some("udmpaint"));
        assert_eq!(classify_facts("UDMPaintEX.exe", r"D:\Apps\UDMPaintEX.exe", "", ""), Some("udmpaint"));
        assert_eq!(classify_facts("CLIPStudioPaint.exe", r"D:\CSP\CLIPStudioPaint.exe", "CLIP STUDIO PAINT", "CLIP STUDIO PAINT"), Some("csp"));
        // Legacy 优动漫 builds share the CSP exe name: product / path / title still separate them.
        assert_eq!(classify_facts("CLIPStudioPaint.exe", r"D:\优动漫\CLIPStudioPaint.exe", "", ""), Some("udmpaint"));
        assert_eq!(classify_facts("CLIPStudioPaint.exe", r"D:\x\CLIPStudioPaint.exe", "优动漫 PAINT", "优动漫 PAINT"), Some("udmpaint"));
        assert_eq!(classify_facts("Photoshop.exe", "", "", ""), Some("photoshop"));
        assert_eq!(classify_facts("sai2.exe", "", "", ""), Some("sai2"));
        assert_eq!(classify_facts("sai.exe", r"C:\PaintTool SAI\sai.exe", "PaintTool SAI", "PaintTool SAI"), Some("sai1"));
        assert_eq!(classify_facts("krita.exe", r"C:\Program Files\Krita (x64)\bin\krita.exe", "Krita", "Krita"), Some("krita"));
        assert_eq!(link_id_for("krita"), "krita");
        assert_eq!(classify_facts("notepad.exe", "", "", ""), None);
    }

    #[test]
    fn frida_free_detection_runs_without_panicking() {
        let list = detect_all(&[], &HashMap::new());
        // May be empty on a clean machine; the guarantee is that enumeration is safe and serialisable.
        let _ = serde_json::to_value(&list).unwrap();
    }
}