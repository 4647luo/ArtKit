// 连接管理器：单适配器写入、回执校验与失败结果构造。

use super::*;

impl LinkManager {
    pub fn failed_result_pub(id: &str, status: &str, code: &str, error: &str, operation_id: &str) -> Value {
        Self::failed_result(id, status, code, error, operation_id)
    }

    fn failed_result(id: &str, status: &str, code: &str, error: &str, operation_id: &str) -> Value {
        json!({
            "id": id, "adapterId": id, "operationId": operation_id,
            "ok": false, "success": false, "status": status,
            "sent": false, "applied": false, "verified": false,
            "errorCode": code, "error": error, "message": error,
        })
    }

    /// 兼容入口（非 ColorLane 路径保留原 LinkManager 内执行 + 统计更新）；ColorLane 直接走 write_one_direct 避免全局 LinkManager 锁。
    pub fn write_one(&mut self, id: &str, spec: &WriteSpec) -> Value {
        Self::write_one_direct(&self.adapter_handles(), &self.live_echo, self.settings.photoshop_pid, id, spec, 0)
    }

    /// 在不持有 Mutex<LinkManager> 的前提下只锁目标适配器执行一次确认写入。
    /// 返回 JSON schema 与原 LinkManager::write_one 完全一致。
    pub fn write_one_direct(
        handles: &AdapterHandles,
        live_echo: &Arc<Mutex<HashMap<String, (SlotColor, Instant)>>>,
        ps_pid: Option<u32>,
        id: &str,
        spec: &WriteSpec,
        csp_lock_ms: u64,
    ) -> Value {
        let operation_id = crate::injection::next_operation_id("link-write");
        match id {
            "photoshop" => match handles.ps.lock().unwrap_or_else(|e| e.into_inner()).write(ps_pid, spec) {
                Ok(v) => {
                    let verified = v.get("verified").and_then(|x| x.as_bool()).unwrap_or(false);
                    let applied = v.get("applied").and_then(|x| x.as_bool()).unwrap_or(false);
                    let status = v.get("status").and_then(|x| x.as_str()).unwrap_or(if verified { "verified" } else { "sent_unverified" }).to_string();
                    if verified && spec.op != "bg" {
                        if let Ok(mut m) = live_echo.lock() { m.insert(id.to_string(), (SlotColor::opaque(spec.rgb), Instant::now())); }
                    }
                    json!({
                        "id": id, "adapterId": id, "operationId": v.get("operationId").cloned().unwrap_or(json!(operation_id)),
                        "targetId": id, "targetPid": v.get("targetPid").cloned().unwrap_or(Value::Null),
                        "ok": verified, "success": verified, "status": status,
                        "sent": v.get("sent").cloned().unwrap_or(json!(true)), "applied": applied, "verified": verified,
                        "slot": spec.op, "mode": v.get("mode").cloned().unwrap_or_else(|| json!("cep-actionmanager")), "color": hex_of(&SlotColor::opaque(spec.rgb)),
                        "errorCode": if verified { Value::Null } else { json!("unverified") },
                        "message": v.get("message").cloned().unwrap_or(Value::Null),
                        "error": if verified { Value::Null } else { v.get("message").cloned().unwrap_or(json!("未验证")) },
                        "snapshot": v.get("snapshot").cloned().unwrap_or(Value::Null),
                    })
                }
                Err(e) => Self::failed_result(id, "failed", "write_failed", &e, &operation_id),
            },
            "csp" => {
                let mut guard = if csp_lock_ms == 0 { handles.csp.lock().unwrap_or_else(|e| e.into_inner()) } else {
                    let t0 = Instant::now();
                    loop {
                        match handles.csp.try_lock() {
                            Ok(g) => break g,
                            Err(std::sync::TryLockError::Poisoned(e)) => break e.into_inner(),
                            Err(std::sync::TryLockError::WouldBlock) => {
                                if t0.elapsed() >= Duration::from_millis(csp_lock_ms) {
                                    return Self::failed_result(id, "failed", "adapter_busy", "CSP 正忙于重连或连接操作，本次写入已放弃等待（不影响其它软件）", &operation_id);
                                }
                                std::thread::sleep(Duration::from_millis(3));
                            }
                        }
                    }
                };
                let outcome = guard.write(spec);
                let live_v = guard.verified();
                drop(guard);
                match outcome {
                    Ok(outcome) => {
                        let verified = outcome.all_verified();
                        let any_applied = outcome.any_applied();
                        let any_sent = [outcome.fg.as_ref(), outcome.bg.as_ref()].into_iter().flatten().any(|a| a.sent);
                        let detail_err = [outcome.fg.as_ref(), outcome.bg.as_ref()].into_iter().flatten().find_map(|a| a.error.clone());
                        let ok = any_applied && detail_err.is_none();
                        let status = if verified { "verified" } else if ok { "sent" } else if any_sent { "needs_confirmation" } else { "failed" };
                        let ack_json = |a: &Option<csp::CspWriteAck>| a.as_ref().map(|x| json!(x)).unwrap_or(Value::Null);
                        let message: String = if verified {
                            "CSP 已回读确认主/副颜色槽".to_string()
                        } else if ok {
                            "已低延迟直写到 CSP（读取 / 轮询时回读确认颜色）".to_string()
                        } else {
                            format!("CSP 写入未完成：{}", detail_err.clone().unwrap_or_else(|| "未收到命令响应".into()))
                        };
                        if ok && spec.op != "bg" {
                            if let Ok(mut m) = live_echo.lock() { m.insert(id.to_string(), (SlotColor::opaque(spec.rgb), Instant::now())); }
                        }
                        json!({
                            "id": id, "adapterId": id, "operationId": operation_id,
                            "targetId": "csp-companion", "targetPid": Value::Null,
                            "ok": ok, "success": ok, "status": status,
                            "sent": any_sent, "applied": any_applied, "verified": verified,
                            "slot": spec.op, "mode": "csp-companion", "color": hex_of(&SlotColor::opaque(spec.rgb)),
                            "errorCode": if ok { Value::Null } else { json!("not_applied") },
                            "message": message.clone(),
                            "error": if ok { Value::Null } else { json!(detail_err.clone().unwrap_or_else(|| message.clone())) },
                            "slots": { "fg": ack_json(&outcome.fg), "bg": ack_json(&outcome.bg) },
                            "liveVerified": live_v,
                            "readbackMs": (outcome.readback_ms * 1000.0).round() / 1000.0,
                            "snapshot": photoshop::snapshot_json(&outcome.snapshot),
                        })
                    }
                    Err(e) => Self::failed_result(id, "failed", "write_failed", &e, &operation_id),
                }
            }
            "udm" => {
                let mut g = handles.udm.lock().unwrap_or_else(|e| e.into_inner());
                let res = g.write(spec);
                let pid_now = g.pid;
                let via_panel = g.last_write_used_panel();
                drop(g);
                match res {
                    Ok(snap) => {
                        let color_ok = |slot: &SlotColor, t: Rgb, transparent: bool| -> bool {
                            if slot.transparent != transparent || transparent {
                                return slot.transparent == transparent;
                            }
                            let d = (slot.r as i16 - t.r as i16).abs().max((slot.g as i16 - t.g as i16).abs()).max((slot.b as i16 - t.b as i16).abs());
                            // 原生色环/色块点击受界面取整与边缘抗锯齿影响，允许 ≤12/255 的误差；内存写入要求精确一致。
                            d <= if via_panel { 12 } else { 0 }
                        };
                        let target = spec.rgb;
                        let fg_ok = color_ok(&snap.fg, target, spec.transparent && spec.op != "bg");
                        let bg_target = spec.bg.unwrap_or(spec.rgb);
                        let bg_ok = if spec.op == "both" { color_ok(&snap.bg, bg_target, false) } else { true };
                        let verified = fg_ok && bg_ok;
                        if verified && spec.op != "bg" {
                            // 面板点击存在界面取整（实际值可能与目标差 ≤12），回声表必须记录“实际回读色”，
                            // 否则轮询读到实际色会被当成外部改色回推给调色面板，造成颜色来回抖动（抽搐）。
                            if let Ok(mut m) = live_echo.lock() { m.insert(id.to_string(), (SlotColor { r: snap.fg.r, g: snap.fg.g, b: snap.fg.b, transparent: false }, Instant::now())); }
                        }
                        json!({
                            "id": id, "adapterId": id, "operationId": operation_id,
                            "targetId": "udm", "targetPid": pid_now,
                            "ok": verified, "success": verified, "status": if verified { "verified" } else { "sent_unverified" },
                            "sent": true, "applied": true, "verified": verified,
                            "slot": spec.op, "mode": if via_panel { "udm-panel-click" } else { "udm-memory" },
                            "color": hex_of(&SlotColor::opaque(target)),
                            "actualColor": hex_of(&snap.fg),
                            "errorCode": if verified { Value::Null } else { json!("readback_mismatch") },
                            "message": if verified {
                                if via_panel { "已通过优动漫 PAINT 原生色轮/色块面板同步前景色并回读校验一致".to_string() }
                                else { "已写入优动漫 PAINT 颜色槽并回读校验一致".to_string() }
                            } else { "已写入但回读校验不一致，适配器将断开连接".into() },
                            "error": if verified { Value::Null } else { json!("回读校验不一致") },
                            "snapshot": photoshop::snapshot_json(&snap),
                        })
                    }
                    Err(e) => {
                        let (status, code) = if e.contains("不在已验证兼容矩阵") { ("unsupported_version", "unsupported_version") } else if e.contains("权限") { ("permission_denied", "permission_denied") } else if e.contains("多个") { ("needs_confirmation", "instance_ambiguous") } else { ("failed", "write_failed") };
                        Self::failed_result(id, status, code, &e, &operation_id)
                    }
                }
            }
            "sai2" => {
                let mut g = handles.sai2.lock().unwrap_or_else(|e| e.into_inner());
                let res = g.write(spec);
                let pid_now = g.pid;
                drop(g);
                match res {
                    Ok((snap, verified)) => {
                        if verified && spec.op != "bg" {
                            if let Ok(mut m) = live_echo.lock() { m.insert(id.to_string(), (SlotColor { r: snap.fg.r, g: snap.fg.g, b: snap.fg.b, transparent: false }, Instant::now())); }
                        }
                        json!({
                            "id": id, "adapterId": id, "operationId": operation_id,
                            "targetId": "sai2", "targetPid": pid_now,
                            "ok": verified, "success": verified, "status": if verified { "verified" } else { "sent_unverified" },
                            "sent": true, "applied": true, "verified": verified,
                            "slot": spec.op, "mode": "sai2-memory", "color": hex_of(&SlotColor::opaque(spec.rgb)),
                            "errorCode": if verified { Value::Null } else { json!("readback_mismatch") },
                            "message": if verified { "已写入 SAI 2 颜色槽并回读校验一致" } else { "已写入 SAI 2 颜色槽，但回读校验不一致" },
                            "error": if verified { Value::Null } else { json!("回读校验不一致") },
                            "snapshot": photoshop::snapshot_json(&snap),
                        })
                    }
                    Err(e) => {
                        let (status, code) = if e.contains("特征码") { ("unsupported_version", "unsupported_version") } else if e.contains("权限") { ("permission_denied", "permission_denied") } else { ("failed", "write_failed") };
                        Self::failed_result(id, status, code, &e, &operation_id)
                    }
                }
            }
            "krita" => {
                let mut g = handles.krita.lock().unwrap_or_else(|e| e.into_inner());
                let res = g.write(spec);
                let pid_now = g.active_pid();
                drop(g);
                match res {
                    Ok((snap, verified)) => {
                        if verified && spec.op != "bg" {
                            if let Ok(mut m) = live_echo.lock() { m.insert(id.to_string(), (SlotColor { r: snap.fg.r, g: snap.fg.g, b: snap.fg.b, transparent: false }, Instant::now())); }
                        }
                        json!({
                            "id": id, "adapterId": id, "operationId": operation_id,
                            "targetId": "krita", "targetPid": pid_now,
                            "ok": verified, "success": verified, "status": if verified { "verified" } else { "sent_unverified" },
                            "sent": true, "applied": true, "verified": verified,
                            "slot": spec.op, "mode": "krita-plugin-http", "color": hex_of(&SlotColor::opaque(spec.rgb)),
                            "errorCode": if verified { Value::Null } else { json!("readback_mismatch") },
                            "message": if verified { "已写入 Krita 颜色并回读校验一致" } else { "已写入 Krita 颜色，但回读校验不一致" },
                            "error": if verified { Value::Null } else { json!("回读校验不一致") },
                            "snapshot": photoshop::snapshot_json(&snap),
                        })
                    }
                    Err(e) => {
                        let (status, code) = if e.contains("没有打开的画布") || e.contains("no_view") { ("needs_view", "no_view") } else { ("failed", "write_failed") };
                        Self::failed_result(id, status, code, &e, &operation_id)
                    }
                }
            }
            "hsjpro" => {
                let mut g = handles.hsjpro.lock().unwrap_or_else(|e| e.into_inner());
                let res = g.write(spec);
                let pid_now = g.pid;
                let via_panel = g.last_write_used_panel();
                let exp_mem = g.memory_write_experimental();
                drop(g);
                match res {
                    Ok((snap, verified)) => {
                        let actual = snap.hex();
                        let target_hex = hex_of(&SlotColor::opaque(spec.rgb));
                        if verified {
                            // 面板点击/精确内存写入可能有 1~4 级取整，回声表记录实际回读色，防止轮询误判为外部改色。
                            if let Ok(mut m) = live_echo.lock() { m.insert(id.to_string(), (SlotColor { r: snap.fg.r, g: snap.fg.g, b: snap.fg.b, transparent: false }, Instant::now())); }
                            let mode = if via_panel { "hsjpro-panel-click" } else { "hsjpro-memory" };
                            let message = if via_panel {
                                format!("已通过颜色面板写入画世界 Pro 前景色 {actual}（目标 {target_hex}）")
                            } else if exp_mem {
                                format!("已通过内存写入画世界 Pro 画笔颜色 {actual}（目标 {target_hex}）；原生色轮/前景色块界面可能暂不刷新，画笔已使用新色")
                            } else {
                                format!("已写入画世界 Pro 前景色槽 {actual}（目标 {target_hex}）")
                            };
                            json!({
                                "id": id, "adapterId": id, "operationId": operation_id,
                                "targetId": "hsjpro", "targetPid": pid_now,
                                "ok": true, "success": true, "status": "verified",
                                "sent": true, "applied": true, "verified": true,
                                "slot": spec.op, "mode": mode, "color": actual,
                                "errorCode": Value::Null,
                                "message": message,
                                "error": Value::Null,
                                "snapshot": photoshop::snapshot_json(&snap),
                            })
                        } else {
                            json!({
                                "id": id, "adapterId": id, "operationId": operation_id,
                                "targetId": "hsjpro", "targetPid": pid_now,
                                "ok": false, "success": false, "status": "sent_unverified",
                                "sent": true, "applied": true, "verified": false,
                                "slot": spec.op, "mode": if via_panel { "hsjpro-panel-click" } else { "hsjpro-memory" }, "color": actual,
                                "errorCode": "readback_mismatch",
                                "message": format!("已向画世界 Pro 写入颜色，但回读颜色 {actual} 与目标 {target_hex} 不一致"),
                                "error": "回读校验不一致",
                                "snapshot": photoshop::snapshot_json(&snap),
                            })
                        }
                    }
                    Err(e) => {
                        let (status, code) = if e.contains("权限") { ("permission_denied", "permission_denied") } else if e.contains("仅支持") { ("unsupported", "unsupported_slot") } else { ("failed", "write_failed") };
                        Self::failed_result(id, status, code, &e, &operation_id)
                    }
                }
            }
            other if other == "sai1" => Self::failed_result(other, "unsupported", "unsupported_adapter", "PaintTool SAI 1 不支持直接写入颜色；取色结果已复制到剪贴板，请在 SAI 1 中手动输入 HEX/RGB。", &operation_id),
            other => Self::failed_result(other, "failed", "unknown_adapter", "未知的软件适配器", &operation_id),
        }
    }

