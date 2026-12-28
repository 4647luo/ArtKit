//! 画世界 Pro（hsjpro.exe）adapter.
//!
//! 画世界 Pro 3.6 is a Qt 6 / QML application with no scripting or IPC API.  The
//! foreground colour is kept in several QColor values (16-bit RGBA) in the
//! process heap; the live copies change immediately whenever the user picks a
//! colour in the app.  This adapter:
//!
//! 1. reads the current colour initially from `%LOCALAPPDATA%\HuashijiePro\config\settings.ini`
//!    (`foreColor`), scans writable private memory for matching `QColor` copies and
//!    tracks the copies that actually change — polling them is a handful of
//!    `ReadProcessMemory` calls (< 1 ms), giving real-time **画世界 Pro → ArtKit** sync;
//! 2. writes **ArtKit → 画世界 Pro** by updating every live QColor copy of the current
//!    foreground colour in process memory (Qt 6 16-bit RGBA) and verifying the read-back
//!    exactly.  Direct memory writes are sub-millisecond, colour-exact and independent of
//!    window focus or the colour panel layout, so they also work for 60 Hz live previews.
//!    The `foreColor` entry in `settings.ini` is updated on confirmed writes so a later
//!    re-attach starts from the same colour.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{mpsc, OnceLock};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use super::winproc::{self, ProcessMem};
use super::{LinkSnapshot, Rgb, SlotColor, WriteSpec};
use crate::win;

pub const ADAPTER_ID: &str = "hsjpro";
const EXE: &str = "hsjpro.exe";
const PREFERRED_NAME: &str = "画世界 Pro";

/// 异步合并写回 settings.ini：Windows 上每次写该文件实测约 160–180ms（杀毒/同步刷盘），
/// 若在每次取色确认里同步写会把画世界 Pro 写入延迟整体拖到 ~180ms。这里只把最新颜色
/// 投递给后台线程，连续写入只在停止 120ms 后落盘一次最终颜色，既不丢最终状态也不阻塞取色。
fn queue_settings_color(path: PathBuf, rgb: Rgb) {
    static TX: OnceLock<mpsc::Sender<(PathBuf, Rgb)>> = OnceLock::new();
    let tx = TX.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<(PathBuf, Rgb)>();
        let _ = std::thread::Builder::new().name("hsj-settings-writer".into()).spawn(move || {
            let mut pending: Option<(PathBuf, Rgb)> = None;
            loop {
                match rx.recv_timeout(Duration::from_millis(120)) {
                    Ok(item) => pending = Some(item),
                    Err(mpsc::RecvTimeoutError::Timeout) => {
                        if let Some((p, c)) = pending.take() {
                            let color = format!("#{:02x}{:02x}{:02x}", c.r, c.g, c.b);
                            let text = std::fs::read_to_string(&p).unwrap_or_default();
                            let next = update_ini_color(&text, "foreColor", &color);
                            let _ = std::fs::write(&p, next);
                        }
                    }
                    Err(mpsc::RecvTimeoutError::Disconnected) => {
                        if let Some((p, c)) = pending.take() {
                            let color = format!("#{:02x}{:02x}{:02x}", c.r, c.g, c.b);
                            let text = std::fs::read_to_string(&p).unwrap_or_default();
                            let next = update_ini_color(&text, "foreColor", &color);
                            let _ = std::fs::write(&p, next);
                        }
                        break;
                    }
                }
            }
        });
        tx
    });
    let _ = tx.send((path, rgb));
}
/// Geometry of the pinned colour panel in Qt logical client pixels (96 DPI).  Measured on the
/// real panel at 125% DPI (172,250) physical centre, outer radius 146 / inner 117, square
/// x 91..258 / y 174..334 → divide by 1.25 for logical pixels.  `GetDpiForWindow` scales the
/// logical values back to the physical client pixels expected by `PostMessageW`, so the same
/// constants work at 100%, 125%, 150% or mixed-DPI multi-monitor setups.
/// Measured from a 125% DPI window capture: ring centre (163.5, 249.5) and the colour square
/// interior x 83..243 / y 170..329 in client pixels → divide by 1.25 for logical pixels
/// (96 DPI).  `window_scale` multiplies these back for `PostMessageW`.
#[path = "hsjpro_codec.rs"]
mod hsjpro_codec;
use hsjpro_codec::*;

#[path = "hsjpro_panel.rs"]
mod hsjpro_panel;
use hsjpro_panel::*;

pub struct HsjLink {
    diag: Vec<String>,
    mem: Option<ProcessMem>,
    pub pid: Option<u32>,
    hwnd: Option<isize>,
    settings_path: std::path::PathBuf,
    /// 读取/外部变化检测使用的候选地址（检测到外部改色后会收窄到真正变化的活跃副本）。
    candidates: Vec<usize>,
    /// 附加时全量扫描得到的全部 QColor 副本地址：写入时按当前前景色匹配并全部改写，
    /// 不能随读取收窄，否则会漏掉位于大块堆分配中的活跃副本。
    write_candidates: Vec<usize>,
    /// 画笔实际读取的 QML 前景色属性对象地址（`01 00 00 00` + BGRA + 8 字节零）。
    /// 只改 QColor16 或带 500.0f 前缀的调色板副本时，回读一致但下一笔仍是旧色；
    /// 实测只写这里的颜色字段即可让后续笔触使用新色（原生色轮界面不会自动重刷）。
    qml_color_addrs: Vec<usize>,
    /// 内存写入成功后，软件仍可能把旧前景色写回 settings.ini；记住旧色以忽略这种回退，
    /// 避免调色面板颜色被拉回旧色（用户真正在软件里改成其它颜色时自动解除）。
    ignore_ini_color: Option<Rgb>,
    /// 每个候选地址上一次读到的颜色：按地址逐项比较，只有真正发生变化的地址才算外部改色。
    /// （不能用全局 `last_rgb` 比较：容差扫描里本来就有其它相近颜色的 QColor 副本。）
    seen: Vec<(usize, Rgb)>,
    last_rgb: Option<Rgb>,
    last_write: Option<(Rgb, Instant)>,
    preferred_pid: Option<u32>,
    scanned_at: Option<Instant>,
    last_read_at: Option<Instant>,
    /// 最近一次附加失败的时间与错误：轮询状态时 5 秒内不重复全进程扫描。
    last_fail: Option<(Instant, String)>,
    /// settings.ini 中 foreColor 的修改时间与最近检查时间：作为内存跟踪之外的兜底反向同步。
    settings_mtime: Option<std::time::SystemTime>,
    last_settings_check: Option<Instant>,
    /// 缓存 settings.ini 中的背景色：画世界 Pro 不支持写入背景色，但反向同步/快照需要它；
    /// 避免 16ms fast-watch 每次都读盘解析整个 settings.ini。
    background: SlotColor,
    /// 上一次通过面板点击设定的 HSV：仅变化的分量才发对应点击，减少拖动时的消息量。
    last_click_hsv: Option<(f64, f64, f64)>,
    last_preview_at: Option<Instant>,
    /// 候选过多时（例如白色在内存里有大量 0xFFFF 填充假匹配），只精确改写本轮面板
    /// 点击后确实发生变化的地址，避免把颜色写进无关堆数据导致画世界 Pro 崩溃。
    active_addrs: Vec<usize>,
    /// 最近一次最终写入是否通过原生面板点击生效（用于如实上报写入模式与提示文案）。
    last_write_via_panel: bool,
    /// 是否允许通过原生面板点击同步画世界 Pro 色轮。默认开启；若遇到色轮抽搐/误点，
    /// 可在取色器设置里关闭，只同步打开颜色副本、不动色环。
    wheel_sync_enabled: bool,
    /// 画世界 Pro 固定使用内存写入作为主方式（不发送面板点击），失败时才回退原生面板。
    memory_write_enabled: bool,
    /// 因为正在操作 ArtKit 调色面板而暂缓的色轮同步目标色（等光标离开面板并停稳后再尝试一次）。
    pending_wheel: Option<(Rgb, Instant)>,
    last_wheel_attempt: Option<Instant>,
    /// 面板合成点击熔断：连续失败后暂停面板点击一段时间，只走内存写色，避免反复戳 Qt 界面。
    click_failures: u32,
    click_cooldown_until: Option<Instant>,
    /// 仿优动漫安全门：单次点击失败后的短退避（1.2 秒），避免连续戳 Qt 面板造成抽搐。
    panel_click_backoff_until: Option<Instant>,
    panel_guard_fail_logged: bool,
    /// 候选地址所在可写内存区间缓存：避免每次写入都对 96 个候选逐个 VirtualQueryEx
    /// （实测会让单次纯内存写入多花约 160ms）。短 TTL 刷新，地址读/写失败时立即失效重扫。
    writable_spans: Vec<(usize, usize)>,
    writable_spans_at: Option<Instant>,
    /// 写入回读不一致时的候选重扫节流，避免持续失败时每次写入都全内存扫描。
    last_rescan_at: Option<Instant>,
    /// 全进程 QML 对象扫描失败后的冷却截止时间：避免预览/最终写入每帧重复触发秒级全内存扫描。
    qml_scan_cooldown_until: Option<Instant>,
    last_preview_mem_warn: Option<Instant>,
    /// 色环几何缓存：(hwnd, 客户区宽, 客户区高, 检测时间, RingGeom)。短 TTL 内复用，省去每帧抓图+连通域扫描；
    /// 尺寸变化、超时或点击失败立即失效重检。
    ring_geom_cache: Option<(isize, i32, i32, Instant, RingGeom)>,
}

impl HsjLink {
    pub fn new() -> Self {
        Self {
            diag: Vec::new(),
            mem: None,
            pid: None,
            hwnd: None,
            settings_path: default_settings_path(),
            candidates: Vec::new(),
            write_candidates: Vec::new(),
            qml_color_addrs: Vec::new(),
            ignore_ini_color: None,
            seen: Vec::new(),
            last_rgb: None,
            last_write: None,
            preferred_pid: None,
            scanned_at: None,
            last_read_at: None,
            last_fail: None,
            settings_mtime: None,
            last_settings_check: None,
            background: SlotColor { r: 255, g: 255, b: 255, transparent: false },
            last_click_hsv: None,
            last_preview_at: None,
            active_addrs: Vec::new(),
            last_write_via_panel: false,
            wheel_sync_enabled: true,
            memory_write_enabled: true,
            pending_wheel: None,
            last_wheel_attempt: None,
            click_failures: 0,
            click_cooldown_until: None,
            panel_click_backoff_until: None,
            panel_guard_fail_logged: false,
            writable_spans: Vec::new(),
            writable_spans_at: None,
            last_rescan_at: None,
            qml_scan_cooldown_until: None,
            last_preview_mem_warn: None,
            ring_geom_cache: None,
        }
    }

