//! ArtKit 屏幕取色器插件后端（极简版，独立进程）。
//!
//! Launched by ArtKit's plugin manager as:
//! `artkit-plugin-color-picker.exe --stdio --data-dir <plugin-data/com.artkit.color-picker>`
//!
//! Speaks the ArtKit plugin JSON-RPC protocol on stdin/stdout and receives
//! host-pushed `comm.message` events on the same stream.
//!
//! 通信与调度原则（协议信封与 Host 完全不变）：
//! - stdin 主循环只负责读行、解析、派发到对应工作池，绝不在 stdin 线程上做慢 I/O；
//! - 颜色写入 (`software.write`) 进入 ColorLane（按软件隔离的独立车道，预览最新值覆盖/确认 FIFO）；
//! - 软件连接/轮询类 RPC (`software.*`) 走独立有界线程池，重连或慢 status 不会阻塞颜色写入；
//! - 屏幕取色类 RPC (`picker.*`) 与通用存储/事件 RPC 分开走独立线程池；
//! - 响应按请求 `id` 原样返回（宿主按 id 匹配，支持乱序），JSON 行通过 stdout 全局锁原子写出。

mod adapters;
mod bridge;
mod color_lane;
mod injection;
mod library;
mod link;
mod live;
mod plugin;
mod safety;
mod store;
mod win;

use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::{Arc, Mutex};
use std::thread;

use artkit_plugin_api::guest::emit_event;
use artkit_plugin_api::protocol::{RpcError, RpcResponse, WireMessage};
use serde_json::Value;

#[link(name = "winmm")]
unsafe extern "system" {
    fn timeBeginPeriod(period: u32) -> u32;
    fn timeEndPeriod(period: u32) -> u32;
}

use plugin::PickerPlugin;

type Job = Box<dyn FnOnce() + Send + 'static>;

fn spawn_pool(name: &str, workers: usize) -> std::sync::mpsc::Sender<Job> {
    let (tx, rx) = std::sync::mpsc::channel::<Job>();
    let rx = Arc::new(Mutex::new(rx));
    for i in 0..workers {
        let rx_c = rx.clone();
        let _ = thread::Builder::new().name(format!("{name}-{i}")).stack_size(512 * 1024).spawn(move || loop {
            // 只在取任务瞬间持有接收器锁，执行期间不持锁，避免任务间互斥串行。
            let job = {
                let guard = match rx_c.lock() {
                    Ok(g) => g,
                    Err(e) => e.into_inner(),
                };
                guard.recv()
            };
            match job {
                Ok(j) => j(),
                Err(_) => break,
            }
        });
    }
    tx
}

fn write_rpc_response(id: u64, result: Result<Value, RpcError>) {
    let resp = match result {
        Ok(value) => RpcResponse { id, result: Some(value), error: None },
        Err(error) => RpcResponse { id, result: None, error: Some(error) },
    };
    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    let _ = serde_json::to_writer(&mut out, &resp);
    let _ = out.write_all(b"\n");
    let _ = out.flush();
}

