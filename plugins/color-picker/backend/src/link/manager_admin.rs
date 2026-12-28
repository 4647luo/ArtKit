// 连接管理器：设置读写、适配器状态、连接诊断与日志清理。

use super::*;

impl LinkManager {
    pub fn save_settings(&self) -> Result<(), String> {
        let text = serde_json::to_string_pretty(&self.settings).map_err(|e| e.to_string())?;
        std::fs::write(self.data_dir.join(SETTINGS_FILE), text).map_err(|e| format!("保存软件连接设置失败: {e}"))
    }

    pub fn update_settings(&mut self, patch: &Value) -> Result<Value, String> {
        let p = patch.get("patch").unwrap_or(patch);
        if let Some(v) = p.get("watchExternal").and_then(|v| v.as_bool()) {
            self.settings.watch_external = v;
        }
        if let Some(v) = p.get("autoPushOnPick").and_then(|v| v.as_bool()) {
            self.settings.auto_push_on_pick = v;
        }
        if let Some(v) = p.get("photoshopPid") {
            self.settings.photoshop_pid = v.as_u64().map(|n| n as u32);
        }
        if let Some(v) = p.get("udmPid") {
            self.settings.udm_pid = v.as_u64().map(|n| n as u32);
            self.m_udm().set_preferred_pid(self.settings.udm_pid);
        }
        if let Some(v) = p.get("cspAutoConnect").and_then(|v| v.as_bool()) {
            self.settings.csp_auto_connect = v;
        }
        if let Some(v) = p.get("udmWheelSync").and_then(|v| v.as_bool()) {
            self.settings.udm_wheel_sync = v;
            self.m_udm().set_wheel_sync(v);
        }
        if let Some(v) = p.get("hsjWheelSync").and_then(|v| v.as_bool()) {
            self.settings.hsj_wheel_sync = v;
            self.m_hsjpro().set_wheel_sync(v);
        }
        if let Some(v) = p.get("saiWheelSync").and_then(|v| v.as_bool()) {
            self.settings.sai_wheel_sync = v;
            self.m_sai2().set_wheel_sync(v);
        }
        // 画世界 Pro 内存写入已成为固定主方式，忽略旧版客户端传来的关闭请求。
        if let Some(map) = p.get("typeOverrides").and_then(|v| v.as_object()) {
            self.settings.type_overrides.clear();
            for (pid, app) in map {
                if let Some(s) = app.as_str() {
                    if matches!(s, "photoshop" | "csp" | "udmpaint" | "sai2" | "sai1" | "krita" | "hsjpro" | "huashijiepro" | "illustrator" | "figma") && !s.is_empty() {
                        self.settings.type_overrides.insert(pid.clone(), s.to_string());
                    }
                }
            }
        }
        if let Some(map) = p.get("writeEnabled").and_then(|v| v.as_object()) {
            for id in IDS {
                if let Some(b) = map.get(id).and_then(|v| v.as_bool()) {
                    self.settings.write_enabled.insert(id.to_string(), b);
                }
            }
        }
        self.save_settings()?;
        Ok(self.settings_json())
    }

    pub fn settings_json(&self) -> Value {
        json!({
            "watchExternal": self.settings.watch_external,
            "autoPushOnPick": self.settings.auto_push_on_pick,
            "photoshopPid": self.settings.photoshop_pid,
            "udmPid": self.settings.udm_pid,
            "cspAutoConnect": self.settings.csp_auto_connect,
            "udmWheelSync": self.settings.udm_wheel_sync,
            "hsjWheelSync": self.settings.hsj_wheel_sync,
            "saiWheelSync": self.settings.sai_wheel_sync,
            "hsjMemoryWrite": true,
            "typeOverrides": self.settings.type_overrides,
            "writeEnabled": self.settings.write_enabled,
        })
    }

    pub(super) fn note(&self, id: &str) -> Value {
        json!(self.verified_notes.get(id).cloned().unwrap_or_default())
    }