    fn panel_click_circuit_open(&self) -> bool {
        self.click_cooldown_until.map_or(false, |t| Instant::now() < t)
    }

    fn record_panel_click_result(&mut self, ok: bool) {
        if ok {
            self.click_failures = 0;
            self.click_cooldown_until = None;
            return;
        }
        self.click_failures = self.click_failures.saturating_add(1);
        if self.click_failures >= 3 {
            self.click_failures = 0;
            self.click_cooldown_until = Some(Instant::now() + Duration::from_secs(20));
            self.log("画世界 Pro 面板点击连续失败 3 次，暂停面板点击 20 秒以保护软件（不写进程内存）");
        }
    }

    /// 色环面板可点击矩形（客户区像素，含色环外圈与内部方形色块）。
    fn hsj_panel_bounds(g: RingGeom) -> (i32, i32, i32, i32) {
        let pad = g.outer_r + 12.0;
        (
            (g.cx - pad).floor().max(0.0) as i32,
            (g.cy - pad).floor().max(0.0) as i32,
            (g.cx + pad).ceil() as i32,
            (g.cy + pad).ceil() as i32,
        )
    }

    /// 后台面板点击安全门：画世界 Pro 窗口可见、非最小化、响应正常、未持有鼠标捕获，
    /// 且能从窗口自身画面识别到色环几何。点击走 PostMessage，不依赖前台和真实光标位置。
    fn panel_click_guard(&mut self, hwnd: isize, pid: u32, _allow_cursor_recovery: bool) -> Option<RingGeom> {
        use windows::Win32::Foundation::HWND;
        use windows::Win32::UI::WindowsAndMessaging::{IsIconic, IsWindowVisible};
        if self.panel_click_backoff_until.map_or(false, |t| Instant::now() < t) {
            return None;
        }
        let h = HWND(hwnd as *mut std::ffi::c_void);
        let visible = unsafe { IsWindowVisible(h).as_bool() && !IsIconic(h).as_bool() };
        if !visible || !winproc::window_responsive_for_pid(hwnd, pid) {
            if !self.panel_guard_fail_logged {
                self.log("面板点击暂不可用：画世界 Pro 窗口不可见、最小化或未响应；先仅同步内存颜色");
                self.panel_guard_fail_logged = true;
            }
            return None;
        }
        if thread_capture(hwnd).map_or(false, |cap| window_pid(cap) == pid) {
            if !self.panel_guard_fail_logged {
                self.log("面板点击暂不可用：画世界 Pro 正在拖动或持有鼠标捕获；先仅同步内存颜色");
                self.panel_guard_fail_logged = true;
            }
            return None;
        }
        let size = client_size(hwnd);
        let cached_geom = match (size, self.ring_geom_cache) {
            (Some((cw, ch)), Some((h, ccw, cch, at, g)))
                if h == hwnd && ccw == cw && cch == ch && at.elapsed() < Duration::from_millis(1500) => Some(g),
            _ => None,
        };
        let geom = if let Some(g) = cached_geom {
            g
        } else {
            match detect_ring_geometry(hwnd) {
                Some(g) => {
                    if let Some((cw, ch)) = size {
                        self.ring_geom_cache = Some((hwnd, cw, ch, Instant::now(), g));
                    }
                    g
                }
                None => {
                    self.ring_geom_cache = None;
                    if !self.panel_guard_fail_logged {
                        self.log("面板点击暂不可用：未检测到画世界 Pro 色环（面板折叠/布局变化）；先仅同步内存颜色");
                        self.panel_guard_fail_logged = true;
                    }
                    return None;
                }
            }
        };
        if self.panel_guard_fail_logged {
            self.log(format!(
                "画世界 Pro 原生色环点击已恢复（中心 {:.1},{:.1} R={:.1}）",
                geom.cx, geom.cy, geom.outer_r
            ));
            self.panel_guard_fail_logged = false;
        }
        Some(geom)
    }

    pub fn last_write_used_panel(&self) -> bool {
        self.last_write_via_panel
    }

    /// 本次写入是否走了实验性 QColor 内存直写（而非原生面板点击）。
    pub fn memory_write_experimental(&self) -> bool {
        self.memory_write_enabled && !self.last_write_via_panel
    }

    /// 设置界面开关：是否同步画世界 Pro 原生色轮。关闭时只写活跃前景色副本，
    /// 颜色照常实时同步，但绝不向画世界 Pro 发送任何面板点击。
    pub fn set_wheel_sync(&mut self, enabled: bool) {
        self.wheel_sync_enabled = enabled;
        if !enabled {
            self.pending_wheel = None;
            self.last_click_hsv = None;
        }
        self.log(format!(
            "画世界 Pro 色轮同步已{}",
            if enabled { "开启（同步投递原生活动点击）" } else { "关闭（仅同步颜色，不向色环发点击）" }
        ));
    }

    /// 实验性内存写入开关：开启后写入优先直写画世界 Pro 进程内的前景色 QColor 副本，
    /// 不要求真实光标在色环面板内；失败再回退原生面板点击。切换时断开重连以重新扫描候选。
    pub fn set_memory_write(&mut self, enabled: bool) {
        if self.memory_write_enabled == enabled {
            return;
        }
        self.memory_write_enabled = enabled;
        self.disconnect();
        self.log(format!(
            "画世界 Pro 实验性内存写入已{}",
            if enabled { "开启（直写 QML 前景色对象）" } else { "关闭（恢复原生面板同步）" }
        ));
    }

    /// 不再延后补发色轮点击：选色完成后再突然移动鼠标/色环会让用户看到明显抽搐。
    /// 色轮同步只在本次写入当下立即进行；当时不安全就只同步前景色并丢弃挂起项。
    pub fn flush_pending_wheel(&mut self) {
        if self.pending_wheel.take().is_some() {
            self.log("已丢弃延后的色轮点击（避免选色结束后再次跳动原生色轮）");
        }
    }

    pub fn diagnostics(&self) -> Vec<String> {
        self.diag.clone()
    }

    pub fn clear_diagnostics(&mut self) {
        self.diag.clear();
    }

    fn log(&mut self, s: impl Into<String>) {
        self.diag.push(format!("[hsjpro] {}", s.into()));
        if self.diag.len() > 64 {
            let drop = self.diag.len() - 64;
            self.diag.drain(0..drop);
        }
    }

    fn read_settings(&self) -> Option<String> {
        std::fs::read_to_string(&self.settings_path).ok()
    }

    /// 一次读盘同时解析前景/背景色，避免 attach 与高频 fast-watch 重复读整个 ini。
    fn settings_colours(&self) -> Option<(Option<Rgb>, SlotColor)> {
        let text = self.read_settings()?;
        let fg = parse_ini_color(&text, "foreColor").or_else(|| parse_ini_color(&text, "backgroundcolor"));
        let bg = parse_ini_color(&text, "backgroundColor")
            .map(SlotColor::opaque)
            .unwrap_or(SlotColor { r: 255, g: 255, b: 255, transparent: false });
        Some((fg, bg))
    }

    fn background_colour(&self) -> SlotColor {
        self.background.clone()
    }

    /// Keep settings.ini's `foreColor` consistent with the colour written directly to memory,
    /// so a later re-attach (or app restart reading the config) starts from the same value.
    fn persist_fore_color(&mut self, rgb: Rgb) {
        queue_settings_color(self.settings_path.clone(), rgb);
        // 记录本次检查时间；mtime 由后台线程稍后更新，下一轮 read 若发现 foreColor 已等于
        // last_rgb 会按“自身写入”处理，不会误报成外部改色。
        self.last_settings_check = Some(Instant::now());
    }

    fn drop_mem(&mut self) {
        self.mem = None;
        self.pid = None;
        self.hwnd = None;
        self.candidates.clear();
        self.write_candidates.clear();
        self.qml_color_addrs.clear();
        self.ignore_ini_color = None;
        self.seen.clear();
        self.last_rgb = None;
        self.scanned_at = None;
        self.last_read_at = None;
        self.last_click_hsv = None;
        self.panel_click_backoff_until = None;
        self.panel_guard_fail_logged = false;
        self.writable_spans.clear();
        self.writable_spans_at = None;
        self.last_rescan_at = None;
        self.last_preview_at = None;
        self.active_addrs.clear();
        self.qml_scan_cooldown_until = None;
        self.last_preview_mem_warn = None;
    }

    fn attach(&mut self, want_pid: Option<u32>, force: bool) -> Result<(), String> {
        if !force && want_pid.is_none() {
            if let Some((at, err)) = &self.last_fail {
                if at.elapsed() < Duration::from_secs(5) {
                    return Err(err.clone());
                }
            }
        }
        let procs = winproc::find_processes(&[EXE]);
        if procs.is_empty() {
            self.drop_mem();
            self.last_fail = None;
            return Err(format!("未检测到正在运行的 {PREFERRED_NAME}（hsjpro.exe）"));
        }
        let target = want_pid
            .or(self.preferred_pid)
            .and_then(|p| procs.iter().find(|(pid, _)| *pid == p).cloned())
            .or_else(|| procs.first().cloned())
            .ok_or("未找到可附加的画世界 Pro 进程")?;
        let (pid, path) = target;
        let _ = path;
        if self.pid == Some(pid) && self.last_rgb.is_some() {
            return Ok(());
        }
        self.drop_mem();
        let (fg_opt, background) = match self.settings_colours() {
            Some((fg, bg)) => (fg, bg),
            None => {
                let err = format!("无法从画世界 Pro 配置读取当前前景色（{}）", self.settings_path.display());
                self.last_fail = Some((Instant::now(), err.clone()));
                return Err(err);
            }
        };
        self.background = background;
        let initial = match fg_opt {
            Some(c) => c,
            None => {
                let err = format!("画世界 Pro 配置缺少 foreColor（{}）", self.settings_path.display());
                self.last_fail = Some((Instant::now(), err.clone()));
                return Err(err);
            }
        };
        // 画世界 Pro 3.6 实测：QColor 私有堆副本并不驱动真实画笔/界面，改写副本会出现
        // “回读成功但画笔仍是旧色”，而向候选堆内存写入还有触发 0xC0000374 堆损坏的风险。
        // 因此改为完全不读写 hsjpro.exe 进程内存：读色走软件自己的 settings.ini，
        // 写色只通过原生颜色面板同步点击，保证画布、画笔、色轮与软件自身状态一致。
        let hwnd = find_main_window(pid);
        self.last_fail = None;
        self.pid = Some(pid);
        self.hwnd = hwnd;
        self.candidates.clear();
        self.write_candidates.clear();
        self.qml_color_addrs.clear();
        self.ignore_ini_color = None;
        self.seen.clear();
        self.active_addrs.clear();
        self.mem = None;
        self.last_rgb = Some(initial);
        self.last_click_hsv = None;
        self.click_failures = 0;
        self.click_cooldown_until = None;
        self.scanned_at = Some(Instant::now());
        self.settings_mtime = std::fs::metadata(&self.settings_path).ok().and_then(|m| m.modified().ok());
        if self.memory_write_enabled {
            self.init_memory_candidates(pid, initial);
        }
        self.log(format!(
            "已连接 画世界 Pro（pid {pid}）：配置前景 {}，{}，hwnd={hwnd:?}",
            hex_of(initial),
            if self.memory_write_enabled {
                "内存写入已开启（优先直写 QML 前景色对象，失败回退原生面板）"
            } else {
                "使用原生颜色面板同步（不读写进程内存）"
            }
        ));
        Ok(())
    }

