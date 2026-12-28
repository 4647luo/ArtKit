//! CSP / 优动漫 PAINT 外部适配：CPU 拓扑与亲和性、GPU 偏好、系统信息读取。
//!
//! 只使用 Windows 官方支持的进程亲和性、优先级与「设置 → 系统 → 显示 → 图形」每应用 GPU 偏好，
//! 不注入 DLL、不 Hook、不修改绘画软件文件；所有改动都可由 ArtKit 恢复。

use std::collections::HashMap;
use std::ffi::c_void;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{CloseHandle, HANDLE, WIN32_ERROR};
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE};
use windows::Win32::System::Registry::{
    RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW, HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE,
    REG_SZ, RRF_RT_REG_SZ,
};
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetProcessAffinityMask, GetProcessInformation, OpenProcess, SetProcessAffinityMask,
    SetProcessInformation, MEMORY_PRIORITY_INFORMATION, MEMORY_PRIORITY_NORMAL,
    PROCESS_POWER_THROTTLING_CURRENT_VERSION,
    PROCESS_POWER_THROTTLING_EXECUTION_SPEED, PROCESS_POWER_THROTTLING_STATE,
    ProcessMemoryPriority, ProcessPowerThrottling, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SET_INFORMATION,
};

use crate::monitor::wide;

pub const GPU_PREFS_KEY: &str = r"Software\Microsoft\DirectX\UserGpuPreferences";
const BACKUP_FILE: &str = "gpu-prefs-backup.json";

// ---------------------------------------------------------------------------
// 基础注册表读写
// ---------------------------------------------------------------------------

fn reg_error_code(r: WIN32_ERROR) -> u32 {
    r.0
}

fn reg_get_sz_root(root: HKEY, subkey: &str, value: &str) -> Option<String> {
    let sub = wide(subkey);
    let val = wide(value);
    let mut len = 0u32;
    let r = unsafe {
        RegGetValueW(
            root,
            PCWSTR(sub.as_ptr()),
            PCWSTR(val.as_ptr()),
            RRF_RT_REG_SZ,
            None,
            None,
            Some(&mut len),
        )
    };
    if reg_error_code(r) != 0 || len == 0 {
        return None;
    }
    let mut buf = vec![0u16; len as usize / 2 + 2];
    let mut got = (buf.len() * 2) as u32;
    let r = unsafe {
        RegGetValueW(
            root,
            PCWSTR(sub.as_ptr()),
            PCWSTR(val.as_ptr()),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr() as *mut c_void),
            Some(&mut got),
        )
    };
    if reg_error_code(r) != 0 {
        return None;
    }
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    Some(String::from_utf16_lossy(&buf[..end]))
}

fn reg_set_sz_root(root: HKEY, subkey: &str, value: &str, data: &str) -> Result<(), String> {
    let sub = wide(subkey);
    let val = wide(value);
    let data_w = wide(data);
    let bytes = (data_w.len() * 2) as u32;
    let r = unsafe {
        RegSetKeyValueW(
            root,
            PCWSTR(sub.as_ptr()),
            PCWSTR(val.as_ptr()),
            REG_SZ.0,
            Some(data_w.as_ptr() as *const c_void),
            bytes,
        )
    };
    if reg_error_code(r) == 0 {
        Ok(())
    } else {
        Err(format!("Windows 未保存该设置（错误码 {}）", r.0))
    }
}

fn reg_delete_value_root(root: HKEY, subkey: &str, value: &str) -> Result<(), String> {
    let sub = wide(subkey);
    let val = wide(value);
    let r = unsafe { RegDeleteKeyValueW(root, PCWSTR(sub.as_ptr()), PCWSTR(val.as_ptr())) };
    // ERROR_FILE_NOT_FOUND = 2：本来就不存在，视为已删除。
    if reg_error_code(r) == 0 || reg_error_code(r) == 2 {
        Ok(())
    } else {
        Err(format!("Windows 未删除该设置（错误码 {}）", r.0))
    }
}

