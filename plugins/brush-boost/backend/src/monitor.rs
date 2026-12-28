//! 真实性能采样：整机每核心 CPU、目标进程 CPU/每线程 CPU/内存、GPU 引擎与显存（Windows PDH）。

use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::time::Instant;

use serde::Serialize;
use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, FILETIME, HANDLE};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, Thread32First, Thread32Next,
    PROCESSENTRY32W, TH32CS_SNAPPROCESS, TH32CS_SNAPTHREAD, THREADENTRY32,
};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows::Win32::System::Performance::{
    PdhAddEnglishCounterW, PdhCloseQuery, PdhCollectQueryData, PdhGetFormattedCounterArrayW,
    PdhOpenQueryW, PDH_FMT_COUNTERVALUE_ITEM_W, PDH_FMT_DOUBLE, PDH_MORE_DATA,
};
use windows::Win32::System::ProcessStatus::{
    GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX,
};
use windows::Win32::System::Threading::{
    GetPriorityClass, GetProcessAffinityMask, GetProcessTimes, GetThreadTimes, OpenProcess, OpenThread,
    QueryFullProcessImageNameW, ABOVE_NORMAL_PRIORITY_CLASS, HIGH_PRIORITY_CLASS,
    NORMAL_PRIORITY_CLASS, PROCESS_NAME_FORMAT, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SET_INFORMATION,
    THREAD_QUERY_LIMITED_INFORMATION,
};

pub const PLUGIN_ID: &str = "com.artkit.brush-boost";

#[derive(Clone, Copy, Debug)]
pub struct AppDef {
    pub id: &'static str,
    pub name: &'static str,
    pub exes: &'static [&'static str],
}

pub const APPS: &[AppDef] = &[
    AppDef { id: "csp", name: "Clip Studio Paint", exes: &["clipstudiopaint.exe"] },
    AppDef { id: "udm", name: "优动漫 PAINT", exes: &["udmpaintpro.exe", "udmpaintex.exe"] },
];

pub fn app_by_id(id: &str) -> Option<&'static AppDef> {
    APPS.iter().find(|a| a.id == id)
}

pub fn wide(s: &str) -> Vec<u16> {
    std::ffi::OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
}

pub fn from_wide(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

pub fn filetime_u64(ft: FILETIME) -> u64 {
    ((ft.dwHighDateTime as u64) << 32) | ft.dwLowDateTime as u64
}

pub fn priority_label(class: u32) -> &'static str {
    match class {
        0x20 => "标准",
        0x8000 => "高于标准",
        0x80 => "高",
        0x40 => "空闲",
        0x4000 => "低于标准",
        0x100 => "实时",
        _ => "未知",
    }
}

pub fn priority_class_for(mode: &str) -> windows::Win32::System::Threading::PROCESS_CREATION_FLAGS {
    match mode {
        "high" => HIGH_PRIORITY_CLASS,
        "restore" => NORMAL_PRIORITY_CLASS,
        "below" => windows::Win32::System::Threading::BELOW_NORMAL_PRIORITY_CLASS,
        "idle" => windows::Win32::System::Threading::IDLE_PRIORITY_CLASS,
        _ => ABOVE_NORMAL_PRIORITY_CLASS,
    }
}

pub fn process_path(pid: u32) -> Option<String> {
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = vec![0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(h, PROCESS_NAME_FORMAT(0), PWSTR(buf.as_mut_ptr()), &mut len).is_ok();
        let _ = CloseHandle(h);
        if ok {
            Some(String::from_utf16_lossy(&buf[..len as usize]))
        } else {
            None
        }
    }
}

#[derive(Clone)]
pub struct ProcInfo {
    pub pid: u32,
    pub exe_name: String,
    pub path: String,
}