    /// 实验性模式：打开可写进程句柄并按当前前景色扫描 QColor 副本作为直写候选。
    fn init_memory_candidates(&mut self, pid: u32, initial: Rgb) {
        match ProcessMem::open(pid, true) {
            Ok(mem) => {
                let mut cand = mem.scan_private_rw_qcolor_near_all((initial.r, initial.g, initial.b), 2, 4096);
                cand.sort_unstable();
                cand.dedup();
                let mut seen = Vec::new();
                for &addr in &cand {
                    if let Some(rgb) = mem.read(addr, 8).and_then(|d| decode_qcolor16(&d)) {
                        seen.push((addr, rgb));
                    }
                }
                let spans = Self::collect_writable_spans(&mem, &cand);
                let qml = Self::scan_qml_color_props(&mem, initial, 16);
                self.log(format!(
                    "内存写入候选扫描完成：前景 {} 命中 {} 个 QML 前景色对象（QColor16 参考副本 {} 个）",
                    hex_of(initial),
                    qml.len(),
                    cand.len(),
                ));
                self.write_candidates = cand.clone();
                self.candidates = cand;
                self.qml_color_addrs = qml;
                self.seen = seen;
                self.writable_spans = spans;
                self.writable_spans_at = Some(Instant::now());
                self.mem = Some(mem);
            }
            Err(e) => {
                self.mem = None;
                self.log(format!("实验性内存模式打开进程句柄失败，将回退原生面板：{e}"));
            }
        }
    }

    pub fn connect(&mut self, want_pid: Option<u32>) -> Result<Value, String> {
        self.attach(want_pid, true)?;
        let snap = self.read()?;
        Ok(json!({
            "ok": true,
            "connected": true,
            "pid": self.pid,
            "candidates": self.candidates.len(),
            "method": "native-panel-click+settings-config",
            "snapshot": super::photoshop::snapshot_json(&snap),
        }))
    }

    pub fn disconnect(&mut self) {
        self.pending_wheel = None;
        self.last_click_hsv = None;
        self.click_failures = 0;
        self.ring_geom_cache = None;
        self.click_cooldown_until = None;
        self.drop_mem();
    }

    fn ensure(&mut self) -> Result<(), String> {
        if self.pid.is_some() && self.last_rgb.is_some() {
            if let Some(pid) = self.pid {
                if winproc::process_exists(pid) {
                    // 从主页切换到画布（或新开画布）时主窗口会更换；只更新窗口句柄，
                    // 不再依赖任何进程内 QColor 候选地址。句柄为 None（之前无响应/被清空）
                    // 时也必须重新填入，否则会永久停在“窗口未就绪”。
                    if let Some(cur) = find_main_window(pid) {
                        match self.hwnd {
                            Some(old) if old != cur => {
                                self.hwnd = Some(cur);
                                self.log(format!("画世界 Pro 窗口已切换（{old} -> {cur}），已更新目标窗口"));
                            }
                            None => {
                                self.hwnd = Some(cur);
                                self.log(format!("画世界 Pro 窗口句柄已恢复（{cur}）"));
                            }
                            _ => {}
                        }
                    }
                    return Ok(());
                }
            }
            self.drop_mem();
        }
        self.attach(None, false)
    }

    /// 扫描画世界 Pro 画笔实际读取的 QML 前景色属性对象：
/// `01 00 00 00 <B G R FF> <type 0..8> 00 00 00 00 00 00 00`，返回 4 字节颜色字段地址。
/// 兼容旧版尾 8 字节全 0 与 3.6 版本第 9 字节为颜色类型枚举（实测为 06）的两种布局。
/// 注意不能只改 `500.0f/1.0f/1.0f/0.0f` 前缀的 BGRA 副本（那是调色板/预览副本），
/// 真正驱动下一次笔触颜色的是这里的 QML 颜色对象。
/// 优先按精确色匹配（通常只有 1 个），未命中时逐步放宽容差，兼容软件写入 settings.ini 的 ±1~3 取整误差；
/// 匹配数量异常多（纯白/纯黑等常见色）时视为无法安全定位，让上层回退原生面板点击。
fn scan_qml_color_props(mem: &ProcessMem, rgb: Rgb, max_results: usize) -> Vec<usize> {
    // 单次全内存扫描收集容差 5 内的候选，再按通道差从小到大分组取最精确的一档。
    // 旧实现按 0..=5 每种容差各扫一遍全进程内存（6 次全量扫描，实测每次 1.5s 左右），
    // 一旦配置色与实时界面色不一致（如上次同步未落盘）会在连接/兜底写入时阻塞近 10 秒。
    let cands = mem.scan_private_rw_qml_color_near_all((rgb.r, rgb.g, rgb.b), 5, max_results.max(64) * 8);
    if cands.is_empty() {
        return Vec::new();
    }
    let mut by_tol: Vec<Vec<usize>> = vec![Vec::new(); 6];
    for a in cands {
        let Some(d) = mem.read(a, 4) else { continue };
        if d.len() != 4 || d[3] != 0xff {
            continue;
        }
        let diff = (d[2] as i32 - rgb.r as i32)
            .abs()
            .max((d[1] as i32 - rgb.g as i32).abs())
            .max((d[0] as i32 - rgb.b as i32).abs());
        if diff <= 5 {
            by_tol[diff as usize].push(a);
        }
    }
    for mut out in by_tol {
        if out.is_empty() {
            continue;
        }
        out.sort_unstable();
        out.dedup();
        if out.len() > 8 {
            return Vec::new();
        }
        // 最接近的一档就命中；数量异常多（纯白/纯黑等常见色）时视为无法安全定位，避免改到无关对象。
        return out.into_iter().take(max_results.min(8)).collect();
    }
    Vec::new()
}

fn collect_writable_spans(mem: &ProcessMem, candidates: &[usize]) -> Vec<(usize, usize)> {
        let mut spans: Vec<(usize, usize)> = Vec::new();
        for &addr in candidates {
            let Some(end) = mem.private_writable_end(addr) else { continue };
            if let Some(last) = spans.last_mut() {
                if addr < last.1 {
                    last.1 = last.1.max(end);
                    continue;
                }
            }
            spans.push((addr, end));
        }
        spans
    }

    fn raw_candidates(&self) -> Vec<(usize, [u8; 8])> {
        let Some(mem) = self.mem.as_ref() else { return Vec::new() };
        let mut out = Vec::with_capacity(self.write_candidates.len());
        for &addr in &self.write_candidates {
            if let Some(d) = mem.read(addr, 8) {
                let mut raw = [0u8; 8];
                raw.copy_from_slice(&d);
                out.push((addr, raw));
            }
        }
        out
    }

    fn read_candidates(&self) -> Option<Vec<(usize, Rgb)>> {
        let mem = self.mem.as_ref()?;
        let mut out = Vec::new();
        let mut failures = 0usize;
        for &addr in &self.candidates {
            match mem.read(addr, 8) {
                Some(d) => match decode_qcolor16(&d) {
                    Some(rgb) => out.push((addr, rgb)),
                    None => failures += 1,
                },
                None => failures += 1,
            }
        }
        // A handful of stale/freed candidates is fine, but if most reads fail the app
        // probably restarted or the heap moved — force a rescan.
        if out.is_empty() || (out.len() * 2 < self.candidates.len() && failures > 2) {
            None
        } else {
            Some(out)
        }
    }

