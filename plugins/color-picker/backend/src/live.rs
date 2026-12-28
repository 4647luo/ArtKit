//! 实时颜色同步引擎：单槽最新值 + RGB 去重 + 写入完成驱动 + 每适配器独立线程。
//!
//! 设计要点（统一颜色中枢 + 非阻塞发送 + 独立实现）：
//! - 生产端 `submit` 只写一个单槽（最新值覆盖旧值），永不积压历史颜色；
//! - 每个目标适配器一个线程、一个 `Condvar`，慢适配器不会阻塞其他适配器或放大镜采样；
//! - 同一 RGB 不重复发送；不再使用全局固定 16ms 节流，改为写入完成驱动：
//!   一次写入结束立即检查单槽是否有更新颜色，有则马上发送最新值，否则休眠等唤醒；
//!   每个适配器可单独设置安全最小间隔（仅 Photoshop 文件信箱保留极小 4ms 间隔）；
//! - 会话 Token 失效 / `stop()` 后立即丢弃未发送颜色；`stop()` 会同步 join 线程，
//!   保证最终确认写入时不再有旧实时写入并行覆盖；
//! - 分阶段统计采样→入队→发送→回读以及鼠标到适配器完成的总耗时。

use std::collections::{BTreeMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};

use crate::link::{AdapterHandles, LinkSnapshot, Rgb, SlotColor, WriteSpec};

/// Epoch milliseconds with sub-millisecond fractional precision (paired with front-end
/// performance.timeOrigin + performance.now()). Avoids Date.now() integer rounding.
pub fn epoch_ms_f64() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64() * 1000.0).unwrap_or(0.0)
}

/// 兼容旧统计字段：全局节流已移除，0 表示写入完成驱动调度。
pub const MIN_SEND_INTERVAL: Duration = Duration::from_millis(0);
/// 写入完成驱动：所有适配器的最小间隔均为 0，一次写入结束立即取单槽最新值。
/// 之所以不保留 Photoshop 的 4ms 定时节流：Windows 上 Condvar 定时等待会按 15.6ms
/// 系统时钟粒度取整，反而把端到端延迟从约 2ms 抬到约 16ms；文件信箱的实际写入耗时
/// （约 1.5–3ms）本身就是天然限速，单槽最新值覆盖保证不会积压旧颜色。
const PER_ADAPTER_MIN_INTERVAL_MS: &[(&str, u64)] = &[
    ("csp", 0),
    ("udm", 0),
    ("sai2", 0),
    ("photoshop", 0),
    ("krita", 0),
];
const MAX_SAMPLES: usize = 2048;

fn adapter_min_interval(adapter: &str) -> Duration {
    let ms = PER_ADAPTER_MIN_INTERVAL_MS
        .iter()
        .find(|(id, _)| *id == adapter)
        .map(|(_, ms)| *ms)
        .unwrap_or(0);
    Duration::from_millis(ms)
}

#[derive(Clone, Copy)]
struct PendingColor {
    seq: u64,
    token: u64,
    rgb: Rgb,
    /// High-precision front-end event timestamp (epoch ms, fractional).
    event_ms: f64,
    /// High-precision timestamp when this colour entered the single slot (cross-process epoch).
    enqueue_ms: f64,
    /// Monotonic instant when this colour entered the slot (for sub-ms queue wait without
    /// Windows SystemTime 15.6ms tick quantization).
    enqueue_instant: Option<Instant>,
    /// Monotonic instant when the probe arrived and the epoch at that moment.
    received_instant: Option<Instant>,
    entry_epoch_ms: f64,
    pending: bool,
    closed: bool,
}

#[derive(Clone)]
struct WorkerState {
    slot: Arc<(Mutex<PendingColor>, Condvar)>,
}

struct Worker {
    adapter: String,
    pid: Option<u32>,
    state: WorkerState,
    join: Option<JoinHandle<()>>,
}