// ---------------------------------------------------------------------------
// Windows 图形设置：每应用 GPU 偏好（HKCU\Software\Microsoft\DirectX\UserGpuPreferences）
// 注册表格式：值名是 exe 完整路径，值是 "Key=Value;"；GpuPreference=2 表示高性能，1 表示省电。
// 只改 GpuPreference，保留其它字段。
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct GpuPrefInfo {
    pub set: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub raw: Option<String>,
    /// high / power / auto
    pub preference: String,
    pub label: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
struct GpuBackup {
    #[serde(default)]
    entries: HashMap<String, Option<String>>,
}

fn normalize_exe_path(exe: &str) -> String {
    let trimmed = exe.trim().trim_matches('"');
    let stripped = trimmed.strip_prefix(r"\\?\").unwrap_or(trimmed);
    stripped.replace('/', "\\")
}

fn parse_settings(raw: &str) -> Vec<(String, String)> {
    raw.split(';')
        .filter_map(|item| {
            let item = item.trim();
            if item.is_empty() {
                return None;
            }
            match item.split_once('=') {
                Some((k, v)) => Some((k.trim().to_string(), v.trim().to_string())),
                None => Some((item.to_string(), String::new())),
            }
        })
        .collect()
}

fn format_settings(settings: &[(String, String)]) -> String {
    let mut out = String::new();
    for (k, v) in settings {
        out.push_str(k);
        out.push('=');
        out.push_str(v);
        out.push(';');
    }
    out
}

fn setting_value<'a>(settings: &'a [(String, String)], key: &str) -> Option<&'a str> {
    settings
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(key))
        .map(|(_, v)| v.as_str())
}

fn with_gpu_preference(raw: &str, preference: Option<&str>) -> String {
    let mut settings = parse_settings(raw);
    settings.retain(|(k, _)| !k.eq_ignore_ascii_case("GpuPreference"));
    if let Some(v) = preference {
        settings.push(("GpuPreference".to_string(), v.to_string()));
    }
    format_settings(&settings)
}

fn preference_from_raw(raw: &str) -> (&'static str, &'static str) {
    let settings = parse_settings(raw);
    match setting_value(&settings, "GpuPreference") {
        Some("2") => ("high", "高性能 GPU"),
        Some("1") => ("power", "省电 GPU"),
        _ => ("auto", "由 Windows 决定"),
    }
}

pub fn gpu_pref_info(exe: &str) -> GpuPrefInfo {
    let path = normalize_exe_path(exe);
    match reg_get_sz_root(HKEY_CURRENT_USER, GPU_PREFS_KEY, &path) {
        Some(raw) => {
            let (preference, label) = preference_from_raw(&raw);
            GpuPrefInfo {
                set: true,
                raw: Some(raw),
                preference: preference.to_string(),
                label: label.to_string(),
            }
        }
        None => GpuPrefInfo {
            set: false,
            raw: None,
            preference: "auto".to_string(),
            label: "未单独设置（由 Windows 决定）".to_string(),
        },
    }
}

fn backup_path(data_dir: &Path) -> PathBuf {
    data_dir.join(BACKUP_FILE)
}

fn load_backup(data_dir: &Path) -> GpuBackup {
    std::fs::read_to_string(backup_path(data_dir))
        .ok()
        .and_then(|t| serde_json::from_str::<GpuBackup>(&t).ok())
        .unwrap_or_default()
}

fn save_backup(data_dir: &Path, backup: &GpuBackup) -> Result<(), String> {
    let path = backup_path(data_dir);
    if backup.entries.is_empty() {
        if path.exists() {
            let _ = std::fs::remove_file(path);
        }
        return Ok(());
    }
    std::fs::create_dir_all(data_dir).map_err(|e| e.to_string())?;
    let text = serde_json::to_string_pretty(backup).map_err(|e| e.to_string())?;
    std::fs::write(path, text).map_err(|e| e.to_string())
}

/// 修改指定 exe 的 Windows 高性能 GPU 偏好。mode: high / default。
/// 首次修改前把原始值备份到 ArtKit 数据目录，供一键恢复。
pub fn set_gpu_preference(exe: &str, mode: &str, data_dir: &Path) -> Result<GpuPrefInfo, String> {
    if exe.trim().is_empty() {
        return Err("没有找到软件可执行文件路径".into());
    }
    let path = normalize_exe_path(exe);
    let current = reg_get_sz_root(HKEY_CURRENT_USER, GPU_PREFS_KEY, &path);
    let mut backup = load_backup(data_dir);
    if !backup.entries.contains_key(&path) {
        backup.entries.insert(path.clone(), current.clone());
        save_backup(data_dir, &backup)?;
    }
    let current_str = current.unwrap_or_default();
    match mode {
        "high" => {
            let next = with_gpu_preference(&current_str, Some("2"));
            reg_set_sz_root(HKEY_CURRENT_USER, GPU_PREFS_KEY, &path, &next)?;
        }
        "default" => {
            let next = with_gpu_preference(&current_str, None);
            if next.is_empty() {
                reg_delete_value_root(HKEY_CURRENT_USER, GPU_PREFS_KEY, &path)?;
            } else {
                reg_set_sz_root(HKEY_CURRENT_USER, GPU_PREFS_KEY, &path, &next)?;
            }
        }
        other => return Err(format!("未知的 GPU 偏好模式：{other}")),
    }
    Ok(gpu_pref_info(&path))
}

