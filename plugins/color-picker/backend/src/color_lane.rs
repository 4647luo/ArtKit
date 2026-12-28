//! Per-adapter independent write lanes ("颜色传输独立车道").
//!
//! 设计目标（不改动 Host、不改 JSON-RPC 协议与信封）：
//! - 每个绘画软件适配器一个常驻 worker 线程 + 一把只属于自己的适配器锁，绝不持 `Mutex<LinkManager>` 做适配器 I/O；
//! - 实时预览（`preview: true`）采用「单槽最新值覆盖」：同一车道未执行的旧预览立即作废并回复 superseded，
//!   不积压、不排队追赶旧颜色；
//! - 最终确认（`preview: false`，默认）进入严格 FIFO 队列，绝不合并、绝不丢弃；确认入队时抬高
//!   `min_preview_seq` 水位，清理所有早于该确认的预览，保证「旧预览绝不覆盖新确认」；
//! - 单家适配器慢、冻结或重连只影响它自己的车道，其他软件的车道照常毫秒级收发。

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::link::{LinkManager, LinkSnapshot, SlotColor, WriteSpec, IDS};

const LANE_IDS: [&str; 6] = ["photoshop", "csp", "udm", "sai2", "krita", "hsjpro"];

type EchoMap = HashMap<String, (SlotColor, Instant)>;

struct Job {
    seq: u64,
    spec: WriteSpec,
    ps_pid: Option<u32>,
    reply: mpsc::Sender<Value>,
}

#[derive(Default)]
struct LaneState {
    confirmed: VecDeque<Job>,
    previews: BTreeMap<String, Job>,
    min_preview_seq: u64,
}

struct Lane {
    state: Mutex<LaneState>,
    cv: Condvar,
    /// 该软件车道的 worker 首次写入时才启动，空闲启动时不常驻 6 个线程。
    started: AtomicBool,
}

pub struct ColorLane {
    link: Arc<Mutex<LinkManager>>,
    seq: AtomicU64,
    lanes: HashMap<String, Arc<Lane>>,
    handles: crate::link::AdapterHandles,
    live_echo: Arc<Mutex<EchoMap>>,
    seen: Arc<Mutex<HashMap<String, LinkSnapshot>>>,
}

fn clone_handles(h: &crate::link::AdapterHandles) -> crate::link::AdapterHandles {
    crate::link::AdapterHandles {
        ps: h.ps.clone(),
        csp: h.csp.clone(),
        udm: h.udm.clone(),
        sai2: h.sai2.clone(),
        krita: h.krita.clone(),
        hsjpro: h.hsjpro.clone(),
    }
}

/// 每次成功写入后更新共享的「上次观测快照」，使 ArtKit 自身的预览/确认写入不会被轮询或
/// fast-watch 误判为外部改色；必须在发布 live_echo 之前调用。
fn update_seen_after_write(
    seen: &Arc<Mutex<HashMap<String, LinkSnapshot>>>,
    id: &str,
    spec: &WriteSpec,
    result: Option<&Value>,
) {
    let mut g = seen.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(snap) = result.and_then(|v| v.get("snapshot")).and_then(crate::link::parse_snapshot_json) {
        g.insert(id.to_string(), snap);
        return;
    }
    let mut snap = g.get(id).cloned().unwrap_or(LinkSnapshot {
        fg: SlotColor::opaque(spec.rgb),
        bg: SlotColor { r: 255, g: 255, b: 255, transparent: false },
        active: 0,
    });
    match spec.op.as_str() {
        "fg" => snap.fg = SlotColor::opaque(spec.rgb),
        "bg" => snap.bg = SlotColor::opaque(spec.rgb),
        "both" => {
            snap.fg = SlotColor::opaque(spec.rgb);
            if let Some(bg) = spec.bg {
                snap.bg = SlotColor::opaque(bg);
            }
        }
        _ => {}
    }
    g.insert(id.to_string(), snap);
}