#[derive(Default)]
struct AdapterStats {
    sent: u64,
    deduped: u64,
    overwritten: u64,
    failures: u64,
    final_confirmed: u64,
    final_failures: u64,
    queue_wait_ms: VecDeque<f64>,
    send_ms: VecDeque<f64>,
    total_ms: VecDeque<f64>,
    /// 最终确认写入与回读单独统计，避免混入实时预览的 adapterSendMs / mouseToAdapterDoneMs。
    final_write_ms: VecDeque<f64>,
    final_readback_ms: VecDeque<f64>,
    final_total_ms: VecDeque<f64>,
}

fn push_sample(v: &mut VecDeque<f64>, value: f64) {
    if v.len() >= MAX_SAMPLES {
        v.pop_front();
    }
    v.push_back(value);
}

fn summarize(v: &VecDeque<f64>) -> Value {
    if v.is_empty() {
        return Value::Null;
    }
    let mut sorted: Vec<f64> = v.iter().copied().collect();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let n = sorted.len();
    let sum: f64 = sorted.iter().sum();
    let p50 = sorted[((n - 1) as f64 * 0.50).round() as usize];
    let p95 = sorted[((n - 1) as f64 * 0.95).round() as usize];
    json!({
        "count": n,
        "avgMs": round3(sum / n as f64),
        "p50Ms": round3(p50),
        "p95Ms": round3(p95),
        "maxMs": round3(*sorted.last().unwrap_or(&0.0)),
        "minMs": round3(*sorted.first().unwrap_or(&0.0)),
    })
}

pub fn round3(v: f64) -> f64 {
    (v * 1000.0).round() / 1000.0
}

#[derive(Default)]
struct Metrics {
    /// 探针分阶段：鼠标事件→采样完成、采样→入队完成（由 probe 直接写入）
    probe_samples: VecDeque<f64>,
    enqueue_ms: VecDeque<f64>,
    adapters: BTreeMap<String, AdapterStats>,
}

impl Metrics {
    fn adapter(&mut self, id: &str) -> &mut AdapterStats {
        self.adapters.entry(id.to_string()).or_default()
    }

    fn record_final(&mut self, adapter: &str, write_ms: f64, readback_ms: f64, total_ms: f64, verified: bool) {
        let s = self.adapter(adapter);
        if verified {
            s.final_confirmed += 1;
        } else {
            s.final_failures += 1;
        }
        // 最终确认写入与实时预览分开存，避免污染 adapterSendMs / mouseToAdapterDoneMs。
        push_sample(&mut s.final_write_ms, write_ms);
        push_sample(&mut s.final_readback_ms, readback_ms);
        push_sample(&mut s.final_total_ms, total_ms);
    }

    fn to_json(&self) -> Value {
        let mut adapters = serde_json::Map::new();
        for (id, s) in &self.adapters {
            let attempts = s.sent + s.failures;
            let failure_rate = if attempts > 0 { s.failures as f64 / attempts as f64 } else { 0.0 };
            adapters.insert(
                id.clone(),
                json!({
                    "sent": s.sent,
                    "deduped": s.deduped,
                    "overwritten": s.overwritten,
                    "failures": s.failures,
                    "failureRate": round3(failure_rate * 100.0) / 100.0,
                    "finalConfirmed": s.final_confirmed,
                    "finalFailures": s.final_failures,
                    "queueWaitMs": summarize(&s.queue_wait_ms),
                    // 实时预览（仅 live worker）耗时，不包含最终确认。
                    "adapterSendMs": summarize(&s.send_ms),
                    "mouseToAdapterDoneMs": summarize(&s.total_ms),
                    // 最终确认独立统计；保留 readbackMs 字段名兼容旧消费者，但只含确认阶段回读。
                    "readbackMs": summarize(&s.final_readback_ms),
                    "finalWriteMs": summarize(&s.final_write_ms),
                    "finalTotalMs": summarize(&s.final_total_ms),
                }),
            );
        }
        let mut intervals = serde_json::Map::new();
        for id in self.adapters.keys() {
            intervals.insert(id.clone(), json!(adapter_min_interval(id).as_secs_f64() * 1000.0));
        }
        json!({
            "thresholds": {
                "minSendIntervalMs": MIN_SEND_INTERVAL.as_millis() as u64,
                "scheduling": "write-completion-driven",
                "perAdapterMinIntervalMs": intervals,
                "maxQueueDepth": 1
            },
            "probe": {
                "sampleMs": summarize(&self.probe_samples),
                "enqueueMs": summarize(&self.enqueue_ms),
            },
            "adapters": adapters,
        })
    }
}