/// 枚举所有进程，只对命中六款绘画软件的进程查询完整路径。
pub fn snapshot_targets() -> Vec<(ProcInfo, &'static AppDef)> {
    let mut out = Vec::new();
    unsafe {
        if let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) {
            let mut pe = PROCESSENTRY32W {
                dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
                ..Default::default()
            };
            let mut ok = Process32FirstW(snap, &mut pe).is_ok();
            while ok {
                let exe_name = from_wide(&pe.szExeFile);
                let lower = exe_name.to_ascii_lowercase();
                if let Some(def) = APPS.iter().find(|a| a.exes.iter().any(|e| *e == lower)) {
                    let path = process_path(pe.th32ProcessID).unwrap_or_default();
                    out.push((ProcInfo { pid: pe.th32ProcessID, exe_name, path }, def));
                }
                ok = Process32NextW(snap, &mut pe).is_ok();
            }
            let _ = CloseHandle(snap);
        }
    }
    out
}

/// 查找 ArtKit 自身的其他功能后端进程（用于智能资源调度降低非必要功能优先级）。
pub fn snapshot_artkit_plugin_processes() -> Vec<(u32, String)> {
    let mut out = Vec::new();
    unsafe {
        if let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) {
            let mut pe = PROCESSENTRY32W {
                dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
                ..Default::default()
            };
            let mut ok = Process32FirstW(snap, &mut pe).is_ok();
            while ok {
                let name = from_wide(&pe.szExeFile);
                let lower = name.to_ascii_lowercase();
                if lower.starts_with("artkit-plugin-") && lower != "artkit-plugin-brush-boost.exe" {
                    out.push((pe.th32ProcessID, name));
                }
                ok = Process32NextW(snap, &mut pe).is_ok();
            }
            let _ = CloseHandle(snap);
        }
    }
    out
}

pub fn file_version(path: &Path) -> Option<String> {
    use windows::Win32::Storage::FileSystem::{
        GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW,
    };
    let w = wide(&path.to_string_lossy());
    unsafe {
        let size = GetFileVersionInfoSizeW(PCWSTR(w.as_ptr()), None);
        if size == 0 {
            return None;
        }
        let mut buf = vec![0u8; size as usize];
        GetFileVersionInfoW(PCWSTR(w.as_ptr()), 0, size, buf.as_mut_ptr() as *mut c_void).ok()?;
        let mut ptr: *mut c_void = std::ptr::null_mut();
        let mut len: u32 = 0;
        let root = wide("\\");
        if !VerQueryValueW(buf.as_ptr() as *const c_void, PCWSTR(root.as_ptr()), &mut ptr, &mut len).as_bool()
            || ptr.is_null()
            || len < 24
        {
            return None;
        }
        let p = ptr as *const u8;
        let read_u32 = |off: usize| -> u32 { std::ptr::read_unaligned(p.add(off) as *const u32) };
        let ms = read_u32(8);
        let ls = read_u32(12);
        let parts = [(ms >> 16) & 0xffff, ms & 0xffff, (ls >> 16) & 0xffff, ls & 0xffff];
        let mut text = format!("{}.{}.{}", parts[0], parts[1], parts[2]);
        if parts[3] != 0 {
            text.push_str(&format!(".{}", parts[3]));
        }
        Some(text)
    }
}

pub fn pe_arch(path: &Path) -> String {
    let Ok(bytes) = std::fs::read(path) else { return "未知".into() };
    if bytes.len() < 0x40 {
        return "未知".into();
    }
    let e_lfanew = u32::from_le_bytes([bytes[0x3c], bytes[0x3d], bytes[0x3e], bytes[0x3f]]) as usize;
    if e_lfanew + 6 > bytes.len() {
        return "未知".into();
    }
    let machine = u16::from_le_bytes([bytes[e_lfanew + 4], bytes[e_lfanew + 5]]);
    match machine {
        0x8664 => "x64".into(),
        0x14c => "x86".into(),
        0xaa64 => "ARM64".into(),
        _ => format!("0x{machine:04x}"),
    }
}

// ---------------------------------------------------------------------------
// 每核心 CPU（NtQuerySystemInformation(SystemProcessorPerformanceInformation)）
// ---------------------------------------------------------------------------

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct ProcessorPerfInfo {
    idle_time: i64,
    kernel_time: i64,
    user_time: i64,
    dpc_time: i64,
    interrupt_time: i64,
    interrupt_count: u32,
    _pad: u32,
}