fn lock_adapter<'a, T>(m: &'a Arc<Mutex<T>>, timeout_ms: u64) -> Option<MutexGuard<'a, T>> {
    if timeout_ms == 0 {
        return Some(m.lock().unwrap_or_else(|e| e.into_inner()));
    }
    let start = Instant::now();
    loop {
        match m.try_lock() {
            Ok(g) => return Some(g),
            Err(std::sync::TryLockError::Poisoned(e)) => return Some(e.into_inner()),
            Err(std::sync::TryLockError::WouldBlock) => {
                if start.elapsed() >= Duration::from_millis(timeout_ms) {
                    return None;
                }
                thread::sleep(Duration::from_millis(3));
            }
        }
    }
}

/// 关键错误写入 stderr（由宿主收集进 artkit.log 供问题反馈日志使用），同一适配器 2 秒内只记一次，避免刷屏拖慢传输。
fn log_lane_error(id: &str, kind: &str, msg: &str) {
    static LAST: OnceLock<Mutex<HashMap<String, std::time::Instant>>> = OnceLock::new();
    let map = LAST.get_or_init(|| Mutex::new(HashMap::new()));
    let key = format!("{id}:{kind}");
    let mut guard = map.lock().unwrap_or_else(|e| e.into_inner());
    let now = std::time::Instant::now();
    if let Some(prev) = guard.get(&key) {
        if now.duration_since(*prev) < std::time::Duration::from_secs(2) {
            return;
        }
    }
    guard.insert(key, now);
    drop(guard);
    eprintln!("[color-picker] lane[{id}] {kind}: {msg}");
}

fn superseded_result(id: &str) -> Value {
    json!({
        "id": id, "adapterId": id,
        "ok": true, "success": true, "status": "superseded",
        "superseded": true, "preview": true,
        "sent": false, "applied": false, "verified": false,
        "message": "已被更新的颜色预览取代（旧预览未发送）",
    })
}

fn preview_result(id: &str, slot: &str, res: Result<(), String>) -> Value {
    match res {
        Ok(()) => json!({
            "id": id, "adapterId": id,
            "ok": true, "success": true, "status": "preview_sent", "preview": true,
            "sent": true, "applied": true, "verified": false,
            "slot": slot,
        }),
        Err(e) => json!({
            "id": id, "adapterId": id,
            "ok": false, "success": false, "status": "preview_failed", "preview": true,
            "sent": false, "applied": false, "verified": false,
            "slot": slot,
            "errorCode": "preview_failed", "error": e, "message": e,
        }),
    }
}

fn timeout_result(id: &str, preview: bool, ms: u64) -> Value {
    json!({
        "id": id, "adapterId": id,
        "ok": false, "success": false,
        "status": if preview { "preview_timeout" } else { "timeout" },
        "preview": preview,
        "sent": false, "applied": false, "verified": false,
        "errorCode": "lane_timeout",
        "error": format!("颜色车道 {} 在 {}ms 内未返回结果", id, ms),
        "message": format!("颜色车道 {} 在 {}ms 内未返回结果", id, ms),
    })
}