pub struct LiveEngine {
    handles: AdapterHandles,
    echo: Arc<Mutex<std::collections::HashMap<String, (SlotColor, Instant)>>>,
    /// 共享的“上次观测快照”表：每次成功写入后立即更新，避免自身实时写入在轮询里被当成外部改色。
    seen: Arc<Mutex<std::collections::HashMap<String, LinkSnapshot>>>,
    workers: Mutex<Vec<Worker>>,
    metrics: Arc<Mutex<Metrics>>,
    /// 当前活动会话 token，0 表示无会话。
    active_token: AtomicU64,
    /// 生产端单调递增序号（每次 submit 自增）。
    seq: AtomicU64,
    /// 自上次 start() 起是否至少有一次实时写入成功；取消时据此决定是否需要恢复原色。
    wrote_any: Arc<AtomicBool>,
}

impl LiveEngine {
    pub fn new(
        handles: AdapterHandles,
        echo: Arc<Mutex<std::collections::HashMap<String, (SlotColor, Instant)>>>,
        seen: Arc<Mutex<std::collections::HashMap<String, LinkSnapshot>>>,
    ) -> Self {
        Self {
            handles,
            echo,
            seen,
            workers: Mutex::new(Vec::new()),
            metrics: Arc::new(Mutex::new(Metrics::default())),
            active_token: AtomicU64::new(0),
            seq: AtomicU64::new(0),
            wrote_any: Arc::new(AtomicBool::new(false)),
        }
    }

    /// 启动一个新会话；旧会话会先同步停止，避免上一会话的旧颜色泄漏到新会话。
    pub fn start(&self, token: u64, targets: Vec<(String, Option<u32>)>) {
        self.stop();
        self.wrote_any.store(false, Ordering::SeqCst);
        if token == 0 || targets.is_empty() {
            return;
        }
        self.active_token.store(token, Ordering::SeqCst);
        let mut workers = self.workers.lock().unwrap_or_else(|e| e.into_inner());
        for (adapter, pid) in targets {
            let slot = Arc::new((
                Mutex::new(PendingColor { seq: 0, token, rgb: Rgb::default(), event_ms: 0.0, enqueue_ms: 0.0, enqueue_instant: None, received_instant: None, entry_epoch_ms: 0.0, pending: false, closed: false }),
                Condvar::new(),
            ));
            let state = WorkerState { slot: Arc::clone(&slot) };
            let handles = AdapterHandles {
                ps: Arc::clone(&self.handles.ps),
                csp: Arc::clone(&self.handles.csp),
                udm: Arc::clone(&self.handles.udm),
                sai2: Arc::clone(&self.handles.sai2),
                krita: Arc::clone(&self.handles.krita),
                hsjpro: Arc::clone(&self.handles.hsjpro),
            };
            let echo = Arc::clone(&self.echo);
            let seen = Arc::clone(&self.seen);
            let adapter_name = adapter.clone();
            let worker_state = WorkerState { slot: Arc::clone(&slot) };
            let metrics = Arc::clone(&self.metrics);
            let wrote_any = Arc::clone(&self.wrote_any);
            let join = std::thread::Builder::new()
                .name(format!("artkit-live-{adapter}"))
                .spawn(move || live_adapter_worker(adapter_name, pid, worker_state, handles, echo, seen, metrics, wrote_any, token))
                .ok();
            workers.push(Worker { adapter, pid, state, join });
        }
    }