    /// PaintTool SAI 1: detected for foreground routing and honest fallback messaging.
    /// No verified write channel exists (no scripting/IPC plug-in, no public memory signature).
    pub(super) fn sai1_status(&self) -> Value {
        let procs = winproc::find_processes(&["sai.exe"]);
        let running = !procs.is_empty();
        let pids: Vec<u32> = procs.iter().map(|(pid, _)| *pid).collect();
        let (state, message) = if running {
            (
                "unsupported",
                "检测到 PaintTool SAI 1。它没有可用的插件/脚本接口，也没有可验证的颜色槽签名，因此不支持直接写入；取色后会自动复制 HEX 到剪贴板。",
            )
        } else {
            ("not_running", "未检测到 PaintTool SAI 1；该软件仅支持复制 HEX（暂不支持直接写入）。")
        };
        json!({
            "id": "sai1",
            "name": "PaintTool SAI 1",
            "state": state,
            "connected": false,
            "running": running,
            "pids": pids,
            "pid": Value::Null,
            "driverAvailable": false,
            "supportedFeatures": ["copy-hex", "clipboard"],
            "unsupportedReason": "SAI 1 无可验证的直接写入通道（无插件/脚本接口，也无公开内存签名）",
            "message": message,
            "fallback": "copy-hex",
            "capabilities": {
                "foreground": false, "background": false, "transparent": false, "swap": false,
                "multiInstance": false,
                "method": "仅识别窗口（防误写后台软件）+ 剪贴板 HEX 兜底"
            },
            "diagnostics": [],
        })
    }

    pub(super) fn bump_stat(&mut self, id: &str, state: &str, pid: Option<u32>, version: Option<String>, connected: bool, err: Option<&str>) {
        let s = self.stats.entry(id.to_string()).or_default();
        let now = crate::store::now_millis();
        if connected && !s.state.eq_ignore_ascii_case("connected") {
            s.connected_at = Some(now);
            s.disconnected_at = None;
            s.push("connected", format!("state={state} pid={pid:?}"));
        }
        if !connected && s.state.eq_ignore_ascii_case("connected") {
            s.disconnected_at = Some(now);
            s.push("disconnected", format!("state={state}"));
        }
        s.state = state.to_string();
        if pid.is_some() {
            s.pid = pid;
        }
        if version.is_some() {
            s.version = version;
        }
        if let Some(e) = err {
            s.last_error = Some(e.to_string());
        }
    }

    pub(super) fn adapter_status(&mut self, id: &str) -> Value {
        let mut v = match id {
            "photoshop" => self.m_ps().status(),
            "csp" => self.m_csp().status(),
            "udm" => self.m_udm().status(),
            "sai2" => self.m_sai2().status(),
            "krita" => self.m_krita().status(),
            "hsjpro" => self.m_hsjpro().status(),
            "sai1" => self.sai1_status(),
            _ => json!({ "id": id, "state": "unknown" }),
        };
        let state = v.get("state").and_then(|x| x.as_str()).unwrap_or("unknown").to_string();
        let connected = is_connected_flag(&v);
        let pid = v.get("pid").or_else(|| v.get("targetPid")).and_then(|x| x.as_u64()).map(|n| n as u32);
        let version = v.get("version").or_else(|| v.pointer("/exe/version")).or_else(|| v.pointer("/exe/fileVersion")).and_then(|x| x.as_str()).map(|s| s.to_string());
        let last_err = v.get("lastError").and_then(|x| x.as_str()).map(|s| s.to_string());
        self.bump_stat(id, &state, pid, version, connected, last_err.as_deref());
        if let Some(obj) = v.as_object_mut() {
            // 已实机验证的说明优先；否则保留适配器自带的 verificationNote（例如 CSP「待实机验证」提示），缺失时补空串
            let verified_note = self.verified_notes.get(id).cloned().unwrap_or_default();
            if !verified_note.is_empty() {
                obj.insert("verificationNote".into(), json!(verified_note));
            } else if !obj.contains_key("verificationNote") {
                obj.insert("verificationNote".into(), json!(""));
            }
            obj.insert("writeEnabled".into(), json!(self.settings.write_enabled.get(id).copied().unwrap_or(false)));
            obj.insert("targetPid".into(), self.stats.get(id).and_then(|s| s.pid).map(|p| json!(p)).unwrap_or(Value::Null));
            obj.insert("stats".into(), json!(self.stats.get(id).cloned().unwrap_or_default()));
        }
        v
    }