fn execute_preview(
    handles: &crate::link::AdapterHandles,
    seen: &Arc<Mutex<HashMap<String, LinkSnapshot>>>,
    live_echo: &Arc<Mutex<EchoMap>>,
    id: &str,
    spec: &WriteSpec,
    ps_pid: Option<u32>,
) -> Result<Option<(u8, u8, u8)>, String> {
    if let Err(e) = crate::safety::global().allow(id) {
        return Err(e);
    }
    // 前景不透明色走各适配器原生低延迟预览通道；背景色 / 透明色走完整写以保证语义正确。
    // 关键：在仍持有适配器锁时就写入共享 seen / live_echo（画世界 Pro 用实际回读色），
    // fast-watch 无法在“颜色已变、回声表还没更新”的窗口抢读到自家预览并误报外部改色。
    let fast_fg = spec.op == "fg" && !spec.transparent;
    let res: Result<Option<(u8, u8, u8)>, String> = if fast_fg {
        match id {
            "photoshop" => lock_adapter(&handles.ps, 80)
                .ok_or_else(|| "Photoshop 写入通道忙".to_string())
                .and_then(|mut g| {
                    g.preview_write(ps_pid, spec)?;
                    record_preview_state(seen, live_echo, id, spec, None);
                    Ok(None)
                }),
            "csp" => lock_adapter(&handles.csp, 60)
                .ok_or_else(|| "CSP 写入通道忙（可能正在重连）".to_string())
                .and_then(|mut g| {
                    let outcome = g.write_fast(spec)?;
                    if outcome.any_applied() {
                        record_preview_state(seen, live_echo, id, spec, None);
                        Ok(None)
                    } else {
                        Err(outcome.fg.as_ref().and_then(|a| a.error.clone()).unwrap_or_else(|| "CSP 实时预览未发送".into()))
                    }
                }),
            "udm" => lock_adapter(&handles.udm, 100)
                .ok_or_else(|| "优动漫写入通道忙".to_string())
                .and_then(|mut g| {
                    g.write_preview_fast(spec)?;
                    record_preview_state(seen, live_echo, id, spec, None);
                    Ok(None)
                }),
            "sai2" => lock_adapter(&handles.sai2, 100)
                .ok_or_else(|| "SAI2 写入通道忙".to_string())
                .and_then(|mut g| {
                    g.write_preview_fast(spec)?;
                    record_preview_state(seen, live_echo, id, spec, None);
                    Ok(None)
                }),
            "krita" => lock_adapter(&handles.krita, 100)
                .ok_or_else(|| "Krita 写入通道忙".to_string())
                .and_then(|mut g| match g.preview_write_fast(spec) {
                    Ok(()) => {
                        record_preview_state(seen, live_echo, id, spec, None);
                        Ok(None)
                    }
                    Err(e) if e.contains("HTTP 404") => {
                        g.write(spec)?;
                        record_preview_state(seen, live_echo, id, spec, None);
                        Ok(None)
                    }
                    Err(e) => Err(e),
                }),
            "hsjpro" => lock_adapter(&handles.hsjpro, 60)
                .ok_or_else(|| "画世界 Pro 写入通道忙".to_string())
                .and_then(|mut g| {
                    g.write_preview_fast(spec)?;
                    // 面板点击回读可能与目标差 1~4 级；回声表/seen 必须用实际回读色，
                    // 否则轮询会把自家预览误判成外部改色，导致面板颜色被拉回或抽搐。
                    let actual = g.last_actual_rgb();
                    record_preview_state(seen, live_echo, id, spec, actual);
                    Ok(actual)
                }),
            _ => Err(format!("{id} 不支持该预览路径")),
        }
    } else {
        Err("__use_full__".to_string())
    };
    if res.as_ref().err().map(|e| e == "__use_full__").unwrap_or(false) || (!fast_fg) {
        return Err("__use_full__".to_string());
    }
    // 即便底层适配器已经更新，也再同步写一次实际回读色（幂等），确保无锁取消等路径的 last_actual 最新。
    if let Ok(Some(actual)) = &res {
        record_preview_state(seen, live_echo, id, spec, Some(*actual));
    }
    match &res {
        Ok(_) => crate::safety::global().record_success(id),
        Err(e) if e != "__use_full__" => crate::safety::global().record_failure(id, e),
        Err(_) => {}
    }
    res
}

fn record_preview_state(
    seen: &Arc<Mutex<HashMap<String, LinkSnapshot>>>,
    live_echo: &Arc<Mutex<EchoMap>>,
    id: &str,
    spec: &WriteSpec,
    actual: Option<(u8, u8, u8)>,
) {
    update_seen_after_preview(seen, id, spec, actual);
    let echo_rgb = actual
        .map(|(r, g, b)| SlotColor { r, g, b, transparent: false })
        .unwrap_or_else(|| SlotColor::opaque(spec.rgb));
    if let Ok(mut m) = live_echo.lock() {
        m.insert(id.to_string(), (echo_rgb, Instant::now()));
    }
}