/// 恢复指定 exe 在 ArtKit 修改前的原始 GPU 偏好。
pub fn restore_gpu_preference(exe: &str, data_dir: &Path) -> Result<Option<GpuPrefInfo>, String> {
    let path = normalize_exe_path(exe);
    let mut backup = load_backup(data_dir);
    let Some(original) = backup.entries.remove(&path) else {
        return Ok(None);
    };
    match original {
        Some(raw) => reg_set_sz_root(HKEY_CURRENT_USER, GPU_PREFS_KEY, &path, &raw)?,
        None => reg_delete_value_root(HKEY_CURRENT_USER, GPU_PREFS_KEY, &path)?,
    }
    save_backup(data_dir, &backup)?;
    Ok(Some(gpu_pref_info(&path)))
}

/// 恢复 ArtKit 记录的全部 GPU 偏好备份。
pub fn restore_all_gpu_preferences(data_dir: &Path) -> usize {
    let mut backup = load_backup(data_dir);
    let entries: Vec<(String, Option<String>)> = backup.entries.drain().collect();
    let mut restored = 0usize;
    for (path, original) in entries {
        let ok = match original {
            Some(raw) => reg_set_sz_root(HKEY_CURRENT_USER, GPU_PREFS_KEY, &path, &raw).is_ok(),
            None => reg_delete_value_root(HKEY_CURRENT_USER, GPU_PREFS_KEY, &path).is_ok(),
        };
        if ok {
            restored += 1;
        }
    }
    let _ = save_backup(data_dir, &backup);
    restored
}

// ---------------------------------------------------------------------------
// CPU 拓扑：物理核心 / SMT 兄弟线程
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct CpuTopology {
    pub physical_cores: u32,
    pub logical_cores: u32,
    pub smt_enabled: bool,
    pub all_mask: usize,
    pub physical_mask: usize,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Slpi {
    mask: usize,
    relationship: u32,
    _pad: u32,
    _data: [u64; 2],
}

const RELATION_PROCESSOR_CORE: u32 = 0;

#[repr(C)]
#[derive(Clone, Copy)]
struct MemoryStatusEx {
    dw_length: u32,
    dw_memory_load: u32,
    ull_total_phys: u64,
    ull_avail_phys: u64,
    ull_total_page_file: u64,
    ull_avail_page_file: u64,
    ull_total_virtual: u64,
    ull_avail_virtual: u64,
    ull_avail_extended_virtual: u64,
}

#[link(name = "kernel32")]
extern "system" {
    fn GetLogicalProcessorInformation(buffer: *mut Slpi, returned_length: *mut u32) -> i32;
    fn GlobalMemoryStatusEx(buffer: *mut MemoryStatusEx) -> i32;
}

/// 返回 Windows 的逻辑处理器拓扑：all_mask 包含全部逻辑线程，physical_mask 为每个物理核心只取一个线程。
pub fn cpu_topology() -> CpuTopology {
    unsafe {
        let mut len = 0u32;
        let _ = GetLogicalProcessorInformation(std::ptr::null_mut(), &mut len);
        if len > 0 {
            let count = len as usize / std::mem::size_of::<Slpi>();
            let mut buf = vec![Slpi { mask: 0, relationship: 0, _pad: 0, _data: [0; 2] }; count];
            let mut got = len;
            if GetLogicalProcessorInformation(buf.as_mut_ptr(), &mut got) != 0 {
                let count = got as usize / std::mem::size_of::<Slpi>();
                let mut all_mask = 0usize;
                let mut physical_mask = 0usize;
                let mut physical_cores = 0u32;
                for item in buf.iter().take(count) {
                    if item.relationship == RELATION_PROCESSOR_CORE && item.mask != 0 {
                        all_mask |= item.mask;
                        // 取该物理核心的第一个逻辑线程。
                        let low = item.mask & item.mask.wrapping_neg();
                        physical_mask |= low;
                        physical_cores += 1;
                    }
                }
                if all_mask != 0 && physical_mask != 0 {
                    let logical_cores = all_mask.count_ones();
                    return CpuTopology {
                        physical_cores,
                        logical_cores,
                        smt_enabled: logical_cores > physical_cores,
                        all_mask,
                        physical_mask,
                    };
                }
            }
        }
    }
    let logical = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1).min(63) as u32;
    let all_mask = if logical >= 63 { usize::MAX } else { (1usize << logical) - 1 };
    CpuTopology {
        physical_cores: logical,
        logical_cores: logical,
        smt_enabled: false,
        all_mask,
        physical_mask: all_mask,
    }
}

