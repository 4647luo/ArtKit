//! 优动漫 PAINT / CSP 性能优化后端：
//! - 真实性能采样（整机每核心、进程/每线程 CPU、内存、GPU 引擎与显存）
//! - 独立参考内核基准（CPU 单线程 / CPU 多线程工作窃取 / D3D11 GPU / CPU+GPU 混合）
//! - 大尺寸笔刷参数评估与本地参数基线备份/恢复（JSON，不改软件笔刷文件）
//! - 智能资源调度（自动/手动性能模式：高负载时降低 ArtKit 非必要功能进程优先级并通知前端降动画；负载降低后恢复）
//! - 外部适配：CPU 单核响应（优先级）、CPU 多核并行（全部逻辑线程 / 仅物理核心亲和性）、
//!   GPU 加速（Windows 每应用高性能 GPU 偏好）；不注入 DLL、不 Hook、不修改绘画软件文件

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use artkit_plugin_api::guest::{emit_event, ok_json, Emit};
use artkit_plugin_api::protocol::RpcError;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use windows::Win32::Foundation::CloseHandle;
use windows::Win32::System::Threading::{
    GetPriorityClass, OpenProcess, SetPriorityClass, BELOW_NORMAL_PRIORITY_CLASS,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SET_INFORMATION,
};

use crate::adapt;
use crate::bench::{self, BrushAnalysis, BrushParams, TextureBenchParams};
use crate::monitor::{
    self, priority_class_for, priority_label, query_process_metrics, snapshot_artkit_plugin_processes,
    snapshot_targets, AppDef, GpuSample, GpuTracker, PerCoreTracker, ProcInfo, ThreadSample, ThreadTracker,
};
use crate::scan;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct AdaptProfile {
    /// normal（不提升）/ smart（高于标准）/ high（高）
    #[serde(default = "default_adapt_priority")]
    priority: String,
    /// all（全部逻辑线程）/ physical（每个物理核心只用一个线程，关闭 SMT 争用）
    #[serde(default = "default_affinity_mode")]
    affinity: String,
}

fn default_adapt_priority() -> String { "smart".into() }
fn default_affinity_mode() -> String { "all".into() }

impl Default for AdaptProfile {
    fn default() -> Self {
        Self { priority: default_adapt_priority(), affinity: default_affinity_mode() }
    }
}

fn normalize_adapt_profile(mut p: AdaptProfile) -> AdaptProfile {
    if !matches!(p.priority.as_str(), "normal" | "smart" | "high") {
        p.priority = default_adapt_priority();
    }
    if !matches!(p.affinity.as_str(), "all" | "physical") {
        p.affinity = default_affinity_mode();
    }
    p
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct BoostSettings {
    /// 手动提升绘画软件优先级时的默认档位：smart / high
    #[serde(default = "default_boost_mode")]
    mode: String,
    /// 调度模式：monitor（只监控）/ auto（自动性能模式）/ manual（手动性能模式）
    #[serde(default = "default_scheduler_mode")]
    scheduler_mode: String,
    #[serde(default = "default_high")]
    high_load_percent: u32,
    #[serde(default = "default_low")]
    low_load_percent: u32,
    /// CSP / 优动漫 已记住的外部适配档位（键为 csp / udm）；启动新进程时自动套用。
    #[serde(default)]
    adapt_profiles: HashMap<String, AdaptProfile>,
    /// 绘画软件启动后是否自动套用已记住的档位。
    #[serde(default = "default_true")]
    adapt_auto_apply: bool,
    /// 持续保持适配：检测到优先级/CPU 亲和性被软件或系统改回时重新套用（不会重新覆盖用户已点击的「恢复此软件默认」）。
    #[serde(default = "default_true")]
    adapt_keep_applied: bool,
    /// 一键适配推荐档：balanced（均衡）/ performance（性能优先）/ conservative（兼容保守）。
    #[serde(default = "default_adapt_preset")]
    adapt_preset: String,
}

fn default_boost_mode() -> String { "smart".into() }
fn default_scheduler_mode() -> String { "monitor".into() }
fn default_high() -> u32 { 55 }
fn default_low() -> u32 { 25 }
fn default_true() -> bool { true }
fn default_adapt_preset() -> String { "balanced".into() }

impl Default for BoostSettings {
    fn default() -> Self {
        Self {
            mode: default_boost_mode(),
            scheduler_mode: default_scheduler_mode(),
            high_load_percent: default_high(),
            low_load_percent: default_low(),
            adapt_profiles: HashMap::new(),
            adapt_auto_apply: default_true(),
            adapt_keep_applied: default_true(),
            adapt_preset: default_adapt_preset(),
        }
    }
}

impl BoostSettings {
    fn normalize(mut self) -> Self {
        if self.mode != "smart" && self.mode != "high" {
            self.mode = default_boost_mode();
        }
        if !matches!(self.scheduler_mode.as_str(), "monitor" | "auto" | "manual") {
            self.scheduler_mode = default_scheduler_mode();
        }
        self.high_load_percent = self.high_load_percent.clamp(20, 95);
        self.low_load_percent = self.low_load_percent.clamp(5, self.high_load_percent.saturating_sub(5));
        if !matches!(self.adapt_preset.as_str(), "balanced" | "performance" | "conservative") {
            self.adapt_preset = default_adapt_preset();
        }
        self.adapt_profiles.retain(|k, _| k == "csp" || k == "udm");
        for p in self.adapt_profiles.values_mut() {
            let normalized = normalize_adapt_profile(p.clone());
            *p = normalized;
        }
        self
    }
}

pub struct SampleState {
    pub per_core: PerCoreTracker,
    pub threads: ThreadTracker,
    pub gpu: GpuTracker,
    pub process_samples: HashMap<u32, (u64, Instant)>,
}

impl SampleState {
    fn new() -> Self {
        // 先建立一次每核心基线，避免第一次 live 返回空。
        let mut per_core = PerCoreTracker::default();
        let cores = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1);
        let _ = per_core.sample(cores);
        Self {
            per_core,
            threads: ThreadTracker::default(),
            gpu: GpuTracker::new(),
            process_samples: HashMap::new(),
        }
    }
}