/// 预览成功后更新共享观测快照（使用实际回读色），防止下一次 poll/fast-watch 把自己的预览
/// 当成外部改色再次广播。
fn update_seen_after_preview(
    seen: &Arc<Mutex<HashMap<String, LinkSnapshot>>>,
    id: &str,
    spec: &WriteSpec,
    actual: Option<(u8, u8, u8)>,
) {
    let rgb = actual.map(|(r, g, b)| crate::link::Rgb { r, g, b }).unwrap_or(spec.rgb);
    let mut g = seen.lock().unwrap_or_else(|e| e.into_inner());
    let mut snap = g.get(id).cloned().unwrap_or(LinkSnapshot {
        fg: SlotColor::opaque(rgb),
        bg: SlotColor { r: 255, g: 255, b: 255, transparent: false },
        active: 0,
    });
    match spec.op.as_str() {
        "fg" => snap.fg = SlotColor::opaque(rgb),
        "bg" => snap.bg = SlotColor::opaque(rgb),
        "both" => {
            snap.fg = SlotColor::opaque(rgb);
            if let Some(bg) = spec.bg {
                snap.bg = SlotColor::opaque(bg);
            }
        }
        _ => {}
    }
    g.insert(id.to_string(), snap);
}

// 纯状态机入队/出队：与线程/适配器无关，便于确定性单元测试验证核心不变量。
// 确认入队时把 min_preview_seq 抬到该确认的 seq；因此队首确认的 seq 必满足 seq <= min_preview_seq，
// 按水位 <= min_preview_seq 清理旧预览与原 p.seq < j.seq || p.seq <= min_preview_seq 完全等价。
fn prune_stale_previews(state: &mut LaneState, id: &str) {
    let min_seq = state.min_preview_seq;
    let keys: Vec<String> = state.previews.iter().filter(|(_, p)| p.seq <= min_seq).map(|(k, _)| k.clone()).collect();
    for k in keys {
        if let Some(p) = state.previews.remove(&k) {
            let _ = p.reply.send(superseded_result(id));
        }
    }
}

fn lane_enqueue(state: &mut LaneState, id: &str, seq: u64, spec: WriteSpec, ps_pid: Option<u32>, tx: mpsc::Sender<Value>, preview: bool) {
    let job = Job { seq, spec: spec.clone(), ps_pid, reply: tx };
    if !preview {
        state.min_preview_seq = state.min_preview_seq.max(seq);
        prune_stale_previews(state, id);
        state.confirmed.push_back(job);
        return;
    }
    if seq <= state.min_preview_seq {
        let _ = job.reply.send(superseded_result(id));
        return;
    }
    if let Some(old) = state.previews.insert(spec.op.clone(), job) {
        let _ = old.reply.send(superseded_result(id));
    }
}

fn lane_pop_next(state: &mut LaneState, id: &str) -> Option<(Job, bool)> {
    if let Some(j) = state.confirmed.pop_front() {
        prune_stale_previews(state, id);
        return Some((j, false));
    }
    prune_stale_previews(state, id);
    let newest_key = state.previews.iter().max_by_key(|(_, p)| p.seq).map(|(k, _)| k.clone())?;
    state.previews.remove(&newest_key).map(|j| (j, true))
}

