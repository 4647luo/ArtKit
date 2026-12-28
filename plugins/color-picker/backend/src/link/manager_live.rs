// 连接管理器：屏幕取色实时预览、原色恢复与取色后自动应用。

use super::*;

impl LinkManager {
    /// Resolve which connected adapters should receive a picked colour.
    /// - If the user came from a recognised drawing application, only that application is
    ///   targeted (never push the colour into some other connected app in the background).
    /// - If picking started from ArtKit itself (foreground is not a drawing app), use every
    ///   connected adapter.

    fn resolve_apply_targets(&mut self, foreground_pid: Option<u32>) -> ResolvedTargets {
        let procs = self.detect_processes();
        let fg_proc = foreground_pid.and_then(|pid| procs.iter().find(|p| p.pid == pid).cloned());
        let mut adapter_messages: HashMap<String, String> = HashMap::new();
        let mut context_proc: Option<detect::DetectedProcess> = None;
        let mut targets: Vec<(String, Option<u32>)> = Vec::new();
        // 快速路径：已经识别出取色来源绘画软件时，只查询该适配器的状态；
        // 不再扫描全部适配器（CSP 状态含安装/进程扫描，约 150ms），最终确认和实时会话启动都更快。
        if let Some(p) = fg_proc {
            if !p.link_id.is_empty() {
                // CSP 的完整 adapter_status 会扫描安装与进程（约 150ms）；前台已明确是 CSP 时
                // 直接查询 TCP 会话是否存活即可，状态细节留给 diagnostics。
                let csp_fast_connected = p.link_id == "csp" && self.m_csp().is_connected();
                if csp_fast_connected {
                    targets.push((p.link_id.clone(), Some(p.pid)));
                } else {
                    let st = self.adapter_status(&p.link_id);
                    if is_connected_flag(&st) {
                        targets.push((p.link_id.clone(), Some(p.pid)));
                    } else if let Some(m) = st.get("message").and_then(|v| v.as_str()) {
                        adapter_messages.insert(p.link_id.clone(), m.to_string());
                    }
                }
                context_proc = Some(p);
            }
        }
        if targets.is_empty() && context_proc.is_none() {
            // 从 ArtKit 自身启动取色：保持原有回退，写入所有已连接的适配器。
            for id in IDS {
                let st = self.adapter_status(id);
                let state = st.get("state").and_then(|v| v.as_str()).unwrap_or("");
                match state {
                    "connected" => targets.push((id.to_string(), None)),
                    "waiting_panel" | "waiting_plugin" | "waiting_view" | "plugin_disabled" | "needs_pairing" | "disconnected" | "waiting_qr"
                    | "not_paired" | "paired_idle" | "authentication_failed" | "protocol_error" | "reconnecting"
                    | "connecting" | "authenticating" | "attach_failed" | "unsupported" => {
                        if let Some(m) = st.get("message").and_then(|v| v.as_str()) {
                            adapter_messages.insert(id.to_string(), m.to_string());
                        }
                    }
                    _ => {}
                }
            }
        }
        let proc_names: Vec<String> = procs.iter().map(|p| format!("{}（pid {}）", adapter_display_name(&p.link_id), p.pid)).collect();
        ResolvedTargets { targets, context_proc, adapter_messages, procs_empty: procs.is_empty(), proc_names }
    }