    /// 生产端投递最新颜色：只覆盖单槽，不排队、不等待任何适配器或 LinkManager 锁。
    /// 返回是否成功进入当前活动会话。
    pub fn submit(&self, token: u64, rgb: Rgb, event_ms: f64, received_instant: Instant, entry_epoch_ms: f64) -> bool {
        if token == 0 || self.active_token.load(Ordering::SeqCst) != token {
            return false;
        }
        let enqueue_instant = Instant::now();
        let enqueue_ms = epoch_ms_f64();
        let seq = self.seq.fetch_add(1, Ordering::SeqCst) + 1;
        let workers = self.workers.lock().unwrap_or_else(|e| e.into_inner());
        let mut any = false;
        for w in workers.iter() {
            let (lock, cv) = &*w.state.slot;
            let mut g = lock.lock().unwrap_or_else(|e| e.into_inner());
            if g.token != token || g.closed {
                continue;
            }
            if g.pending {
                let mut m = self.metrics.lock().unwrap_or_else(|e| e.into_inner());
                m.adapter(&w.adapter).overwritten += 1;
            }
            g.seq = seq;
            g.token = token;
            g.rgb = rgb;
            g.event_ms = event_ms;
            g.enqueue_ms = enqueue_ms;
            g.enqueue_instant = Some(enqueue_instant);
            g.received_instant = Some(received_instant);
            g.entry_epoch_ms = entry_epoch_ms;
            g.pending = true;
            cv.notify_all();
            any = true;
        }
        any
    }

    /// 同步停止当前会话：立即丢弃未发送颜色，并等待每个适配器线程退出（包括其正在进行的
    /// 一次写入结束），确保随后的最终确认颜色不会再被旧实时颜色覆盖。
    pub fn stop(&self) {
        self.active_token.store(0, Ordering::SeqCst);
        let mut workers = self.workers.lock().unwrap_or_else(|e| e.into_inner());
        for w in workers.iter() {
            let (lock, cv) = &*w.state.slot;
            let mut g = lock.lock().unwrap_or_else(|e| e.into_inner());
            g.closed = true;
            g.pending = false;
            g.token = 0;
            cv.notify_all();
        }
        for mut w in workers.drain(..) {
            if let Some(j) = w.join.take() {
                let _ = j.join();
            }
        }
    }

    pub fn active(&self) -> bool {
        self.active_token.load(Ordering::SeqCst) != 0
    }

    /// 当前会话是否真正有实时写入成功过（用于取消时决定是否恢复软件原色）。
    pub fn wrote_any(&self) -> bool {
        self.wrote_any.load(Ordering::SeqCst)
    }

    pub fn record_probe(&self, sample_ms: f64, enqueue_ms: f64) {
        let mut m = self.metrics.lock().unwrap_or_else(|e| e.into_inner());
        push_sample(&mut m.probe_samples, sample_ms);
        push_sample(&mut m.enqueue_ms, enqueue_ms);
    }

    pub fn record_final(&self, adapter: &str, write_ms: f64, readback_ms: f64, total_ms: f64, verified: bool) {
        let mut m = self.metrics.lock().unwrap_or_else(|e| e.into_inner());
        m.record_final(adapter, write_ms, readback_ms, total_ms, verified);
    }

    pub fn metrics_json(&self) -> Value {
        self.metrics.lock().unwrap_or_else(|e| e.into_inner()).to_json()
    }

    pub fn reset_metrics(&self) {
        *self.metrics.lock().unwrap_or_else(|e| e.into_inner()) = Metrics::default();
    }
}

fn write_live_color(handles: &AdapterHandles, id: &str, pid: Option<u32>, rgb: Rgb) -> Result<(), String> {
    if let Err(e) = crate::safety::global().allow(id) {
        return Err(e);
    }
    let spec = WriteSpec { op: "fg".into(), rgb, bg: None, transparent: false };
    let result = match id {
        "photoshop" => {
            let mut ps = handles.ps.lock().unwrap_or_else(|e| e.into_inner());
            ps.preview_write(pid, &spec).map(|_| ())
        }
        "csp" => {
            let mut csp = handles.csp.lock().unwrap_or_else(|e| e.into_inner());
            let outcome = csp.write_fast(&spec)?;
            if outcome.any_applied() {
                Ok(())
            } else {
                Err(outcome
                    .fg
                    .as_ref()
                    .and_then(|a| a.error.clone())
                    .unwrap_or_else(|| "CSP 实时写入未生效".into()))
            }
        }
        "udm" => {
            let mut udm = handles.udm.lock().unwrap_or_else(|e| e.into_inner());
            udm.write_preview_fast(&spec)
        }
        "sai2" => {
            let mut sai2 = handles.sai2.lock().unwrap_or_else(|e| e.into_inner());
            sai2.write_preview_fast(&spec)
        }
        "krita" => {
            let mut krita = handles.krita.lock().unwrap_or_else(|e| e.into_inner());
            match krita.preview_write_fast(&spec) {
                Ok(()) => Ok(()),
                // Older installed bridge without /preview: fall back to full write until updated.
                Err(e) if e.contains("HTTP 404") => krita.write(&spec).map(|_| ()),
                Err(e) => Err(e),
            }
        }
        "hsjpro" => {
            let mut hsj = handles.hsjpro.lock().unwrap_or_else(|e| e.into_inner());
            hsj.write_preview_fast(&spec)
        }
        other => Err(format!("适配器 {other} 不支持实时预览")),
    };
    match &result {
        Ok(()) => crate::safety::global().record_success(id),
        Err(e) => crate::safety::global().record_failure(id, e),
    }
    result
}