fn worker_loop(
    id: String,
    lane: Arc<Lane>,
    handles: crate::link::AdapterHandles,
    live_echo: Arc<Mutex<EchoMap>>,
    seen: Arc<Mutex<HashMap<String, LinkSnapshot>>>,
) {
    loop {
        let job = {
            let mut guard = lane.state.lock().unwrap_or_else(|e| e.into_inner());
            loop {
                if let Some(p) = lane_pop_next(&mut guard, &id) {
                    break Some(p);
                }
                let (g, _) = lane.cv.wait_timeout(guard, Duration::from_secs(30)).unwrap_or_else(|e| e.into_inner());
                guard = g;
            }
        };
        let Some((job, is_preview)) = job else { continue };

        if is_preview {
            let spec_c = job.spec.clone();
            let h_c = clone_handles(&handles);
            let id_c = id.clone();
            let seen_c = seen.clone();
            let le_c = live_echo.clone();
            let out = catch_unwind(AssertUnwindSafe(move || {
                execute_preview(&h_c, &seen_c, &le_c, &id_c, &spec_c, job.ps_pid)
            }))
            .unwrap_or_else(|_| Err("预览执行内部异常（已隔离）".into()));
            if out.as_ref().err().map(|e| e == "__use_full__").unwrap_or(false) {
                let spec_c2 = job.spec.clone();
                let ps_pid2 = job.ps_pid;
                let h_c2 = clone_handles(&handles);
                let id_c2 = id.clone();
                let le_c2 = live_echo.clone();
                let full = catch_unwind(AssertUnwindSafe(move || {
                    LinkManager::write_one_direct(&h_c2, &le_c2, ps_pid2, &id_c2, &spec_c2, 120)
                }));
                let r = match full {
                    Ok(v) => {
                        let ok = v.get("ok").and_then(|x| x.as_bool()).unwrap_or(false);
                        if ok {
                            update_seen_after_write(&seen, &id, &job.spec, Some(&v));
                        }
                        json!({
                            "id": id, "adapterId": id, "ok": ok, "success": ok,
                            "status": if ok { "preview_sent" } else { "preview_failed" },
                            "preview": true, "slot": job.spec.op,
                            "verified": v.get("verified").cloned().unwrap_or(json!(false)),
                            "message": v.get("message").cloned().unwrap_or(Value::Null),
                        })
                    }
                    Err(_) => preview_result(&id, &job.spec.op, Err("预览内部异常（已隔离）".into())),
                };
                let _ = job.reply.send(r);
                continue;
            }
            if let Err(e) = &out {
                log_lane_error(&id, "preview_failed", e);
            }
            // seen / live_echo 已由 execute_preview 在持有适配器锁期间更新完毕（HSJ 用实际回读色），
            // 这里不再用目标色二次覆盖，避免把像素点选 ±1~4 的误差误判成外部改色。
            let preview_out = out.map(|_| ());
            let _ = job.reply.send(preview_result(&id, &job.spec.op, preview_out));
        } else {
            if let Err(e) = crate::safety::global().allow(&id) {
                let v = LinkManager::failed_result_pub(
                    &id,
                    "failed",
                    "safety_guard",
                    &e,
                    &crate::injection::next_operation_id(&format!("lane-{id}")),
                );
                let _ = job.reply.send(v);
                continue;
            }
            let hung_pid = {
                let exes: &[&str] = match id.as_str() {
                    "csp" => &["CLIPStudioPaint.exe"],
                    "udm" => &["UDMPaintPRO.exe", "UDMPaintEX.exe"],
                    "photoshop" => &["Photoshop.exe"],
                    "sai2" => &["sai2.exe"],
                    "krita" => &["krita.exe"],
                    "hsjpro" => &["hsjpro.exe"],
                    _ => &[],
                };
                if exes.is_empty() {
                    None
                } else {
                    crate::link::winproc::find_processes(exes)
                        .into_iter()
                        .map(|(p, _)| p)
                        .find(|p| crate::link::winproc::process_has_hung_window(*p))
                }
            };
            if let Some(pid) = hung_pid {
                // 软件 UI 线程已挂起时，不再塞入同步写入（COM/消息/脚本调用可能继续阻塞或加重卡死），
                // 直接如实返回失败，让用户先恢复软件；不记入结构异常计数，避免误触发崩溃保护。
                let v = LinkManager::failed_result_pub(
                    &id,
                    "failed",
                    "target_not_responding",
                    &format!("目标软件当前未响应（PID {pid}），本次颜色写入已跳过以保护软件；请等待其恢复后再试"),
                    &crate::injection::next_operation_id(&format!("lane-{id}")),
                );
                let _ = job.reply.send(v);
                continue;
            }
            let spec_c = job.spec.clone();
            let h_c = clone_handles(&handles);
            let id_c = id.clone();
            let le_c = live_echo.clone();
            let out = catch_unwind(AssertUnwindSafe(move || {
                LinkManager::write_one_direct(&h_c, &le_c, job.ps_pid, &id_c, &spec_c, 2500)
            }));
            let v = match out {
                Ok(v) => v,
                Err(_) => LinkManager::failed_result_pub(&id, "failed", "worker_panic", "适配器执行发生内部异常（已隔离恢复）", &crate::injection::next_operation_id(&format!("lane-{id}"))),
            };
            let ok = v.get("ok").and_then(|x| x.as_bool()).unwrap_or(false);
            if ok {
                crate::safety::global().record_success(&id);
                update_seen_after_write(&seen, &id, &job.spec, Some(&v));
            } else {
                let err = v.get("error").or_else(|| v.get("message")).and_then(|x| x.as_str()).unwrap_or("写入未确认");
                crate::safety::global().record_failure(&id, err);
                log_lane_error(&id, "confirm_failed", err);
            }
            let _ = job.reply.send(v);
        }
    }
}