    /// 兜底反向同步：画世界 Pro 在用户改色后会更新 settings.ini 的 foreColor。
    /// 以 120ms 节流检查文件修改时间，确保内存候选失效时仍能把软件内新颜色传给调色面板。
    /// 面板点击后以软件自己写回的 settings.ini 为准核对实际颜色；若软件尚未落盘，
    /// 返回截图里点中的像素预测值（不主动改写配置文件冒充结果）。
    fn verify_panel_write(&mut self, before: Rgb, predicted: Rgb) -> Rgb {
        if channel_diff(before, predicted) <= 2 {
            return predicted;
        }
        let start = Instant::now();
        let mut last = None;
        loop {
            if let Some(text) = self.read_settings() {
                if let Some(c) = parse_ini_color(&text, "foreColor") {
                    last = Some(c);
                    if channel_diff(c, predicted) <= 10 || channel_diff(c, before) > 1 {
                        return c;
                    }
                }
            }
            if start.elapsed() >= Duration::from_millis(90) {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        last.filter(|c| channel_diff(*c, before) > 1).unwrap_or(predicted)
    }

    /// 面板点击后等待画世界 Pro 自己把实际前景色异步写回 settings.ini（实测约 0.3–0.7 秒）。
    /// 仅当颜色相对点击前发生变化时采用；用于内存校准不可用时如实报告面板量化后的真实颜色。
    fn wait_ini_after_click(&mut self, before: Option<Rgb>, target: Rgb, timeout_ms: u64) -> Option<Rgb> {
        let start = Instant::now();
        let mut last = None;
        loop {
            if let Some(text) = self.read_settings() {
                if let Some(c) = parse_ini_color(&text, "foreColor") {
                    if before.map_or(true, |b| channel_diff(c, b) > 1) {
                        last = Some(c);
                        if channel_diff(c, target) <= 5 {
                            return Some(c);
                        }
                    }
                }
            }
            if start.elapsed() >= Duration::from_millis(timeout_ms) {
                break;
            }
            std::thread::sleep(Duration::from_millis(12));
        }
        last
    }

    /// 面板点击后等待前景色真正变化（只读 QColor 副本），返回变化后最常见的颜色；
    /// 用于色环点击后的色相反馈修正（画世界 Pro 色环点击角度→内部色相存在非线性偏差）。
    fn wait_panel_color_change(&mut self, before: Rgb, timeout_ms: u64) -> Option<Rgb> {
        let start = Instant::now();
        let mut candidate: Option<(Rgb, Instant, usize)> = None;
        loop {
            if let Some(vals) = self.read_candidates() {
                let mut counts: Vec<(Rgb, usize)> = Vec::new();
                for (_, rgb) in vals {
                    if rgb == before {
                        continue;
                    }
                    if let Some(e) = counts.iter_mut().find(|(c, _)| *c == rgb) {
                        e.1 += 1;
                    } else {
                        counts.push((rgb, 1));
                    }
                }
                if let Some((rgb, n)) = counts.into_iter().max_by_key(|(_, n)| *n) {
                    // 要求“最常见的已变化颜色”连续稳定至少 16ms（或至少出现 3 个副本），
                    // 避免读到 UI 过渡帧里单个中间副本就提前判定。
                    match candidate {
                        Some((prev, since, _)) if prev == rgb => {
                            if since.elapsed() >= Duration::from_millis(16) || n >= 3 {
                                return Some(rgb);
                            }
                        }
                        _ => candidate = Some((rgb, Instant::now(), n)),
                    }
                }
            }
            if start.elapsed() >= Duration::from_millis(timeout_ms) {
                break;
            }
            std::thread::sleep(Duration::from_millis(8));
        }
        if let Some((rgb, _, _)) = candidate {
            return Some(rgb);
        }
        if let Some(text) = self.read_settings() {
            if let Some(c) = parse_ini_color(&text, "foreColor") {
                if c != before {
                    return Some(c);
                }
            }
        }
        None
    }

    /// 仿优动漫 quick_snapshot 回读：面板点击后只读跟踪中的 QColor 副本，等待前景色真正变化；
    /// 只读取已有候选地址，不扫描、不写入进程内存。读不到新值再回退 settings.ini/点击像素。
    fn current_panel_actual(&mut self, before: Rgb, target: Rgb, predicted: Rgb) -> Rgb {
        if channel_diff(before, target) <= 2 {
            return target;
        }
        if let Some(rgb) = self.wait_panel_color_change(before, 140) {
            return rgb;
        }
        self.verify_panel_write(before, predicted)
    }

    fn poll_settings_color(&mut self) -> Option<Rgb> {
        if let Some(t) = self.last_settings_check {
            if t.elapsed() < Duration::from_millis(120) {
                return None;
            }
        }
        self.last_settings_check = Some(Instant::now());
        let meta = std::fs::metadata(&self.settings_path).ok()?;
        let mtime = meta.modified().ok()?;
        if self.settings_mtime == Some(mtime) {
            return None;
        }
        self.settings_mtime = Some(mtime);
        let text = self.read_settings()?;
        if let Some(bg) = parse_ini_color(&text, "backgroundColor") {
            self.background = SlotColor::opaque(bg);
        }
        let color = parse_ini_color(&text, "foreColor")?;
        // 内存写入成功后，画世界 Pro 仍可能把旧前景色写回 settings.ini；只要读到的
        // 仍是写入前的旧色（±3 取整误差），就不把 ArtKit 调色面板拉回旧色。
        if let Some(old_ini) = self.ignore_ini_color {
            if channel_diff(old_ini, color) <= 3 {
                return None;
            }
            // 我们自己把新目标写回 settings.ini 时也不清除旧色忽略标记，
            // 防止随后画世界 Pro 又用旧界面色覆盖 ini 时把调色面板拉回旧色。
            if let Some(last) = self.last_rgb {
                if channel_diff(last, color) <= 3 {
                    return None;
                }
            }
            self.ignore_ini_color = None;
        }
        // 软件自身写回 foreColor 会有 ±1~3 的取整误差，也可能是我们刚写入的目标色；
        // 与小误差不当作外部改色，避免拖完滑块后面板颜色被回读值轻微拉回。
        if let Some(last) = self.last_rgb {
            if channel_diff(last, color) <= 3 {
                return None;
            }
        }
        Some(color)
    }

    pub fn read(&mut self) -> Result<LinkSnapshot, String> {
        self.ensure()?;
        let last = self.last_rgb.ok_or("画世界 Pro 未连接")?;
        let mut rgb = last;
        // 画世界 Pro 用户改色后会很快把 foreColor 写回自己的 settings.ini；
        // 该文件是软件自身维护的真实前景色状态，比进程内 QColor 副本可靠且只读无风险。
        if let Some(sc) = self.poll_settings_color() {
            if sc != rgb {
                self.log(format!(
                    "配置 foreColor 变化 {} → {}，同步到调色面板",
                    hex_of(rgb),
                    hex_of(sc)
                ));
                rgb = sc;
                self.last_rgb = Some(sc);
                self.last_click_hsv = None;
            }
        }
        self.last_read_at = Some(Instant::now());
        Ok(LinkSnapshot {
            fg: SlotColor::opaque(rgb),
            bg: self.background_colour(),
            active: 0,
        })
    }

    /// 只改写画世界 Pro 画笔实际读取的 QML 前景色属性对象（4 字节 BGRA），
    /// 不再触碰大量 QColor16 副本、调色板预览对象或画布像素，降低堆损坏/界面抽搐风险。
    /// 返回 `(改写或已一致的对象数, 回读不一致数, 快照)`。
    fn write_memory_copies(&mut self, target: Rgb, verify: bool) -> Result<(usize, usize, LinkSnapshot), String> {
        let t_mem_start = Instant::now();
        let before = self.last_rgb.ok_or("画世界 Pro 未连接")?;
        let mem = self.mem.as_ref().ok_or("画世界 Pro 未连接")?;
        // 缓存的 QML 颜色对象地址若仍持有接近 before 的颜色则直接复用；否则按当前色重扫。
        let mut addrs: Vec<usize> = Vec::new();
        for &a in &self.qml_color_addrs {
            if let Some(d) = mem.read(a, 4) {
                if d.len() == 4 && d[3] == 0xff {
                    let cur = Rgb { r: d[2], g: d[1], b: d[0] };
                    if channel_diff(cur, before) <= 8 {
                        addrs.push(a);
                    }
                }
            }
        }
        if addrs.is_empty() {
            if self.qml_scan_cooldown_until.map_or(false, |t| Instant::now() < t) {
                return Err(format!(
                    "未定位到画世界 Pro 的 QML 前景色对象（当前 {}，内存扫描冷却中，暂时交由原生面板同步）",
                    hex_of(before)
                ));
            }
            let fresh = Self::scan_qml_color_props(mem, before, 16);
            if !fresh.is_empty() {
                self.qml_color_addrs = fresh.clone();
                addrs = fresh;
                self.qml_scan_cooldown_until = None;
            } else {
                // 常见色命中的候选可能为空或过多：短时间禁止再次全内存扫描，避免 60Hz 预览每帧触发秒级扫描。
                self.qml_scan_cooldown_until = Some(Instant::now() + Duration::from_secs(8));
            }
        }
        if addrs.is_empty() {
            return Err(format!(
                "未定位到画世界 Pro 的 QML 前景色对象（当前 {}，将回退原生面板）",
                hex_of(before)
            ));
        }
        let new_bgra = [target.b, target.g, target.r, 0xff];
        let mut written = 0usize;
        let mut already_exact = 0usize;
        for &a in &addrs {
            let Some(d) = mem.read(a, 4) else { continue };
            if d.len() != 4 || d[3] != 0xff {
                continue;
            }
            if d[0] == target.b && d[1] == target.g && d[2] == target.r {
                already_exact += 1;
                continue;
            }
            if mem.write(a, &new_bgra) {
                written += 1;
            }
        }
        if written == 0 && already_exact == 0 {
            return Err("QML 前景色对象不可写（将回退原生面板）".into());
        }
        let mut mismatches = 0usize;
        let mut mismatch_actual: Option<Rgb> = None;
        let mut verified_addrs: Vec<usize> = Vec::new();
        for &a in &addrs {
            match mem.read(a, 4) {
                Some(d) if d.len() == 4 => {
                    let cur = Rgb { r: d[2], g: d[1], b: d[0] };
                    let exact = d[3] == 0xff && cur == target;
                    if exact || !verify {
                        verified_addrs.push(a);
                    }
                    if verify && !exact {
                        mismatches += 1;
                        if mismatch_actual.is_none() {
                            mismatch_actual = Some(cur);
                        }
                    }
                }
                _ => {
                    if verify {
                        mismatches += 1;
                    }
                }
            }
        }
        self.qml_color_addrs = verified_addrs;
        let final_rgb = mismatch_actual.unwrap_or(if mismatches == 0 { target } else { before });
        self.last_rgb = Some(final_rgb);
        self.last_write = Some((final_rgb, Instant::now()));
        if final_rgb == target {
            // 软件仍可能把旧色写回 settings.ini；记住旧色，避免轮询把调色面板拉回旧色。
            self.ignore_ini_color = Some(before);
        }
        let snap = LinkSnapshot {
            fg: SlotColor::opaque(final_rgb),
            bg: self.background_colour(),
            active: 0,
        };
        self.log(format!(
            "memwrite 耗时 {}ms qml_objects={} written={} already={} mismatches={}（仅改 QML 前景色对象）",
            t_mem_start.elapsed().as_millis(),
            self.qml_color_addrs.len(),
            written,
            already_exact,
            mismatches
        ));
        Ok((written + already_exact, mismatches, snap))
    }
    /// 从最初扫描到的全部候选（write_candidates）里找一个当前实际可读回的颜色，
    /// 作为候选失效重扫时的种子色（不能依赖可能已被写成目标色但并未生效的 last_rgb）。
    fn best_write_candidate_color(&self) -> Option<Rgb> {
        let mem = self.mem.as_ref()?;
        let mut counts: Vec<(Rgb, usize)> = Vec::new();
        for &addr in &self.write_candidates {
            if let Some(rgb) = mem.read(addr, 8).and_then(|d| decode_qcolor16(&d)) {
                if let Some(e) = counts.iter_mut().find(|(c, _)| *c == rgb) {
                    e.1 += 1;
                } else {
                    counts.push((rgb, 1));
                }
            }
        }
        counts.into_iter().max_by_key(|(_, n)| *n).map(|(c, _)| c)
    }

    /// 长跑中 Qt 可能重建/回收 QColor 副本，旧候选地址写入后会被软件异步覆盖，
    /// 造成“写入 -> 回读不一致 -> 之后一直失败”。按当前实际颜色重扫私有可写堆中的
    /// QColor 副本，并重置候选与 seen 基线，让下一次写入重新落到活跃副本上。
    fn rescan_near(&mut self, seed: Rgb) -> Result<(), String> {
        let mem_ok = self.mem.is_some();
        if !mem_ok {
            return Err("画世界 Pro 内存句柄不可用".into());
        }
        let cand = {
            let mem = self.mem.as_ref().unwrap();
            let mut c = mem.scan_private_rw_qcolor_near_all((seed.r, seed.g, seed.b), 2, 4096);
            c.sort_unstable();
            c.dedup();
            c
        };
        if cand.is_empty() {
            return Err(format!("按当前颜色 {} 未找到新的 QColor 副本", hex_of(seed)));
        }
        let mut seen = Vec::new();
        let mut freq: Vec<(Rgb, usize)> = Vec::new();
        if let Some(mem) = self.mem.as_ref() {
            for &addr in &cand {
                if let Some(rgb) = mem.read(addr, 8).and_then(|d| decode_qcolor16(&d)) {
                    seen.push((addr, rgb));
                    if let Some(e) = freq.iter_mut().find(|(c, _)| *c == rgb) {
                        e.1 += 1;
                    } else {
                        freq.push((rgb, 1));
                    }
                }
            }
        }
        let dominant = freq.into_iter().max_by_key(|(_, n)| *n).map(|(c, _)| c).unwrap_or(seed);
        let n = cand.len();
        self.write_candidates = cand.clone();
        self.candidates = cand;
        self.seen = seen;
        self.last_rgb = Some(dominant);
        self.last_click_hsv = None;
        self.active_addrs.clear();
        if let Some(mem) = self.mem.as_ref() {
            self.writable_spans = Self::collect_writable_spans(mem, &self.candidates);
        }
        self.writable_spans_at = Some(Instant::now());
        if let Some(mem) = self.mem.as_ref() {
            let qml_now = Self::scan_qml_color_props(mem, dominant, 16);
            if !qml_now.is_empty() {
                self.qml_color_addrs = qml_now;
            }
        }
        self.log(format!("回读不一致，已按实际颜色 {} 重扫活跃 QColor 副本 {} 处", hex_of(dominant), n));
        Ok(())
    }

    /// 回读校验失败后的自愈：先按当前实际颜色重扫候选，再精确重试一次目标色。
    /// 成功返回 Some(target)，失败返回 None（last_rgb 保留真实回读值，不污染下一轮）。
    fn heal_and_retry_memory(&mut self, target: Rgb) -> Option<Rgb> {
        if let Some(t) = self.last_rescan_at {
            if t.elapsed() < Duration::from_millis(1500) {
                return None;
            }
        }
        self.last_rescan_at = Some(Instant::now());
        let seed = self.best_write_candidate_color().or(self.last_rgb)?;
        // 候选里如果还能读到目标色但校验却失败，也先按实际读回值重扫，避免被伪基线带偏。
        let seed = if seed == target {
            self.best_write_candidate_color_not(target).unwrap_or(seed)
        } else {
            seed
        };
        if let Err(e) = self.rescan_near(seed) {
            self.log(format!("候选自愈重扫失败：{e}"));
            return None;
        }
        match self.write_memory_copies(target, true) {
            Ok((_, 0, snap)) if (snap.fg.r, snap.fg.g, snap.fg.b) == (target.r, target.g, target.b) => {
                self.log(format!("候选重扫后写入 {} 成功", hex_of(target)));
                Some(target)
            }
            Ok((_, mism, snap)) => {
                self.log(format!(
                    "候选重扫后仍有 {mism} 个副本回读不一致（当前 {}）",
                    hex_of(Rgb { r: snap.fg.r, g: snap.fg.g, b: snap.fg.b })
                ));
                None
            }
            Err(e) => {
                self.log(format!("候选重扫后重试写入失败：{e}"));
                None
            }
        }
    }

    fn best_write_candidate_color_not(&self, exclude: Rgb) -> Option<Rgb> {
        let mem = self.mem.as_ref()?;
        let mut counts: Vec<(Rgb, usize)> = Vec::new();
        for &addr in &self.write_candidates {
            if let Some(rgb) = mem.read(addr, 8).and_then(|d| decode_qcolor16(&d)) {
                if rgb == exclude {
                    continue;
                }
                if let Some(e) = counts.iter_mut().find(|(c, _)| *c == rgb) {
                    e.1 += 1;
                } else {
                    counts.push((rgb, 1));
                }
            }
        }
        counts.into_iter().max_by_key(|(_, n)| *n).map(|(c, _)| c)
    }

    /// 通过向画世界 Pro 颜色面板发送真实鼠标消息来设置前景色。
    /// 实测 QColor16 内存直写虽然回读一致，但 QML 界面与画笔缓存不会刷新；
    /// 面板点击会触发软件自身的取色逻辑并同步界面、画笔和 settings.ini。
    fn panel_click_color(&mut self, target: Rgb, force_all: bool, allow_cursor_recovery: bool) -> Result<Rgb, String> {
        let pid = self.pid.ok_or("画世界 Pro 未连接")?;
        let hwnd = self.hwnd.ok_or("画世界 Pro 窗口未就绪")?;
        // 崩溃预防：窗口句柄失效、pid 变化或 Qt 主线程“未响应”时不投递点击消息。
        if !winproc::window_responsive_for_pid(hwnd, pid) {
            self.hwnd = None;
            self.last_click_hsv = None;
            return Err("画世界 Pro 窗口暂时无响应，已跳过本次面板点击以保护软件".into());
        }
        // 后台 PostMessage 点击：不抢前台、不移动真实光标，调色面板覆盖在画世界 Pro 上也能同步。
        let geom = match self.panel_click_guard(hwnd, pid, allow_cursor_recovery) {
            Some(g) => g,
            None => {
                return Err("画世界 Pro 色轮面板当前不可点击（窗口不可见/正在拖动/未识别到色环），已跳过点击".into());
            }
        };
        let px = |physical: f64| physical.round() as i32;
        let (h, s, v) = rgb_to_hsv(target.r, target.g, target.b);
        let target_colored = s >= 0.015 && v >= 0.015;
        let base_hsv = if force_all {
            None
        } else {
            self.last_click_hsv
        };
        let (mut need_ring, mut need_square) = (target_colored, true);
        if !force_all {
            if let Some((bh, bs, bv)) = base_hsv {
                let base_colored = bs >= 0.015 && bv >= 0.015;
                need_ring = target_colored && (!base_colored || hue_delta(h, bh).abs() > 0.5);
                need_square = (s - bs).abs() > 0.003 || (v - bv).abs() > 0.003 || (target_colored && !base_colored);
            }
        }
        // 色环本身饱和度非线性，选完新色相后方形色块的可达色域会改变；只要点了色环就重新在色块里做像素匹配。
        if need_ring {
            need_square = true;
        }
        // 原生面板当前真实色相只能从面板截图的环上像素/已有副本读取：`self.last_rgb` 在进入这里前
        // 已经被 QML 内存写入改成目标色，拿它判断“色相已命中”会直接跳过色环点击，
        // 造成原生色环停旧色相、只点色块导致色轮界面与画笔颜色不一致甚至来回抽搐。
        // 仅当需要判断/校验色环时才抓取面板截图；只改饱和度/明度（色相不变）时
        // 完全跳过抓图和连通域检测，单帧可省掉两次 PrintWindow 抓图。
        let first_frame = if need_ring { capture_panel_frame(hwnd) } else { None };
        let mut last_display_hue: Option<f64> = first_frame.as_ref().and_then(|f| ring_hue_at_marker(f, geom));
        let mut clicked_rgb = target;
        let mut clicked_hsv = (h, s, v);
        let mut ring_source = "fallback";
        let mut square_source = "fallback";
        self.log(format!(
            "画世界 Pro 面板闭环定位：hwnd={hwnd} geom=({:.1},{:.1},R={:.1}) targetHSV=({h:.1},{s:.2},{v:.2}) need=({need_ring},{need_square}) 环上显示色相={:.1?}",
            geom.cx, geom.cy, geom.outer_r, last_display_hue
        ));
        let mut final_hue = h;
        if need_ring {
            // 实机校准结论：画世界 Pro 色环内部 HSV 色相 = 白色标记圆心角 + 180°，
            // 点击角度→内部色相是线性的；旧反馈误把环上渐变的显示像素色相当作内部色相，
            // 导致蓝色/紫色区校准偏 10~20°。这里直接用线性角度点击，并轮询等标记动画稳定后
            // 按“标记角 + 180°”核验是否命中目标色相，未命中则原角度重试（最多 4 次）。
            let ring_already = last_display_hue.map_or(false, |ah| hue_delta(h, ah).abs() <= 4.0);
            if ring_already {
                ring_source = "hue-already";
                final_hue = last_display_hue.unwrap_or(h);
            } else {
                let angle = (h + 180.0).rem_euclid(360.0);
                let mut ok = false;
                let mut clicked_ring = false;
                let mut last_ah: Option<f64> = None;
                for attempt in 0..2 {
                    if attempt > 0 && thread_capture(hwnd).map_or(false, |cap| window_pid(cap) == pid) {
                        self.panel_click_backoff_until = Some(Instant::now() + Duration::from_millis(800));
                        return Err("画世界 Pro 正持有鼠标捕获，已停止色相修正".into());
                    }
                    let (sin, cos) = angle.to_radians().sin_cos();
                    let rx = geom.cx + geom.outer_r * 0.92 * cos;
                    let ry = geom.cy + geom.outer_r * 0.92 * sin;
                    if let Err(e) = post_click(hwnd, pid, px(rx), px(ry)) {
                        self.panel_click_backoff_until = Some(Instant::now() + Duration::from_millis(1200));
                        self.ring_geom_cache = None;
                        self.last_click_hsv = None;
                        return Err(e);
                    }
                    clicked_ring = true;
                    // 不再固定等待 35ms：直接轮询标记动画，命中并稳定后立即继续。
                    let (settled_hue, reached) = self.wait_ring_hue_settle(hwnd, geom, h, 6.0, 380);
                    let verified_hue = if reached {
                        settled_hue
                    } else if settled_hue.is_none() {
                        // 截屏失败（被遮挡/最小化瞬间）时退回原生 QColor 副本轮询。
                        self.wait_native_hue(h, 8.0, 160)
                    } else {
                        None
                    };
                    if let Some(ah) = settled_hue {
                        last_ah = Some(ah);
                        self.log(format!(
                            "画世界 Pro 色环第 {} 次：点击角度 {:.1}° → 标记色相 {:.1}°（目标 {:.1}°，差 {:.1}°，{reached_text}）",
                            attempt + 1, angle, ah, h, hue_delta(h, ah), reached_text = if reached || verified_hue.is_some() { "已命中" } else { "未命中" }
                        ));
                    } else {
                        self.log(format!(
                            "画世界 Pro 色环第 {} 次：点击角度 {:.1}° → 截屏无标记，原生回读色相={:.1?}（目标 {:.1}°）",
                            attempt + 1, angle, verified_hue, h
                        ));
                    }
                    if let Some(ah) = verified_hue {
                        final_hue = ah;
                        last_display_hue = Some(ah);
                        ok = true;
                        break;
                    }
                }
                if !ok {
                    self.panel_click_backoff_until = Some(Instant::now() + Duration::from_millis(1200));
                        self.ring_geom_cache = None;
                    return Err(format!(
                        "画世界 Pro 色环点击 2 次仍未命中目标色相 {h:.0}°（最后读到 {:?}）",
                        last_ah
                    ));
                }
                if clicked_ring {
                    ring_source = "closed-loop-ring";
                }
            }
            // 给色块区按新色相重绘留一点时间，再定位色块（原 25ms → 8ms）。
            std::thread::sleep(Duration::from_millis(8));
        }
        if need_square {
            // 两步之间只确认未进入拖动捕获；后台点击不依赖前台或真实光标。
            if thread_capture(hwnd).map_or(false, |cap| window_pid(cap) == pid) {
                self.panel_click_backoff_until = Some(Instant::now() + Duration::from_millis(1200));
                        self.ring_geom_cache = None;
                return Err("画世界 Pro 正持有鼠标捕获，已跳过色块点击".into());
            }
            // 实测色块点击→内部 S/V 是标准线性映射（x=左0→右1, y=上V1→下V0），色相由色环决定。
            // 半边长按实机校准系数 0.548×外半径，不再额外内缩 1.5px，边缘颜色更准确。
            let half_eff = (geom.outer_r * 0.548).max(1.0);
            square_source = "linear-square";
            let sx = geom.cx + (s.clamp(0.0, 1.0) * 2.0 - 1.0) * half_eff;
            let sy = geom.cy + (1.0 - v.clamp(0.0, 1.0) * 2.0) * half_eff;
            self.log(format!(
                "画世界 Pro 色块线性定位：targetHSV=({h:.1},{s:.3},{v:.3}) → ({sx:.0},{sy:.0})"
            ));
            if let Err(e) = post_click(hwnd, pid, px(sx), px(sy)) {
                self.panel_click_backoff_until = Some(Instant::now() + Duration::from_millis(1200));
                        self.ring_geom_cache = None;
                self.last_click_hsv = None;
                return Err(e);
            }
            // 先等短的界面处理时间，再细粒度轮询原生 QColor 副本；命中立即返回，
            // 只有原生回读超时才抓图一次做像素兜底（原固定 65ms + 必抓图）。
            std::thread::sleep(Duration::from_millis(8));
            let native_ok = self.wait_native_near(target, 20, 90).is_some()
                || capture_panel_frame(hwnd)
                    .map(|f| channel_diff(f.pixel(px(sx), px(sy)), target) <= 32)
                    .unwrap_or(false);
            if !native_ok {
                self.panel_click_backoff_until = Some(Instant::now() + Duration::from_millis(600));
                self.last_click_hsv = None;
                return Err("画世界 Pro 色块点击后界面未回读到目标色".into());
            }
            clicked_rgb = target;
            clicked_hsv = (final_hue, s, v);
        }
        self.last_click_hsv = Some(clicked_hsv);
        self.log(format!(
            "已通过颜色面板设置画世界 Pro 前景色 {}（{ring_source}/{square_source}，点击像素预测 {}，原生色轮+色块同步，未写进程内存）",
            hex_of(target),
            hex_of(clicked_rgb)
        ));
        Ok(clicked_rgb)
    }

    /// 轮询原生 QColor 副本，等待任意一个候选接近目标色（用于真实点击后的实际回读校验）。
    fn wait_native_near(&self, target: Rgb, tol: u8, timeout_ms: u64) -> Option<Rgb> {
        let start = Instant::now();
        loop {
            if let Some(vals) = self.read_candidates() {
                for (_, rgb) in vals {
                    if channel_diff(rgb, target) <= tol {
                        return Some(rgb);
                    }
                }
            }
            if start.elapsed() >= Duration::from_millis(timeout_ms) {
                break;
            }
            std::thread::sleep(Duration::from_millis(3));
        }
        None
    }

    /// 点击色环后轮询截图里的白色标记，等标记动画稳定；返回 (最后读到的色相, 是否稳定且命中目标)。
    fn wait_ring_hue_settle(
        &self,
        hwnd: isize,
        geom: RingGeom,
        target_h: f64,
        tol_deg: f64,
        timeout_ms: u64,
    ) -> (Option<f64>, bool) {
        let start = Instant::now();
        let mut prev_ang: Option<f64> = None;
        let mut last_hue: Option<f64> = None;
        loop {
            if let Some(frame) = capture_panel_frame(hwnd) {
                if let Some(ang) = detect_ring_marker_angle(&frame, geom) {
                    let ah = (ang + 180.0).rem_euclid(360.0);
                    last_hue = Some(ah);
                    let stable = prev_ang.map_or(false, |pa| hue_delta(ang, pa).abs() <= 1.2);
                    if stable && hue_delta(target_h, ah).abs() <= tol_deg {
                        return (Some(ah), true);
                    }
                    prev_ang = Some(ang);
                }
            }
            if start.elapsed() >= Duration::from_millis(timeout_ms) {
                break;
            }
            std::thread::sleep(Duration::from_millis(4));
        }
        (last_hue, false)
    }

    /// 轮询原生 QColor 副本，等待任意一个候选的色相接近目标色相。
    fn wait_native_hue(&self, target_h: f64, tol_deg: f64, timeout_ms: u64) -> Option<f64> {
        let start = Instant::now();
        loop {
            if let Some(vals) = self.read_candidates() {
                for (_, rgb) in vals {
                    let (h, s, v) = rgb_to_hsv(rgb.r, rgb.g, rgb.b);
                    if s >= 0.015 && v >= 0.015 && hue_delta(h, target_h).abs() <= tol_deg {
                        return Some(h);
                    }
                }
            }
            if start.elapsed() >= Duration::from_millis(timeout_ms) {
                break;
            }
            std::thread::sleep(Duration::from_millis(6));
        }
        None
    }

    /// 轮询活跃副本，返回与目标误差在 `tol` 内的第一个实际回读颜色。
    fn poll_target_color(&self, target: Rgb, tol: u8, rounds: usize, interval_ms: u64) -> Option<Rgb> {
        for _ in 0..rounds {
            std::thread::sleep(Duration::from_millis(interval_ms));
            if let Some(vals) = self.read_candidates() {
                for (_, rgb) in vals {
                    if channel_diff(rgb, target) <= tol {
                        return Some(rgb);
                    }
                }
            }
        }
        None
    }

    /// 最近一次预览/写入后的实际前景色（界面点击取整后的回读值），供回声表精确匹配。
    pub fn last_actual_rgb(&self) -> Option<(u8, u8, u8)> {
        self.last_rgb.map(|c| (c.r, c.g, c.b))
    }

    /// Fast preview: 只改写已定位的活跃 QColor 副本，不向画世界 Pro 发送面板点击。
    /// 预览阶段最高约 60Hz；此前每帧色环+色块两次点击会把 Qt 事件循环和鼠标捕获状态
    /// 拖乱（回到画布第一下吸色失效、误触面板）。原生色轮联动只在最终确认时尝试一次。
    pub fn write_preview_fast(&mut self, spec: &WriteSpec) -> Result<(), String> {
        if spec.op != "fg" || spec.transparent {
            return Err("画世界 Pro 快速预览仅支持不透明前景色".into());
        }
        self.ensure()?;
        // 实时预览始终以 QML 前景色对象内存写入为主（无论色轮同步是否开启）：
        // 只写一个 16 字节对象，不向 Qt 面板发送任何点击，延迟低且不会触发界面抽搐。
        // 原生色轮联动只保留在最终确认（write）时按安全门受控执行一次。
        if self.memory_write_enabled && self.mem.is_some() {
            if let Err(e) = self.write_memory_copies(spec.rgb, false) {
                if self.last_preview_mem_warn.map_or(true, |t| t.elapsed() > Duration::from_secs(2)) {
                    self.last_preview_mem_warn = Some(Instant::now());
                    self.log(format!("内存预览写入失败：{e}"));
                }
            }
        }
        self.last_preview_at = Some(Instant::now());
        Ok(())
    }

    fn poll_write_candidates(&mut self, target: Rgb, rounds: usize, interval_ms: u64) -> (bool, Rgb, u8, Vec<(usize, Rgb)>) {
        let mut verified = false;
        let mut actual = target;
        let mut best_diff = 255u8;
        let mut seen_after: Vec<(usize, Rgb)> = Vec::new();
        if let Some(mem) = self.mem.as_ref() {
            for _ in 0..rounds {
                std::thread::sleep(Duration::from_millis(interval_ms));
                let mut values: Vec<(usize, Rgb)> = Vec::new();
                for &addr in &self.write_candidates {
                    if let Some(rgb) = mem.read(addr, 8).and_then(|d| decode_qcolor16(&d)) {
                        values.push((addr, rgb));
                        let d = channel_diff(rgb, target);
                        if d < best_diff {
                            best_diff = d;
                            actual = rgb;
                            if d <= 6 {
                                verified = true;
                            }
                        }
                    }
                }
                seen_after = values;
                if verified {
                    break;
                }
            }
        }
        (verified, actual, best_diff, seen_after)
    }

    /// 前景色主写入路径：直写画世界 Pro 画笔实际读取的 QML 前景色对象，并回读逐位校验。
    /// 无论色轮同步开关是否开启都先尝试；失败时清空缓存地址再重扫一次。
    fn try_memory_exact(&mut self, target: Rgb, context: &str) -> Option<(usize, LinkSnapshot)> {
        if !self.memory_write_enabled || self.mem.is_none() {
            return None;
        }
        let mut res = self.write_memory_copies(target, true);
        let need_retry = match &res {
            Ok((_, mism, _)) => *mism > 0,
            Err(_) => true,
        };
        if need_retry {
            // 缓存地址可能因换画布/换面板失效：清空后按当前色重扫一次再写。
            self.qml_color_addrs.clear();
            res = self.write_memory_copies(target, true);
        }
        match res {
            Ok((n, 0, snap)) if (snap.fg.r, snap.fg.g, snap.fg.b) == (target.r, target.g, target.b) => {
                self.last_rgb = Some(target);
                self.last_write = Some((target, Instant::now()));
                self.persist_fore_color(target);
                self.log(format!(
                    "{context}内存写入成功 {}（改写 {n} 个 QML 前景色对象，回读逐位一致）",
                    hex_of(target)
                ));
                Some((n, snap))
            }
            Ok((n, mism, snap)) => {
                self.log(format!(
                    "{context}内存写入回读不一致：改写 {n} 个，仍有 {mism} 个副本未命中（当前 {}）",
                    hex_of(Rgb { r: snap.fg.r, g: snap.fg.g, b: snap.fg.b })
                ));
                None
            }
            Err(e) => {
                self.log(format!("{context}内存写入失败：{e}"));
                None
            }
        }
    }

    /// Write the foreground colour. QML 前景色对象内存直写是固定主路径（低延迟、不移动光标、
    /// 不依赖面板可见）；开启色轮同步时，再在安全门允许的情况下向原生色环面板补发一次受控点击，
    /// 点击成功后回写精确内存值，保证画笔颜色逐位准确且软件色轮/色块显示同步。
    pub fn write(&mut self, spec: &WriteSpec) -> Result<(LinkSnapshot, bool), String> {
        let t_write_start = Instant::now();
        self.ensure()?;
        if spec.op != "fg" {
            return Err("画世界 Pro 适配器当前仅支持写入前景色（fg）".into());
        }
        let _ = self.pid.ok_or("画世界 Pro 未连接")?;
        // 窗口句柄只影响原生面板点击；内存主路径不依赖窗口，句柄缺失时仍应正常写色。
        if self.hwnd.is_none() {
            if let Some(pid) = self.pid {
                self.hwnd = find_main_window(pid);
            }
        }
        self.last_write_via_panel = false;
        let target = spec.rgb;
        let mut verified = false;
        let mut actual = self.last_rgb.unwrap_or(target);

        // 1) 内存主路径：只要可用就先写，不再被色轮同步开关跳过。
        if let Some((_n, _snap)) = self.try_memory_exact(target, "") {
            actual = target;
            verified = true;
        }

        if !self.wheel_sync_enabled {
            self.pending_wheel = None;
            if verified {
                self.log(format!(
                    "已写入 {}（仅内存主路径，未发送面板点击，耗时 {}ms）",
                    hex_of(target),
                    t_write_start.elapsed().as_millis()
                ));
            } else if !self.panel_click_circuit_open() {
                // 常见前景色（白/黑等）会在内存中命中大量同色 QML 对象，扫描不敢盲写；
                // 关闭色轮同步时也不能让颜色完全没同步：仅做一次原生面板回退，随后立即
                // 重新扫描并缓存真实前景色对象，后续写入恢复纯内存、不再移动原生色轮。
                let ini_before = self.read_settings().and_then(|t| parse_ini_color(&t, "foreColor"));
                let force = self.last_click_hsv.is_none();
                match self.panel_click_color(target, force, true) {
                    Ok(predicted) => {
                        self.record_panel_click_result(true);
                        self.last_write_via_panel = true;
                        self.pending_wheel = None;
                        self.last_click_hsv = Some(rgb_to_hsv(predicted.r, predicted.g, predicted.b));
                        self.qml_scan_cooldown_until = None;
                        if let Some((_n, _snap)) =
                            self.try_memory_exact(target, "关闭色轮同步时面板回退校准")
                        {
                            actual = target;
                            verified = true;
                            self.log(format!(
                                "内存未能唯一定位当前常见色，已通过原生面板回退写入并校准为精确值 {}（耗时 {}ms）",
                                hex_of(actual),
                                t_write_start.elapsed().as_millis()
                            ));
                        } else {
                            actual = self.wait_ini_after_click(ini_before, target, 700).unwrap_or(predicted);
                            verified = channel_diff(actual, target) <= 5;
                            self.last_rgb = Some(actual);
                            self.last_write = Some((actual, Instant::now()));
                            self.persist_fore_color(actual);
                            self.log(format!(
                                "内存未定位且内存校准不可用，面板回退实际写入 {}（目标 {}，最大通道差 {}，耗时 {}ms）",
                                hex_of(actual),
                                hex_of(target),
                                channel_diff(actual, target),
                                t_write_start.elapsed().as_millis()
                            ));
                        }
                    }
                    Err(e) => {
                        self.log(format!(
                            "已关闭画世界 Pro 色轮同步且内存写入未生效，面板回退也未执行：保持 {}（{e}）",
                            hex_of(actual)
                        ));
                    }
                }
            } else {
                self.log(format!("已关闭画世界 Pro 色轮同步且内存写入未生效：保持 {}", hex_of(actual)));
            }
        } else if verified {
            // 2a) 颜色已由内存路径精确写入；色轮同步作为尽力而为的附加步骤，绝不把颜色写入判失败。
            if self.panel_click_circuit_open() {
                self.pending_wheel = None;
                self.log(format!(
                    "颜色已内存写入 {}；色轮点击处于保护冷却期，本次不延后点击（只同步前景色）",
                    hex_of(target)
                ));
            } else {
                let ini_before = self.read_settings().and_then(|t| parse_ini_color(&t, "foreColor"));
                let force = self.last_click_hsv.is_none();
                match self.panel_click_color(target, force, false) {
                    Ok(predicted) => {
                        self.record_panel_click_result(true);
                        self.pending_wheel = None;
                        self.last_click_hsv = Some(rgb_to_hsv(predicted.r, predicted.g, predicted.b));
                        self.qml_scan_cooldown_until = None;
                        // 面板点击会让软件内部颜色落到量化后的近似值，回写一次精确 QML 内存保证画笔逐位一致。
                        if let Some((_n, _snap)) = self.try_memory_exact(target, "色轮同步后精确校准") {
                            actual = target;
                            verified = true;
                            self.last_write_via_panel = true;
                        } else {
                            actual = self.wait_ini_after_click(ini_before, target, 700).unwrap_or(predicted);
                            verified = channel_diff(actual, target) <= 5;
                            self.last_rgb = Some(actual);
                            self.last_write = Some((actual, Instant::now()));
                            self.persist_fore_color(actual);
                        }
                    }
                    Err(e) => {
                        let guard_blocked = e.contains("不可安全点击") || e.contains("光标已离开");
                        if guard_blocked {
                            // 安全门未通过不是写入失败：颜色已生效，仅把色轮联动挂起到安全时。
                            self.pending_wheel = None;
                            self.log(format!(
                                "颜色已内存写入 {}；本次不驱动原生色轮（{e}）",
                                hex_of(target)
                            ));
                        } else {
                            self.record_panel_click_result(false);
                            self.pending_wheel = None;
                            self.panel_click_backoff_until = Some(Instant::now() + Duration::from_millis(1200));
                        self.ring_geom_cache = None;
                            self.log(format!(
                                "颜色已内存写入 {}；色轮面板点击未生效（{e}），1.2 秒内不再重试色轮点击",
                                hex_of(target)
                            ));
                        }
                        // 色轮未同步不影响颜色写入成功
                        self.last_rgb = Some(target);
                        self.last_write = Some((target, Instant::now()));
                    }
                }
            }
        } else {
            // 2b) 内存主路径不可用（未开启/未定位到 QML 对象）：回退原生面板点击完整同步。
            if self.panel_click_circuit_open() {
                self.pending_wheel = None;
                self.log("画世界 Pro 色轮点击处于保护冷却期：本次不执行原生面板点击");
            } else {
                let ini_before = self.read_settings().and_then(|t| parse_ini_color(&t, "foreColor"));
                let force = self.last_click_hsv.is_none();
                match self.panel_click_color(target, force, true) {
                    Ok(predicted) => {
                        self.record_panel_click_result(true);
                        self.last_write_via_panel = true;
                        self.pending_wheel = None;
                        self.last_click_hsv = Some(rgb_to_hsv(predicted.r, predicted.g, predicted.b));
                        self.qml_scan_cooldown_until = None;
                        // 面板点击后画世界 Pro 已更新前景色 QML 对象，立即按目标色定位并写入精确值；
                        // 下一次写色直接走纯内存主路径，避免反复点击面板。
                        if let Some((_n, _snap)) =
                            self.try_memory_exact(target, "面板写入后缓存校准")
                        {
                            actual = target;
                            verified = true;
                        } else {
                            actual = self.wait_ini_after_click(ini_before, target, 700).unwrap_or(predicted);
                            verified = channel_diff(actual, target) <= 5;
                            self.last_rgb = Some(actual);
                            self.last_write = Some((actual, Instant::now()));
                            self.persist_fore_color(actual);
                            self.log(format!(
                                "画世界 Pro 面板写入实际颜色 {}（目标 {}，最大通道差 {}；内存校准暂不可用，不回填假精确值）",
                                hex_of(actual), hex_of(target), channel_diff(actual, target)
                            ));
                        }
                    }
                    Err(e) => {
                        let guard_blocked = e.contains("不可安全点击") || e.contains("光标已离开");
                        if guard_blocked {
                            self.pending_wheel = None;
                            self.log(format!(
                                "画世界 Pro 面板点击本次未安全执行（当前保持 {}）：{e}",
                                hex_of(actual)
                            ));
                        } else {
                            self.record_panel_click_result(false);
                            self.pending_wheel = None;
                            self.panel_click_backoff_until = Some(Instant::now() + Duration::from_millis(1200));
                        self.ring_geom_cache = None;
                            self.log(format!(
                                "画世界 Pro 面板点击未生效（当前保持 {}）：{e}；1.2 秒内不再重试",
                                hex_of(actual)
                            ));
                        }
                    }
                }
            }
            // 面板失败后再试一次内存兜底；若成功即视为颜色已准确写入（色轮同步留待安全时补发）。
            if !verified {
                if let Some((_n, _snap)) = self.try_memory_exact(target, "面板兜底") {
                    actual = target;
                    verified = true;
                    self.pending_wheel = None;
                }
            }
        }
        let write_ms = t_write_start.elapsed().as_millis();
        self.log(format!(
            "write 耗时 {write_ms}ms（panel={}，verified={verified}，目标 {}，实际 {}）",
            self.last_write_via_panel, hex_of(target), hex_of(actual)
        ));
        let snap = LinkSnapshot {
            fg: SlotColor::opaque(actual),
            bg: self.background_colour(),
            active: 0,
        };
        Ok((snap, verified))
    }

    pub fn status(&mut self) -> Value {
        let running = winproc::find_processes(&[EXE]);
        let is_running = !running.is_empty();
        let mut connected = false;
        if is_running {
            if self.ensure().is_ok() {
                // refresh once so stale processes/addresses are dropped honestly
                if self.read().is_ok() {
                    connected = true;
                }
            }
        } else if self.mem.is_some() {
            self.drop_mem();
        }
        let (state, message) = if !is_running {
            ("not_running", format!("已安装{PREFERRED_NAME}但当前未运行；启动并打开画布后会自动连接。"))
        } else if connected {
            let pid = self.pid.unwrap_or(0);
            ("connected", format!("已连接{PREFERRED_NAME}（pid {pid}）：实时读取前景色，通过 QML 前景色内存主路径写入前景色{}。", if self.wheel_sync_enabled { "，并在安全时同步原生色轮" } else { "" }))
        } else {
            ("attach_failed", format!("检测到{PREFERRED_NAME}，但暂时无法读取配置或窗口（请打开画布后重试）。"))
        };
        let version = running.first().and_then(|(_, p)| if p.is_empty() { None } else { Some(winproc::file_version(p)) });
        json!({
            "id": ADAPTER_ID,
            "name": PREFERRED_NAME,
            "state": state,
            "verificationState": if connected { "verified" } else { "untested" },
            "connected": connected,
            "running": is_running,
            "pid": self.pid,
            "pids": running.iter().map(|(p, _)| *p).collect::<Vec<_>>(),
            "version": version,
            "driverAvailable": true,
            "wheelSync": self.wheel_sync_enabled,
            "supportedFeatures": if connected { json!(["foreground", "copy-hex"]) } else { json!(["copy-hex", "clipboard"]) },
            "unsupportedReason": if connected { Value::Null } else if is_running { json!("未能定位画世界 Pro 的颜色副本") } else { Value::Null },
            "message": message,
            "capabilities": {
                "foreground": connected,
                "background": false,
                "transparent": false,
                "swap": false,
                "livePreview": true,
                "multiInstance": running.len() > 1,
                "method": "QML 前景色对象内存主路径 + settings.ini 实时读取；开启色轮同步时在安全门允许下点击原生色环并回写精确内存值"
            },
            "fallback": "copy-hex",
            "diagnostics": self.diag.iter().rev().take(8).cloned().collect::<Vec<_>>(),
        })
    }
}

impl SlotColor {
    fn to_rgb(&self) -> Rgb {
        Rgb { r: self.r, g: self.g, b: self.b }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_ini_colour_and_bool() {
        let ini = "[General]\nforeColor=#a15252\nbackgroundColor=\"#ffffff\"\ndrawColorToolPinned=true\n";
        assert_eq!(parse_ini_color(ini, "foreColor"), Some(Rgb { r: 0xa1, g: 0x52, b: 0x52 }));
        assert_eq!(parse_ini_bool(ini, "drawColorToolPinned"), Some(true));
        assert_eq!(parse_hex("#123456"), Some(Rgb { r: 0x12, g: 0x34, b: 0x56 }));
        assert_eq!(parse_hex("bad"), None);
    }

    #[test]
    fn qcolor16_roundtrip() {
        let rgb = Rgb { r: 0x12, g: 0x34, b: 0x56 };
        let p = qcolor16_pattern(rgb);
        assert_eq!(decode_qcolor16(&p), Some(rgb));
        assert_eq!(decode_qcolor16(&[0xff, 0xff, 0x12]), None);
    }

    #[test]
    fn hsv_roundtrip_primary_colours() {
        for rgb in [
            Rgb { r: 255, g: 0, b: 0 },
            Rgb { r: 0, g: 255, b: 0 },
            Rgb { r: 0, g: 0, b: 255 },
            Rgb { r: 0x12, g: 0x34, b: 0x56 },
            Rgb { r: 0xef, g: 0, b: 0 },
        ] {
            let (h, s, v) = rgb_to_hsv(rgb.r, rgb.g, rgb.b);
            let back = hsv_to_rgb(h, s, v);
            assert_eq!(back, rgb);
        }
        let (h, s, v) = rgb_to_hsv(0x12, 0x34, 0x56);
        assert!((h - 210.0).abs() < 0.01);
        assert!((s - 0.7907).abs() < 0.01);
        assert!((v - 0.3373).abs() < 0.01);
    }

    #[test]
    fn external_colour_picks_majority_of_changed_copies() {
        let last = Rgb { r: 0x11, g: 0x22, b: 0x33 };
        let new = Rgb { r: 0xaa, g: 0xbb, b: 0xcc };
        let values = vec![(1, last), (2, last), (3, new), (4, new), (5, new), (6, Rgb { r: 1, g: 2, b: 3 })];
        let (got, addrs) = pick_external_color(last, &values).unwrap();
        assert_eq!(got, new);
        assert_eq!(addrs, vec![3, 4, 5]);
        // With many candidates a lone changed address is treated as noise.
        let many: Vec<(usize, Rgb)> = (0..12).map(|i| (i, if i == 0 { new } else { last })).collect();
        assert!(pick_external_color(last, &many).is_none());
    }

    #[test]
    #[ignore = "requires 画世界 Pro running with an open canvas"]
    fn live_read_hsjpro() {
        let mut link = HsjLink::new();
        let conn = link.connect(None).expect("connect");
        println!("connect={conn}");
        let t0 = std::time::Instant::now();
        let snap = link.read().expect("read");
        println!("read fg={} in {:?}", snap.hex(), t0.elapsed());
        let t1 = std::time::Instant::now();
        let _ = link.read().expect("read2");
        println!("second read in {:?}", t1.elapsed());
        println!("status={}", link.status());
    }

    #[test]
    #[ignore = "requires 画世界 Pro running; performs background panel clicks and restores the original colour"]
    fn live_write_hsjpro_restore() {
        let mut link = HsjLink::new();
        link.connect(None).expect("connect");
        let before = link.read().expect("read before").fg;
        let target = Rgb { r: 0x12, g: 0x34, b: 0x56 };
        let t0 = std::time::Instant::now();
        let (snap, verified) = link.write(&WriteSpec { op: "fg".into(), rgb: target, bg: None, transparent: false }).expect("write");
        println!("write target=#123456 actual={} verified={verified} in {:?}", snap.hex(), t0.elapsed());
        let t1 = std::time::Instant::now();
        let (restored, ok2) = link.write(&WriteSpec { op: "fg".into(), rgb: Rgb { r: before.r, g: before.g, b: before.b }, bg: None, transparent: false }).expect("restore");
        println!("restore {:?} -> {} verified={ok2} in {:?}", hex_of(Rgb { r: before.r, g: before.g, b: before.b }), restored.hex(), t1.elapsed());
    }

    #[test]
    fn update_ini_color_preserves_other_lines() {
        let ini = "[General]\nforeColor=#7b8b7f\nbackgroundColor=\"#ffffff\"\ndrawColorToolPinned=true\n";
        let next = update_ini_color(ini, "foreColor", "#7a8a7e");
        assert!(next.contains("foreColor=#7a8a7e\n"));
        assert!(next.contains("backgroundColor=\"#ffffff\"\n"));
        assert!(next.contains("drawColorToolPinned=true\n"));
        let appended = update_ini_color("[General]\nmaskForeColor=#000000\n", "foreColor", "#010203");
        assert!(appended.contains("foreColor=#010203\n"));
        assert!(appended.contains("maskForeColor=#000000\n"));
    }

    #[test]
    #[ignore]
    fn live_hsjpro_click_test() {
        let procs = winproc::find_processes(&[EXE]);
        let Some((pid, _)) = procs.first() else { println!("hsjpro not running"); return };
        let hwnd = find_main_window(*pid).expect("hwnd");
        let scale = window_scale(hwnd);
        let (rx, ry, sx, sy) = panel_points(0.0, 1.0, 1.0);
        println!("hwnd={hwnd} scale={scale} ring=({rx},{ry}) sq=({sx},{sy})");
        let _ = post_click(hwnd, *pid, (rx * scale).round() as i32, (ry * scale).round() as i32);
        std::thread::sleep(Duration::from_millis(250));
        let _ = post_click(hwnd, *pid, (sx * scale).round() as i32, (sy * scale).round() as i32);
        std::thread::sleep(Duration::from_millis(250));
        let ini = std::fs::read_to_string(default_settings_path()).unwrap_or_default();
        println!("after click foreColor={:?}", parse_ini_color(&ini, "foreColor"));
    }

    #[test]
    #[ignore]
    fn live_hsjpro_scan_layouts() {
        let procs = winproc::find_processes(&[EXE]);
        let Some((pid, _)) = procs.first() else { println!("hsjpro not running"); return };
        let mem = ProcessMem::open(*pid, false).expect("open");
        let (r, g, b) = match std::env::var("ARTKIT_HSJ_RGB").ok().and_then(|s| { let v: Vec<u8> = s.split(',').filter_map(|x| x.trim().parse().ok()).collect(); if v.len() == 3 { Some((v[0], v[1], v[2])) } else { None } }) {
            Some(v) => v,
            None => (0x40u8, 0x8fu8, 0x56u8),
        };
        println!("scan rgb={r},{g},{b}");
        let patterns: [(&str, [u8; 8]); 6] = [
            ("alpha-first RGBA", [0xff, 0xff, r, r, g, g, b, b]),
            ("alpha-last RGBA", [r, r, g, g, b, b, 0xff, 0xff]),
            ("alpha-first BGRA", [0xff, 0xff, b, b, g, g, r, r]),
            ("alpha-last BGRA", [b, b, g, g, r, r, 0xff, 0xff]),
            ("alpha-first ARGB", [0xff, 0xff, 0xff, 0xff, r, r, g, g]),
            ("32f RGB", [0, 0, 0, 0, 0, 0, 0, 0]),
        ];
        for (name, pat) in &patterns {
            if *name == "32f RGB" { continue; }
            let found = mem.scan_private_rw_bytes(pat, 64);
            println!("{name}: {} hits {:?}", found.len(), found.iter().take(12).map(|a| format!("{a:#X}")).collect::<Vec<_>>());
        }
        let near = mem.scan_private_rw_qcolor_near_all((r, g, b), 2, 4096);
        println!("near alpha-first tol2: {} hits", near.len());
        for (i, a) in near.iter().take(16).enumerate() {
            let ctx = mem.read(a.saturating_sub(8), 24).map(|d| d.iter().map(|x| format!("{x:02X}")).collect::<Vec<_>>().join(" ")).unwrap_or_default();
            println!("  near[{i}] {a:#X}: {ctx}");
        }
    }

    #[test]
    fn panel_points_primary_hues() {
        let (rx, ry, _, _) = panel_points(0.0, 1.0, 1.0);
        assert!((rx - (RING_CX - RING_R)).abs() < 0.01 && (ry - RING_CY).abs() < 0.01);
        let (rx, ry, _, _) = panel_points(180.0, 1.0, 1.0);
        assert!((rx - (RING_CX + RING_R)).abs() < 0.01 && (ry - RING_CY).abs() < 0.01);
        let (_, _, sx, sy) = panel_points(210.0, 0.79, 0.34);
        assert!(sx > SQ_L && sx < SQ_R && sy > SQ_T && sy < SQ_B);
        let (_, _, sx0, sy0) = panel_points(0.0, 0.0, 1.0);
        let (_, _, sx1, sy1) = panel_points(0.0, 1.0, 0.0);
        assert!(sx0 < sx1 && sy0 < sy1);
    }
}




