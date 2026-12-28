// 性能优化运行时：采样、压力调度、外部适配配置应用与临时提升恢复。

use super::*;

pub(super) fn epoch_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

pub(super) fn set_process_priority(pid: u32, class: windows::Win32::System::Threading::PROCESS_CREATION_FLAGS) -> Result<u32, String> {
    unsafe {
        let h = OpenProcess(PROCESS_SET_INFORMATION | PROCESS_QUERY_LIMITED_INFORMATION, false, pid)
            .map_err(|e| format!("打开进程 {pid} 失败：{e}"))?;
        let orig = GetPriorityClass(h);
        let res = SetPriorityClass(h, class).map_err(|e| format!("设置进程 {pid} 优先级失败：{e}"));
        let _ = CloseHandle(h);
        res.map(|_| orig)
    }
}

/// 进入/退出 ArtKit 内部性能调度状态；只调整 ArtKit 自有功能后端进程与自身采样后端，不动绘画软件/系统服务/注册表。
pub(super) fn apply_pressure(core: &mut Core, active: bool, reason: &str) {
    if active == core.pressure_active {
        if active && !reason.is_empty() {
            core.pressure_reason = reason.to_string();
        }
        return;
    }
    if active {
        let others = snapshot_artkit_plugin_processes();
        let mut lowered = 0usize;
        for (pid, name) in others {
            let lower = name.to_ascii_lowercase();
            // 取色器需要维持低延迟颜色同步、自动保存在前台时发键，均不降级；只降低批量图片/找参考等后台功能。
            if lower.contains("color-picker") || lower.contains("auto-save") {
                continue;
            }
            if let Ok(orig) = set_process_priority(pid, BELOW_NORMAL_PRIORITY_CLASS) {
                core.artkit_restore.entry(pid).or_insert(orig);
                lowered += 1;
            }
        }
        let self_pid = std::process::id();
        if let Ok(orig) = set_process_priority(self_pid, BELOW_NORMAL_PRIORITY_CLASS) {
            core.artkit_restore.entry(self_pid).or_insert(orig);
        }
        core.pressure_active = true;
        core.pressure_reason = reason.to_string();
        core.pressure_since_ms = epoch_ms();
        emit_event(
            "perf.pressure",
            json!({
                "active": true,
                "reason": core.pressure_reason,
                "loweredProcesses": lowered,
                "mode": core.settings.scheduler_mode,
            }),
        );
    } else {
        for (pid, orig) in core.artkit_restore.drain() {
            let _ = set_process_priority_raw(pid, orig);
        }
        core.pressure_active = false;
        core.pressure_reason.clear();
        core.pressure_since_ms = 0;
        emit_event("perf.pressure", json!({ "active": false, "reason": "" }));
    }
}

pub(super) fn set_process_priority_raw(pid: u32, raw_class: u32) -> Result<(), String> {
    set_process_priority(pid, windows::Win32::System::Threading::PROCESS_CREATION_FLAGS(raw_class)).map(|_| ())
}

/// 对单个 CSP / 优动漫进程套用适配档位（优先级 + CPU 亲和性）。返回 (实际核心数, 是否改了优先级)。
pub(super) fn apply_profile_to_pid(core: &mut Core, pid: u32, profile: &AdaptProfile) -> Result<(u32, bool), String> {
    let mut priority_changed = false;
    match profile.priority.as_str() {
        "normal" => {
            if let Some(orig) = core.boosted_targets.remove(&pid) {
                let _ = set_process_priority_raw(pid, orig);
                priority_changed = true;
            }
            if let Some(snap) = core.quality_restore.remove(&pid) {
                adapt::restore_runtime_quality(pid, snap);
            }
            if let Some(tb) = core.thread_boost.remove(&pid) {
                adapt::restore_thread_boost(pid, tb);
            }
        }
        mode @ ("smart" | "high") => {
            let orig = set_process_priority(pid, priority_class_for(mode))?;
            core.boosted_targets.entry(pid).or_insert(orig);
            // 大尺寸笔刷/大画布：同时把内存页优先级设为最高、清除 EcoQoS 执行降速，
            // 首次套用前保存原值，恢复/退出/还原默认时写回。
            if let Some(snap) = adapt::apply_runtime_quality(pid) {
                core.quality_restore.entry(pid).or_insert(snap);
            }
            // 只对真正在吃满一个核心的最忙线程（大笔刷渲染线程）做一次精准提权，
            // 不改亲和性、不碰输入/数位板线程；恢复时按记录的原优先级写回。
            if !core.thread_boost.contains_key(&pid) {
                if let Some(tb) = adapt::boost_busiest_thread(pid) {
                    core.thread_boost.insert(pid, tb);
                }
            }
            priority_changed = true;
        }
        _ => {}
    }

    let topo = adapt::cpu_topology();
    let sys_mask = adapt::system_affinity_mask();
    let target_mask = match profile.affinity.as_str() {
        "physical" => topo.physical_mask & sys_mask,
        _ => sys_mask,
    };
    if target_mask == 0 {
        return Ok((0, priority_changed));
    }
    let (orig_mask, actual_sys) = adapt::set_process_affinity(pid, target_mask)?;
    core.affinity_restore.entry(pid).or_insert(orig_mask);
    Ok(((target_mask & actual_sys).count_ones(), priority_changed))
}