impl ColorLane {
    pub fn new(link: &Arc<Mutex<LinkManager>>) -> Self {
        let (handles, live_echo, seen) = {
            let g = link.lock().unwrap_or_else(|e| e.into_inner());
            (g.adapter_handles(), g.live_echo(), g.seen_handle())
        };
        let mut lanes = HashMap::new();
        for id in LANE_IDS {
            lanes.insert(
                id.to_string(),
                Arc::new(Lane { state: Mutex::new(LaneState::default()), cv: Condvar::new(), started: AtomicBool::new(false) }),
            );
        }
        Self { link: Arc::clone(link), seq: AtomicU64::new(1), lanes, handles, live_echo, seen }
    }

    /// 车道 worker 懒启动：首次向该软件写入颜色时再创建线程。
    fn ensure_lane_worker(&self, id: &str, lane: &Arc<Lane>) -> Result<(), String> {
        if lane.started.load(Ordering::Acquire) {
            return Ok(());
        }
        if lane.started.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire).is_err() {
            return Ok(());
        }
        let l_clone = lane.clone();
        let h_clone = clone_handles(&self.handles);
        let le_clone = self.live_echo.clone();
        let seen_clone = self.seen.clone();
        let tid = id.to_string();
        match thread::Builder::new().name(format!("color-lane-{id}")).stack_size(512 * 1024).spawn(move || {
            worker_loop(tid, l_clone, h_clone, le_clone, seen_clone);
        }) {
            Ok(_) => Ok(()),
            Err(e) => {
                lane.started.store(false, Ordering::Release);
                Err(e.to_string())
            }
        }
    }

    fn submit(&self, id: &str, spec: WriteSpec, preview: bool, ps_pid: Option<u32>, tx: mpsc::Sender<Value>) {
        let Some(lane) = self.lanes.get(id) else {
            let _ = tx.send(LinkManager::failed_result_pub(id, "failed", "unknown_adapter", "未知的软件适配器", &crate::injection::next_operation_id("lane")));
            return;
        };
        if let Err(e) = self.ensure_lane_worker(id, lane) {
            log_lane_error(id, "worker_spawn_failed", &e);
            let _ = tx.send(LinkManager::failed_result_pub(id, "failed", "worker_unavailable", "颜色传输工作线程启动失败", &crate::injection::next_operation_id("lane")));
            return;
        }
        let seq = self.seq.fetch_add(1, Ordering::Relaxed);
        // 确认 FIFO 不合并；预览单槽最新值覆盖；旧确认水位以下的预览立即作废回包。
        let mut guard = lane.state.lock().unwrap_or_else(|e| e.into_inner());
        lane_enqueue(&mut guard, id, seq, spec, ps_pid, tx, preview);
        drop(guard);
        lane.cv.notify_one();
    }

    pub fn write_rpc(&self, params: &Value) -> Result<Value, String> {
        let color_v = params.get("color").cloned().unwrap_or(Value::Null);
        let rgb = crate::link::parse_rgb(&color_v).ok_or_else(|| "缺少或无法解析颜色 color".to_string())?;
        let bg = params.get("bg").and_then(crate::link::parse_rgb);
        let op = params.get("slot").and_then(|v| v.as_str()).unwrap_or("fg").to_string();
        if !["fg", "bg", "both", "swap"].contains(&op.as_str()) {
            return Err("slot 必须是 fg / bg / both / swap".into());
        }
        let preview = params.get("preview").and_then(|v| v.as_bool()).unwrap_or(false);
        let transparent = params.get("transparent").and_then(|v| v.as_bool()).unwrap_or(false);
        let spec = WriteSpec { op: op.clone(), rgb, bg, transparent };

        let default_targets = |enabled_map: &dyn Fn(&str) -> bool| -> Vec<String> {
            IDS.iter().filter(|id| enabled_map(id)).map(|s| s.to_string()).collect()
        };
        let (mut list, ps_pid): (Vec<String>, Option<u32>) = match params.get("targets").and_then(|v| v.as_array()) {
            Some(arr) if !arr.is_empty() => (
                arr.iter().filter_map(|x| x.as_str()).filter(|s| IDS.contains(s)).map(|s| s.to_string()).collect(),
                None,
            ),
            _ => {
                if let Ok(g) = self.link.try_lock() {
                    let wm = &g.settings.write_enabled;
                    let list = default_targets(&|id| wm.get(id).copied().unwrap_or(false));
                    (list, g.settings.photoshop_pid)
                } else {
                    (Vec::new(), None)
                }
            }
        };
        if list.is_empty() {
            // targets 显式传了但都不合法，或默认开启列表为空：与原版一致返回空结果；
            // 若默认列表为空是因 try_lock 短暂失败，再重试一次拿默认配置。
            if params.get("targets").is_none() {
                if let Ok(g) = self.link.try_lock() {
                    list = default_targets(&|id| g.settings.write_enabled.get(id).copied().unwrap_or(false));
                }
            }
        }
        let ps_pid_final = ps_pid.or_else(|| {
            self.link.try_lock().ok().and_then(|g| g.settings.photoshop_pid)
        });
        let operation_id = crate::injection::next_operation_id("link-write");
        if list.is_empty() {
            return Ok(json!({
                "operationId": operation_id,
                "ok": false,
                "allSucceeded": false,
                "partialSuccess": false,
                "results": [],
                "successfulAdapters": [],
                "failedAdapters": [],
            }));
        }

        // 实时预览是 fire-and-forget：入队即返回，不等待慢适配器执行完毕。
        // 每个车道内部用单槽最新值覆盖旧预览，因此调用方（前端）无需节流、也不会被
        // 某一个软件的写入耗时拖住其它软件或 UI；最终确认仍走下面的同步等待 + FIFO。
        if preview {
            let mut results: Vec<Value> = Vec::with_capacity(list.len());
            for id in &list {
                let (tx, _rx) = mpsc::channel();
                self.submit(id.as_str(), spec.clone(), true, ps_pid_final, tx);
                results.push(json!({
                    "id": id, "adapterId": id,
                    "ok": true, "success": true,
                    "status": "preview_queued", "preview": true, "queued": true,
                    "sent": false, "applied": false, "verified": false,
                    "slot": op,
                }));
            }
            return Ok(json!({
                "operationId": operation_id,
                "preview": true,
                "queued": true,
                "ok": true,
                "allSucceeded": true,
                "partialSuccess": false,
                "results": results,
                "successfulAdapters": list,
                "failedAdapters": [],
            }));
        }

        let mut receivers: Vec<(String, mpsc::Receiver<Value>)> = Vec::with_capacity(list.len());
        for id in &list {
            let (tx, rx) = mpsc::channel();
            self.submit(id.as_str(), spec.clone(), preview, ps_pid_final, tx);
            receivers.push((id.clone(), rx));
        }
        let timeout = Duration::from_millis(12000);
        let mut results: Vec<Value> = Vec::with_capacity(list.len());
        for (id, rx) in receivers {
            let r = match rx.recv_timeout(timeout) {
                Ok(v) => v,
                Err(_) => timeout_result(&id, preview, timeout.as_millis() as u64),
            };
            results.push(r);
        }
        let successful: Vec<String> = list
            .iter()
            .zip(results.iter())
            .filter(|(_, r)| r.get("ok").and_then(|v| v.as_bool()).unwrap_or(false))
            .map(|(id, _)| id.clone())
            .collect();
        let failed: Vec<String> = list.iter().filter(|id| !successful.contains(id)).cloned().collect();
        let all_succeeded = !list.is_empty() && failed.is_empty();
        let partial_success = !successful.is_empty() && !failed.is_empty();
        Ok(json!({
            "operationId": operation_id,
            "ok": all_succeeded,
            "allSucceeded": all_succeeded,
            "partialSuccess": partial_success,
            "results": results,
            "successfulAdapters": successful,
            "failedAdapters": failed,
        }))
    }
}