fn live_adapter_worker(
    adapter: String,
    pid: Option<u32>,
    state: WorkerState,
    handles: AdapterHandles,
    echo: Arc<Mutex<std::collections::HashMap<String, (SlotColor, Instant)>>>,
    seen: Arc<Mutex<std::collections::HashMap<String, LinkSnapshot>>>,
    metrics: Arc<Mutex<Metrics>>,
    wrote_any: Arc<AtomicBool>,
    token: u64,
) {
    let mut last_rgb: Option<Rgb> = None;
    let mut last_send: Option<Instant> = None;
    let min_interval = adapter_min_interval(&adapter);
    let (lock, cv) = &*state.slot;
    loop {
        // 1) 等待新颜色（或关闭）。等待期间新颜色会覆盖单槽，只保留最新值。
        let (seq, rgb, event_ms, enqueue_ms, enqueue_instant, received_instant, entry_epoch_ms) = {
            let mut g = lock.lock().unwrap_or_else(|e| e.into_inner());
            loop {
                if g.closed || g.token != token {
                    return;
                }
                if g.pending && g.seq != 0 {
                    break;
                }
                let (ng, _) = cv.wait_timeout(g, Duration::from_millis(100)).unwrap_or_else(|e| e.into_inner());
                g = ng;
            }
            // 2) 写入完成驱动调度：只有显式配置了单适配器最小间隔的适配器才等待；
            //    等待期间不消费，让更新的颜色直接覆盖旧值。其余适配器间隔为 0，
            //    写入结束后立刻取最新值，不再被全局 16ms 窗口拖慢。
            if !min_interval.is_zero() {
                if let Some(prev) = last_send {
                    let due = prev + min_interval;
                    loop {
                        if g.closed || g.token != token {
                            return;
                        }
                        let now = Instant::now();
                        if now >= due {
                            break;
                        }
                        let (ng, _) = cv.wait_timeout(g, due - now).unwrap_or_else(|e| e.into_inner());
                        g = ng;
                    }
                }
            }
            if g.closed || g.token != token {
                return;
            }
            let s = g.seq;
            let c = g.rgb;
            let e = g.event_ms;
            let q = g.enqueue_ms;
            let qi = g.enqueue_instant;
            let ri = g.received_instant;
            let ee = g.entry_epoch_ms;
            g.pending = false;
            (s, c, e, q, qi, ri, ee)
        };
        let _ = seq;
        if last_rgb == Some(rgb) {
            let mut m = metrics.lock().unwrap_or_else(|e| e.into_inner());
            m.adapter(&adapter).deduped += 1;
            continue;
        }
        let t_send = Instant::now();
        let start_epoch = epoch_ms_f64();
        let res = write_live_color(&handles, &adapter, pid, rgb);
        let send_ms = t_send.elapsed().as_secs_f64() * 1000.0;
        let done_epoch = epoch_ms_f64();
        let t_done = Instant::now();
        let _ = (start_epoch, done_epoch, entry_epoch_ms);
        // Use monotonic Instant for queue wait and plugin-side total to avoid Windows
        // SystemTime tick quantization (15.6ms) being mistaken for real queue latency.
        let queue_wait_ms = enqueue_instant
            .map(|t| t_send.duration_since(t).as_secs_f64() * 1000.0)
            .unwrap_or_else(|| (start_epoch - enqueue_ms).max(0.0));
        let mouse_to_plugin_ms = if event_ms > 0.0 && entry_epoch_ms > 0.0 {
            (entry_epoch_ms - event_ms).max(0.0)
        } else {
            0.0
        };
        let total_ms = if event_ms > 0.0 {
            let after_received = received_instant
                .map(|t| t_done.duration_since(t).as_secs_f64() * 1000.0)
                .unwrap_or(send_ms);
            mouse_to_plugin_ms + after_received
        } else {
            send_ms
        };
        last_send = Some(Instant::now());
        match res {
            Ok(()) => {
                last_rgb = Some(rgb);
                wrote_any.store(true, Ordering::SeqCst);
                // Update the shared observation baseline BEFORE publishing the echo timestamp so
                // any read that starts after this write sees the same snapshot and won't emit a
                // self-originated link.color event after the echo window expires.
                {
                    let mut s = seen.lock().unwrap_or_else(|e| e.into_inner());
                    let mut snap = s.get(&adapter).cloned().unwrap_or(LinkSnapshot {
                        fg: SlotColor::opaque(rgb),
                        bg: SlotColor { r: 255, g: 255, b: 255, transparent: false },
                        active: 0,
                    });
                    snap.fg = SlotColor::opaque(rgb);
                    s.insert(adapter.clone(), snap);
                }
                let mut e = echo.lock().unwrap_or_else(|e| e.into_inner());
                e.insert(adapter.clone(), (SlotColor::opaque(rgb), Instant::now()));
                drop(e);
                let mut m = metrics.lock().unwrap_or_else(|e| e.into_inner());
                let s = m.adapter(&adapter);
                s.sent += 1;
                push_sample(&mut s.send_ms, send_ms);
                push_sample(&mut s.total_ms, total_ms);
                push_sample(&mut s.queue_wait_ms, queue_wait_ms);
            }
            Err(err) => {
                // 失败不更新 last_rgb，下一次同色仍会重试；避免后台无限刷屏。
                let mut m = metrics.lock().unwrap_or_else(|e| e.into_inner());
                let s = m.adapter(&adapter);
                s.failures += 1;
                push_sample(&mut s.send_ms, send_ms);
                push_sample(&mut s.total_ms, total_ms);
                push_sample(&mut s.queue_wait_ms, queue_wait_ms);
                eprintln!("[color-picker] live {adapter} write failed: {err}");
            }
        }
    }
}

