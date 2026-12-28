// 后台软件自动发现、连接尝试、适配器快照读取与外部变更事件构造。

use super::*;

/// 后台「软件自动发现」线程调用：扫描当前运行的全部绘画软件，把尚未连接的自动附加。
/// 只对单个适配器 try_lock（不持 LinkManager 全局锁、不阻塞颜色写入或 software.poll），
/// 某款软件连接失败只对它自己退避，不影响其它软件；CSP 由独立自动重连线程负责。
pub fn auto_attach_once(handles: &AdapterHandles, next_try: &mut HashMap<&'static str, Instant>) -> Vec<&'static str> {
    let now = Instant::now();
    let mut attached: Vec<&'static str> = Vec::new();
    let due = |id: &'static str, map: &HashMap<&'static str, Instant>| map.get(id).map(|t| now >= *t).unwrap_or(true);
    let log = |id: &str, ok: bool, msg: &str| {
        if ok {
            eprintln!("[color-picker] auto-attach[{id}] ok: {msg}");
        } else {
            eprintln!("[color-picker] auto-attach[{id}] failed: {msg}");
        }
    };

    // ---- Photoshop：CEP 心跳或 COM 自动化；COM 探测较慢，失败后退避 20s ----
    if due("photoshop", next_try) {
        let running = !winproc::find_processes(&["Photoshop.exe"]).is_empty();
        if !running {
            next_try.insert("photoshop", now + Duration::from_millis(900));
        } else if let Ok(mut g) = handles.ps.try_lock() {
            if g.connected_live() {
                next_try.insert("photoshop", now + Duration::from_millis(900));
            } else {
                match g.connect(None) {
                    Ok(_) => {
                        attached.push("photoshop");
                        next_try.insert("photoshop", now + Duration::from_secs(2));
                        log("photoshop", true, "COM/CEP 已就绪");
                    }
                    Err(e) => {
                        next_try.insert("photoshop", now + Duration::from_secs(20));
                        log("photoshop", false, &e);
                    }
                }
            }
        }
    }

    // ---- PaintTool SAI 2 ----
    if due("sai2", next_try) {
        let running = !winproc::find_processes(&["sai2.exe"]).is_empty();
        if !running {
            next_try.insert("sai2", now + Duration::from_millis(900));
        } else if let Ok(mut g) = handles.sai2.try_lock() {
            let alive = g.pid.filter(|p| winproc::process_exists(*p)).is_some();
            if alive {
                next_try.insert("sai2", now + Duration::from_millis(900));
            } else {
                match g.connect(None) {
                    Ok(_) => {
                        attached.push("sai2");
                        next_try.insert("sai2", now + Duration::from_secs(2));
                        log("sai2", true, "颜色槽已附加");
                    }
                    Err(e) => {
                        next_try.insert("sai2", now + Duration::from_secs(8));
                        log("sai2", false, &e);
                    }
                }
            }
        }
    }

    // ---- 优动漫 PAINT（只匹配 UDMPaintPRO.exe / UDMPaintEX.exe，不会碰 CSP 进程）----
    if due("udm", next_try) {
        let running = !winproc::find_processes(&["UDMPaintPRO.exe", "UDMPaintEX.exe"]).is_empty();
        if !running {
            next_try.insert("udm", now + Duration::from_millis(900));
        } else if let Ok(mut g) = handles.udm.try_lock() {
            let alive = g.pid.filter(|p| winproc::process_exists(*p)).is_some();
            if alive {
                next_try.insert("udm", now + Duration::from_millis(900));
            } else {
                match g.read() {
                    Ok(_) => {
                        attached.push("udm");
                        next_try.insert("udm", now + Duration::from_secs(2));
                        log("udm", true, "ColorManager 已附加");
                    }
                    Err(e) => {
                        next_try.insert("udm", now + Duration::from_secs(8));
                        log("udm", false, &e);
                    }
                }
            }
        }
    }

    // ---- Krita（桥接插件 HTTP，无画布时为 waiting_view，退避后继续探测）----
    if due("krita", next_try) {
        let running = !winproc::find_processes(&["krita.exe"]).is_empty();
        if !running {
            next_try.insert("krita", now + Duration::from_millis(900));
        } else if let Ok(mut g) = handles.krita.try_lock() {
            if g.active_pid().is_some() {
                next_try.insert("krita", now + Duration::from_millis(900));
            } else {
                match g.connect(&json!({})) {
                    Ok(_) => {
                        attached.push("krita");
                        next_try.insert("krita", now + Duration::from_millis(1800));
                    }
                    Err(e) => {
                        next_try.insert("krita", now + Duration::from_secs(6));
                        log("krita", false, &e);
                    }
                }
            }
        }
    }

    // ---- 画世界 Pro ----
    if due("hsjpro", next_try) {
        let running = !winproc::find_processes(&["hsjpro.exe"]).is_empty();
        if !running {
            next_try.insert("hsjpro", now + Duration::from_millis(900));
        } else if let Ok(mut g) = handles.hsjpro.try_lock() {
            let alive = g.pid.filter(|p| winproc::process_exists(*p)).is_some();
            if alive {
                next_try.insert("hsjpro", now + Duration::from_millis(900));
            } else {
                match g.connect(None) {
                    Ok(_) => {
                        attached.push("hsjpro");
                        next_try.insert("hsjpro", now + Duration::from_secs(2));
                        log("hsjpro", true, "颜色副本已附加");
                    }
                    Err(e) => {
                        next_try.insert("hsjpro", now + Duration::from_secs(8));
                        log("hsjpro", false, &e);
                    }
                }
            }
        }
    }

    attached
}

/// 后台静默自动安装/更新 Photoshop CEP 与 Krita 桥接：仅在软件已安装/运行、且桥接缺失或过旧时写文件，
/// 只 try_lock 对应适配器，不阻塞颜色链路；已是最新时只是一次廉价文件比对（调用方每 ~20s 一次即可）。
pub fn auto_ensure_bridges_once(handles: &AdapterHandles) {
    if let Ok(mut g) = handles.ps.try_lock() {
        match g.ensure_installed_silent() {
            Ok(true) => eprintln!("[color-picker] auto-bridge[photoshop] installed/updated silently"),
            Err(e) => eprintln!("[color-picker] auto-bridge[photoshop] failed: {e}"),
            _ => {}
        }
    }
    if let Ok(mut g) = handles.krita.try_lock() {
        match g.ensure_installed_silent() {
            Ok(true) => eprintln!("[color-picker] auto-bridge[krita] installed/updated silently"),
            Err(e) => eprintln!("[color-picker] auto-bridge[krita] failed: {e}"),
            _ => {}
        }
    }
}

/// 快速反向监听线程：只 try_lock 单个适配器读取当前颜色快照（绝不持 LinkManager 全局锁，
/// 也不会阻塞颜色写入）。未连接或适配器正忙时返回 None。
/// Fast reverse-sync demand gate: only poll a drawing application when
/// (a) it is actually attached, (b) the floating palette is visible,
/// (c) that drawing application owns the foreground window, and
/// (d) the user produced input within the last 8 seconds.
/// This keeps live drag updates smooth while letting idle ArtKit cost ~0 CPU.
/// 供 fast-watch 线程在拿适配器锁之前先做一次廉价全局判断：
/// 面板不可见、前台不是绘画软件或用户已空闲时，把轮询降到低频，避免空转唤醒。
/// 只读暴露 CSP 安装信息（笔刷优化环境扫描用）。
pub fn csp_install_info() -> Option<csp::CspInstallInfo> {
    csp::install_info()
}

pub fn fast_watch_demand_global() -> bool {
    link_test_unlocked() || winproc::fast_watch_demand_global()
}

/// 仅用于无头自动化回归测试：设置 `ARTKIT_LINK_TEST_UNLOCKED=1` 时跳过
/// “调色面板可见 + 目标软件前台 + 8 秒内有输入”的门控，让 CI / 锁屏环境也能
/// 通过真实的 fast-watch 线程验证反向读取与 `link.color` 事件链路。
/// 正常运行时该环境变量不存在，生产门控逻辑保持不变。
fn link_test_unlocked() -> bool {
    std::env::var("ARTKIT_LINK_TEST_UNLOCKED").map(|v| v == "1").unwrap_or(false)
}

fn fast_watch_demand(pid: u32) -> bool {
    if link_test_unlocked() {
        return pid != 0;
    }
    if pid == 0 || !winproc::palette_window_visible() {
        return false;
    }
    if winproc::foreground_pid() != pid {
        return false;
    }
    winproc::system_idle_seconds() < 8.0
}

pub fn read_adapter_snapshot(handles: &AdapterHandles, id: &str, ps_pid: Option<u32>) -> Option<(Instant, Result<LinkSnapshot, String>)> {
    // 记录读取开始时刻：若读取期间目标适配器完成了新的写入，这份快照可能是写入前的旧值，
    // 调用方会用 echo_written_since 丢弃它，避免旧色被当作外部改色回写。
    let read_start = Instant::now();
    let res = std::panic::catch_unwind(AssertUnwindSafe(|| match id {
        "photoshop" => {
            let unlocked = link_test_unlocked();
            if !unlocked && !winproc::palette_window_visible() {
                return None;
            }
            let fg = winproc::foreground_pid();
            let mut g = handles.ps.try_lock().ok()?;
            let target = if unlocked {
                g.instances().iter().find(|i| i.connected).map(|i| i.pid)?
            } else {
                g.instances().iter().find(|i| i.connected && i.pid == fg).map(|i| i.pid)?
            };
            if !fast_watch_demand(target) {
                return None;
            }
            Some(g.read(Some(target)).map(|(_, s)| s))
        }
        "csp" => {
            let mut g = handles.csp.try_lock().ok()?;
            if !g.is_connected() {
                return None;
            }
            let unlocked = link_test_unlocked();
            let fg = winproc::foreground_pid();
            let fg_is_csp = winproc::find_processes(&["CLIPStudioPaint.exe"]).iter().any(|(p, _)| *p == fg);
            if !unlocked && (!fast_watch_demand(fg) || !fg_is_csp) {
                return None;
            }
            Some(g.poll_read())
        }
        "udm" => {
            let mut g = handles.udm.try_lock().ok()?;
            let pid = g.pid?;
            if !fast_watch_demand(pid) {
                return None;
            }
            Some(g.read())
        }
        "sai2" => {
            let mut g = handles.sai2.try_lock().ok()?;
            let pid = g.pid?;
            if !fast_watch_demand(pid) {
                return None;
            }
            Some(g.read())
        }
        "krita" => {
            let mut g = handles.krita.try_lock().ok()?;
            let pid = g.active_pid()?;
            if !fast_watch_demand(pid) {
                return None;
            }
            Some(g.read())
        }
        "hsjpro" => {
            let mut g = handles.hsjpro.try_lock().ok()?;
            let pid = g.pid?;
            if !fast_watch_demand(pid) {
                return None;
            }
            Some(g.read())
        }
        _ => None,
    })).unwrap_or(None);
    res.map(|r| (read_start, r))
}

/// 读取开始后目标适配器是否完成过新的写入（用于丢弃跨越写入时刻的旧快照）。
pub fn echo_written_since(id: &str, read_start: Instant, live_echo: &Arc<Mutex<HashMap<String, (SlotColor, Instant)>>>) -> bool {
    // 1) 读取开始后又有新写入：本次读跨越写入时刻，丢弃；
    // 2) 最近 45ms 刚发生过写入（含“写前占位—适配器解锁—worker 回填实际色”的微秒级窗口）：
    //    画世界 Pro 的像素点选实际色与目标可能差 1~4，若在解锁后、回填前被 fast-watch 抢读，
    //    旧逻辑会把它当成外部改色再广播一次（抽搐）。短暂静默窗内一律让 fast-watch 下轮再读。
    live_echo
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(id)
        .map(|(_, t)| *t > read_start || t.elapsed() < Duration::from_millis(45))
        .unwrap_or(false)
}

/// Parse the `snapshot` object included in write results back into a LinkSnapshot.
pub fn parse_snapshot_json(v: &Value) -> Option<LinkSnapshot> {
    fn slot(v: &Value) -> Option<SlotColor> {
        Some(SlotColor {
            r: v.get("r")?.as_u64()? as u8,
            g: v.get("g")?.as_u64()? as u8,
            b: v.get("b")?.as_u64()? as u8,
            transparent: v.get("transparent").and_then(|x| x.as_bool()).unwrap_or(false),
        })
    }
    let fg = slot(v.get("fg")?)?;
    let bg = v.get("bg").and_then(slot).unwrap_or(SlotColor { r: 255, g: 255, b: 255, transparent: false });
    let active = v.get("active").and_then(|x| x.as_u64()).unwrap_or(0) as u8;
    Some(LinkSnapshot { fg, bg, active })
}

/// 判断快照相对上次观测是否发生变化（并更新共享观测表）；ArtKit 自己刚写入的颜色由
/// live_echo 回声表抑制，避免把自身写入当成外部改色回环。
pub fn external_changed_shared(
    id: &str,
    snap: &LinkSnapshot,
    seen: &Arc<Mutex<HashMap<String, LinkSnapshot>>>,
    live_echo: &Arc<Mutex<HashMap<String, (SlotColor, Instant)>>>,
) -> bool {
    let live_echo_hit = live_echo
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(id)
        .map(|(c, t)| t.elapsed() < ECHO_WINDOW && c.r == snap.fg.r && c.g == snap.fg.g && c.b == snap.fg.b)
        .unwrap_or(false);
    let mut seen_guard = seen.lock().unwrap_or_else(|e| e.into_inner());
    let changed = seen_guard.get(id).map(|p| p != snap).unwrap_or(true);
    seen_guard.insert(id.to_string(), snap.clone());
    changed && !live_echo_hit
}

/// 构造与 software.poll 完全同 schema 的外部改色事件。
pub fn external_change_event(id: &str, snap: &LinkSnapshot, event_seq: u64) -> Value {
    json!({
        "eventId": format!("grey-evt-{}-{}-{}", crate::store::now_millis(), id, event_seq),
        "operationId": Value::Null,
        "sourceAdapter": format!("external:{id}"),
        "sourcePlugin": Value::Null,
        "targetPid": Value::Null,
        "slot": if snap.active == 0 { "fg" } else { "bg" },
        "color": { "hex": snap.hex(), "r": snap.fg.r, "g": snap.fg.g, "b": snap.fg.b, "bgHex": hex_of(&snap.bg), "active": snap.active },
        "timestamp": crate::store::now_millis(),
        "adapter": id,
        "snapshot": photoshop::snapshot_json(snap),
        "hex": snap.hex(),
        "at": now_ms(),
    })
}