/// 当前进程允许使用的系统处理器掩码；失败时退回拓扑的全部核心掩码。
pub fn system_affinity_mask() -> usize {
    unsafe {
        let mut proc_mask = 0usize;
        let mut sys_mask = 0usize;
        if GetProcessAffinityMask(GetCurrentProcess(), &mut proc_mask, &mut sys_mask).is_ok() && sys_mask != 0 {
            return sys_mask;
        }
    }
    let topo = cpu_topology();
    if topo.all_mask != 0 { topo.all_mask } else { 1 }
}

#[cfg(test)]
pub fn get_process_affinity(pid: u32) -> Result<(usize, usize), String> {
    unsafe {
        let h: HANDLE = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid)
            .map_err(|e| format!("打开进程 {pid} 失败：{e}"))?;
        let mut proc_mask = 0usize;
        let mut sys_mask = 0usize;
        let ok = GetProcessAffinityMask(h, &mut proc_mask, &mut sys_mask).is_ok();
        let _ = CloseHandle(h);
        if ok && proc_mask != 0 && sys_mask != 0 {
            Ok((proc_mask, sys_mask))
        } else {
            Err(format!("读取进程 {pid} 的 CPU 亲和性失败"))
        }
    }
}

/// 把进程亲和性设置为 mask，返回 (调整前进程掩码, 系统掩码)。
pub fn set_process_affinity(pid: u32, mask: usize) -> Result<(usize, usize), String> {
    unsafe {
        let h: HANDLE = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SET_INFORMATION, false, pid)
            .map_err(|e| format!("打开进程 {pid} 失败：{e}"))?;
        let mut proc_mask = 0usize;
        let mut sys_mask = 0usize;
        if GetProcessAffinityMask(h, &mut proc_mask, &mut sys_mask).is_err() || proc_mask == 0 || sys_mask == 0 {
            let _ = CloseHandle(h);
            return Err(format!("读取进程 {pid} 的 CPU 亲和性失败"));
        }
        let effective = mask & sys_mask;
        if effective == 0 {
            let _ = CloseHandle(h);
            return Err("目标 CPU 掩码与系统可用核心没有交集".into());
        }
        let r = SetProcessAffinityMask(h, effective).map_err(|e| format!("设置进程 {pid} 的 CPU 亲和性失败：{e}"));
        let _ = CloseHandle(h);
        r.map(|_| (proc_mask, sys_mask))
    }
}

// ---------------------------------------------------------------------------
// 进程运行质量：内存页优先级 + 关闭能效节流（Windows 官方 SetProcessInformation）
// 大尺寸笔刷/大画布需要频繁访问像素与纹理内存；把绘画进程的内存页优先级设为最高
// （MEMORY_PRIORITY_NORMAL = 5，Windows 文档最高档），并清除 EcoQoS 执行降速标记，
// 可减少后台时的内存页回收/降频抖动。只影响目标进程，可读取原值并完整恢复。
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, Default)]
pub struct QualityRestore {
    pub mem_priority: u32,
    pub has_mem_priority: bool,
    pub power_state: u32,
    pub has_power: bool,
    pub timer_raised: bool,
}

// Windows 默认定时器精度约 15.6ms；笔刷输入/界面重绘在 1ms 精度下调度更细，
// 可减少大笔刷临界帧的输入-显示跳动。只提升到 1ms，恢复时成对降回。
#[link(name = "winmm")]
extern "system" {
    fn timeBeginPeriod(uPeriod: u32) -> u32;
    fn timeEndPeriod(uPeriod: u32) -> u32;
}

fn process_power_state(h: HANDLE) -> Option<PROCESS_POWER_THROTTLING_STATE> {
    let mut power = PROCESS_POWER_THROTTLING_STATE {
        Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
        ControlMask: 0,
        StateMask: 0,
    };
    let ok = unsafe {
        GetProcessInformation(
            h,
            ProcessPowerThrottling,
            &mut power as *mut _ as *mut c_void,
            std::mem::size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32,
        )
    };
    ok.ok().map(|_| power)
}