/// 动态热点线程跟随：大笔刷渲染线程会随文档/画布/笔刷大小变化而改变，且软件启动套用适配时
/// 可能还没开始绘制、当时提权的并不是真正的渲染线程。这里每隔几秒重采样一次已提权进程，
/// 若出现新的单核热点渲染线程就把优先级平滑切换过去，并恢复旧线程原优先级。
pub(super) fn follow_hot_thread_tick(core: &mut Core) {
    // 候选：已提权的进程 + 当前仍处于适配提升状态的进程。
    // 后者覆盖“软件启动套用适配时还没开始绘制，首次采样没找到热点线程”的情况，之后会持续重试。
    let mut pids: Vec<u32> = core.thread_boost.keys().copied().collect();
    for pid in core.boosted_targets.keys().copied() {
        if !pids.contains(&pid) {
            pids.push(pid);
        }
    }
    for pid in pids {
        if let Some(cur) = core.thread_boost.get(&pid).copied() {
            if let Some(next) = adapt::retarget_busiest_thread(pid, &cur) {
                adapt::restore_thread_boost(pid, cur);
                core.thread_boost.insert(pid, next);
                emit_event(
                    "perf.hot_thread",
                    json!({ "pid": pid, "fromTid": cur.tid, "toTid": next.tid }),
                );
            }
        } else if let Some(tb) = adapt::boost_busiest_thread(pid) {
            core.thread_boost.insert(pid, tb);
            emit_event(
                "perf.hot_thread",
                json!({ "pid": pid, "fromTid": 0, "toTid": tb.tid }),
            );
        }
    }
}

/// 恢复自动性能模式临时提升的前台绘图进程（只还原该 PID 记录过的原始状态）。
pub(super) fn restore_auto_boost(core: &mut Core) {
    let Some(pid) = core.auto_boost_pid.take() else { return };
    if let Some(orig) = core.boosted_targets.remove(&pid) {
        let _ = set_process_priority_raw(pid, orig);
    }
    if let Some(orig_mask) = core.affinity_restore.remove(&pid) {
        let _ = adapt::set_process_affinity(pid, orig_mask);
    }
    if let Some(snap) = core.quality_restore.remove(&pid) {
        adapt::restore_runtime_quality(pid, snap);
    }
    if let Some(tb) = core.thread_boost.remove(&pid) {
        adapt::restore_thread_boost(pid, tb);
    }
    core.adapt_applied.remove(&pid);
    emit_event("perf.auto_boost", json!({ "active": false, "pid": pid, "reason": "" }));
}

pub(super) fn restore_runtime_processes(core: &mut Core) -> (usize, usize) {
    core.auto_boost_pid = None;
    let threads: Vec<(u32, adapt::ThreadBoostRestore)> = core.thread_boost.drain().collect();
    for (pid, tb) in threads {
        adapt::restore_thread_boost(pid, tb);
    }
    let qualities: Vec<(u32, adapt::QualityRestore)> = core.quality_restore.drain().collect();
    for (pid, snap) in qualities {
        adapt::restore_runtime_quality(pid, snap);
    }
    let affinities: Vec<(u32, usize)> = core.affinity_restore.drain().collect();
    let mut restored_affinity = 0usize;
    for (pid, orig_mask) in affinities {
        if adapt::set_process_affinity(pid, orig_mask).is_ok() {
            restored_affinity += 1;
        }
    }
    let boosted: Vec<(u32, u32)> = core.boosted_targets.drain().collect();
    let mut restored_boosted = 0usize;
    for (pid, orig) in boosted {
        if set_process_priority_raw(pid, orig).is_ok() {
            restored_boosted += 1;
        }
    }
    core.adapt_applied.clear();
    (restored_boosted, restored_affinity)
}

/// 检查已套用的进程是否被软件自身或系统改回了优先级 / CPU 亲和性。
pub(super) fn profile_needs_reapply(pid: u32, profile: &AdaptProfile) -> bool {
    let Some(m) = query_process_metrics(pid) else { return false };
    let expected_priority = match profile.priority.as_str() {
        "high" => Some(0x80),
        "smart" => Some(0x8000),
        "normal" => Some(0x20),
        _ => None,
    };
    if let Some(expected) = expected_priority {
        if m.priority_class != expected {
            return true;
        }
    }
    let topo = adapt::cpu_topology();
    let sys_mask = adapt::system_affinity_mask();
    if sys_mask == 0 {
        return false;
    }
    let target_mask = match profile.affinity.as_str() {
        "physical" => topo.physical_mask & sys_mask,
        _ => sys_mask,
    };
    let expected_cores = target_mask.count_ones();
    expected_cores > 0 && m.affinity_cores != expected_cores
}