    /// Begin the live preview session used while the screen-picker overlay is open: resolve the
    /// same target(s) as `auto_apply_fg` and temporarily pin their instance routing so each cursor
    /// move can write without re-enumerating processes. Returns a JSON summary.
    pub fn live_begin(&mut self, foreground_pid: Option<u32>, enabled: bool) -> Value {
        self.live_end();
        if !enabled {
            return json!({ "ok": true, "enabled": false, "live": false, "targets": [], "names": [], "reason": "disabled" });
        }
        let mut res = self.resolve_apply_targets(foreground_pid);
        // 实时预览只写当前前台绘画软件；仅当从 ArtKit 自身启动且只连接了一个绘画软件时
        // 才写这个唯一目标，绝不在多个后台软件之间广播。
        if let Some(fg) = &res.context_proc {
            let fg_pid = fg.pid;
            res.targets.retain(|(_, hint)| *hint == Some(fg_pid));
        } else if res.targets.len() != 1 {
            res.targets.clear();
        }
        // 画世界 Pro 已改为 QColor 内存直写（亚毫秒、精确），与其他适配器一样支持拖动预览。
        if res.targets.is_empty() {
            let reason = if foreground_pid.is_none() {
                "未从绘画软件窗口启动取色，拖动中不做实时预览".to_string()
            } else if res.context_proc.is_none() {
                "当前前台不是已识别的绘画软件，拖动中不做实时预览".to_string()
            } else if let Some(p) = &res.context_proc {
                let name = adapter_display_name(&p.link_id);
                res.adapter_messages.get(&p.link_id).cloned().unwrap_or_else(|| format!("{name} 尚未与 ArtKit 建立连接"))
            } else if res.procs_empty {
                "未检测到正在运行的绘画软件".to_string()
            } else {
                format!("检测到 {} 正在运行，但尚未与 ArtKit 建立连接", res.proc_names.join("、"))
            };
            return json!({ "ok": true, "enabled": true, "live": false, "targets": [], "names": [], "reason": reason });
        }
        let mut state = LiveState {
            targets: res.targets.clone(),
            originals: Vec::new(),
            saved_photoshop_pid: self.settings.photoshop_pid,
            saved_udm_pid: self.settings.udm_pid,
            saved_krita_pid: self.m_krita().preferred_pid(),
            sai2_temp_pid: None,
        };
        for (id, hint) in &res.targets {
            match (id.as_str(), hint) {
                ("photoshop", Some(pid)) => self.settings.photoshop_pid = Some(*pid),
                ("udm", Some(pid)) => self.m_udm().set_preferred_pid(Some(*pid)),
                ("krita", Some(pid)) => self.m_krita().set_preferred_pid(Some(*pid)),
                ("sai2", Some(pid)) => {
                    let same = self.m_sai2().pid == Some(*pid);
                    if !same && self.m_sai2().connect(Some(*pid)).is_ok() {
                        state.sai2_temp_pid = Some(*pid);
                    }
                }
                _ => {}
            }
        }
        // 在真正写入实时预览之前抓取目标实例原色，供取消时恢复。读取失败不阻塞实时预览
        // （仅记录为 None，取消时无法恢复该实例，但不会误用别的实例颜色）。
        let pinned_targets = state.targets.clone();
        for (id, hint) in &pinned_targets {
            let snap = self.capture_live_original(id, *hint);
            state.originals.push((id.clone(), *hint, snap));
        }
        let ids: Vec<String> = state.targets.iter().map(|(id, _)| id.clone()).collect();
        let names: Vec<String> = ids.iter().map(|id| adapter_display_name(id)).collect();
        let entries: Vec<Value> = state.targets.iter().map(|(id, pid)| json!([id, pid])).collect();
        self.live = Some(state);
        json!({
            "ok": true, "enabled": true, "live": true, "targets": ids, "names": names,
            "targetEntries": entries, "reason": ""
        })
    }

    /// Write one foreground colour to the live preview target(s) using the pinned routing.
    pub fn live_write(&mut self, rgb: Rgb) -> Value {
        let Some(state) = self.live.clone() else {
            return json!({ "ok": false, "skipped": true, "reason": "no_live_session" });
        };
        if state.targets.is_empty() {
            return json!({ "ok": false, "skipped": true, "reason": "no_target" });
        }
        let spec = WriteSpec { op: "fg".into(), rgb, bg: None, transparent: false };
        let mut results: Vec<Value> = Vec::new();
        for (id, _) in &state.targets {
            let r = self.write_one(id, &spec);
            results.push(json!({
                "id": id,
                "ok": r.get("ok").cloned().unwrap_or(json!(false)),
                "verified": r.get("verified").cloned().unwrap_or(json!(false)),
                "status": r.get("status").cloned().unwrap_or(Value::Null),
                "message": r.get("message").cloned().unwrap_or(Value::Null),
            }));
        }
        let all_ok = !results.is_empty() && results.iter().all(|r| r.get("verified").and_then(|v| v.as_bool()).unwrap_or(false));
        json!({
            "ok": all_ok,
            "live": true,
            "color": format!("#{:02X}{:02X}{:02X}", rgb.r, rgb.g, rgb.b),
            "results": results,
        })
    }