struct Core {
    data_dir: PathBuf,
    settings: BoostSettings,
    sample: SampleState,
    /// 用户/自动适配设置过优先级的绘画软件 PID -> 原始优先级
    boosted_targets: HashMap<u32, u32>,
    /// 设置过 CPU 亲和性的绘画软件 PID -> 原始进程亲和性掩码
    affinity_restore: HashMap<u32, usize>,
    /// 设置过内存优先级 / 关闭能效节流的绘画软件 PID -> 原始状态（用于完整恢复）
    quality_restore: HashMap<u32, adapt::QualityRestore>,
    /// 提升过高优先级的最忙渲染线程：PID -> 线程 ID 与原始线程优先级（用于完整恢复）
    thread_boost: HashMap<u32, adapt::ThreadBoostRestore>,
    /// 已由自动适配套用过的 PID，避免每次 tick 重复设置或覆盖用户手动调整
    adapt_applied: HashSet<u32>,
    /// 自动性能模式在大笔刷高负载期间临时提升的前台绘画进程 PID（负载回落后完整恢复）
    auto_boost_pid: Option<u32>,
    /// 智能调度降低过的 ArtKit 功能进程 PID -> 原始优先级
    artkit_restore: HashMap<u32, u32>,
    pressure_active: bool,
    pressure_reason: String,
    pressure_since_ms: u64,
    high_streak: u32,
    low_streak: u32,
    scheduler_cpu: HashMap<u32, (u64, Instant)>,
    last_auto_sample_ms: u64,
    last_auto_cpu: f64,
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
    fn profiles_dir(&self) -> PathBuf {
        self.data_dir.join("profiles")
    }
}

#[path = "runtime.rs"]
mod runtime;
use runtime::*;

pub struct Plugin {
    core: Arc<Mutex<Core>>,
    started_at: Instant,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct LiveApp {
    pid: u32,
    app_id: String,
    name: String,
    exe_name: String,
    exe_path: String,
    priority: String,
    priority_class: u32,
    affinity_cores: u32,
    affinity_total: u32,
    affinity_restricted: bool,
    cpu_percent: Option<f64>,
    cores_equivalent: Option<f64>,
    working_set_mb: f64,
    private_mb: f64,
    peak_working_set_mb: f64,
    threads_observed: u32,
    threads_active: u32,
    top_threads: Vec<ThreadSample>,
    top_thread_share: Option<f64>,
    threads_sum_percent: f64,
    classification: String,
    gpu: GpuSample,
    warming_up: bool,
}

fn classify(cpu_percent: Option<f64>, active: u32, top_share: Option<f64>) -> &'static str {
    let Some(pct) = cpu_percent else { return "warming" };
    if pct < 20.0 {
        return "light";
    }
    let share = top_share.unwrap_or(0.0);
    if share >= 0.70 && active <= 2 {
        "single_thread_bound"
    } else if active >= 3 && share < 0.70 {
        "multi_thread"
    } else {
        "mixed"
    }
}