/// 便于 `LinkManager` 复用：实时预览后的状态快照是否与写入颜色一致。
pub fn snapshot_matches(snap: &LinkSnapshot, rgb: Rgb) -> bool {
    snap.fg.r == rgb.r && snap.fg.g == rgb.g && snap.fg.b == rgb.b
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn final_confirmation_metrics_stay_separate_from_live_preview() {
        let mut metrics = Metrics::default();
        metrics.record_final("csp", 12.0, 3.0, 18.0, true);
        let m = metrics.to_json();
        let csp = &m["adapters"]["csp"];
        // 确认阶段不得污染实时预览的 adapterSendMs / mouseToAdapterDoneMs。
        assert!(csp["adapterSendMs"].is_null(), "live send stats polluted: {csp}");
        assert!(csp["mouseToAdapterDoneMs"].is_null(), "live total stats polluted: {csp}");
        assert!(csp["finalWriteMs"].is_object());
        assert!(csp["finalTotalMs"].is_object());
        assert_eq!(csp["readbackMs"]["p50Ms"], json!(3.0));
        assert_eq!(csp["finalConfirmed"], json!(1));
    }

    #[test]
    fn sample_ring_buffer_is_bounded() {
        let mut v = VecDeque::new();
        for i in 0..(MAX_SAMPLES + 50) {
            push_sample(&mut v, i as f64);
        }
        assert_eq!(v.len(), MAX_SAMPLES);
        assert_eq!(v.front().copied(), Some(50.0));
        assert_eq!(v.back().copied(), Some((MAX_SAMPLES + 49) as f64));
    }
}