    fn capture_live_original(&mut self, id: &str, hint: Option<u32>) -> Option<LinkSnapshot> {
        match id {
            "photoshop" => self.m_ps().preview_snapshot(hint),
            "csp" => self.m_csp().preview_snapshot(),
            "udm" => self.m_udm().read().ok(),
            "sai2" => {
                let attached_ok = hint.map_or(true, |pid| self.m_sai2().pid == Some(pid));
                if attached_ok {
                    self.m_sai2().read().ok()
                } else {
                    None
                }
            }
            "krita" => self.m_krita().read().ok(),
            "hsjpro" => self.m_hsjpro().read().ok(),
            _ => None,
        }
    }

    /// Stop the live preview session and restore any temporary instance routing.
    /// Does NOT restore the pre-session foreground colour (used before final commit or a new
    /// session). Pending async previews (Krita queue / Photoshop mailbox) are discarded.
    pub fn live_end(&mut self) -> Value {
        self.live_end_inner(false)
    }

    /// End the session because the user cancelled: additionally restore each target instance's
    /// original foreground colour so cancelling leaves no preview colour behind.
    pub fn live_cancel(&mut self) -> Value {
        self.live_end_inner(true)
    }

    fn live_end_inner(&mut self, restore_originals: bool) -> Value {
        let Some(state) = self.live.take() else {
            return json!({ "ok": true, "live": false });
        };
        // 1) 先丢弃未消费的异步预览：Krita 清空桥接单槽；Photoshop 删除尚未被面板读取的
        //    per-PID 命令文件，防止会话结束后 CEP 面板再执行一次旧预览。
        for (id, hint) in &state.targets {
            match id.as_str() {
                "krita" => self.m_krita().cancel_preview(),
                "photoshop" => self.m_ps().cancel_preview(*hint),
                _ => {}
            }
        }
        // 2) 取消路径：用原有完整写入 + 回读校验把前景色恢复为会话开始前的快照。
        //    仍在临时固定路由生效期间恢复，避免写到其他实例；每项结果如实返回。
        let mut restored: Vec<Value> = Vec::new();
        if restore_originals {
            for (id, hint, original) in state.originals.clone() {
                let Some(snap) = original else { continue };
                let rgb = Rgb { r: snap.fg.r, g: snap.fg.g, b: snap.fg.b };
                // Photoshop 无透明前景语义，其余适配器按原快照恢复透明标记。
                let transparent = if id == "photoshop" { false } else { snap.fg.transparent };
                let spec = WriteSpec { op: "fg".into(), rgb, bg: None, transparent };
                let out = if id == "udm" && transparent {
                    // UDM 的透明写入分支只切透明标记、不写 RGB：先恢复 RGB，再恢复透明。
                    let opaque = WriteSpec { op: "fg".into(), rgb, bg: None, transparent: false };
                    let first = self.write_one_with_hint(&id, &opaque, hint);
                    let second = self.write_one_with_hint(&id, &spec, hint);
                    let ok = first.get("ok").and_then(|v| v.as_bool()).unwrap_or(false)
                        && second.get("ok").and_then(|v| v.as_bool()).unwrap_or(false);
                    json!({ "id": id, "ok": ok, "verified": ok, "status": if ok { "verified" } else { "restore_failed" } })
                } else {
                    let o = self.write_one_with_hint(&id, &spec, hint);
                    json!({
                        "id": id,
                        "ok": o.get("ok").cloned().unwrap_or(json!(false)),
                        "verified": o.get("verified").cloned().unwrap_or(json!(false)),
                        "status": o.get("status").cloned().unwrap_or(Value::Null),
                        "message": o.get("message").cloned().unwrap_or(Value::Null),
                    })
                };
                restored.push(out);
            }
        }
        // 3) 恢复会话前的实例路由。
        if self.settings.photoshop_pid != state.saved_photoshop_pid {
            self.settings.photoshop_pid = state.saved_photoshop_pid;
        }
        if self.m_udm().preferred_pid() != state.saved_udm_pid {
            self.m_udm().set_preferred_pid(state.saved_udm_pid);
        }
        if self.m_krita().preferred_pid() != state.saved_krita_pid {
            self.m_krita().set_preferred_pid(state.saved_krita_pid);
        }
        if let Some(pid) = state.sai2_temp_pid {
            if self.m_sai2().pid == Some(pid) {
                self.m_sai2().disconnect();
            }
        }
        json!({ "ok": true, "live": false, "restored": restored })
    }

