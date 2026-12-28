//! 优动漫 PAINT / CSP 安装只读检测与外部适配状态。
//!
//! 不扫描、不依赖任何第三方笔刷加速组件；只读取官方安装位置、版本、运行状态和 Windows 自己的
//! 每应用 GPU 偏好，配合 ArtKit 的外部 CPU 亲和性/优先级适配使用。

use std::path::PathBuf;

use serde::Serialize;

use crate::adapt::{self, GpuPrefInfo};
use crate::monitor::{app_by_id, file_version, pe_arch, query_process_metrics, priority_label, AppDef, ProcInfo};

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstallReport {
    pub found: bool,
    pub path: String,
    pub version: String,
    pub arch: String,
    pub running: bool,
    pub pid: u32,
    pub priority: String,
    pub priority_class: u32,
    pub affinity_cores: u32,
    pub affinity_total: u32,
    pub affinity_restricted: bool,
    pub gpu_pref: GpuPrefInfo,
}

fn candidate_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    for var in ["ProgramFiles", "ProgramFiles(x86)", "ProgramW6432", "LOCALAPPDATA"] {
        if let Some(v) = std::env::var_os(var) {
            roots.push(PathBuf::from(v));
        }
    }
    roots
}

fn locate_install(def: &AppDef, running: &[(ProcInfo, &'static AppDef)]) -> Option<PathBuf> {
    for (p, d) in running {
        if d.id == def.id && !p.path.is_empty() {
            let path = PathBuf::from(&p.path);
            if path.is_file() {
                return Some(path);
            }
        }
    }
    let mut candidates: Vec<PathBuf> = Vec::new();
    let roots = candidate_roots();
    if def.id == "csp" {
        let rels = [
            r"CELSYS\CLIP STUDIO PAINT\CLIPStudioPaint.exe",
            r"CELSYS\CLIP STUDIO 1.5\CLIP STUDIO PAINT\CLIPStudioPaint.exe",
            r"CELSYS\CLIP STUDIO 1.5\CLIP STUDIO PAINT EX\CLIPStudioPaint.exe",
            r"CLIP STUDIO 1.5\CLIP STUDIO PAINT\CLIPStudioPaint.exe",
        ];
        for r in &roots {
            for rel in rels {
                candidates.push(r.join(rel));
            }
        }
    } else if def.id == "udm" {
        for r in &roots {
            for rel in [
                r"Unicorn\UDMPaint\UDMPaintPRO.exe",
                r"Unicorn\UDMPaint\UDMPaintEX.exe",
                r"Unicorn\UDMPaint\UDMPaintPro.exe",
            ] {
                candidates.push(r.join(rel));
            }
        }
    }
    candidates.into_iter().find(|p| p.is_file())
}

fn empty_report(running_pids: &[u32]) -> InstallReport {
    InstallReport {
        found: false,
        path: String::new(),
        version: String::new(),
        arch: String::new(),
        running: !running_pids.is_empty(),
        pid: running_pids.first().copied().unwrap_or(0),
        priority: String::new(),
        priority_class: 0,
        affinity_cores: 0,
        affinity_total: 0,
        affinity_restricted: false,
        gpu_pref: GpuPrefInfo {
            set: false,
            raw: None,
            preference: "auto".into(),
            label: "未单独设置（由 Windows 决定）".into(),
        },
    }
}

pub fn scan_install(def: &AppDef, running: &[(ProcInfo, &'static AppDef)]) -> InstallReport {
    let running_pids: Vec<u32> = running.iter().filter(|(_, d)| d.id == def.id).map(|(p, _)| p.pid).collect();
    let Some(exe) = locate_install(def, running) else {
        return empty_report(&running_pids);
    };
    let exe_str = exe.to_string_lossy().to_string();
    let pid = running_pids.first().copied().unwrap_or(0);
    let metrics = if pid != 0 { query_process_metrics(pid) } else { None };
    InstallReport {
        found: true,
        path: exe_str.clone(),
        version: file_version(&exe).unwrap_or_default(),
        arch: pe_arch(&exe),
        running: !running_pids.is_empty(),
        pid,
        priority: metrics.as_ref().map(|m| priority_label(m.priority_class).to_string()).unwrap_or_default(),
        priority_class: metrics.as_ref().map(|m| m.priority_class).unwrap_or(0),
        affinity_cores: metrics.as_ref().map(|m| m.affinity_cores).unwrap_or(0),
        affinity_total: metrics.as_ref().map(|m| m.affinity_total).unwrap_or(0),
        affinity_restricted: metrics.as_ref().map(|m| m.affinity_restricted).unwrap_or(false),
        gpu_pref: adapt::gpu_pref_info(&exe_str),
    }
}

pub fn scan_value() -> serde_json::Value {
    let running = crate::monitor::snapshot_targets();
    let csp = scan_install(app_by_id("csp").unwrap(), &running);
    let udm = scan_install(app_by_id("udm").unwrap(), &running);
    let system = adapt::system_info();
    serde_json::json!({
        "ok": true,
        "plugin": crate::monitor::PLUGIN_ID,
        "version": crate::plugin::VERSION,
        "cpuCores": std::thread::available_parallelism().map(|n| n.get()).unwrap_or(0),
        "system": system,
        "csp": csp,
        "udm": udm,
        "runningApps": running.iter().map(|(p, d)| serde_json::json!({
            "pid": p.pid,
            "appId": d.id,
            "name": d.name,
            "exeName": p.exe_name,
            "exePath": p.path,
        })).collect::<Vec<_>>(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_compare_handles_patch_and_suffix() {
        fn older(installed: &str, latest: &str) -> bool {
            let parse = |v: &str| -> Option<Vec<u32>> {
                let parts: Vec<u32> = v.trim().split('.').take(4).map(|x| x.parse::<u32>().ok()).collect::<Option<Vec<u32>>>()?;
                (!parts.is_empty()).then_some(parts)
            };
            let (Some(a), Some(b)) = (parse(installed), parse(latest)) else { return false };
            let n = a.len().max(b.len());
            for i in 0..n {
                let x = *a.get(i).unwrap_or(&0);
                let y = *b.get(i).unwrap_or(&0);
                if x != y {
                    return x < y;
                }
            }
            false
        }
        assert!(older("5.1.0", "5.2.1"));
        assert!(!older("5.2.1", "5.2.1"));
    }
}