    /// Running-process detection for the unified ProcessDetector list.
    pub fn detect_processes(&mut self) -> Vec<detect::DetectedProcess> {
        let ps_conn = self.m_ps().connected_live();
        let mut links: Vec<String> = Vec::new();
        if ps_conn {
            links.push("photoshop".into());
        }
        if self.m_csp().is_connected() {
            links.push("csp".into());
        }
        if self.m_udm().pid.is_some() {
            links.push("udm".into());
        }
        if self.m_sai2().pid.is_some() {
            links.push("sai2".into());
        }
        if self.m_krita().active_pid().is_some() {
            links.push("krita".into());
        }
        if self.m_hsjpro().pid.is_some() {
            links.push("hsjpro".into());
        }
        let overrides: HashMap<String, String> = self.settings.type_overrides.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
        detect::detect_all(&links, &overrides)
    }

    pub fn statuses(&mut self) -> Value {
        let adapters: Vec<Value> = IDS.iter().map(|id| self.adapter_status(id)).collect();
        for a in &adapters {
            if let Some(id) = a.get("id").and_then(|x| x.as_str()) {
                self.last_full_status.insert(id.to_string(), a.clone());
            }
        }
        let processes = self.detect_processes();
        json!({
            "adapters": adapters,
            "settings": self.settings_json(),
            "echoWindowMs": ECHO_WINDOW.as_millis() as u64,
            "processes": processes,
            "stats": self.stats,
        })
    }

    /// 轮询专用轻量状态：绝不在这里调用 adapter_status 全量探测（SAI2 connect 扫描、PS COM PowerShell 探测、
    /// UDM/hsjpro 版本布局扫描会把 software.poll 拖到数百毫秒，并占着全局 LinkManager 锁）。
    /// 采用最近一次完整 status 缓存 + try_lock 实时覆盖 connected/state，schema 保持不变。
    pub fn statuses_fast(&mut self) -> Value {
        if let Some((at, cached)) = &self.status_cache {
            if at.elapsed() < Duration::from_millis(600) {
                return cached.clone();
            }
        }
        let adapters: Vec<Value> = IDS.iter().map(|id| self.light_status(id)).collect();
        let out = json!({
            "adapters": adapters,
            "settings": self.settings_json(),
            "processes": Vec::<Value>::new(),
            "stats": self.stats,
        });
        self.status_cache = Some((Instant::now(), out.clone()));
        out
    }

    pub(super) fn light_status(&mut self, id: &str) -> Value {
        let mut base = self.last_full_status.get(id).cloned().unwrap_or_else(|| {
            let st = self.stats.get(id).map(|s| s.state.clone()).unwrap_or_else(|| "disconnected".to_string());
            json!({ "id": id, "name": id, "state": st, "connected": false, "message": Value::Null })
        });
        let live: Option<(bool, Option<u32>)> = match id {
            "photoshop" => self.ps.try_lock().ok().map(|mut g| (g.connected_live(), None)),
            "csp" => self.csp.try_lock().ok().map(|g| (g.is_connected(), None)),
            "udm" => self.udm.try_lock().ok().map(|g| {
                let pid = g.pid.filter(|p| winproc::process_exists(*p));
                (pid.is_some(), pid)
            }),
            "sai2" => self.sai2.try_lock().ok().map(|g| {
                let pid = g.pid.filter(|p| winproc::process_exists(*p));
                (pid.is_some(), pid)
            }),
            "krita" => self.krita.try_lock().ok().map(|g| (g.active_pid().is_some(), g.active_pid())),
            "hsjpro" => self.hsjpro.try_lock().ok().map(|g| {
                let pid = g.pid.filter(|p| winproc::process_exists(*p));
                (pid.is_some(), pid)
            }),
            _ => None,
        };
        if let Some((conn, pid)) = live {
            if let Some(obj) = base.as_object_mut() {
                obj.insert("connected".into(), json!(conn));
                let cur_state = obj.get("state").and_then(|x| x.as_str()).unwrap_or("").to_string();
                if conn && !cur_state.eq_ignore_ascii_case("connected") {
                    obj.insert("state".into(), json!("connected"));
                } else if !conn && cur_state.eq_ignore_ascii_case("connected") {
                    obj.insert("state".into(), json!("disconnected"));
                }
                if pid.is_some() {
                    obj.insert("pid".into(), json!(pid));
                    if let Some(s) = self.stats.get_mut(id) { s.pid = pid; }
                }
            }
        }
        // 轻量状态也带上软件版本，前端按适配器显示（不同版本可区分）。
        if let Some(ver) = self.stats.get(id).and_then(|s| s.version.clone()).filter(|v| !v.trim().is_empty()) {
            if let Some(obj) = base.as_object_mut() {
                obj.insert("version".into(), json!(ver));
            }
        }
        base
    }
    pub fn diagnostics(&mut self) -> Value {
        let ps = self.m_ps().diagnostics();
        let mut out = json!({
            "photoshop": ps,
            "csp": self.m_csp().diagnostics(),
            "udm": self.m_udm().diagnostics(),
            "sai2": self.m_sai2().diagnostics(),
            "krita": self.m_krita().diagnostics(),
            "hsjpro": self.m_hsjpro().diagnostics(),
            "sai1": { "status": self.sai1_status() },
            "states": IDS.iter().map(|id| { let s = self.adapter_status(id); json!({ "id": id, "state": s.get("state").cloned().unwrap_or(Value::Null), "message": s.get("message").cloned().unwrap_or(Value::Null) }) }).collect::<Vec<_>>(),
            "stats": self.stats,
        });
        if let Some(o) = out.as_object_mut() {
            o.insert("echo".into(), json!({
                "lastWritten": self.last_written.iter().map(|(k, (s, t))| (k.clone(), json!({ "hex": s.hex(), "ageMs": t.elapsed().as_millis() as u64 }))).collect::<HashMap<_, _>>(),
                "lastSeen": self.last_seen.lock().unwrap_or_else(|e| e.into_inner()).iter().map(|(k, s)| (k.clone(), json!({ "hex": s.hex(), "active": s.active }))).collect::<HashMap<_, _>>(),
            }));
        }
        out
    }