/// 读取目标进程当前的内存优先级与能效节流状态并设为“高响应”：
/// 内存优先级 = Normal(5)，EcoQoS 执行降速 = 关闭。返回原始值用于恢复。
pub fn apply_runtime_quality(pid: u32) -> Option<QualityRestore> {
    unsafe {
        let timer_raised = timeBeginPeriod(1) == 0; // TIMERR_NOERROR
        let h: HANDLE = match OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SET_INFORMATION, false, pid) {
            Ok(h) => h,
            Err(_) => {
                if timer_raised { let _ = timeEndPeriod(1); }
                return None;
            }
        };
        let mut snap = QualityRestore::default();
        snap.timer_raised = timer_raised;
        let mut mem = MEMORY_PRIORITY_INFORMATION { MemoryPriority: MEMORY_PRIORITY_NORMAL };
        if GetProcessInformation(
            h,
            ProcessMemoryPriority,
            &mut mem as *mut _ as *mut c_void,
            std::mem::size_of::<MEMORY_PRIORITY_INFORMATION>() as u32,
        )
        .is_ok()
        {
            snap.mem_priority = mem.MemoryPriority.0;
            snap.has_mem_priority = true;
        }
        if let Some(power) = process_power_state(h) {
            snap.power_state = power.StateMask;
            snap.has_power = true;
        }
        let set_mem = MEMORY_PRIORITY_INFORMATION { MemoryPriority: MEMORY_PRIORITY_NORMAL };
        let _ = SetProcessInformation(
            h,
            ProcessMemoryPriority,
            &set_mem as *const _ as *const c_void,
            std::mem::size_of::<MEMORY_PRIORITY_INFORMATION>() as u32,
        );
        let set_power = PROCESS_POWER_THROTTLING_STATE {
            Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
            ControlMask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
            StateMask: 0,
        };
        let _ = SetProcessInformation(
            h,
            ProcessPowerThrottling,
            &set_power as *const _ as *const c_void,
            std::mem::size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32,
        );
        let _ = CloseHandle(h);
        Some(snap)
    }
}

/// 恢复 apply_runtime_quality 记录的原值（进程已退出或权限不足时静默跳过）。
pub fn restore_runtime_quality(pid: u32, snap: QualityRestore) {
    unsafe {
        if snap.timer_raised { let _ = timeEndPeriod(1); }
        let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SET_INFORMATION, false, pid) else { return };
        if snap.has_mem_priority {
            let mem = MEMORY_PRIORITY_INFORMATION { MemoryPriority: windows::Win32::System::Threading::MEMORY_PRIORITY(snap.mem_priority) };
            let _ = SetProcessInformation(
                h,
                ProcessMemoryPriority,
                &mem as *const _ as *const c_void,
                std::mem::size_of::<MEMORY_PRIORITY_INFORMATION>() as u32,
            );
        }
        if snap.has_power {
            let power = PROCESS_POWER_THROTTLING_STATE {
                Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
                ControlMask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
                StateMask: snap.power_state,
            };
            let _ = SetProcessInformation(
                h,
                ProcessPowerThrottling,
                &power as *const _ as *const c_void,
                std::mem::size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32,
            );
        }
        let _ = CloseHandle(h);
    }
}

// ---------------------------------------------------------------------------
// 单线程精准提权：大笔刷耗时集中在绘画进程的一个渲染/笔触线程（此前实测优动漫大笔刷
// 主线程占进程 CPU 约 80%）。只把这一个最忙的线程临时提到 HIGHEST 并记录原优先级，
// 不提高整个进程、不改亲和性、不碰 GPU/数位板线程；恢复/退出/还原时完整写回。
// 这比“整个进程 HIGH_PRIORITY_CLASS”更温和：既减少渲染线程被后台任务抢占，
// 又不会让绘画软件的 UI/输入线程或 ArtKit 自身被饿死。
// ---------------------------------------------------------------------------
#[derive(Clone, Copy, Debug)]
pub struct ThreadBoostRestore {
    pub tid: u32,
    pub old_priority: i32,
}

#[repr(C)]
struct RawFileTime {
    low: u32,
    high: u32,
}

#[repr(C)]
struct RawThreadEntry32 {
    dw_size: u32,
    cnt_usage: u32,
    th32_thread_id: u32,
    th32_owner_process_id: u32,
    tp_base_pri: i32,
    tp_delta_pri: i32,
    dw_flags: u32,
}

#[link(name = "kernel32")]
extern "system" {
    fn CreateToolhelp32Snapshot(flags: u32, pid: u32) -> *mut c_void;
    fn Thread32First(snapshot: *mut c_void, entry: *mut RawThreadEntry32) -> i32;
    fn Thread32Next(snapshot: *mut c_void, entry: *mut RawThreadEntry32) -> i32;
    fn OpenThread(access: u32, inherit: i32, tid: u32) -> *mut c_void;
    fn GetThreadPriority(thread: *mut c_void) -> i32;
    fn SetThreadPriority(thread: *mut c_void, priority: i32) -> i32;
    fn GetThreadTimes(
        thread: *mut c_void,
        creation: *mut RawFileTime,
        exit: *mut RawFileTime,
        kernel: *mut RawFileTime,
        user: *mut RawFileTime,
    ) -> i32;
}