type NtQuerySystemInformationFn = unsafe extern "system" fn(u32, *mut c_void, u32, *mut u32) -> i32;

fn nt_query_processor_info(buf: &mut [ProcessorPerfInfo]) -> bool {
    unsafe {
        let name = wide("ntdll.dll");
        let Ok(module) = GetModuleHandleW(PCWSTR(name.as_ptr())) else { return false };
        let Some(proc) = GetProcAddress(module, windows::core::s!("NtQuerySystemInformation")) else {
            return false;
        };
        let func: NtQuerySystemInformationFn = std::mem::transmute(proc);
        let mut ret: u32 = 0;
        let status = func(
            8, // SystemProcessorPerformanceInformation
            buf.as_mut_ptr() as *mut c_void,
            (buf.len() * std::mem::size_of::<ProcessorPerfInfo>()) as u32,
            &mut ret,
        );
        status >= 0 && ret as usize >= buf.len()
    }
}

#[derive(Default)]
pub struct PerCoreTracker {
    prev: Vec<(i64, i64)>, // (idle, total)
}

impl PerCoreTracker {
    /// 返回每个核心的实时使用率（0–100）。首次或间隔过短返回空向量。
    pub fn sample(&mut self, core_count: usize) -> Vec<f64> {
        let count = core_count.max(1);
        let mut buf = vec![ProcessorPerfInfo::default(); count];
        if !nt_query_processor_info(&mut buf) {
            return Vec::new();
        }
        let cur: Vec<(i64, i64)> = buf
            .iter()
            .map(|p| {
                let total = p.kernel_time.saturating_add(p.user_time);
                let idle = p.idle_time.clamp(0, total.max(0));
                (idle, total)
            })
            .collect();
        let mut out = Vec::new();
        if self.prev.len() == cur.len() {
            let mut any = false;
            for (i, (idle, total)) in cur.iter().enumerate() {
                let (pidle, ptotal) = self.prev[i];
                let d_total = total.saturating_sub(ptotal);
                let d_idle = idle.saturating_sub(pidle);
                if d_total > 100_000 {
                    any = true;
                }
                if d_total > 0 {
                    let busy = (d_total - d_idle).clamp(0, d_total);
                    out.push(((busy as f64 / d_total as f64) * 1000.0).round() / 10.0);
                } else {
                    out.push(0.0);
                }
            }
            if !any {
                out.clear();
            }
        }
        self.prev = cur;
        out
    }
}

// ---------------------------------------------------------------------------
// 进程内线程采样
// ---------------------------------------------------------------------------

#[derive(Default)]
pub struct ThreadTracker {
    samples: HashMap<u32, (u64, Instant)>,
}

#[derive(Clone, Debug)]
struct ThreadRaw {
    tid: u32,
    cpu_100ns: u64,
}

fn snapshot_thread_cpu(pids: &HashSet<u32>) -> Vec<(u32, ThreadRaw)> {
    let mut out = Vec::new();
    if pids.is_empty() {
        return out;
    }
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) else { return out };
        let mut te = THREADENTRY32 {
            dwSize: std::mem::size_of::<THREADENTRY32>() as u32,
            ..Default::default()
        };
        if Thread32First(snap, &mut te).is_ok() {
            loop {
                if pids.contains(&te.th32OwnerProcessID) {
                    if let Ok(ht) = OpenThread(THREAD_QUERY_LIMITED_INFORMATION, false, te.th32ThreadID) {
                        let mut c = FILETIME::default();
                        let mut e = FILETIME::default();
                        let mut k = FILETIME::default();
                        let mut u = FILETIME::default();
                        if GetThreadTimes(ht, &mut c, &mut e, &mut k, &mut u).is_ok() {
                            out.push((
                                te.th32OwnerProcessID,
                                ThreadRaw { tid: te.th32ThreadID, cpu_100ns: filetime_u64(k) + filetime_u64(u) },
                            ));
                        }
                        let _ = CloseHandle(ht);
                    }
                }
                if Thread32Next(snap, &mut te).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snap);
    }
    out
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadSample {
    pub tid: u32,
    pub cpu_percent: f64,
}