    /// Human-readable diagnostics report for copy/export from the connection center.
    pub fn diagnostics_report(&mut self) -> String {
        let mut lines: Vec<String> = Vec::new();
        lines.push(format!("ArtKit Color Picker 连接诊断报告  {}", chrono::Local::now().format("%Y-%m-%d %H:%M:%S")));
        lines.push(format!("echoWindowMs={}  cspAutoConnect={}", ECHO_WINDOW.as_millis(), self.settings.csp_auto_connect));
        for id in IDS {
            let st = self.adapter_status(id);
            let stats = self.stats.get(id).cloned().unwrap_or_default();
            lines.push(String::new());
            lines.push(format!("=== {} ({}) ===", st.get("name").and_then(|v| v.as_str()).unwrap_or(id), id));
            lines.push(format!("state={} connected={} message={}", st.get("state").and_then(|v| v.as_str()).unwrap_or("?"), is_connected_flag(&st), st.get("message").and_then(|v| v.as_str()).unwrap_or("")));
            if let Some(err) = st.get("lastError").and_then(|v| v.as_str()) {
                lines.push(format!("lastError={err}"));
            }
            lines.push(format!(
                "pid={:?} version={:?} connectLatencyMs={:?} reconnectCount={} lastReadOkAt={:?} lastWriteOkAt={:?} lastVerifiedAt={:?}",
                stats.pid, stats.version, stats.connect_latency_ms, stats.reconnect_count, stats.last_read_ok_at, stats.last_write_ok_at, stats.last_verified_at
            ));
            if let Some(h) = stats.history.last() {
                lines.push(format!("lastHistory=[{}] {} {}", h.at, h.event, h.detail));
            }
            let diag: Vec<String> = match id {
                "photoshop" => self.m_ps().diagnostics(),
                "csp" => self.m_csp().diagnostics(),
                "udm" => self.m_udm().diagnostics(),
                "sai2" => self.m_sai2().diagnostics(),
                "krita" => self.m_krita().diagnostics(),
                "hsjpro" => self.m_hsjpro().diagnostics(),
                _ => vec!["SAI 1 无写入驱动：仅识别运行窗口，颜色通过剪贴板 HEX 兜底。".to_string()],
            };
            for d in diag.iter().rev().take(12) {
                lines.push(format!("  {d}"));
            }
        }
        lines.push(String::new());
        lines.push("注：CSP 配对密码等凭据不会写入日志；未实机验证的软件在当前报告中标为「待实机验证」。".into());
        lines.join("\n")
    }

    /// Clear adapter diagnostic logs, connection history and stats (keeps pairings/settings).
    pub fn clear_diagnostics(&mut self) {
        self.m_ps().clear_diagnostics();
        self.m_csp().clear_diagnostics();
        self.m_udm().clear_diagnostics();
        self.m_sai2().clear_diagnostics();
        self.m_krita().clear_diagnostics();
        self.m_hsjpro().clear_diagnostics();
        for s in self.stats.values_mut() {
            s.history.clear();
        }
    }
}