const TH32CS_SNAPTHREAD: u32 = 0x0000_0004;
const THREAD_QUERY_INFORMATION: u32 = 0x0040;
const THREAD_SET_INFORMATION: u32 = 0x0020;
const THREAD_PRIORITY_HIGHEST: i32 = 2;
const THREAD_PRIORITY_ERROR_RETURN: i32 = 0x7FFF_FFFF;
const INVALID_HANDLE_VALUE_RAW: isize = -1;

fn ft_to_u64(ft: &RawFileTime) -> u64 {
    ((ft.high as u64) << 32) | ft.low as u64
}

/// 枚举目标进程各线程的累计 CPU 时间（100ns）。
fn thread_cpu_samples(pid: u32) -> Vec<(u32, u64)> {
    let mut out = Vec::new();
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0);
        if snap.is_null() || snap as isize == INVALID_HANDLE_VALUE_RAW {
            return out;
        }
        let mut te = RawThreadEntry32 {
            dw_size: std::mem::size_of::<RawThreadEntry32>() as u32,
            cnt_usage: 0,
            th32_thread_id: 0,
            th32_owner_process_id: 0,
            tp_base_pri: 0,
            tp_delta_pri: 0,
            dw_flags: 0,
        };
        if Thread32First(snap, &mut te) != 0 {
            loop {
                if te.th32_owner_process_id == pid {
                    let th = OpenThread(THREAD_QUERY_INFORMATION, 0, te.th32_thread_id);
                    if !th.is_null() {
                        let (mut c, mut e, mut k, mut u) = (
                            RawFileTime { low: 0, high: 0 },
                            RawFileTime { low: 0, high: 0 },
                            RawFileTime { low: 0, high: 0 },
                            RawFileTime { low: 0, high: 0 },
                        );
                        if GetThreadTimes(th, &mut c, &mut e, &mut k, &mut u) != 0 {
                            out.push((te.th32_thread_id, ft_to_u64(&k) + ft_to_u64(&u)));
                        }
                        let _ = CloseHandle(HANDLE(th));
                    }
                }
                if Thread32Next(snap, &mut te) == 0 {
                    break;
                }
            }
        }
        let _ = CloseHandle(HANDLE(snap));
    }
    out
}

/// 采样 80ms 找到目标进程里持续占满单核的“最忙线程”（大笔刷渲染/笔触线程），
/// 仅当它占进程 CPU 的 60% 以上、且 80ms 内吃掉至少 24ms CPU 时才提升到 HIGHEST。
/// 返回原优先级用于恢复；找不到明显热点或权限不足时返回 None，不做任何修改。
pub fn boost_busiest_thread(pid: u32) -> Option<ThreadBoostRestore> {
    let first = thread_cpu_samples(pid);
    if first.is_empty() {
        return None;
    }
    std::thread::sleep(std::time::Duration::from_millis(80));
    let second = thread_cpu_samples(pid);
    let mut prev = std::collections::HashMap::with_capacity(first.len());
    for (tid, t) in first {
        prev.insert(tid, t);
    }
    let mut top: Option<(u32, u64)> = None;
    let mut total = 0u64;
    for (tid, now) in second {
        if let Some(old) = prev.get(&tid) {
            let d = now.saturating_sub(*old);
            if d == 0 {
                continue;
            }
            total = total.saturating_add(d);
            if top.map_or(true, |(_, best)| d > best) {
                top = Some((tid, d));
            }
        }
    }
    let (tid, top_delta) = top?;
    // 100ns → ms；阈值保证只有真正的单核热点线程才被提权，避免误伤后台加载/保存线程。
    let top_ms = top_delta as f64 / 10_000.0;
    let share = if total > 0 { top_delta as f64 / total as f64 } else { 0.0 };
    if top_ms < 24.0 || share < 0.60 {
        return None;
    }
    unsafe {
        let th = OpenThread(THREAD_QUERY_INFORMATION | THREAD_SET_INFORMATION, 0, tid);
        if th.is_null() {
            return None;
        }
        let old = GetThreadPriority(th);
        if old == THREAD_PRIORITY_ERROR_RETURN || old >= THREAD_PRIORITY_HIGHEST {
            let _ = CloseHandle(HANDLE(th));
            return None;
        }
        if SetThreadPriority(th, THREAD_PRIORITY_HIGHEST) == 0 {
            let _ = CloseHandle(HANDLE(th));
            return None;
        }
        let _ = CloseHandle(HANDLE(th));
        Some(ThreadBoostRestore { tid, old_priority: old })
    }
}