    /// Writes to one adapter, pinning the instance the user was actually in when `pid_hint`
    /// is given (multi-instance Photoshop / 优动漫 PAINT / SAI 2). The stored preference is
    /// restored afterwards so a one-off pick never changes the user's saved routing.
    pub(super) fn write_one_with_hint(&mut self, id: &str, spec: &WriteSpec, pid_hint: Option<u32>) -> Value {
        match (id, pid_hint) {
            ("photoshop", Some(pid)) => {
                let prev = self.settings.photoshop_pid;
                self.settings.photoshop_pid = Some(pid);
                let out = self.write_one(id, spec);
                self.settings.photoshop_pid = prev;
                out
            }
            ("udm", Some(pid)) => {
                self.m_udm().set_preferred_pid(Some(pid));
                let out = self.write_one(id, spec);
                self.m_udm().set_preferred_pid(self.settings.udm_pid);
                out
            }
            ("sai2", Some(pid)) => {
                if self.m_sai2().pid != Some(pid) {
                    let _ = self.m_sai2().connect(Some(pid));
                }
                let out = self.write_one(id, spec);
                // One-off routing: drop the temporary attach so later picks follow the active instance.
                if self.m_sai2().pid == Some(pid) {
                    self.m_sai2().disconnect();
                }
                out
            }
            ("krita", Some(pid)) => {
                let prev = self.m_krita().preferred_pid();
                self.m_krita().set_preferred_pid(Some(pid));
                let out = self.write_one(id, spec);
                self.m_krita().set_preferred_pid(prev);
                out
            }
            _ => self.write_one(id, spec),
        }
    }
}