pub struct ThreadSummary {
    pub observed: u32,
    pub active: u32,
    pub top: Vec<ThreadSample>,
    pub top_share: f64,
    pub sum_percent: f64,
}

impl ThreadTracker {
    pub fn sample(&mut self, pids: &HashSet<u32>, now: Instant) -> HashMap<u32, ThreadSummary> {
        let raws = snapshot_thread_cpu(pids);
        let mut current_tids: HashSet<u32> = HashSet::new();
        let mut by_pid: HashMap<u32, Vec<ThreadSample>> = HashMap::new();
        let mut observed: HashMap<u32, u32> = HashMap::new();
        for (pid, raw) in &raws {
            current_tids.insert(raw.tid);
            *observed.entry(*pid).or_insert(0) += 1;
            let pct = if let Some((prev_cpu, prev_t)) = self.samples.get(&raw.tid).copied() {
                let dt = now.duration_since(prev_t).as_secs_f64();
                if dt > 0.05 && raw.cpu_100ns >= prev_cpu {
                    let d_ms = (raw.cpu_100ns - prev_cpu) as f64 / 10_000.0;
                    Some(((d_ms / (dt * 1000.0)) * 100.0).clamp(0.0, 100.0))
                } else {
                    None
                }
            } else {
                None
            };
            self.samples.insert(raw.tid, (raw.cpu_100ns, now));
            if let Some(p) = pct {
                by_pid.entry(*pid).or_default().push(ThreadSample { tid: raw.tid, cpu_percent: (p * 10.0).round() / 10.0 });
            }
        }
        self.samples.retain(|tid, _| current_tids.contains(tid));
        let mut out = HashMap::new();
        for pid in pids {
            let mut list = by_pid.remove(pid).unwrap_or_default();
            list.sort_by(|a, b| b.cpu_percent.partial_cmp(&a.cpu_percent).unwrap_or(std::cmp::Ordering::Equal));
            let sum: f64 = list.iter().map(|t| t.cpu_percent).sum();
            let active = list.iter().filter(|t| t.cpu_percent >= 5.0).count() as u32;
            let top_share = if sum > 0.5 { (list.first().map(|t| t.cpu_percent).unwrap_or(0.0) / sum).clamp(0.0, 1.0) } else { 0.0 };
            list.truncate(8);
            out.insert(
                *pid,
                ThreadSummary {
                    observed: *observed.get(pid).unwrap_or(&0),
                    active,
                    top: list,
                    top_share,
                    sum_percent: (sum * 10.0).round() / 10.0,
                },
            );
        }
        out
    }
}

// ---------------------------------------------------------------------------
// 目标进程指标
// ---------------------------------------------------------------------------

pub struct ProcessMetrics {
    pub priority_class: u32,
    pub affinity_cores: u32,
    pub affinity_total: u32,
    pub affinity_restricted: bool,
    pub cpu_100ns: u64,
    pub working_set_mb: f64,
    pub private_mb: f64,
    pub peak_working_set_mb: f64,
}

pub fn query_process_metrics(pid: u32) -> Option<ProcessMetrics> {
    unsafe {
        let h: HANDLE = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SET_INFORMATION, false, pid)
            .or_else(|_| OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid))
            .ok()?;
        let priority_class = GetPriorityClass(h);
        let mut proc_mask: usize = 0;
        let mut sys_mask: usize = 0;
        let _ = GetProcessAffinityMask(h, &mut proc_mask, &mut sys_mask);
        let mut creation = FILETIME::default();
        let mut exit = FILETIME::default();
        let mut kernel = FILETIME::default();
        let mut user = FILETIME::default();
        let cpu = if GetProcessTimes(h, &mut creation, &mut exit, &mut kernel, &mut user).is_ok() {
            filetime_u64(kernel) + filetime_u64(user)
        } else {
            0
        };
        let mut mem = PROCESS_MEMORY_COUNTERS_EX {
            cb: std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32,
            ..Default::default()
        };
        let mut working_set = 0f64;
        let mut private = 0f64;
        let mut peak = 0f64;
        if GetProcessMemoryInfo(
            h,
            &mut mem as *mut PROCESS_MEMORY_COUNTERS_EX as *mut PROCESS_MEMORY_COUNTERS,
            mem.cb,
        )
        .is_ok()
        {
            working_set = mem.WorkingSetSize as f64 / 1048576.0;
            private = mem.PrivateUsage as f64 / 1048576.0;
            peak = mem.PeakWorkingSetSize as f64 / 1048576.0;
        }
        let _ = CloseHandle(h);
        let a_cores = if proc_mask == 0 { 0 } else { proc_mask.count_ones() };
        let a_total = if sys_mask == 0 { a_cores } else { sys_mask.count_ones() };
        Some(ProcessMetrics {
            priority_class,
            affinity_cores: a_cores,
            affinity_total: a_total,
            affinity_restricted: proc_mask != 0 && sys_mask != 0 && proc_mask != sys_mask,
            cpu_100ns: cpu,
            working_set_mb: working_set,
            private_mb: private,
            peak_working_set_mb: peak,
        })
    }
}