/// 持续绘制时重新识别真正的热点渲染线程：若当前提权线程已空闲、另一个线程成为单核热点，
/// 则把优先级切换到新线程并返回新的记录，由调用方恢复旧线程。返回 None 表示无需切换。
pub fn retarget_busiest_thread(pid: u32, current: &ThreadBoostRestore) -> Option<ThreadBoostRestore> {
    let first = thread_cpu_samples(pid);
    if first.is_empty() {
        return None;
    }
    std::thread::sleep(std::time::Duration::from_millis(80));
    let second = thread_cpu_samples(pid);
    let mut prev = std::collections::HashMap::with_capacity(first.len());
    for (tid, t) in first {
        prev.insert(tid, t);
    }
    let mut top: Option<(u32, u64)> = None;
    let mut total = 0u64;
    for (tid, now) in second {
        if let Some(old) = prev.get(&tid) {
            let d = now.saturating_sub(*old);
            if d == 0 {
                continue;
            }
            total = total.saturating_add(d);
            if top.map_or(true, |(_, best)| d > best) {
                top = Some((tid, d));
            }
        }
    }
    let (tid, top_delta) = top?;
    if tid == current.tid {
        return None;
    }
    let top_ms = top_delta as f64 / 10_000.0;
    let share = if total > 0 { top_delta as f64 / total as f64 } else { 0.0 };
    if top_ms < 24.0 || share < 0.60 {
        return None;
    }
    unsafe {
        let th = OpenThread(THREAD_QUERY_INFORMATION | THREAD_SET_INFORMATION, 0, tid);
        if th.is_null() {
            return None;
        }
        let old = GetThreadPriority(th);
        if old == THREAD_PRIORITY_ERROR_RETURN || old >= THREAD_PRIORITY_HIGHEST {
            let _ = CloseHandle(HANDLE(th));
            return None;
        }
        if SetThreadPriority(th, THREAD_PRIORITY_HIGHEST) == 0 {
            let _ = CloseHandle(HANDLE(th));
            return None;
        }
        let _ = CloseHandle(HANDLE(th));
        Some(ThreadBoostRestore { tid, old_priority: old })
    }
}

/// 恢复 boost_busiest_thread 修改过的线程优先级；线程/进程已退出时静默跳过。
pub fn restore_thread_boost(_pid: u32, restore: ThreadBoostRestore) {
    unsafe {
        let th = OpenThread(THREAD_QUERY_INFORMATION | THREAD_SET_INFORMATION, 0, restore.tid);
        if th.is_null() {
            return;
        }
        let _ = SetThreadPriority(th, restore.old_priority);
        let _ = CloseHandle(HANDLE(th));
    }
}

/// 当前前台窗口所属进程 PID；用于自动性能模式只在用户真正绘制时临时提升绘画进程。
pub fn foreground_pid() -> Option<u32> {
    use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};
    let hwnd = unsafe { GetForegroundWindow() };
    if hwnd.0.is_null() {
        return None;
    }
    let mut pid = 0u32;
    let tid = unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    if tid != 0 && pid != 0 { Some(pid) } else { None }
}

// ---------------------------------------------------------------------------
// 系统概况
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct GpuInfo {
    pub name: String,
    pub vram_mb: u64,
}

#[derive(Clone, Debug, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct SystemInfo {
    pub cpu_name: String,
    pub physical_cores: u32,
    pub logical_cores: u32,
    pub smt_enabled: bool,
    pub all_mask: String,
    pub physical_mask: String,
    pub total_ram_mb: u64,
    pub available_ram_mb: u64,
    pub recommended_mem_mb: u64,
    pub gpus: Vec<GpuInfo>,
}

fn mask_hex(mask: usize) -> String {
    format!("0x{mask:X}")
}

fn enum_gpus() -> Vec<GpuInfo> {
    let mut out: Vec<GpuInfo> = Vec::new();
    unsafe {
        let Ok(factory) = CreateDXGIFactory1::<IDXGIFactory1>() else { return out };
        for i in 0..16u32 {
            let Ok(adapter) = factory.EnumAdapters1(i) else { break };
            let Ok(desc) = adapter.GetDesc1() else { continue };
            if desc.Flags & (DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32) != 0 {
                continue;
            }
            let end = desc.Description.iter().position(|&c| c == 0).unwrap_or(desc.Description.len());
            let name = String::from_utf16_lossy(&desc.Description[..end]).trim().to_string();
            if name.is_empty() || out.iter().any(|g| g.name == name) {
                continue;
            }
            out.push(GpuInfo { name, vram_mb: (desc.DedicatedVideoMemory as u64) / (1024 * 1024) });
        }
    }
    out
}