impl Plugin {
    pub fn new(data_dir: PathBuf) -> Result<Self, String> {
        std::fs::create_dir_all(&data_dir).map_err(|e| e.to_string())?;
        let settings = std::fs::read_to_string(data_dir.join("settings.json"))
            .ok()
            .and_then(|t| serde_json::from_str::<BoostSettings>(&t).ok())
            .unwrap_or_default()
            .normalize();
        let core = Arc::new(Mutex::new(Core {
            data_dir,
            settings,
            sample: SampleState::new(),
            boosted_targets: HashMap::new(),
            affinity_restore: HashMap::new(),
            quality_restore: HashMap::new(),
            thread_boost: HashMap::new(),
            adapt_applied: HashSet::new(),
            auto_boost_pid: None,
            artkit_restore: HashMap::new(),
            pressure_active: false,
            pressure_reason: String::new(),
            pressure_since_ms: 0,
            high_streak: 0,
            low_streak: 0,
            scheduler_cpu: HashMap::new(),
            last_auto_sample_ms: 0,
            last_auto_cpu: 0.0,
        }));
        let bg = Arc::clone(&core);
        std::thread::Builder::new()
            .name("artkit-perf-scheduler".into())
            .stack_size(256 * 1024)
            .spawn(move || {
                let mut tick: u64 = 0;
                loop {
                    std::thread::sleep(Duration::from_millis(1000));
                    let mut c = bg.lock().unwrap_or_else(|e| e.into_inner());
                    run_auto_scheduler_tick(&mut c);
                    // 每 4 秒跟随一次热点渲染线程，避免频繁 80ms 采样影响绘制。
                    tick = tick.wrapping_add(1);
                    if tick % 4 == 0 {
                        follow_hot_thread_tick(&mut c);
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(Self { core, started_at: Instant::now() })
    }

    fn scheduler_value(c: &Core) -> Value {
        json!({
            "mode": c.settings.scheduler_mode,
            "pressureActive": c.pressure_active,
            "pressureReason": c.pressure_reason,
            "pressureSinceMs": c.pressure_since_ms,
            "highLoadPercent": c.settings.high_load_percent,
            "lowLoadPercent": c.settings.low_load_percent,
            "lastAutoCpuPercent": c.last_auto_cpu,
            "lastAutoSampleMs": c.last_auto_sample_ms,
            "loweredProcessCount": c.artkit_restore.len(),
            "boostedTargets": c.boosted_targets.len(),
            "note": "自动/手动性能模式只降低 ArtKit 自有后台功能进程（素材库、找参考等）与自身采样后端的优先级，并通知主界面关闭动画；不会修改优动漫/CSP 优先级、系统服务或注册表。CSP/优动漫的外部适配请使用「软件适配」页单独开启。",
        })
    }

    fn adapt_value(c: &Core) -> Value {
        let profiles: serde_json::Map<String, Value> = c
            .settings
            .adapt_profiles
            .iter()
            .map(|(k, v)| (k.clone(), serde_json::to_value(v).unwrap_or(Value::Null)))
            .collect();
        json!({
            "profiles": profiles,
            "autoApply": c.settings.adapt_auto_apply,
            "keepApplied": c.settings.adapt_keep_applied,
            "preset": c.settings.adapt_preset,
            "autoAppliedPids": c.adapt_applied.iter().copied().collect::<Vec<u32>>(),
            "restorePending": {
                "priority": c.boosted_targets.len(),
                "affinity": c.affinity_restore.len(),
            }
        })
    }

    fn settings_value(&self) -> Value {
        let c = self.core.lock().unwrap_or_else(|e| e.into_inner());
        json!({ "ok": true, "mode": c.settings.mode, "scheduler": Self::scheduler_value(&c), "adapt": Self::adapt_value(&c) })
    }

    fn set_settings(&self, params: &Value) -> Result<Value, String> {
        let mut c = self.core.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(mode) = params.get("mode").and_then(|v| v.as_str()) {
            if mode != "smart" && mode != "high" {
                return Err("未知的优先级模式".into());
            }
            c.settings.mode = mode.to_string();
        }
        if let Some(m) = params.get("schedulerMode").and_then(|v| v.as_str()) {
            if !matches!(m, "monitor" | "auto" | "manual") {
                return Err("未知的调度模式".into());
            }
            c.settings.scheduler_mode = m.to_string();
            c.high_streak = 0;
            c.low_streak = 0;
            if m == "manual" {
                apply_pressure(&mut c, true, "手动性能模式");
            } else if c.pressure_active {
                apply_pressure(&mut c, false, if m == "monitor" { "性能监控模式" } else { "自动性能模式待机" });
            }
        }
        if let Some(v) = params.get("highLoadPercent").and_then(|v| v.as_u64()) {
            c.settings.high_load_percent = (v as u32).clamp(20, 95);
        }
        if let Some(v) = params.get("lowLoadPercent").and_then(|v| v.as_u64()) {
            c.settings.low_load_percent = (v as u32).clamp(5, c.settings.high_load_percent.saturating_sub(5));
        }
        if let Some(v) = params.get("adaptAutoApply").and_then(|v| v.as_bool()) {
            c.settings.adapt_auto_apply = v;
        }
        if let Some(v) = params.get("adaptKeepApplied").and_then(|v| v.as_bool()) {
            c.settings.adapt_keep_applied = v;
        }
        if let Some(p) = params.get("adaptPreset").and_then(|v| v.as_str()) {
            if !matches!(p, "balanced" | "performance" | "conservative") {
                return Err("未知的推荐档位".into());
            }
            c.settings.adapt_preset = p.to_string();
            // 档位是「已记住的适配」：同步写入 CSP / 优动漫的 CPU 档位，开启启动时自动套用时
            // 立即在本次保存里 try_apply 到正在运行的软件（不再只影响下一次手动一键适配）。
            let prof = adapt_preset_profile(p);
            for id in ["csp", "udm"] {
                c.settings.adapt_profiles.insert(id.to_string(), prof.clone());
            }
        }
        c.settings = c.settings.clone().normalize();
        c.save_settings()?;
        // 打开「启动时自动套用」时立即尝试一次，无需等待下一次每秒调度。
        if c.settings.adapt_auto_apply {
            run_adapt_tick(&mut c);
        }
        drop(c);
        Ok(self.settings_value())
    }

    fn restore_original(&self) -> Value {
        let mut c = self.core.lock().unwrap_or_else(|e| e.into_inner());
        apply_pressure(&mut c, false, "");
        let (restored_boosted, restored_affinity) = restore_runtime_processes(&mut c);
        let data_dir = c.data_dir.clone();
        let restored_gpu = adapt::restore_all_gpu_preferences(&data_dir);
        c.settings.adapt_profiles.clear();
        c.settings.scheduler_mode = "monitor".into();
        let _ = c.save_settings();
        json!({
            "ok": true,
            "restoredBoostedProcesses": restored_boosted,
            "restoredAffinityProcesses": restored_affinity,
            "restoredGpuPreferences": restored_gpu,
            "scheduler": Self::scheduler_value(&c),
            "adapt": Self::adapt_value(&c),
            "message": format!("已恢复：优先级 {} 个进程、CPU 亲和性 {} 个进程、内存优先级与能效节流状态、GPU 偏好 {} 项；并关闭自动适配。", restored_boosted, restored_affinity, restored_gpu),
        })
    }

    fn live_value(&self, params: &Value) -> Value {
        let wanted: Option<Vec<String>> = params
            .get("appIds")
            .and_then(|v| v.as_array())
            .map(|a| a.iter().filter_map(|x| x.as_str().map(|s| s.to_string())).collect());
        let running = snapshot_targets();
        let now = Instant::now();
        let total_cores = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1) as u32;
        let mut c = self.core.lock().unwrap_or_else(|e| e.into_inner());

        let per_core = c.sample.per_core.sample(total_cores as usize);
        let system_cpu = if per_core.is_empty() {
            None
        } else {
            Some(((per_core.iter().sum::<f64>() / per_core.len() as f64) * 10.0).round() / 10.0)
        };
        let pids: HashSet<u32> = running
            .iter()
            .filter(|(_, d)| wanted.as_ref().map(|w| w.iter().any(|x| x == d.id)).unwrap_or(true))
            .map(|(p, _)| p.pid)
            .collect();
        let thread_summaries = c.sample.threads.sample(&pids, now);
        let gpu_map = c.sample.gpu.sample();
        let gpu_counter_ok = c.sample.gpu.available;

        let mut apps = Vec::new();
        let mut alive_pids = Vec::new();
        for (p, def) in &running {
            if wanted.as_ref().map(|w| !w.iter().any(|x| x == def.id)).unwrap_or(false) {
                continue;
            }
            alive_pids.push(p.pid);
            let Some(m) = query_process_metrics(p.pid) else { continue };
            let prev = c.sample.process_samples.get(&p.pid).copied();
            let warming = prev.is_none();
            let cpu_percent = match prev {
                Some((prev_cpu, prev_t)) => {
                    let dt = now.duration_since(prev_t).as_secs_f64();
                    if dt > 0.05 && m.cpu_100ns >= prev_cpu {
                        let d_ms = (m.cpu_100ns - prev_cpu) as f64 / 10_000.0;
                        Some(((d_ms / (dt * 1000.0)) * 100.0).min(6400.0))
                    } else {
                        None
                    }
                }
                None => None,
            };
            c.sample.process_samples.insert(p.pid, (m.cpu_100ns, now));
            let th = thread_summaries.get(&p.pid);
            let observed = th.map(|t| t.observed).unwrap_or(0);
            let active = th.map(|t| t.active).unwrap_or(0);
            let top = th.map(|t| t.top.clone()).unwrap_or_default();
            let share = th.and_then(|t| if t.sum_percent > 0.5 { Some(t.top_share) } else { None });
            let threads_sum = th.map(|t| t.sum_percent).unwrap_or(0.0);
            let gpu = gpu_map.get(&p.pid).cloned().unwrap_or_else(|| GpuSample {
                available: gpu_counter_ok,
                engines: Vec::new(),
                total_percent: 0.0,
                dedicated_mem_mb: 0.0,
                shared_mem_mb: 0.0,
                warming_up: true,
            });
            let classification = classify(cpu_percent, active, share).to_string();
            apps.push(LiveApp {
                pid: p.pid,
                app_id: def.id.to_string(),
                name: def.name.to_string(),
                exe_name: p.exe_name.clone(),
                exe_path: p.path.clone(),
                priority: priority_label(m.priority_class).to_string(),
                priority_class: m.priority_class,
                affinity_cores: m.affinity_cores,
                affinity_total: m.affinity_total,
                affinity_restricted: m.affinity_restricted,
                cpu_percent: cpu_percent.map(|v| (v * 10.0).round() / 10.0),
                cores_equivalent: cpu_percent.map(|v| ((v / 100.0) * 100.0).round() / 100.0),
                working_set_mb: (m.working_set_mb * 10.0).round() / 10.0,
                private_mb: (m.private_mb * 10.0).round() / 10.0,
                peak_working_set_mb: (m.peak_working_set_mb * 10.0).round() / 10.0,
                threads_observed: observed,
                threads_active: active,
                top_threads: top,
                top_thread_share: share.map(|v| (v * 100.0).round() / 100.0),
                threads_sum_percent: threads_sum,
                classification,
                gpu,
                warming_up: warming,
            });
        }
        c.sample.process_samples.retain(|pid, _| alive_pids.contains(pid));
        let scheduler = Self::scheduler_value(&c);
        json!({
            "ok": true,
            "cpuCores": total_cores,
            "systemCpuPercent": system_cpu,
            "perCore": per_core,
            "apps": apps,
            "scheduler": scheduler,
            "sampledAtMs": self.started_at.elapsed().as_millis() as u64,
        })
    }

    fn apply_boost(&self, params: &Value) -> Result<Value, String> {
        let pid = params.get("pid").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
        if pid == 0 {
            return Err("缺少进程 PID".into());
        }
        let mode = params.get("mode").and_then(|v| v.as_str()).unwrap_or("smart");
        if !matches!(mode, "smart" | "high" | "restore") {
            return Err("未知的优先级模式".into());
        }
        let def = snapshot_targets()
            .into_iter()
            .find(|(p, _)| p.pid == pid)
            .map(|(_, d)| d)
            .ok_or_else(|| "该进程已退出或不是受支持的绘画软件".to_string())?;
        let orig = set_process_priority(pid, priority_class_for(mode))
            .map_err(|e| format!("调整 {} 优先级失败：{e}", def.name))?;
        let mut c = self.core.lock().unwrap_or_else(|e| e.into_inner());
        if mode == "restore" {
            c.boosted_targets.remove(&pid);
        } else {
            c.boosted_targets.entry(pid).or_insert(orig);
        }
        // 手动改优先级不覆盖用户单独设置的 CPU 亲和性。
        let restored_affinity = false;
        drop(c);
        Ok(json!({
            "ok": true,
            "pid": pid,
            "appId": def.id,
            "appName": def.name,
            "mode": mode,
            "priority": priority_label(priority_class_for(mode).0 as u32),
            "restoredAffinity": restored_affinity,
            "message": if mode == "restore" {
                format!("{} 已恢复为原始优先级", def.name)
            } else if mode == "high" {
                format!("{} 已设为高优先级", def.name)
            } else {
                format!("{} 已设为高于标准优先级", def.name)
            },
        }))
    }

    /// 一键/分项套用 CSP / 优动漫外部适配：保存档位，设置 GPU 偏好，并对当前已运行进程立即生效。
    fn adapt_apply(&self, params: &Value) -> Result<Value, String> {
        let app_id = params.get("appId").and_then(|v| v.as_str()).unwrap_or("");
        if !matches!(app_id, "csp" | "udm") {
            return Err("软件适配只支持 CSP（csp）与优动漫 PAINT（udm）".into());
        }
        let def = monitor::app_by_id(app_id).ok_or_else(|| "未知的绘画软件".to_string())?;
        let priority = params.get("priority").and_then(|v| v.as_str()).unwrap_or("smart");
        if !matches!(priority, "normal" | "smart" | "high") {
            return Err("未知的优先级档位".into());
        }
        let affinity = params.get("affinity").and_then(|v| v.as_str()).unwrap_or("all");
        if !matches!(affinity, "all" | "physical") {
            return Err("未知的 CPU 亲和性档位".into());
        }
        let gpu = params.get("gpu").and_then(|v| v.as_str()).unwrap_or("skip");
        if !matches!(gpu, "skip" | "high" | "default") {
            return Err("未知的 GPU 偏好操作".into());
        }
        let running = snapshot_targets();
        let report = scan::scan_install(def, &running);
        if !report.found {
            return Err(format!("未找到 {} 的安装文件，无法套用适配", def.name));
        }
        let profile = normalize_adapt_profile(AdaptProfile { priority: priority.to_string(), affinity: affinity.to_string() });
        let (data_dir, auto_apply) = {
            let mut c = self.core.lock().unwrap_or_else(|e| e.into_inner());
            c.settings.adapt_profiles.insert(app_id.to_string(), profile.clone());
            c.save_settings()?;
            (c.data_dir.clone(), c.settings.adapt_auto_apply)
        };
        // 只有明确要求时才改 Windows 图形偏好；一键适配（gpu=skip）不碰注册表。
        let gpu_result = if gpu == "skip" {
            None
        } else {
            Some(adapt::set_gpu_preference(&report.path, gpu, &data_dir)?)
        };

        let pids: Vec<u32> = running.iter().filter(|(_, d)| d.id == app_id).map(|(p, _)| p.pid).collect();
        let mut applied = 0usize;
        let mut cores_now = 0u32;
        let mut last_error: Option<String> = None;
        {
            let mut c = self.core.lock().unwrap_or_else(|e| e.into_inner());
            for pid in &pids {
                // 若该进程正处于自动性能模式临时提升中，交给显式档位接管，避免后续恢复时覆盖新档位。
                if c.auto_boost_pid == Some(*pid) {
                    c.auto_boost_pid = None;
                }
                // 强制重新套用：即便之前自动套过，这次分项修改也要立即生效。
                c.adapt_applied.remove(pid);
                match apply_profile_to_pid(&mut c, *pid, &profile) {
                    Ok((cores, _)) => {
                        c.adapt_applied.insert(*pid);
                        applied += 1;
                        cores_now = cores;
                    }
                    Err(e) => last_error = Some(e),
                }
            }
        }
        let gpu_info = gpu_result.unwrap_or_else(|| adapt::gpu_pref_info(&report.path));
        let profile_label = format!(
            "{} + {}{}",
            match profile.priority.as_str() {
                "high" => "高优先级",
                "normal" => "不提升优先级",
                _ => "高于标准优先级",
            },
            if profile.affinity == "physical" { "仅物理核心" } else { "全部逻辑线程" },
            if profile.priority == "normal" { "" } else { "、高内存页优先级、关闭能效节流、1ms 计时精度" }
        );
        let message = if applied > 0 {
            format!(
                "{} 已套用并记住：{}；仅调整当前进程调度，不注入、不改软件文件；共 {} 个核心。",
                def.name, profile_label, cores_now
            )
        } else if pids.is_empty() {
            if auto_apply {
                format!("{} 当前未运行：已记住 {}；下次启动后 1 秒内自动套用。", def.name, profile_label)
            } else {
                format!("{} 当前未运行：已记住 {}；「启动时自动套用」已关闭，启动后可手动点一次套用。", def.name, profile_label)
            }
        } else {
            format!("已记住 {} 的适配，但当前进程套用失败：{}", def.name, last_error.unwrap_or_else(|| "未知错误".into()))
        };
        Ok(json!({
            "ok": true,
            "appId": app_id,
            "appName": def.name,
            "profile": profile,
            "appliedPids": applied,
            "cores": cores_now,
            "gpuPref": gpu_info,
            "message": message,
        }))
    }

    /// 把当前推荐档位立即套用到 CSP 与优动漫 PAINT（运行中的进程立即生效，未运行的记住档位）。
    fn adapt_apply_preset(&self) -> Value {
        let preset = {
            let c = self.core.lock().unwrap_or_else(|e| e.into_inner());
            c.settings.adapt_preset.clone()
        };
        let prof = adapt_preset_profile(&preset);
        let mut applied = 0u32;
        let mut notes: Vec<String> = Vec::new();
        let mut results: Vec<Value> = Vec::new();
        for app_id in ["csp", "udm"] {
            match self.adapt_apply(&json!({ "appId": app_id, "priority": prof.priority, "affinity": prof.affinity, "gpu": "skip" })) {
                Ok(v) => {
                    applied += v.get("appliedPids").and_then(|x| x.as_u64()).unwrap_or(0) as u32;
                    if let Some(m) = v.get("message").and_then(|x| x.as_str()) {
                        notes.push(m.to_string());
                    }
                    results.push(v);
                }
                Err(e) => {
                    notes.push(e.clone());
                    results.push(json!({ "ok": false, "appId": app_id, "message": e }));
                }
            }
        }
        let mut c = self.core.lock().unwrap_or_else(|e| e.into_inner());
        c.settings.adapt_preset = preset.clone();
        let prof2 = prof.clone();
        for id in ["csp", "udm"] {
            c.settings.adapt_profiles.insert(id.to_string(), prof2.clone());
        }
        let _ = c.save_settings();
        drop(c);
        json!({
            "ok": true,
            "preset": preset,
            "appliedPids": applied,
            "results": results,
            "message": if notes.is_empty() {
                format!("已按「{}」档位保存设置；CSP / 优动漫未安装或未运行，会在启动后自动套用。", preset)
            } else {
                notes.join(" ")
            },
        })
    }

    /// 仅修改 Windows 每应用 GPU 偏好，不改变 CPU 适配档位。
    fn adapt_gpu(&self, params: &Value) -> Result<Value, String> {
        let app_id = params.get("appId").and_then(|v| v.as_str()).unwrap_or("");
        if !matches!(app_id, "csp" | "udm") {
            return Err("GPU 偏好只支持 CSP 与优动漫 PAINT".into());
        }
        let mode = params.get("mode").and_then(|v| v.as_str()).unwrap_or("high");
        if !matches!(mode, "high" | "default") {
            return Err("未知的 GPU 偏好模式".into());
        }
        let def = monitor::app_by_id(app_id).ok_or_else(|| "未知的绘画软件".to_string())?;
        let running = snapshot_targets();
        let report = scan::scan_install(def, &running);
        if !report.found {
            return Err(format!("未找到 {} 的安装文件", def.name));
        }
        let data_dir = {
            let c = self.core.lock().unwrap_or_else(|e| e.into_inner());
            c.data_dir.clone()
        };
        let info = adapt::set_gpu_preference(&report.path, mode, &data_dir)?;
        Ok(json!({
            "ok": true,
            "appId": app_id,
            "appName": def.name,
            "gpuPref": info,
            "message": format!("{} 的 Windows 图形偏好已设为「{}」；重启软件后生效（双显卡机型可确保走高性能独显）。", def.name, info.label),
        }))
    }

    /// 恢复单个软件的默认状态：移除自动适配档位，恢复当前进程优先级/亲和性与 GPU 原始偏好。
    fn adapt_reset(&self, params: &Value) -> Result<Value, String> {
        let app_id = params.get("appId").and_then(|v| v.as_str()).unwrap_or("");
        if !matches!(app_id, "csp" | "udm") {
            return Err("软件适配只支持 CSP 与优动漫 PAINT".into());
        }
        let def = monitor::app_by_id(app_id).ok_or_else(|| "未知的绘画软件".to_string())?;
        let running = snapshot_targets();
        let report = scan::scan_install(def, &running);
        let data_dir = {
            let mut c = self.core.lock().unwrap_or_else(|e| e.into_inner());
            c.settings.adapt_profiles.remove(app_id);
            c.save_settings()?;
            let pids: Vec<u32> = running.iter().filter(|(_, d)| d.id == app_id).map(|(p, _)| p.pid).collect();
            for pid in &pids {
                c.adapt_applied.remove(pid);
                if c.auto_boost_pid == Some(*pid) {
                    c.auto_boost_pid = None;
                }
                if let Some(orig_mask) = c.affinity_restore.remove(pid) {
                    let _ = adapt::set_process_affinity(*pid, orig_mask);
                }
                if let Some(orig) = c.boosted_targets.remove(pid) {
                    let _ = set_process_priority_raw(*pid, orig);
                }
                if let Some(snap) = c.quality_restore.remove(pid) {
                    adapt::restore_runtime_quality(*pid, snap);
                }
            }
            c.data_dir.clone()
        };
        let gpu_restored = if report.found {
            adapt::restore_gpu_preference(&report.path, &data_dir)?
        } else {
            None
        };
        let gpu_info = if report.found { adapt::gpu_pref_info(&report.path) } else { report.gpu_pref.clone() };
        Ok(json!({
            "ok": true,
            "appId": app_id,
            "appName": def.name,
            "gpuPref": gpu_info,
            "gpuRestored": gpu_restored.is_some(),
            "message": format!(
                "{} 已恢复：移除自动适配档位，恢复当前进程的原始优先级、CPU 亲和性、内存页优先级与能效节流状态{}。",
                def.name,
                if gpu_restored.is_some() { "，并恢复 Windows GPU 原始偏好" } else { "" }
            ),
        }))
    }

    fn benchmark(&self, params: &Value) -> Value {
        let width = params.get("width").and_then(|v| v.as_u64()).unwrap_or(1024) as usize;
        let height = params.get("height").and_then(|v| v.as_u64()).unwrap_or(1024) as usize;
        let runs = params.get("runs").and_then(|v| v.as_u64()).unwrap_or(3) as usize;
        let report = bench::run_benchmark(width, height, runs);
        serde_json::to_value(report).unwrap_or_else(|_| json!({ "ok": false, "error": "序列化基准结果失败" }))
    }

    fn analyze_brush(&self, params: &Value) -> Result<Value, String> {
        let p: BrushParams = serde_json::from_value(params.clone()).map_err(|e| format!("笔刷参数无效：{e}"))?;
        let analysis = bench::analyze_brush(&p);
        serde_json::to_value(analysis).map_err(|e| e.to_string())
    }

    fn texture_benchmark(&self, params: &Value) -> Result<Value, String> {
        let p: TextureBenchParams =
            serde_json::from_value(params.clone()).map_err(|e| format!("纹理笔刷参数无效：{e}"))?;
        let report = bench::run_texture_benchmark(&p);
        serde_json::to_value(report).map_err(|e| e.to_string())
    }

    fn profiles_list(&self) -> Value {
        let c = self.core.lock().unwrap_or_else(|e| e.into_inner());
        let dir = c.profiles_dir();
        let mut items: Vec<Value> = Vec::new();
        if let Ok(rd) = std::fs::read_dir(&dir) {
            for e in rd.flatten() {
                let path = e.path();
                if !path.extension().map(|x| x == "json").unwrap_or(false) {
                    continue;
                }
                if let Ok(text) = std::fs::read_to_string(&path) {
                    if let Ok(v) = serde_json::from_str::<Value>(&text) {
                        items.push(v);
                    }
                }
            }
        }
        items.sort_by(|a, b| {
            let ta = a.get("createdAtMs").and_then(|v| v.as_u64()).unwrap_or(0);
            let tb = b.get("createdAtMs").and_then(|v| v.as_u64()).unwrap_or(0);
            tb.cmp(&ta)
        });
        json!({ "ok": true, "profiles": items, "dir": dir.to_string_lossy() })
    }

    fn profile_save(&self, params: &Value) -> Result<Value, String> {
        let p: BrushParams = params.get("params").cloned().ok_or_else(|| "缺少笔刷参数".to_string())
            .and_then(|v| serde_json::from_value::<BrushParams>(v).map_err(|e| e.to_string()))?;
        let analysis: Option<BrushAnalysis> = params
            .get("analysis")
            .cloned()
            .and_then(|v| serde_json::from_value::<BrushAnalysis>(v).ok());
        let created = epoch_ms();
        let id = format!("profile-{created}");
        let name = if p.name.trim().is_empty() { "未命名笔刷".to_string() } else { p.name.trim().to_string() };
        let record = json!({
            "id": id,
            "name": name,
            "createdAtMs": created,
            "params": p,
            "measuredMs": analysis.as_ref().map(|a| a.measured_ms),
            "score": analysis.as_ref().map(|a| a.score),
            "level": analysis.as_ref().map(|a| a.level.clone()),
            "note": "ArtKit 本地笔刷参数基线（只保存你填写的参数与参考内核实测结果），不会修改软件内笔刷素材或预设。",
        });
        let c = self.core.lock().unwrap_or_else(|e| e.into_inner());
        let dir = c.profiles_dir();
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let file = dir.join(format!("{id}.json"));
        let text = serde_json::to_string_pretty(&record).map_err(|e| e.to_string())?;
        std::fs::write(&file, text).map_err(|e| e.to_string())?;
        Ok(json!({ "ok": true, "profile": record }))
    }

    fn profile_delete(&self, params: &Value) -> Result<Value, String> {
        let id = params.get("id").and_then(|v| v.as_str()).unwrap_or("");
        if id.is_empty() || id.contains("..") || id.contains('/') || id.contains('\\') {
            return Err("无效的基线 ID".into());
        }
        let c = self.core.lock().unwrap_or_else(|e| e.into_inner());
        let file = c.profiles_dir().join(format!("{id}.json"));
        if file.exists() {
            std::fs::remove_file(file).map_err(|e| e.to_string())?;
        }
        Ok(json!({ "ok": true }))
    }

    pub fn handle(&self, method: &str, params: Value, _emit: &Emit<'_>) -> Result<Value, RpcError> {
        match method {
            "lifecycle.activate" => Ok(json!({
                "ok": true,
                "plugin": monitor::PLUGIN_ID,
                "version": VERSION,
                "apiVersion": artkit_plugin_api::SUPPORTED_API_VERSION,
            })),
            "lifecycle.configure" => Ok(json!({ "ok": true })),
            "lifecycle.deactivate" => {
                let mut c = self.core.lock().unwrap_or_else(|e| e.into_inner());
                apply_pressure(&mut c, false, "");
                // 退出功能时恢复进程级改动，避免绘画软件停在临时优先级/亲和性上；已记住的档位与 GPU 偏好保留。
                let _ = restore_runtime_processes(&mut c);
                Ok(json!({ "ok": true }))
            }
            "lifecycle.health" => Ok(json!({
                "ok": true,
                "plugin": monitor::PLUGIN_ID,
                "version": VERSION,
                "uptimeMs": self.started_at.elapsed().as_millis() as u64,
            })),
            "brush.scan" => {
                let mut v = scan::scan_value();
                let c = self.core.lock().unwrap_or_else(|e| e.into_inner());
                v["adaptProfiles"] = serde_json::to_value(&c.settings.adapt_profiles).unwrap_or_else(|_| json!({}));
                v["adaptAppliedPids"] = json!(c.adapt_applied.iter().copied().collect::<Vec<u32>>());
                Ok(ok_json(&v)?)
            }
            "brush.live" => Ok(ok_json(&self.live_value(&params))?),
            "brush.settings" => Ok(ok_json(&self.settings_value())?),
            "brush.settings.set" => Ok(ok_json(&self.set_settings(&params).map_err(RpcError::invalid_params)?)?),
            "brush.scheduler.restore" => Ok(ok_json(&self.restore_original())?),
            "brush.apply" => Ok(ok_json(&self.apply_boost(&params).map_err(RpcError::internal)?)?),
            "brush.adapt.apply" => Ok(ok_json(&self.adapt_apply(&params).map_err(RpcError::internal)?)?),
            "brush.adapt.applyPreset" => Ok(ok_json(&self.adapt_apply_preset())?),
            "brush.adapt.gpu" => Ok(ok_json(&self.adapt_gpu(&params).map_err(RpcError::internal)?)?),
            "brush.adapt.reset" => Ok(ok_json(&self.adapt_reset(&params).map_err(RpcError::internal)?)?),
            "brush.benchmark" => Ok(ok_json(&self.benchmark(&params))?),
            "brush.analyze" => Ok(ok_json(&self.analyze_brush(&params).map_err(RpcError::invalid_params)?)?),
            "brush.textureBench" => Ok(ok_json(&self.texture_benchmark(&params).map_err(RpcError::invalid_params)?)?),
            "brush.profiles.list" => Ok(ok_json(&self.profiles_list())?),
            "brush.profiles.save" => Ok(ok_json(&self.profile_save(&params).map_err(RpcError::internal)?)?),
            "brush.profiles.delete" => Ok(ok_json(&self.profile_delete(&params).map_err(RpcError::internal)?)?),
            other => Err(RpcError::method_not_found(other)),
        }
    }

    pub fn on_event(&self, _event: &str, _data: Value, _emit: &Emit<'_>) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adapt_profiles_normalize_rejects_unknown_values() {
        let mut s = BoostSettings::default();
        s.adapt_profiles.insert("csp".into(), AdaptProfile { priority: "turbo".into(), affinity: "weird".into() });
        s.adapt_profiles.insert("udm".into(), AdaptProfile { priority: "high".into(), affinity: "physical".into() });
        s.adapt_profiles.insert("other".into(), AdaptProfile::default());
        let s = s.normalize();
        assert_eq!(s.adapt_profiles.len(), 2);
        let csp = s.adapt_profiles.get("csp").unwrap();
        assert_eq!(csp.priority, "smart");
        assert_eq!(csp.affinity, "all");
        let udm = s.adapt_profiles.get("udm").unwrap();
        assert_eq!(udm.priority, "high");
        assert_eq!(udm.affinity, "physical");
    }

    #[test]
    fn recommended_presets_map_to_expected_cpu_profiles() {
        let balanced = adapt_preset_profile("balanced");
        assert_eq!((balanced.priority.as_str(), balanced.affinity.as_str()), ("smart", "all"));
        let perf = adapt_preset_profile("performance");
        assert_eq!((perf.priority.as_str(), perf.affinity.as_str()), ("high", "all"));
        let safe = adapt_preset_profile("conservative");
        assert_eq!((safe.priority.as_str(), safe.affinity.as_str()), ("normal", "all"));
    }

    #[test]
    fn settings_normalize_rejects_unknown_mode() {
        let s = BoostSettings { mode: "turbo".into(), scheduler_mode: "weird".into(), ..Default::default() }.normalize();
        assert_eq!(s.mode, "smart");
        assert_eq!(s.scheduler_mode, "monitor");
        let s = BoostSettings { mode: "high".into(), scheduler_mode: "auto".into(), ..Default::default() }.normalize();
        assert_eq!(s.mode, "high");
        assert_eq!(s.scheduler_mode, "auto");
    }

    #[test]
    fn priority_classes_are_mapped() {
        assert_eq!(priority_class_for("smart"), windows::Win32::System::Threading::ABOVE_NORMAL_PRIORITY_CLASS);
        assert_eq!(priority_class_for("high"), windows::Win32::System::Threading::HIGH_PRIORITY_CLASS);
        assert_eq!(
            priority_class_for("restore"),
            windows::Win32::System::Threading::NORMAL_PRIORITY_CLASS
        );
        assert_eq!(priority_class_for("below"), BELOW_NORMAL_PRIORITY_CLASS);
    }

    #[test]
    fn classification_separates_single_and_multi_thread() {
        assert_eq!(classify(None, 0, None), "warming");
        assert_eq!(classify(Some(8.0), 1, Some(1.0)), "light");
        assert_eq!(classify(Some(98.0), 1, Some(0.92)), "single_thread_bound");
        assert_eq!(classify(Some(240.0), 5, Some(0.35)), "multi_thread");
        assert_eq!(classify(Some(70.0), 2, Some(0.55)), "mixed");
    }

    #[test]
    fn cpu_multi_matches_single_checksum() {
        let r = bench::run_benchmark(256, 256, 1);
        assert!(r.ok);
        assert!(r.exact_match_multi, "multi-thread checksum must match single-thread");
        assert!(r.threads >= 1);
    }

    #[test]
    fn profile_apply_and_restore_round_trip_on_self() {
        let dir = std::env::temp_dir().join(format!("artkit-bb-adapt-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let plugin = Plugin::new(dir.clone()).expect("plugin init");
        let pid = std::process::id();
        let orig = query_process_metrics(pid).expect("self metrics");
        let topo = adapt::cpu_topology();
        {
            let mut c = plugin.core.lock().unwrap_or_else(|e| e.into_inner());
            let profile = AdaptProfile { priority: "smart".into(), affinity: "physical".into() };
            let (cores, priority_changed) = apply_profile_to_pid(&mut c, pid, &profile).expect("apply profile to self");
            assert!(priority_changed);
            assert!(cores >= 1);
            if topo.smt_enabled {
                assert_eq!(cores, topo.physical_cores, "仅物理核心档应只保留每个物理核心的一个线程");
            }
            let after = query_process_metrics(pid).expect("self metrics after");
            assert_eq!(after.priority_class, 0x8000, "smart 档应设为高于标准优先级");
            if topo.smt_enabled {
                assert!(after.affinity_cores <= topo.physical_cores, "仅物理核心档不能超过物理核心数");
            }
            let (restored_boosted, restored_affinity) = restore_runtime_processes(&mut c);
            assert!(restored_boosted >= 1);
            assert!(restored_affinity >= 1);
            let restored = query_process_metrics(pid).expect("self metrics restored");
            assert_eq!(restored.priority_class, orig.priority_class, "优先级必须还原");
            assert_eq!(restored.affinity_cores, orig.affinity_cores, "亲和性必须还原");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}