// ---------------------------------------------------------------------------
// GPU 引擎/显存采样（Windows PDH）
// ---------------------------------------------------------------------------

pub struct GpuTracker {
    query: isize,
    engine_counter: isize,
    mem_dedicated_counter: isize,
    mem_shared_counter: isize,
    pub available: bool,
    primed: bool,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GpuSample {
    pub available: bool,
    pub engines: Vec<GpuEngine>,
    pub total_percent: f64,
    pub dedicated_mem_mb: f64,
    pub shared_mem_mb: f64,
    pub warming_up: bool,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GpuEngine {
    pub name: String,
    pub percent: f64,
}

impl Default for GpuTracker {
    fn default() -> Self {
        Self {
            query: 0,
            engine_counter: 0,
            mem_dedicated_counter: 0,
            mem_shared_counter: 0,
            available: false,
            primed: false,
        }
    }
}

impl GpuTracker {
    pub fn new() -> Self {
        let mut t = Self::default();
        unsafe {
            let mut q: isize = 0;
            if PdhOpenQueryW(PCWSTR(std::ptr::null()), 0, &mut q) != 0 || q == 0 {
                return t;
            }
            t.query = q;
            let add = |t: &Self, path: &str| -> isize {
                let w = wide(path);
                let mut c: isize = 0;
                let st = PdhAddEnglishCounterW(t.query, PCWSTR(w.as_ptr()), 0, &mut c);
                if st != 0 || c == 0 {
                    return 0;
                }
                c
            };
            t.engine_counter = add(&t, r"\GPU Engine(*)\Utilization Percentage");
            t.mem_dedicated_counter = add(&t, r"\GPU Process Memory(*)\Dedicated Usage");
            t.mem_shared_counter = add(&t, r"\GPU Process Memory(*)\Shared Usage");
            let e = t.engine_counter != 0;
            let d = t.mem_dedicated_counter != 0;
            let s = t.mem_shared_counter != 0;
            t.available = e || d || s;
            if t.available {
                let _ = PdhCollectQueryData(t.query);
            }
        }
        t
    }

    fn read_array(counter: isize) -> Vec<(String, f64)> {
        if counter == 0 {
            return Vec::new();
        }
        unsafe {
            let mut size: u32 = 0;
            let mut count: u32 = 0;
            let mut status = PdhGetFormattedCounterArrayW(counter, PDH_FMT_DOUBLE, &mut size, &mut count, None);
            if status != PDH_MORE_DATA && status != 0 {
                return Vec::new();
            }
            if size == 0 {
                return Vec::new();
            }
            let mut buf: Vec<u64> = vec![0; (size as usize + 7) / 8];
            status = PdhGetFormattedCounterArrayW(
                counter,
                PDH_FMT_DOUBLE,
                &mut size,
                &mut count,
                Some(buf.as_mut_ptr() as *mut PDH_FMT_COUNTERVALUE_ITEM_W),
            );
            if status != 0 {
                return Vec::new();
            }
            let items = std::slice::from_raw_parts(buf.as_ptr() as *const PDH_FMT_COUNTERVALUE_ITEM_W, count as usize);
            let mut out = Vec::new();
            for it in items {
                if it.FmtValue.CStatus != 0 || it.szName.0.is_null() {
                    continue;
                }
                let mut len = 0usize;
                while *it.szName.0.add(len) != 0 && len < 512 {
                    len += 1;
                }
                let name = String::from_utf16_lossy(std::slice::from_raw_parts(it.szName.0, len));
                let val = it.FmtValue.Anonymous.doubleValue;
                if val.is_finite() {
                    out.push((name, val));
                }
            }
            out
        }
    }

    fn instance_pid(name: &str) -> Option<u32> {
        let rest = name.strip_prefix("pid_")?;
        let end = rest.find('_')?;
        rest[..end].parse::<u32>().ok()
    }

    fn instance_engine(name: &str) -> String {
        if let Some(pos) = name.find("engtype_") {
            let s = &name[pos + 8..];
            let end = s.find('_').unwrap_or(s.len());
            return s[..end].to_string();
        }
        "Unknown".into()
    }

    /// 采集一次 PDH 数据并为目标 PID 返回 GPU 引擎/进程显存。
    pub fn sample(&mut self) -> HashMap<u32, GpuSample> {
        let mut map: HashMap<u32, GpuSample> = HashMap::new();
        if !self.available || self.query == 0 {
            return map;
        }
        unsafe {
            let _ = PdhCollectQueryData(self.query);
        }
        let engines = Self::read_array(self.engine_counter);
        let dedicated = Self::read_array(self.mem_dedicated_counter);
        let shared = Self::read_array(self.mem_shared_counter);
        let mut per: HashMap<u32, HashMap<String, f64>> = HashMap::new();
        for (name, val) in &engines {
            if let Some(pid) = Self::instance_pid(name) {
                let eng = Self::instance_engine(name);
                let e = per.entry(pid).or_default();
                let slot = e.entry(eng).or_insert(0.0);
                if *val > *slot {
                    *slot = *val;
                }
            }
        }
        let mut mem_ded: HashMap<u32, f64> = HashMap::new();
        for (name, val) in &dedicated {
            if let Some(pid) = Self::instance_pid(name) {
                *mem_ded.entry(pid).or_insert(0.0) += val.max(0.0);
            }
        }
        let mut mem_sh: HashMap<u32, f64> = HashMap::new();
        for (name, val) in &shared {
            if let Some(pid) = Self::instance_pid(name) {
                *mem_sh.entry(pid).or_insert(0.0) += val.max(0.0);
            }
        }
        let mut all_pids: HashSet<u32> = HashSet::new();
        all_pids.extend(per.keys().copied());
        all_pids.extend(mem_ded.keys().copied());
        for pid in all_pids {
            let mut engs: Vec<GpuEngine> = per
                .remove(&pid)
                .unwrap_or_default()
                .into_iter()
                .map(|(name, percent)| GpuEngine { name, percent: (percent.clamp(0.0, 100.0) * 10.0).round() / 10.0 })
                .collect();
            engs.sort_by(|a, b| b.percent.partial_cmp(&a.percent).unwrap_or(std::cmp::Ordering::Equal));
            let total: f64 = engs.iter().map(|e| e.percent).sum();
            map.insert(
                pid,
                GpuSample {
                    available: !engs.is_empty() || mem_ded.contains_key(&pid) || mem_sh.contains_key(&pid),
                    engines: engs,
                    total_percent: (total.min(400.0) * 10.0).round() / 10.0,
                    dedicated_mem_mb: ((mem_ded.get(&pid).copied().unwrap_or(0.0)) / 1048576.0 * 10.0).round() / 10.0,
                    shared_mem_mb: ((mem_sh.get(&pid).copied().unwrap_or(0.0)) / 1048576.0 * 10.0).round() / 10.0,
                    warming_up: !self.primed,
                },
            );
        }
        self.primed = true;
        map
    }
}

impl Drop for GpuTracker {
    fn drop(&mut self) {
        if self.query != 0 {
            unsafe {
                PdhCloseQuery(self.query);
            }
        }
    }
}