/// 推荐档位 → 保存到软件适配里的 CPU 档位（只做进程级安全适配，不改 GPU 注册表）。
pub(super) fn adapt_preset_profile(preset: &str) -> AdaptProfile {
    normalize_adapt_profile(match preset {
        "performance" => AdaptProfile { priority: "high".into(), affinity: "all".into() },
        "conservative" => AdaptProfile { priority: "normal".into(), affinity: "all".into() },
        _ => AdaptProfile { priority: "smart".into(), affinity: "all".into() },
    })
}

/// 每秒检查：对已记住适配档位的 CSP / 优动漫新进程自动套用优先级与亲和性；
/// 已套用进程若被系统/软件改回，可按设置持续保持。关闭「启动时自动套用」后只清理已退出 PID。
/// `targets` 由调用方复用同一份进程快照，避免自动调度每秒重复枚举两次进程。
pub(super) fn run_adapt_tick_with(core: &mut Core, targets: &[(ProcInfo, &'static AppDef)]) {
    let profiles = core.settings.adapt_profiles.clone();
    let auto_apply = core.settings.adapt_auto_apply;
    let keep_applied = core.settings.adapt_keep_applied;
    // 没有任何已记住档位 / 待恢复状态且没有已套用进程时，连进程快照都不需要做。
    if profiles.is_empty()
        && core.adapt_applied.is_empty()
        && core.boosted_targets.is_empty()
        && core.affinity_restore.is_empty()
        && core.quality_restore.is_empty()
        && core.thread_boost.is_empty()
    {
        return;
    }
    let alive: HashSet<u32> = targets.iter().map(|(p, _)| p.pid).collect();
    let stale: Vec<u32> = core
        .adapt_applied
        .iter()
        .copied()
        .filter(|pid| !alive.contains(pid))
        .collect();
    for pid in stale {
        core.adapt_applied.remove(&pid);
        core.boosted_targets.remove(&pid);
        core.affinity_restore.remove(&pid);
        core.quality_restore.remove(&pid);
        core.thread_boost.remove(&pid);
    }
    if profiles.is_empty() {
        return;
    }
    for (p, d) in targets {
        let Some(profile) = profiles.get(d.id) else { continue };
        if core.adapt_applied.contains(&p.pid) {
            if keep_applied && profile_needs_reapply(p.pid, profile) {
                let _ = apply_profile_to_pid(core, p.pid, profile);
            }
            continue;
        }
        if !auto_apply {
            continue;
        }
        if apply_profile_to_pid(core, p.pid, profile).is_ok() {
            core.adapt_applied.insert(p.pid);
        }
    }
}

pub(super) fn run_adapt_tick(core: &mut Core) {
    if core.settings.adapt_profiles.is_empty()
        && core.adapt_applied.is_empty()
        && core.boosted_targets.is_empty()
        && core.affinity_restore.is_empty()
        && core.quality_restore.is_empty()
        && core.thread_boost.is_empty()
    {
        return;
    }
    let targets: Vec<(ProcInfo, &'static AppDef)> = snapshot_targets()
        .into_iter()
        .filter(|(_, d)| d.id == "csp" || d.id == "udm")
        .collect();
    run_adapt_tick_with(core, &targets);
}

pub(super) fn run_auto_scheduler_tick(core: &mut Core) {
    let mode = core.settings.scheduler_mode.clone();
    let adapt_needs_targets = !core.settings.adapt_profiles.is_empty()
        || !core.adapt_applied.is_empty()
        || !core.boosted_targets.is_empty()
        || !core.affinity_restore.is_empty()
        || !core.quality_restore.is_empty()
        || !core.thread_boost.is_empty();
    let auto_mode = mode == "auto";
    // 监控模式且没有适配档位时完全不枚举进程；省掉每秒两次 Toolhelp 快照和系统调用。
    if !adapt_needs_targets && !auto_mode {
        if mode == "manual" {
            if !core.pressure_active {
                apply_pressure(core, true, "手动性能模式");
            }
        } else if core.pressure_active {
            apply_pressure(core, false, "性能监控模式");
        }
        return;
    }
    let targets: Vec<(ProcInfo, &'static AppDef)> = snapshot_targets()
        .into_iter()
        .filter(|(_, d)| d.id == "csp" || d.id == "udm")
        .collect();
    if adapt_needs_targets {
        run_adapt_tick_with(core, &targets);
    }
    if mode == "monitor" || mode == "off" {
        if core.auto_boost_pid.is_some() {
            restore_auto_boost(core);
        }
        if core.pressure_active {
            apply_pressure(core, false, "性能监控模式");
        }
        return;
    }
    if mode == "manual" {
        if core.auto_boost_pid.is_some() {
            restore_auto_boost(core);
        }
        if !core.pressure_active {
            apply_pressure(core, true, "手动性能模式");
        }
        return;
    }
    if !auto_mode {
        return;
    }
    // auto：复用同一份优动漫 / CSP 进程快照，每 1 秒采样一次进程 CPU。
    let now = Instant::now();
    let mut max_cpu = 0.0f64;
    let mut any = false;
    let mut alive = Vec::new();
    for (p, _) in &targets {
        alive.push(p.pid);
        let Some(m) = query_process_metrics(p.pid) else { continue };
        let prev = core.scheduler_cpu.get(&p.pid).copied();
        core.scheduler_cpu.insert(p.pid, (m.cpu_100ns, now));
        if let Some((prev_cpu, prev_t)) = prev {
            let dt = now.duration_since(prev_t).as_secs_f64();
            if dt > 0.1 && m.cpu_100ns >= prev_cpu {
                let d_ms = (m.cpu_100ns - prev_cpu) as f64 / 10_000.0;
                let pct = ((d_ms / (dt * 1000.0)) * 100.0).max(0.0);
                if pct > max_cpu {
                    max_cpu = pct;
                }
                any = true;
            }
        }
    }
    core.scheduler_cpu.retain(|pid, _| alive.contains(pid));
    core.last_auto_cpu = (max_cpu * 10.0).round() / 10.0;
    core.last_auto_sample_ms = epoch_ms();
    if any || targets.is_empty() {
        if targets.is_empty() {
            if core.auto_boost_pid.is_some() {
                restore_auto_boost(core);
            }
            if core.pressure_active {
                apply_pressure(core, false, "绘画软件已关闭");
            }
            core.high_streak = 0;
            core.low_streak = 0;
            return;
        }
    }
    let high = core.settings.high_load_percent as f64;
    let low = core.settings.low_load_percent as f64;
    if any {
        if max_cpu >= high {
            core.high_streak = core.high_streak.saturating_add(1);
            core.low_streak = 0;
        } else if max_cpu <= low {
            core.low_streak = core.low_streak.saturating_add(1);
            core.high_streak = 0;
        } else if core.high_streak > 0 || core.low_streak > 0 {
            // 中间区间缓慢衰减，避免抖动。
            core.high_streak = core.high_streak.saturating_sub(1);
            core.low_streak = core.low_streak.saturating_sub(1);
        }
    }
    if !core.pressure_active && core.high_streak >= 2 {
        apply_pressure(core, true, &format!("检测到绘画软件高负载（CPU {:.0}%）", max_cpu));
        // 大笔刷拖动时高负载持续 2 秒：若前台是 CSP/优动漫且尚未套用自定义档位，
        // 临时提升该前台进程（高于标准 + 全部逻辑线程 + 高内存优先级 + 关闭能效节流）；
        // 负载回落后在下方完整恢复，不改动 ArtKit 已保存的档位设置。
        if core.auto_boost_pid.is_none() {
            if let Some(fg_pid) = adapt::foreground_pid() {
                if let Some((p, d)) = targets.iter().find(|(p, _)| p.pid == fg_pid) {
                    if !core.adapt_applied.contains(&p.pid) && !core.boosted_targets.contains_key(&p.pid) {
                        let auto_profile = AdaptProfile { priority: "smart".into(), affinity: "all".into() };
                        if apply_profile_to_pid(core, p.pid, &auto_profile).is_ok() {
                            core.auto_boost_pid = Some(p.pid);
                            emit_event(
                                "perf.auto_boost",
                                json!({
                                    "active": true,
                                    "pid": p.pid,
                                    "appName": d.name,
                                    "reason": "大笔刷高负载：临时提升前台绘画进程优先级、内存页优先级并关闭能效节流",
                                }),
                            );
                        }
                    }
                }
            }
        }
    } else if core.pressure_active && (core.low_streak >= 4 || targets.is_empty()) {
        if core.auto_boost_pid.is_some() {
            restore_auto_boost(core);
        }
        apply_pressure(core, false, "绘画负载已降低");
    } else if core.auto_boost_pid.is_some() {
        // 被临时提升的进程已退出或被用户切走超过退避时间：恢复并等待下一次高负载重新判断。
        let alive_pid = core.auto_boost_pid.unwrap();
        if !targets.iter().any(|(p, _)| p.pid == alive_pid) {
            restore_auto_boost(core);
        }
    }
}