pub fn system_info() -> SystemInfo {
    let topo = cpu_topology();
    let cpu_name = reg_get_sz_root(
        HKEY_LOCAL_MACHINE,
        r"HARDWARE\DESCRIPTION\System\CentralProcessor\0",
        "ProcessorNameString",
    )
    .map(|s| s.split_whitespace().collect::<Vec<_>>().join(" "))
    .unwrap_or_else(|| "未知处理器".into());
    let mut mem = MemoryStatusEx {
        dw_length: std::mem::size_of::<MemoryStatusEx>() as u32,
        dw_memory_load: 0,
        ull_total_phys: 0,
        ull_avail_phys: 0,
        ull_total_page_file: 0,
        ull_avail_page_file: 0,
        ull_total_virtual: 0,
        ull_avail_virtual: 0,
        ull_avail_extended_virtual: 0,
    };
    let (total_ram_mb, available_ram_mb) = unsafe {
        if GlobalMemoryStatusEx(&mut mem) != 0 {
            (mem.ull_total_phys / (1024 * 1024), mem.ull_avail_phys / (1024 * 1024))
        } else {
            (0, 0)
        }
    };
    let mut recommended_mem_mb = 0u64;
    if total_ram_mb > 0 {
        // 给系统、ArtKit 与驱动留出至少 25% 余量；CSP 性能设置里作为「可用内存」上限参考。
        let target = total_ram_mb * 3 / 4;
        let step = if target >= 8192 { 512 } else { 256 };
        let mut rec = (target / step) * step;
        if total_ram_mb > 4096 {
            rec = rec.min((total_ram_mb - 2048) / step * step);
        }
        recommended_mem_mb = rec.max(1024);
    }
    SystemInfo {
        cpu_name,
        physical_cores: topo.physical_cores,
        logical_cores: topo.logical_cores,
        smt_enabled: topo.smt_enabled,
        all_mask: mask_hex(topo.all_mask),
        physical_mask: mask_hex(topo.physical_mask),
        total_ram_mb,
        available_ram_mb,
        recommended_mem_mb,
        gpus: enum_gpus(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gpu_pref_strings_preserve_other_fields() {
        let raw = "AutoHDREnable=6193;GpuPreference=1;SwapEffectUpgradeEnable=1;";
        assert_eq!(preference_from_raw(raw).0, "power");
        let next = with_gpu_preference(raw, Some("2"));
        assert!(next.contains("AutoHDREnable=6193;"));
        assert!(next.contains("GpuPreference=2;"));
        assert!(next.contains("SwapEffectUpgradeEnable=1;"));
        assert_eq!(next.matches("GpuPreference=").count(), 1);
        let cleared = with_gpu_preference(&next, None);
        assert!(!cleared.to_ascii_lowercase().contains("gpupreference"));
        assert!(cleared.contains("AutoHDREnable=6193;"));
        assert_eq!(with_gpu_preference("GpuPreference=2;", None), "");
        assert_eq!(preference_from_raw("GpuPreference=2;").0, "high");
        assert_eq!(preference_from_raw("").0, "auto");
    }

    #[test]
    fn topology_masks_are_consistent() {
        let t = cpu_topology();
        assert!(t.physical_cores >= 1);
        assert!(t.logical_cores >= t.physical_cores);
        assert_eq!(t.all_mask.count_ones(), t.logical_cores);
        assert_eq!(t.physical_mask.count_ones(), t.physical_cores);
        assert_eq!(t.all_mask & t.physical_mask, t.physical_mask);
        assert_eq!(t.smt_enabled, t.logical_cores > t.physical_cores);
    }

    #[test]
    fn self_affinity_round_trip() {
        let topo = cpu_topology();
        let pid = std::process::id();
        let (orig, sys_mask) = match get_process_affinity(pid) {
            Ok(v) => v,
            Err(_) => return,
        };
        if orig == topo.physical_mask || topo.physical_mask == 0 || sys_mask == 0 {
            return;
        }
        let _ = set_process_affinity(pid, topo.physical_mask);
        if let Ok((after, _)) = get_process_affinity(pid) {
            assert_eq!(after & topo.physical_mask, after, "进程掩码应只包含物理核心代表线程");
        }
        let _ = set_process_affinity(pid, orig);
        if let Ok((restored, _)) = get_process_affinity(pid) {
            assert_eq!(restored, orig, "恢复后的亲和性必须与原来一致");
        }
    }

    #[test]
    fn busiest_thread_boost_round_trip() {
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::Arc;
        let stop = Arc::new(AtomicBool::new(false));
        let stop_busy = Arc::clone(&stop);
        let busy = std::thread::spawn(move || {
            while !stop_busy.load(Ordering::Relaxed) {
                std::hint::spin_loop();
            }
        });
        let pid = std::process::id();
        let got = boost_busiest_thread(pid);
        stop.store(true, Ordering::Relaxed);
        let _ = busy.join();
        if let Some(restore) = got {
            assert!(restore.tid != 0);
            assert!(restore.old_priority < THREAD_PRIORITY_HIGHEST);
            restore_thread_boost(pid, restore);
        }
    }
}