#[cfg(test)]
mod lane_tests {
    use super::*;

    fn spec(rgb: u8, op: &str) -> WriteSpec {
        WriteSpec { op: op.into(), rgb: crate::link::Rgb { r: rgb, g: rgb, b: rgb }, bg: None, transparent: false }
    }

    fn enqueue(state: &mut LaneState, seq: u64, val: u8, op: &str, preview: bool) -> mpsc::Receiver<Value> {
        let (tx, rx) = mpsc::channel();
        lane_enqueue(state, "sai2", seq, spec(val, op), None, tx, preview);
        rx
    }

    #[test]
    fn preview_single_slot_latest_value_supersedes_old_same_slot_only() {
        let mut st = LaneState::default();
        let r1 = enqueue(&mut st, 1, 10, "fg", true);
        let r2 = enqueue(&mut st, 2, 20, "fg", true);
        let r3 = enqueue(&mut st, 3, 30, "fg", true);
        let rb = enqueue(&mut st, 4, 40, "bg", true);
        assert_eq!(r1.try_recv().unwrap()["status"], "superseded");
        assert_eq!(r2.try_recv().unwrap()["status"], "superseded");
        assert_eq!(r3.try_recv().unwrap_err(), mpsc::TryRecvError::Empty);
        assert_eq!(rb.try_recv().unwrap_err(), mpsc::TryRecvError::Empty);
        assert_eq!(st.previews.len(), 2);
        // Worker 先取 seq 更大的预览，取出后剩余键不被误清
        let (j1, is_p1) = lane_pop_next(&mut st, "sai2").unwrap();
        assert!(is_p1 && j1.seq == 4);
        let (j2, is_p2) = lane_pop_next(&mut st, "sai2").unwrap();
        assert!(is_p2 && j2.seq == 3);
        assert!(lane_pop_next(&mut st, "sai2").is_none());
    }