fn main() {
    // Windows 默认计时粒度为 15.625ms，会让协议里的 1ms 非阻塞排空、4ms/5ms 回执轮询全部
    // 变成 ~15.6ms 固定开销。把进程计时粒度提升到 1ms，所有短等待立即恢复真实精度。
    unsafe {
        let _ = timeBeginPeriod(1);
    }

    // Physical-pixel coordinates require Per-Monitor-V2 awareness in this
    // process as well (we enumerate monitors and take the screen snapshot).
    artkit_screen_capture::dpi::ensure_per_monitor_v2();

    let mut data_dir: Option<PathBuf> = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--data-dir" => {
                data_dir = args.next().map(PathBuf::from);
            }
            "--version" => {
                println!("artkit-plugin-color-picker {}", env!("CARGO_PKG_VERSION"));
                return;
            }
            _ => {}
        }
    }

    let Some(data_dir) = data_dir else {
        eprintln!("[color-picker] 缺少 --data-dir 参数，无法启动");
        std::process::exit(2);
    };

    let plugin = match PickerPlugin::new(&data_dir) {
        Ok(p) => Arc::new(p),
        Err(e) => {
            eprintln!("[color-picker] 初始化失败：{e}");
            std::process::exit(3);
        }
    };

    eprintln!("[color-picker] 后端已启动 v{}（多车道并发传输版），数据目录 {}", env!("CARGO_PKG_VERSION"), data_dir.display());

    // CSP 自动重连移到独立后台线程：只持 CSP 适配器锁（try_lock），绝不持 LinkManager 锁，
    // 也不再由 software.poll 同步触发，彻底消除不可达 CSP 每轮 ~3.2s 卡死全局连接的状态。
    {
        let link_arc = plugin.link_handle();
        let csp_arc = {
            let g = link_arc.lock().unwrap_or_else(|e| e.into_inner());
            g.csp.clone()
        };
        let _ = thread::Builder::new().name("csp-auto-reconnect".into()).stack_size(256 * 1024).spawn(move || loop {
            thread::sleep(std::time::Duration::from_millis(350));
            let allow = link_arc.try_lock().map(|g| g.settings.csp_auto_connect).unwrap_or(false);
            if !allow {
                continue;
            }
            if let Ok(mut csp) = csp_arc.try_lock() {
                let _ = csp.auto_tick(true);
            }
        });
    }

    // 绘画软件自动发现：后台持续扫描已打开但尚未连接的绘画软件并自动附加（PS / SAI2 / 优动漫 / Krita / 画世界 Pro）。
    // 只 try_lock 单个适配器、不持 LinkManager 锁，因此不会阻塞已连接软件的颜色写入与 UI 轮询；
    // 这样先打开 ArtKit 再打开多个绘画软件时，后续颜色也能实时送达每一款已打开的软件。
    {
        let handles = {
            let link_arc = plugin.link_handle();
            let g = link_arc.lock().unwrap_or_else(|e| e.into_inner());
            g.adapter_handles()
        };
        let skip_auto_attach = std::env::var("ARTKIT_SKIP_AUTO_ATTACH").map(|v| v == "1").unwrap_or(false);
        if skip_auto_attach {
            eprintln!("[color-picker] auto-attach disabled by ARTKIT_SKIP_AUTO_ATTACH=1");
        } else {
            let _ = thread::Builder::new().name("software-auto-attach".into()).stack_size(512 * 1024).spawn(move || {
                let mut next_try: std::collections::HashMap<&'static str, std::time::Instant> = std::collections::HashMap::new();
                let mut tick: u32 = 0;
                loop {
                    thread::sleep(std::time::Duration::from_millis(450));
                    if tick % 40 == 0 {
                        link::auto_ensure_bridges_once(&handles);
                    }
                    tick = tick.wrapping_add(1);
                    let _ = link::auto_attach_once(&handles, &mut next_try);
                }
            });
        }
    }

    // 快速反向同步监听：单个 deadline 调度线程统一轮询 6 款已连接软件，只 try_lock 各自的适配器读取当前颜色，
    // 一旦发现外部改色立即 emit link.color 推给调色面板/主界面（不经过 400-600ms 的 UI 轮询）。
    // 面板隐藏 / 前台不是绘画软件时只做低频廉价判断；不持 LinkManager 全局锁，也不阻塞写入车道。
    {
        let link_arc = plugin.link_handle();
        let (handles, live_echo, seen) = {
            let g = link_arc.lock().unwrap_or_else(|e| e.into_inner());
            (g.adapter_handles(), g.live_echo(), g.seen_handle())
        };
        let intervals: [(&'static str, u64); 6] = [
            // 反向同步轮询间隔（毫秒）：每款软件独立线程轮询，互不阻塞；只在面板可见 +
            // 绘画软件前台 + 用户正在操作时进入该频率，空闲时统一退到 12ms 廉价判断。
            // 内存直读类（优动漫/SAI2/画世界 Pro）压到 3–4ms；
            // Photoshop 读状态文件较轻，3ms；CSP 改为 5ms 纯非阻塞 drain（请求单飞，见 csp.rs），
            // 不再每 12ms 强制向 CSP UI 线程塞一次 SyncColorCircleUIState；
            // Krita 读取经过 Qt 主线程 HTTP，保留 20ms 防止绘画卡顿。
            ("udm", 3),
            ("sai2", 3),
            ("hsjpro", 4),
            ("photoshop", 3),
            ("csp", 5),
            ("krita", 20),
        ];
        for (id, interval_ms) in intervals {
            let handles_c = handles.clone();
            let le_c = live_echo.clone();
            let seen_c = seen.clone();
            let link_c = link_arc.clone();
            let _ = thread::Builder::new()
                .name(format!("fast-watch-{id}"))
                .stack_size(256 * 1024)
                .spawn(move || {
                    let mut seq = 0u64;
                    let mut watch = true;
                    let mut ps_pid: Option<u32> = None;
                    let interval = std::time::Duration::from_millis(interval_ms);
                    loop {
                        if !link::fast_watch_demand_global() {
                            // 空闲时 6 条监听线程各自每 60ms 才做一次合并门控判断（而不是 12ms）；
                            // 面板刚打开/切回绘画软件时最多多等一次 60ms 就进入 3–5ms 高频跟随，
                            // 换来常态待机开销明显下降。
                            thread::sleep(std::time::Duration::from_millis(60));
                            continue;
                        }
                        if let Ok(g) = link_c.try_lock() {
                            watch = g.settings.watch_external;
                            ps_pid = g.settings.photoshop_pid;
                        }
                        if !watch {
                            thread::sleep(std::time::Duration::from_millis(80));
                            continue;
                        }
                        let started = std::time::Instant::now();
                        if let Some((started, Ok(snap))) = link::read_adapter_snapshot(&handles_c, id, ps_pid) {
                            if !link::echo_written_since(id, started, &le_c)
                                && link::external_changed_shared(id, &snap, &seen_c, &le_c)
                            {
                                seq += 1;
                                let ev = link::external_change_event(id, &snap, seq);
                                emit_event("link.color", ev);
                            }
                        }
                        // 慢适配器读取耗时长时不再叠加固定间隔，避免延迟累积；至少让出 1ms。
                        let elapsed = started.elapsed();
                        let sleep = interval.saturating_sub(elapsed);
                        if sleep > std::time::Duration::from_micros(500) {
                            thread::sleep(sleep);
                        } else {
                            thread::yield_now();
                        }
                    }
                });
        }
    }

    // 线程池精简：软件写入保留 6 个并发，链路控制 / 取色 / 通用 UI 各 2 个，降低空闲线程栈与上下文切换。
    let write_tx = spawn_pool("lane-write-rpc", 6);
    let link_tx = spawn_pool("lane-link-ctl", 2);
    let picker_tx = spawn_pool("lane-picker", 2);
    let ui_tx = spawn_pool("lane-general-ui", 2);

    let stdin = std::io::stdin();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let msg: WireMessage = match serde_json::from_str(trimmed) {
            Ok(m) => m,
            Err(e) => {
                eprintln!("[color-picker] 无法解析消息: {e}");
                continue;
            }
        };

        // Host 推送事件（comm.message 等）：交给通用池异步处理，不阻塞 stdin 后续颜色写入。
        if msg.method.is_none() {
            if let Some(event) = msg.event {
                let data = msg.data.unwrap_or(Value::Null);
                let p = plugin.clone();
                let _ = ui_tx.send(Box::new(move || {
                    let emit = |ev: &str, d: Value| emit_event(ev, d);
                    let _ = catch_unwind(AssertUnwindSafe(|| p.on_event(&event, data, &emit)));
                }));
            }
            continue;
        }

        let method = msg.method.unwrap_or_default();
        let params: Value = msg.params.unwrap_or(Value::Null);
        let id = msg.id.unwrap_or(0);

        let target_tx = if method == "software.write" {
            &write_tx
        } else if method.starts_with("software.") {
            &link_tx
        } else if method.starts_with("picker.") || method.starts_with("inject.") {
            &picker_tx
        } else {
            &ui_tx
        };

        let p = plugin.clone();
        let m = method.clone();
        let job: Job = Box::new(move || {
            let emit = |ev: &str, d: Value| emit_event(ev, d);
            let res = catch_unwind(AssertUnwindSafe(|| p.handle(&m, params, &emit))).unwrap_or_else(|_| {
                Err(RpcError::internal("插件处理内部异常，已隔离且不影响后续颜色传输"))
            });
            write_rpc_response(id, res);
        });
        if target_tx.send(job).is_err() {
            write_rpc_response(id, Err(RpcError::internal("工作线程池已关闭")));
        }
    }

    unsafe {
        let _ = timeEndPeriod(1);
    }
    // 与原实现一致：stdin 关闭立即退出，避免后台常驻线程阻塞进程退出。
    std::process::exit(0);
}