    pub fn live_active(&self) -> bool {
        self.live.is_some()
    }

    /// Auto-apply the freshly picked colour to the foreground colour of the current drawing
    /// application. This is the single entry point used by `picker.commit`.
    ///
    /// - `foreground_pid`: PID of the window that was foreground before the picker overlay
    ///   opened (the drawing application the user came from).
    /// - `enabled`: false when the user turned auto-apply off (`autoPushOnPick=false`).
    ///
    /// Returns a JSON object whose `status` is one of `applied`, `not_running`,
    /// `not_connected`, `failed`, `clipboard_only`. `applied` is only ever true when the
    /// adapter read the foreground colour back and it matched the picked colour.

    pub fn auto_apply_fg(&mut self, hex: &str, foreground_pid: Option<u32>, enabled: bool) -> Value {
        let hex_up = format!("#{}", hex.trim().trim_start_matches('#').to_uppercase());
        let base = |status: &str, message: String| -> Value {
            json!({
                "status": status, "applied": false, "clipboard": true, "fallback": "clipboard",
                "hex": hex_up, "message": message, "targets": [], "results": [],
            })
        };
        let Some(rgb) = parse_hex_rgb(&hex_up) else {
            return base(APPLY_FAILED, "颜色格式无效，仅复制到剪贴板，尚未应用。".into());
        };
        if !enabled {
            return base(APPLY_CLIPBOARD_ONLY, "仅复制到剪贴板，尚未应用（自动应用已关闭）。".into());
        }
        let spec = WriteSpec { op: "fg".into(), rgb, bg: None, transparent: false };
        let res = self.resolve_apply_targets(foreground_pid);
        let (targets, context_proc, adapter_messages, procs_empty, proc_names) =
            (res.targets, res.context_proc, res.adapter_messages, res.procs_empty, res.proc_names);

        if targets.is_empty() {
            if let Some(p) = &context_proc {
                let name = adapter_display_name(&p.link_id);
                let reason = adapter_messages
                    .get(&p.link_id)
                    .cloned()
                    .unwrap_or_else(|| format!("{name} 正在运行，但尚未与 ArtKit 建立连接"));
                let mut out = base(APPLY_NOT_CONNECTED, format!("{reason}。颜色仅复制到剪贴板，尚未应用到 {name}。"));
                if let Some(o) = out.as_object_mut() {
                    o.insert("targetAdapter".into(), json!(p.link_id));
                    o.insert("targetName".into(), json!(name));
                    o.insert("targetPid".into(), json!(p.pid));
                    o.insert("processName".into(), json!(p.exe_name));
                    o.insert("reasonCode".into(), json!("not_connected"));
                }
                return out;
            }
            if procs_empty {
                return base(APPLY_NOT_RUNNING, "未检测到正在运行的绘画软件，颜色仅复制到剪贴板，尚未应用。".into());
            }
            let mut out = base(APPLY_NOT_CONNECTED, format!("检测到 {} 正在运行，但尚未与 ArtKit 建立连接。颜色仅复制到剪贴板，尚未应用。", proc_names.join("、")));
            if let Some(o) = out.as_object_mut() {
                o.insert("reasonCode".into(), json!("not_connected"));
            }
            return out;
        }

        // 4. Write + verify. 最终确认不受实时节流影响；CSP 低延迟直写后若尚未收到回执，
        // 在这里补一次回读验证，只有回读一致才报告 verified/applied。
        let mut results: Vec<Value> = Vec::new();
        for (id, pid_hint) in &targets {
            let t_write = Instant::now();
            let mut result = self.write_one_with_hint(id, &spec, *pid_hint);
            let write_ms = t_write.elapsed().as_secs_f64() * 1000.0;
            let mut readback_ms = result.get("readbackMs").and_then(|v| v.as_f64()).unwrap_or(0.0);
            if id == "csp" && result.get("verified").and_then(|v| v.as_bool()).unwrap_or(false) != true {
                let t_read = Instant::now();
                match self.read("csp") {
                    Ok((snap, _)) if snap.fg.r == rgb.r && snap.fg.g == rgb.g && snap.fg.b == rgb.b => {
                        readback_ms = t_read.elapsed().as_secs_f64() * 1000.0;
                        self.record_written("csp", snap.clone());
                        if let Some(o) = result.as_object_mut() {
                            o.insert("ok".into(), json!(true));
                            o.insert("success".into(), json!(true));
                            o.insert("status".into(), json!("verified"));
                            o.insert("verified".into(), json!(true));
                            o.insert("applied".into(), json!(true));
                            o.insert("errorCode".into(), Value::Null);
                            o.insert("error".into(), Value::Null);
                            o.insert("message".into(), json!("已写入 CSP 并回读校验一致"));
                            o.insert("snapshot".into(), photoshop::snapshot_json(&snap));
                        }
                    }
                    Ok((snap, _)) => {
                        readback_ms = t_read.elapsed().as_secs_f64() * 1000.0;
                        if let Some(o) = result.as_object_mut() {
                            o.insert("verified".into(), json!(false));
                            o.insert("ok".into(), json!(false));
                            o.insert("status".into(), json!("readback_mismatch"));
                            o.insert("message".into(), json!(format!(
                                "已发送到 CSP，但回读颜色 {} 与目标 {} 不一致",
                                snap.hex(), hex_up
                            )));
                            o.insert("snapshot".into(), photoshop::snapshot_json(&snap));
                        }
                    }
                    Err(e) => {
                        readback_ms = t_read.elapsed().as_secs_f64() * 1000.0;
                        if let Some(o) = result.as_object_mut() {
                            o.insert("verified".into(), json!(false));
                            o.insert("message".into(), json!(format!("CSP 写入后回读失败：{e}")));
                        }
                    }
                }
            }
            if let Some(o) = result.as_object_mut() {
                let pure_write_ms = (write_ms - readback_ms).max(0.0);
                o.insert("writeMs".into(), json!((pure_write_ms * 1000.0).round() / 1000.0));
                o.insert("readbackMs".into(), json!((readback_ms * 1000.0).round() / 1000.0));
            }
            results.push(result);
        }
        let target_ids: Vec<String> = targets.iter().map(|(id, _)| id.clone()).collect();
        let target_names: Vec<String> = target_ids.iter().map(|id| adapter_display_name(id)).collect();
        let failures: Vec<String> = results
            .iter()
            .zip(target_ids.iter())
            .filter(|(r, _)| r.get("verified").and_then(|v| v.as_bool()).unwrap_or(false) != true)
            .map(|(r, id)| {
                let msg = r.get("message").or_else(|| r.get("error")).and_then(|v| v.as_str()).unwrap_or("未验证");
                format!("{}：{msg}", adapter_display_name(id))
            })
            .collect();
        let target_pid = targets.first().and_then(|(_, p)| *p).or_else(|| results.first().and_then(|r| r.get("targetPid").and_then(|v| v.as_u64()).map(|n| n as u32)));
        if failures.is_empty() {
            let message = if target_names.len() == 1 {
                format!("已应用到 {} 前景色", target_names[0])
            } else {
                format!("已应用到 {} 的前景色", target_names.join("、"))
            };
            json!({
                "status": APPLY_APPLIED, "applied": true, "partial": false, "verified": true,
                "clipboard": true, "fallback": "clipboard", "hex": hex_up, "message": message,
                "targetAdapter": target_ids.first().cloned().unwrap_or_default(),
                "targetName": target_names.first().cloned().unwrap_or_default(),
                "targetPid": target_pid,
                "targets": target_ids, "results": results,
            })
        } else {
            let any_verified = failures.len() < results.len();
            let message = format!("应用失败（{}）。颜色已复制到剪贴板，可手动粘贴。", failures.join("；"));
            json!({
                "status": APPLY_FAILED, "applied": any_verified, "partial": any_verified, "verified": false,
                "clipboard": true, "fallback": "clipboard", "hex": hex_up, "message": message,
                "targetAdapter": target_ids.first().cloned().unwrap_or_default(),
                "targetName": target_names.first().cloned().unwrap_or_default(),
                "targetPid": target_pid,
                "targets": target_ids, "results": results,
            })
        }
    }

}