    #[test]
    fn confirmed_fifo_never_merges_and_confirmed_has_priority_over_previews() {
        let mut st = LaneState::default();
        for i in 1..=100u64 {
            enqueue(&mut st, i, 0x55, "fg", false); // 100 个完全相同颜色的最终确认也绝不合并丢弃
        }
        assert_eq!(st.confirmed.len(), 100);
        // 在确认后到达、seq 更大的预览可以保留，但必须排在所有已确认队列之后执行
        let rp = enqueue(&mut st, 200, 99, "fg", true);
        assert!(rp.try_recv().unwrap_err() == mpsc::TryRecvError::Empty);
        for expected in 1..=100u64 {
            let (j, is_preview) = lane_pop_next(&mut st, "sai2").unwrap();
            assert!(!is_preview && j.seq == expected);
        }
        let (jp, isp) = lane_pop_next(&mut st, "sai2").unwrap();
        assert!(isp && jp.seq == 200);
        assert!(lane_pop_next(&mut st, "sai2").is_none());
    }

    #[test]
    fn confirm_watermark_invalidates_old_and_late_arriving_previews() {
        let mut st = LaneState::default();
        let r1 = enqueue(&mut st, 10, 11, "fg", true);
        let r2 = enqueue(&mut st, 20, 22, "bg", true);
        // 确认 seq=30 入队：所有 seq<=30 的未执行预览全部立即作废回包
        let rc = enqueue(&mut st, 30, 33, "fg", false);
        assert_eq!(r1.try_recv().unwrap()["status"], "superseded");
        assert_eq!(r2.try_recv().unwrap()["status"], "superseded");
        assert_eq!(st.previews.len(), 0);
        // 迟到的旧预览（seq=25）直接回 superseded，绝不执行
        let rlate = enqueue(&mut st, 25, 25, "fg", true);
        assert_eq!(rlate.try_recv().unwrap()["status"], "superseded");
        // 先弹出确认 30，之后才能执行新预览 40（最终确认不被旧预览覆盖）
        let (jc, isp_c) = lane_pop_next(&mut st, "sai2").unwrap();
        assert!(!isp_c && jc.seq == 30);
        let rnew = enqueue(&mut st, 40, 44, "fg", true);
        assert!(rnew.try_recv().unwrap_err() == mpsc::TryRecvError::Empty);
        let (jn, isp_n) = lane_pop_next(&mut st, "sai2").unwrap();
        assert!(isp_n && jn.seq == 40);
        assert!(rc.try_recv().is_err()); // 确认结果由 worker 真正执行适配器后回包，不提前假成功
    }
}

