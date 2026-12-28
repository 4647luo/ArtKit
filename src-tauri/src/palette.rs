//! 取色器独立调色小窗（色轮 + 多色彩空间滑块）生命周期。
//!
//! 窗口无边框、透明、置顶、可拖动、可调整大小；支持三种显示模式：
//! - hold（默认）：按住快捷键在笔尖/光标位置呼出，松开自动隐藏；
//! - temp：临时固定在屏幕上，可自由移动，窗口仍保持置顶；下次按快捷键时
//!   自动回到光标位置；不会持久化，重启 ArtKit 后自动恢复为 hold；
//! - long：长期固定，跨重启保留位置与尺寸，快捷键切换显示/隐藏；可在
//!   快捷键设置中重新绑定或清空该按键。

use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use artkit_core::COLOR_PICKER_ID;
use serde_json::{json, Value};
use tauri::{AppHandle, Emitter, LogicalSize, Manager, PhysicalPosition};

use crate::state::AppState;
use crate::hotkeys::{binding_key, PALETTE_ACTION};

pub const PALETTE_LABEL: &str = "palette";
pub const MODULE_LABEL: &str = "palette-module";
pub const EV_PALETTE_STATE: &str = "artkit://palette-state";
pub const EV_PALETTE_MODULE: &str = "artkit://palette-module";
pub const EV_PALETTE_MODULE_CLOSED: &str = "artkit://palette-module-closed";
/// 调色面板快速淡入淡出通知（payload: { visible, instant }），前端用 WAAPI 过渡透明度。
pub const EV_PALETTE_FADE: &str = "artkit://palette-fade";
pub const MIN_W: f64 = 240.0;
pub const MAX_W: f64 = 560.0;
pub const MIN_H: f64 = 200.0;
/// 调色面板高度随模块内容自适应（无内部纵向滚动条），允许放下一整屏模块。
pub const MAX_H: f64 = 4000.0;

/// 按下快捷键呼出调色面板时的代次；每次显示 / 释放 / 隐藏都会递增，
/// 旧的保持检测线程看到代次变化立即退出，避免多次按键产生多个看门狗互相干扰。
static HOLD_SEQ: AtomicU64 = AtomicU64::new(0);
static FADE_SEQ: AtomicU64 = AtomicU64::new(0);
/// 调色面板前端已完成首次布局、字体就绪和尺寸同步后由 `palette_mark_ready` 置位。
/// 显示窗口前等待该标记，替代固定 sleep(180ms)：WebView2 冷启动慢时不会把空白/半成品画面显示出来。
static PALETTE_READY: AtomicBool = AtomicBool::new(false);
/// 当前是否处于「按住快捷键显示」状态；用于过滤 Windows 按住按键时重复发送的 Pressed。
static HOLDING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// 常驻（long）模式下当前这次物理按键是否还没松开：用于忽略 Windows 按住快捷键时的重复 Pressed，
/// 避免一次长按把面板反复开关。按键松开后由看门狗 / Released 复位。
static TOGGLE_KEY_DOWN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static TOGGLE_SEQ: AtomicU64 = AtomicU64::new(0);
/// 当前常驻切换锁存对应的物理主键（0 表示未使用看门狗）。Released 事件可能早于真实松键到达，
/// 只有物理键确实松开才允许复位锁存，避免长按触发系统重复 Pressed 时把面板误关掉。
static TOGGLE_VK: AtomicI32 = AtomicI32::new(0);
/// 当前「跟随模式」按住的快捷键；Released 事件到达时用它复核物理键是否仍按下。
static HOLD_SHORTCUT: Mutex<String> = Mutex::new(String::new());
/// 串行化调色面板创建：后台预热与首次快捷键呼出可能同时触发创建，避免竞争导致其中一路报“窗口已存在”。
static CREATE_LOCK: Mutex<()> = Mutex::new(());
/// 常驻模式的绘画软件看门狗线程只启动一次。
static GATE_WATCH_STARTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// 绘画软件自动显示看门狗的调度参数：未检测到绘画软件时每 700ms 检查一次，尽快自动弹出；
/// 已检测到时放宽到 2.5s，只负责发现退出并自动收起，降低空闲唤醒开销。
const GATE_TICK: Duration = Duration::from_millis(200);
const GATE_POLL_WAITING: Duration = Duration::from_millis(400);
const GATE_POLL_RUNNING: Duration = Duration::from_millis(1200);
/// 常驻模式快捷键切换的防抖间隔：首次冷启动创建窗口期间用户容易连按，忽略 260ms 内的重复切换，
/// 避免刚显示出来就被第二次按下立刻隐藏（看起来像“按好几次才成功”）。
const TOGGLE_DEBOUNCE: Duration = Duration::from_millis(260);
/// 调色面板窗口预热启动延迟：不阻塞主界面启动，又能在用户第一次按快捷键前把隐藏的 WebView2 准备好。
const PREWARM_DELAY: Duration = Duration::from_millis(700);
/// 上一次常驻模式切换的时间（单调时钟毫秒，0 表示从未切换）。
static LAST_TOGGLE_MS: AtomicU64 = AtomicU64::new(0);
static PROCESS_START_MS: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
/// 因绘画软件全部退出而自动收起后，延迟销毁隐藏的调色面板 WebView2，释放渲染进程内存；
/// 再次检测到绘画软件运行时会按需重新创建窗口。
const AUTO_HIDE_DESTROY_DELAY_SECS: u64 = 30;

fn auto_gate_enabled(p: &artkit_settings::PickerSettings) -> bool {
    p.palette_auto_show_on_drawing
}

fn now_ms_since_start() -> u64 {
    let start = PROCESS_START_MS.get_or_init(Instant::now);
    start.elapsed().as_millis() as u64
}

/// 后台预热隐藏的调色面板窗口：首次快捷键呼出 / 检测到绘画软件启动时可直接显示，
/// 不必现场创建 WebView2（冷创建实测 300ms+，用户容易误以为没按成功而连按把面板关掉）。
fn spawn_palette_prewarm(app: AppHandle, delay: Duration) {
    std::thread::spawn(move || {
        if !delay.is_zero() {
            std::thread::sleep(delay);
        }
        if app.get_webview_window(PALETTE_LABEL).is_some() {
            return;
        }
        match create_window(&app) {
            Ok(()) => log::info!("palette: 调色面板窗口已预热，首次呼出可直接显示"),
            Err(e) => log::warn!("palette: 预热调色面板窗口失败: {e}"),
        }
    });
}

fn clamp_size(w: f64, h: f64) -> (f64, f64) {
    (w.clamp(MIN_W, MAX_W), h.clamp(MIN_H, MAX_H))
}

fn clamp_module_size(w: f64, h: f64) -> (f64, f64) {
    (w.clamp(280.0, 760.0), h.clamp(120.0, 1400.0))
}

fn valid_module_id(id: &str) -> bool {
    matches!(
        id,
        "wheel-hsl"
            | "wheel-hsv"
            | "wheel-vhsv"
            | "wheel-classic"
            | "square-hsv"
            | "cangse"
            | "related"
            | "history"
            | "fg"
            | "extract"
            | "swatches"
            | "tones"
            | "sliders-rgb"
            | "sliders-hsl"
            | "sliders-hsv"
            | "sliders-vhsv"
            | "sliders-lab"
            | "sliders-lch"
            | "sliders-oklab"
            | "sliders-oklch"
            | "sliders-cmyk"
    )
}

/// 已接入颜色联动的绘画软件进程名（小写）。
const DRAWING_PROCS: [&str; 7] = [
    "photoshop.exe",
    "clipstudiopaint.exe",
    "udmpaint.exe",
    "udmpaintpro.exe",
    "sai2.exe",
    "krita.exe",
    "hsjpro.exe",
];

static DRAWING_CHECK: Mutex<Option<(Instant, bool)>> = Mutex::new(None);

/// 检测当前是否有受支持的绘画软件在运行。首次或缓存过期时使用 Toolhelp
/// 快照（毫秒级），并缓存 800ms；不再同步启动 tasklist 子进程，避免快捷键
/// 呼出被阻塞数百毫秒。较短缓存也让自动弹出更快感知绘画软件启动/退出。
fn drawing_software_running() -> bool {
    if let Ok(guard) = DRAWING_CHECK.lock() {
        if let Some((at, running)) = *guard {
            if at.elapsed() < Duration::from_millis(800) {
                return running;
            }
        }
    }
    let running = detect_drawing_process();
    if let Ok(mut guard) = DRAWING_CHECK.lock() {
        *guard = Some((Instant::now(), running));
    }
    running
}

fn detect_drawing_process() -> bool {
    artkit_system::any_process_running(&DRAWING_PROCS)
}

pub fn create_window(app: &AppHandle) -> tauri::Result<()> {
    let _create_guard = CREATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    if app.get_webview_window(PALETTE_LABEL).is_some() {
        return Ok(());
    }
    PALETTE_READY.store(false, Ordering::SeqCst);
    let st = app.state::<AppState>();
    let (w, h) = clamp_size(st.settings().picker.palette_width as f64, st.settings().picker.palette_height as f64);
    let _win = tauri::WebviewWindowBuilder::new(
        app,
        PALETTE_LABEL,
        tauri::WebviewUrl::App("index.html?win=palette".into()),
    )
    .title("铜锣烧工具箱 · 取色面板")
    .background_color(tauri::window::Color(0, 0, 0, 0))
    .inner_size(w, h)
    .min_inner_size(MIN_W, MIN_H)
    .decorations(false)
    .transparent(true)
    .always_on_top(true)
    .skip_taskbar(true)
    .shadow(false)
    // 调色面板禁止拖拽窗口边缘随意缩放，只能在标题栏尺寸悬浮窗内调整宽度；高度随内容自适应。
    .resizable(false)
    .maximizable(false)
    .minimizable(false)
    .visible(false)
    .focused(false)
    .build()?;
    let _ = _win;
    Ok(())
}

/// 前端完成首帧布局与尺寸自适应后调用：允许宿主安全显示面板，避免显示空白或未排版完成的画面。
pub fn mark_ready() {
    PALETTE_READY.store(true, Ordering::SeqCst);
}


/// 确保调色面板窗口已创建。就绪等待不在这里阻塞：快捷键回调运行在事件循环线程，
/// 若在此等待前端调用 `palette_mark_ready` 会互相等死；显示函数改为“未就绪则后台等待后延迟显示”。
fn ensure_palette_window(app: &AppHandle) -> Result<tauri::WebviewWindow, String> {
    if app.get_webview_window(PALETTE_LABEL).is_none() {
        create_window(app).map_err(|e| format!("创建调色面板窗口失败：{e}"))?;
    }
    app.get_webview_window(PALETTE_LABEL).ok_or_else(|| "调色面板窗口尚未创建".to_string())
}

/// 在后台等待调色面板前端就绪（或超时兜底），然后在主线程执行显示收尾；若期间用户已收起则取消。
fn schedule_show_when_ready(app: AppHandle, seq: u64, after_ready: impl FnOnce(&AppHandle) + Send + 'static) {
    std::thread::spawn(move || {
        let start = Instant::now();
        while !PALETTE_READY.load(Ordering::SeqCst) && start.elapsed() < Duration::from_millis(1500) {
            std::thread::sleep(Duration::from_millis(8));
        }
        if FADE_SEQ.load(Ordering::SeqCst) != seq {
            return;
        }
        let app2 = app.clone();
        let _ = app.run_on_main_thread(move || {
            if FADE_SEQ.load(Ordering::SeqCst) != seq {
                return;
            }
            after_ready(&app2);
        });
    });
}

/// 调色模块弹窗按需创建：不在启动时常驻一个隐藏的 WebView2 渲染进程，
/// 打开模块时再创建；窗口挂载后自身会拉取 palette_get_state 取得 moduleId。
fn ensure_module_window(app: &AppHandle, width: f64, height: f64) -> Result<tauri::WebviewWindow, String> {
    if let Some(w) = app.get_webview_window(MODULE_LABEL) {
        return Ok(w);
    }
    tauri::WebviewWindowBuilder::new(
        app,
        MODULE_LABEL,
        tauri::WebviewUrl::App("index.html?win=palette-module".into()),
    )
    .title("铜锣烧工具箱 · 调色模块")
    .background_color(tauri::window::Color(0, 0, 0, 0))
    .inner_size(width, height)
    .min_inner_size(280.0, 120.0)
    .decorations(false)
    .transparent(true)
    .always_on_top(true)
    .skip_taskbar(true)
    .shadow(false)
    .resizable(true)
    .maximizable(false)
    .minimizable(false)
    .visible(false)
    .focused(false)
    .build()
    .map_err(|e| format!("创建调色模块窗口失败：{e}"))
}

fn current_shortcut(app: &AppHandle) -> Option<String> {
    let st = app.state::<AppState>();
    let key = binding_key(COLOR_PICKER_ID, PALETTE_ACTION);
    let reg = st.hotkey_state.lock().unwrap_or_else(|e| e.into_inner());
    reg.registered.get(&key).map(|(_, canon)| canon.clone())
}

pub fn state_json(app: &AppHandle) -> Value {
    let st = app.state::<AppState>();
    let s = st.settings();
    let (temp_pinned, visible, module_id, last_picked_hex) = {
        let p = st.palette.lock().unwrap_or_else(|e| e.into_inner());
        (p.temp_pinned, p.visible, p.module_id.clone(), p.last_picked_hex.clone())
    };
    let mut width = s.picker.palette_width as f64;
    let mut height = s.picker.palette_height as f64;
    let mut x = s.picker.palette_x;
    let mut y = s.picker.palette_y;
    if let Some(win) = app.get_webview_window(PALETTE_LABEL) {
        if let (Ok(scale), Ok(size), Ok(pos)) = (win.scale_factor(), win.inner_size(), win.outer_position()) {
            let sf = scale.max(0.5);
            width = size.width as f64 / sf;
            height = size.height as f64 / sf;
            x = Some(pos.x);
            y = Some(pos.y);
        }
    }
    let start_key = binding_key(COLOR_PICKER_ID, "picker.start");
    let start_shortcut = st
        .hotkey_state
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .registered
        .get(&start_key)
        .map(|(_, c)| c.clone());
    json!({
        "visible": visible,
        "tempPinned": temp_pinned,
        "longPinned": s.picker.palette_pinned,
        // 界面只保留跟随 / 固定两种模式；旧临时固定状态不再暴露为第三种模式。
        "mode": if s.picker.palette_pinned { "long" } else { "hold" },
        "width": width.round() as u32,
        "height": height.round() as u32,
        "minWidth": MIN_W,
        "maxWidth": MAX_W,
        "minHeight": MIN_H,
        "maxHeight": MAX_H,
        "x": x,
        "y": y,
        "shortcut": current_shortcut(app),
        "startShortcut": start_shortcut,
        "drawingOnly": s.picker.palette_drawing_only,
        "autoShowOnDrawing": s.picker.palette_auto_show_on_drawing,
        "drawingRunning": drawing_software_running(),
        "theme": s.picker.palette_theme,
        "customLayout": s.picker.palette_custom_layout,
        "background": s.picker.palette_background,
        "followAnchor": match s.picker.palette_follow_anchor {
            artkit_settings::PaletteFollowAnchor::Auto => "auto",
            artkit_settings::PaletteFollowAnchor::Right => "right",
            artkit_settings::PaletteFollowAnchor::Left => "left",
            artkit_settings::PaletteFollowAnchor::Above => "above",
            artkit_settings::PaletteFollowAnchor::Below => "below",
        },
        "openPosition": match s.picker.palette_open_position {
            artkit_settings::PaletteOpenPosition::Last => "last",
            artkit_settings::PaletteOpenPosition::Cursor => "cursor",
        },
        "layout": s.picker.palette_layout,
        "presets": s.picker.palette_presets,
        "liveSync": s.picker.palette_live_sync,
        "moduleId": module_id,
        "lastPickedHex": last_picked_hex,
    })
}

fn emit_state(app: &AppHandle) {
    let _ = app.emit(EV_PALETTE_STATE, state_json(app));
}

/// 记录屏幕取色最终确认的颜色并广播状态：调色面板无论当时可见、被取色挂起隐藏，
/// 还是尚未创建，打开后都能把当前色对齐到最后一次取色结果。
pub fn note_picked_color(app: &AppHandle, hex: &str) {
    {
        let st = app.state::<AppState>();
        let mut p = st.palette.lock().unwrap_or_else(|e| e.into_inner());
        p.last_picked_hex = Some(hex.to_ascii_uppercase());
    }
    emit_state(app);
}

fn emit_fade(app: &AppHandle, visible: bool, instant: bool) {
    if app.get_webview_window(PALETTE_LABEL).is_some() {
        let _ = app.emit_to(PALETTE_LABEL, EV_PALETTE_FADE, json!({ "visible": visible, "instant": instant }));
    }
}

fn persist_settings(app: &AppHandle, mutate: impl FnOnce(&mut artkit_settings::PickerSettings)) {
    let st = app.state::<AppState>();
    // 读取最新快照、修改并落盘必须处于同一个写锁临界区：否则旧快照会在并发命令
    // 或主窗口 update_settings 之后落盘，把更新的设置覆盖回去。
    let write_guard = st.settings_write.lock().unwrap_or_else(|e| e.into_inner());
    let snapshot = {
        let mut s = st.settings.write().unwrap_or_else(|e| e.into_inner());
        mutate(&mut s.picker);
        s.clone()
    };
    let save_result = st.settings_store.save(&snapshot);
    drop(write_guard);
    match save_result {
        Ok(()) => {
            // 通知主窗口同步最新完整设置，避免其下一次全量保存覆盖面板字段。
            let _ = app.emit("artkit://settings-changed", &snapshot);
        }
        Err(e) => log::warn!("palette: 保存设置失败: {e}"),
    }
}

fn show_no_activate(win: &tauri::WebviewWindow) {
    #[cfg(windows)]
    {
        if let Ok(h) = win.hwnd() {
            artkit_system::show_no_activate(h.0 as isize);
            return;
        }
    }
    let _ = win.show();
}

/// 与 `show_no_activate` 对称：直接通过 Win32 隐藏窗口。
/// 调色面板 / 模块窗口以 `.visible(false)` 创建，再被 `show_no_activate` 显示，
/// tao 内部仍认为它处于隐藏状态，因此 `win.hide()` 不会真正把窗口藏起来。
fn hide_webview_window(win: &tauri::WebviewWindow) {
    #[cfg(windows)]
    {
        if let Ok(h) = win.hwnd() {
            artkit_system::hide_window(h.0 as isize);
            return;
        }
    }
    let _ = win.hide();
}

fn window_is_visible(win: &tauri::WebviewWindow) -> bool {
    #[cfg(windows)]
    {
        if let Ok(h) = win.hwnd() {
            return artkit_system::is_window_visible(h.0 as isize);
        }
    }
    win.is_visible().unwrap_or(false)
}

fn set_visible(app: &AppHandle, visible: bool) {
    let st = app.state::<AppState>();
    st.palette.lock().unwrap_or_else(|e| e.into_inner()).visible = visible;
}

fn monitor_for(st: &AppState, x: i32, y: i32) -> artkit_screen_capture::MonitorInfo {
    let monitors = st.monitors.lock().unwrap_or_else(|e| e.into_inner()).clone();
    monitors
        .iter()
        .find(|m| m.contains(x, y))
        .or_else(|| monitors.first())
        .cloned()
        .unwrap_or(artkit_screen_capture::MonitorInfo {
            device: String::new(),
            name: "primary".into(),
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
            work_x: 0,
            work_y: 0,
            work_width: 1920,
            work_height: 1040,
            dpi: 96,
            scale_factor: 1.0,
            is_primary: true,
        })
}

fn place_near(app: &AppHandle, win: &tauri::WebviewWindow, cursor: Option<(i32, i32)>, fallback_center: bool) -> (f64, f64, f64) {
    let st = app.state::<AppState>();
    let s = st.settings();
    let (lw, lh) = clamp_size(s.picker.palette_width as f64, s.picker.palette_height as f64);
    let (cx, cy) = cursor.unwrap_or((0, 0));
    let m = monitor_for(&st, cx, cy);
    let scale = m.scale_factor.max(0.5);
    // 用窗口当前实际物理尺寸计算落点，呼出时不重新 set_size 覆盖比例缩放后的宽高，避免弹窗瞬间变形或裁切。
    let (pw, ph) = win
        .inner_size()
        .map(|sz| (sz.width as i32, sz.height as i32))
        .unwrap_or(((lw * scale).round() as i32, (lh * scale).round() as i32));
    let pw = pw.max((240.0 * scale) as i32);
    let ph = ph.max((200.0 * scale) as i32);
    let (wx, wy, ww, wh) = if m.work_width > 0 {
        (m.work_x, m.work_y, m.work_width as i32, m.work_height as i32)
    } else {
        (0, 0, m.width as i32, m.height as i32)
    };

    let (mut px, mut py) = if fallback_center {
        (wx + (ww - pw) / 2, wy + (wh - ph) / 2)
    } else {
        let gap = (16.0 * scale).round() as i32;
        match s.picker.palette_follow_anchor {
            // 明确指定的相对位置：面板紧贴光标对应方向，不做自动翻转，由下方统一夹到工作区内。
            artkit_settings::PaletteFollowAnchor::Right => (cx + gap, cy - ph / 2),
            artkit_settings::PaletteFollowAnchor::Left => (cx - pw - gap, cy - ph / 2),
            artkit_settings::PaletteFollowAnchor::Above => (cx - pw / 2, cy - ph - gap),
            artkit_settings::PaletteFollowAnchor::Below => (cx - pw / 2, cy + gap),
            // 自动避让：默认贴在光标右下方，靠近屏幕右/下边缘时翻到另一侧。
            artkit_settings::PaletteFollowAnchor::Auto => {
                let mut ax = cx + gap;
                let mut ay = cy + gap;
                if ax + pw > wx + ww - 8 {
                    ax = cx - pw - gap;
                }
                if ay + ph > wy + wh - 8 {
                    ay = cy - ph - gap;
                }
                (ax, ay)
            }
        }
    };
    px = px.clamp(wx + 4, (wx + ww - pw - 4).max(wx + 4));
    py = py.clamp(wy + 4, (wy + wh - ph - 4).max(wy + 4));
    let _ = win.set_position(PhysicalPosition::new(px, py));
    (pw as f64 / scale, ph as f64 / scale, scale)
}

/// 收起模块弹窗（不改变调色面板自身的可见状态）。
fn hide_module_inner(app: &AppHandle, notify: bool) {
    let had = {
        let st = app.state::<AppState>();
        let mut p = st.palette.lock().unwrap_or_else(|e| e.into_inner());
        p.module_id.take().is_some()
    };
    if let Some(win) = app.get_webview_window(MODULE_LABEL) {
        // 模块弹窗关闭即销毁其 WebView2 渲染进程，释放内存；下次打开再按需创建。
        let _ = win.destroy();
    }
    if notify && had {
        let _ = app.emit(EV_PALETTE_MODULE_CLOSED, json!({}));
    }
}

fn monitor_work_area(st: &AppState, x: i32, y: i32) -> (i32, i32, i32, i32) {
    let m = monitor_for(st, x, y);
    if m.work_width > 0 {
        (m.work_x, m.work_y, m.work_width as i32, m.work_height as i32)
    } else {
        (0, 0, m.width as i32, m.height as i32)
    }
}

/// 计算模块弹窗应放在调色面板左侧还是右侧（按屏幕可用空间自动换边），并返回物理坐标。
fn module_side_position(app: &AppHandle, w: f64, h: f64) -> Result<(i32, i32, &'static str), String> {
    let palette = ensure_palette_window(app)?;
    let ppos = palette.outer_position().map_err(|e| e.to_string())?;
    let psize = palette.inner_size().map_err(|e| e.to_string())?;
    let scale = palette.scale_factor().unwrap_or(1.0).max(0.5);
    let st = app.state::<AppState>();
    let (wx, wy, ww, wh) = monitor_work_area(&st, ppos.x + psize.width as i32 / 2, ppos.y + psize.height as i32 / 2);
    let gap = (10.0 * scale).round() as i32;
    let pw = (w * scale).round() as i32;
    let ph = (h * scale).round() as i32;
    let p_right = ppos.x + psize.width as i32;
    let p_left = ppos.x;
    let space_right = wx + ww - 2 - p_right - gap;
    let space_left = p_left - gap - wx - 2;
    let (side, mut px) = if space_right >= pw {
        ("right", p_right + gap)
    } else if space_left >= pw {
        ("left", p_left - gap - pw)
    } else if space_right >= space_left {
        ("right", p_right + gap)
    } else {
        ("left", p_left - gap - pw)
    };
    px = px.clamp(wx + 2, (wx + ww - pw - 2).max(wx + 2));
    let mut py = ppos.y;
    if py + ph > wy + wh - 2 {
        py = wy + wh - ph - 2;
    }
    py = py.clamp(wy + 2, (wy + wh - ph - 2).max(wy + 2));
    Ok((px, py, side))
}

/// 在调色面板左侧或右侧打开模块弹窗；已打开时复用同一个窗口切换模块。
pub fn open_module(app: &AppHandle, module_id: &str, width: Option<f64>, height: Option<f64>) -> Result<Value, String> {
    if !valid_module_id(module_id) {
        return Err(format!("未知的调色模块：{module_id}"));
    }
    let st = app.state::<AppState>();
    let visible = st.palette.lock().unwrap_or_else(|e| e.into_inner()).visible;
    if !visible {
        return Err("调色面板尚未显示".into());
    }
    let (w, h) = clamp_module_size(width.unwrap_or(520.0), height.unwrap_or(240.0));
    let (px, py, side) = module_side_position(app, w, h)?;
    let win = ensure_module_window(app, w, h)?;
    let _ = win.set_size(LogicalSize::new(w, h));
    let _ = win.set_position(PhysicalPosition::new(px, py));
    let changed = {
        let mut p = st.palette.lock().unwrap_or_else(|e| e.into_inner());
        let changed = p.module_id.as_deref() != Some(module_id);
        p.module_id = Some(module_id.to_string());
        changed
    };
    show_no_activate(&win);
    if changed {
        let _ = app.emit(EV_PALETTE_MODULE, json!({ "moduleId": module_id }));
    }
    emit_state(app);
    Ok(json!({
        "moduleId": module_id,
        "side": side,
        "width": w.round() as u32,
        "height": h.round() as u32,
    }))
}

/// 模块内容高度变化后调整弹窗尺寸，并重新贴回调色面板旁边。
pub fn resize_module(app: &AppHandle, width: f64, height: f64) -> Result<Value, String> {
    let win = app.get_webview_window(MODULE_LABEL).ok_or("调色模块窗口尚未创建")?;
    if !window_is_visible(&win) {
        return Ok(json!({}));
    }
    let (w, h) = clamp_module_size(width, height);
    let (px, py, side) = module_side_position(app, w, h)?;
    let _ = win.set_size(LogicalSize::new(w, h));
    let _ = win.set_position(PhysicalPosition::new(px, py));
    Ok(json!({ "side": side, "width": w.round() as u32, "height": h.round() as u32 }))
}

/// 关闭模块弹窗。
pub fn close_module(app: &AppHandle) -> Value {
    hide_module_inner(app, true);
    emit_state(app);
    state_json(app)
}

/// 在笔尖/当前光标附近呼出，不抢占当前绘画软件焦点。
pub fn show_at_cursor(app: &AppHandle) -> Result<(), String> {
    let seq = FADE_SEQ.fetch_add(1, Ordering::SeqCst) + 1;
    let win = ensure_palette_window(app)?;
    let cursor = artkit_system::cursor_position();
    if !PALETTE_READY.load(Ordering::SeqCst) {
        schedule_show_when_ready(app.clone(), seq, move |a| {
            finish_show_at_cursor(a, &win, cursor, seq);
        });
        return Ok(());
    }
    finish_show_at_cursor(app, &win, cursor, seq);
    Ok(())
}

fn finish_show_at_cursor(app: &AppHandle, win: &tauri::WebviewWindow, cursor: Option<(i32, i32)>, seq: u64) {
    if FADE_SEQ.load(Ordering::SeqCst) != seq {
        return;
    }
    hide_module_inner(app, true);
    place_near(app, win, cursor, false);
    emit_fade(app, false, true);
    show_no_activate(win);
    // 快捷键呼出只做 90ms 透明度快速渐变，不做缩放/位移动画。
    emit_fade(app, true, false);
    set_visible(app, true);
    emit_state(app);
}

/// 按用户设置决定调色面板的打开位置：默认上次摆放位置，也支持鼠标旁边。
fn show_for_open(app: &AppHandle) -> Result<(), String> {
    let pos = app.state::<AppState>().settings().picker.palette_open_position;
    match pos {
        artkit_settings::PaletteOpenPosition::Cursor => show_at_cursor(app),
        artkit_settings::PaletteOpenPosition::Last => show_saved_or_default(app),
    }
}

/// 长期固定模式：按上次保存的位置显示；首次或位置越界时回到主屏右侧。
pub fn show_saved_or_default(app: &AppHandle) -> Result<(), String> {
    let seq = FADE_SEQ.fetch_add(1, Ordering::SeqCst) + 1;
    let win = ensure_palette_window(app)?;
    if !PALETTE_READY.load(Ordering::SeqCst) {
        let app2 = app.clone();
        schedule_show_when_ready(app.clone(), seq, move |a| {
            if let Some(w) = app2.get_webview_window(PALETTE_LABEL) {
                finish_show_saved_or_default(a, &w, seq);
            }
        });
        return Ok(());
    }
    finish_show_saved_or_default(app, &win, seq);
    Ok(())
}

fn finish_show_saved_or_default(app: &AppHandle, win: &tauri::WebviewWindow, seq: u64) {
    if FADE_SEQ.load(Ordering::SeqCst) != seq {
        return;
    }
    hide_module_inner(app, true);
    let st = app.state::<AppState>();
    let s = st.settings();
    let (lw, lh) = clamp_size(s.picker.palette_width as f64, s.picker.palette_height as f64);
    let saved = s.picker.palette_x.zip(s.picker.palette_y);
    let mut positioned = false;
    if let Some((sx, sy)) = saved {
        let m = monitor_for(&st, sx, sy);
        let scale = m.scale_factor.max(0.5);
        let pw = (lw * scale).round() as i32;
        let ph = (lh * scale).round() as i32;
        let (wx, wy, ww, wh) = if m.work_width > 0 {
            (m.work_x, m.work_y, m.work_width as i32, m.work_height as i32)
        } else {
            (0, 0, m.width as i32, m.height as i32)
        };
        // 只接受完整落在某个显示器工作区内的位置（防止显示器拔掉后窗口丢失）。
        if sx >= wx && sy >= wy && sx + pw <= wx + ww + 2 && sy + ph <= wy + wh + 2 {
            let _ = win.set_size(LogicalSize::new(lw, lh));
            let _ = win.set_position(PhysicalPosition::new(sx, sy));
            positioned = true;
        }
    }
    if !positioned {
        // 默认停靠主屏右侧中部。
        let monitors = st.monitors.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let m = monitors.iter().find(|m| m.is_primary).or_else(|| monitors.first()).cloned().unwrap_or_else(|| monitor_for(&st, 0, 0));
        let scale = m.scale_factor.max(0.5);
        let pw = (lw * scale).round() as i32;
        let ph = (lh * scale).round() as i32;
        let (wx, wy, ww, wh) = if m.work_width > 0 {
            (m.work_x, m.work_y, m.work_width as i32, m.work_height as i32)
        } else {
            (0, 0, m.width as i32, m.height as i32)
        };
        let px = (wx + ww - pw - (24.0 * scale) as i32).max(wx + 4);
        let py = (wy + (wh - ph) / 2).max(wy + 4);
        let _ = win.set_size(LogicalSize::new(lw, lh));
        let _ = win.set_position(PhysicalPosition::new(px, py));
    }
    {
        let mut p = st.palette.lock().unwrap_or_else(|e| e.into_inner());
        p.hidden_by_no_drawing = false;
    }
    emit_fade(app, false, true);
    show_no_activate(win);
    emit_fade(app, true, false);
    set_visible(app, true);
    emit_state(app);
}

pub fn hide(app: &AppHandle) {
    hide_with_flag(app, false);
}

fn hide_with_flag(app: &AppHandle, by_no_drawing: bool) {
    HOLD_SEQ.fetch_add(1, Ordering::SeqCst);
    HOLDING.store(false, Ordering::SeqCst);
    let seq = FADE_SEQ.fetch_add(1, Ordering::SeqCst) + 1;
    let st = app.state::<AppState>();
    let already_hidden = {
        let mut p = st.palette.lock().unwrap_or_else(|e| e.into_inner());
        let prev = !p.visible;
        p.temp_pinned = false;
        p.visible = false;
        p.hidden_by_no_drawing = by_no_drawing;
        prev
    };
    let win_visible = palette_window_is_visible(app);
    if already_hidden && !win_visible {
        if let Some(win) = app.get_webview_window(PALETTE_LABEL) {
            hide_webview_window(&win);
        }
        hide_module_inner(app, true);
        emit_state(app);
        if by_no_drawing {
            schedule_palette_destroy_if_idle(app.clone(), seq, true);
        }
        return;
    }
    // 快速淡出（约 85ms），淡出结束再由 Win32 真正隐藏窗口；期间若重新呼出则由 FADE_SEQ 取消旧隐藏。
    emit_fade(app, false, false);
    let app2 = app.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(90));
        if FADE_SEQ.load(Ordering::SeqCst) != seq {
            return;
        }
        if let Some(win) = app2.get_webview_window(PALETTE_LABEL) {
            hide_webview_window(&win);
        }
        hide_module_inner(&app2, true);
        emit_state(&app2);
        if by_no_drawing {
            schedule_palette_destroy_if_idle(app2.clone(), seq, true);
        }
    });
}

/// 因绘画软件退出而自动收起后，延迟销毁隐藏的调色面板窗口。
/// 仅当期间没有重新显示（FADE_SEQ 未变）、仍处于自动收起状态且仍无绘画软件运行时销毁；
/// 面板状态/尺寸/位置已持久化，下次自动弹出或手动呼出会按需重新创建。
fn schedule_palette_destroy_if_idle(app: AppHandle, fade_seq: u64, enabled: bool) {
    if !enabled {
        return;
    }
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(AUTO_HIDE_DESTROY_DELAY_SECS));
        if FADE_SEQ.load(Ordering::SeqCst) != fade_seq {
            return;
        }
        let st = app.state::<AppState>();
        if !auto_gate_enabled(&st.settings().picker) || drawing_software_running() {
            return;
        }
        let (waiting_for_drawing, visible) = {
            let p = st.palette.lock().unwrap_or_else(|e| e.into_inner());
            (p.hidden_by_no_drawing, p.visible)
        };
        if !waiting_for_drawing || visible || palette_window_is_visible(&app) {
            return;
        }
        if let Some(win) = app.get_webview_window(PALETTE_LABEL) {
            PALETTE_READY.store(false, Ordering::SeqCst);
            let _ = win.destroy();
            hide_module_inner(&app, true);
            emit_state(&app);
            log::info!("palette: 绘画软件已退出且面板自动收起，销毁隐藏窗口以释放内存");
        }
    });
}

fn palette_window_is_visible(app: &AppHandle) -> bool {
    app.get_webview_window(PALETTE_LABEL)
        .map(|w| window_is_visible(&w))
        .unwrap_or(false)
}

fn reposition_popup_if_open(app: &AppHandle) {
    let Some(mwin) = app.get_webview_window(MODULE_LABEL) else { return };
    if !window_is_visible(&mwin) {
        return;
    }
    let has_module = app
        .state::<AppState>()
        .palette
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .module_id
        .is_some();
    if !has_module {
        return;
    }
    let (Ok(scale), Ok(size)) = (mwin.scale_factor(), mwin.inner_size()) else { return };
    let sf = scale.max(0.5);
    let lw = size.width as f64 / sf;
    let lh = size.height as f64 / sf;
    if let Ok((px, py, _)) = module_side_position(app, lw, lh) {
        let _ = mwin.set_position(PhysicalPosition::new(px, py));
    }
}

/// 保存当前窗口位置与逻辑尺寸（拖动 / 缩放后由前端防抖调用）。
pub fn save_bounds(app: &AppHandle) {
    let Some(win) = app.get_webview_window(PALETTE_LABEL) else { return };
    let (Ok(scale), Ok(size), Ok(pos)) = (win.scale_factor(), win.inner_size(), win.outer_position()) else {
        return;
    };
    let sf = scale.max(0.5);
    let lw = (size.width as f64 / sf).clamp(MIN_W, MAX_W);
    let lh = (size.height as f64 / sf).clamp(MIN_H, MAX_H);
    // 自定义标题栏没有系统关闭按钮兜底：把窗口夹回当前显示器工作区，
    // 避免面板被拖出屏幕后右上角的关闭按钮不可见、无法关闭。
    let st = app.state::<AppState>();
    let (wx, wy, ww, wh) = monitor_work_area(&st, pos.x + size.width as i32 / 2, pos.y + size.height as i32 / 2);
    let pw = size.width as i32;
    let ph = size.height as i32;
    let pad = (4.0 * sf).round() as i32;
    let px = pos.x.clamp(wx + pad, (wx + ww - pw - pad).max(wx + pad));
    let py = pos.y.clamp(wy + pad, (wy + wh - ph - pad).max(wy + pad));
    if px != pos.x || py != pos.y {
        let _ = win.set_position(PhysicalPosition::new(px, py));
    }
    persist_settings(app, |p| {
        p.palette_width = lw.round() as u32;
        p.palette_height = lh.round() as u32;
        p.palette_x = Some(px);
        p.palette_y = Some(py);
    });
    reposition_popup_if_open(app);
    emit_state(app);
}

/// 预设 / 自定义面板长度与宽度（逻辑像素）。
pub fn set_size(app: &AppHandle, width: Option<f64>, height: Option<f64>) -> Result<Value, String> {
    let Some(win) = app.get_webview_window(PALETTE_LABEL) else {
        // 面板尚未创建（懒加载）：只保存尺寸配置，等首次呼出时按新尺寸创建，避免为一个隐藏窗口拉起 WebView2。
        let s = app.state::<AppState>().settings();
        let (nw, nh) = clamp_size(
            width.unwrap_or(s.picker.palette_width as f64),
            height.unwrap_or(s.picker.palette_height as f64),
        );
        persist_settings(app, |p| {
            p.palette_width = nw.round() as u32;
            p.palette_height = nh.round() as u32;
        });
        emit_state(app);
        return Ok(state_json(app));
    };
    let st = app.state::<AppState>();
    let visible = st.palette.lock().unwrap_or_else(|e| e.into_inner()).visible;
    let s = st.settings();
    let (cur_w, cur_h) = clamp_size(s.picker.palette_width as f64, s.picker.palette_height as f64);
    let (nw, nh) = clamp_size(width.unwrap_or(cur_w), height.unwrap_or(cur_h));
    // 保持窗口左上角不动并限制在工作区内（尤其是从较长面板缩回时）。
    let scale = win.scale_factor().unwrap_or(1.0).max(0.5);
    if let Ok(pos) = win.outer_position() {
        let m = monitor_for(&st, pos.x, pos.y);
        let (wx, wy, ww, wh) = if m.work_width > 0 {
            (m.work_x, m.work_y, m.work_width as i32, m.work_height as i32)
        } else {
            (0, 0, m.width as i32, m.height as i32)
        };
        let pw = (nw * scale).round() as i32;
        let ph = (nh * scale).round() as i32;
        let px = pos.x.clamp(wx + 4, (wx + ww - pw - 4).max(wx + 4));
        let py = pos.y.clamp(wy + 4, (wy + wh - ph - 4).max(wy + 4));
        // 尺寸未变化时不重复 set_size；左上角无需纠正时不重复 set_position，消除调尺寸时的窗口抖动回环。
        let cur_size = win.inner_size().ok();
        if cur_size
            .map(|s| (s.width as i32 - pw).abs() > 1 || (s.height as i32 - ph).abs() > 1)
            .unwrap_or(true)
        {
            let _ = win.set_size(LogicalSize::new(nw, nh));
        }
        if (px - pos.x).abs() > 1 || (py - pos.y).abs() > 1 {
            let _ = win.set_position(PhysicalPosition::new(px, py));
        }
        persist_settings(app, |p| {
            p.palette_width = nw.round() as u32;
            p.palette_height = nh.round() as u32;
            // 隐藏时（例如首次加载时按内容自适应高度）窗口还停在初始位置，不能覆盖固定模式记住的位置。
            if visible {
                p.palette_x = Some(px);
                p.palette_y = Some(py);
            }
        });
    } else {
        let _ = win.set_size(LogicalSize::new(nw, nh));
        persist_settings(app, |p| {
            p.palette_width = nw.round() as u32;
            p.palette_height = nh.round() as u32;
        });
    }
    if let Some(w) = app.get_webview_window(PALETTE_LABEL) {
        let _ = w.set_always_on_top(true);
    }
    reposition_popup_if_open(app);
    emit_state(app);
    Ok(state_json(app))
}

/// 切换固定模式："hold" | "temp" | "long"。
pub fn set_pin_mode(app: &AppHandle, mode: &str) -> Result<Value, String> {
    let st = app.state::<AppState>();
    match mode {
        "temp" => {
            st.palette.lock().unwrap_or_else(|e| e.into_inner()).temp_pinned = true;
            persist_settings(app, |p| p.palette_pinned = false);
            if !st.palette.lock().unwrap_or_else(|e| e.into_inner()).visible {
                show_for_open(app)?;
            }
        }
        "long" => {
            if let Some(win) = app.get_webview_window(PALETTE_LABEL) {
                if let (Ok(scale), Ok(size), Ok(pos)) = (win.scale_factor(), win.inner_size(), win.outer_position()) {
                    let sf = scale.max(0.5);
                    let lw = (size.width as f64 / sf).clamp(MIN_W, MAX_W);
                    let lh = (size.height as f64 / sf).clamp(MIN_H, MAX_H);
                    persist_settings(app, |p| {
                        p.palette_width = lw.round() as u32;
                        p.palette_height = lh.round() as u32;
                        p.palette_x = Some(pos.x);
                        p.palette_y = Some(pos.y);
                    });
                }
            }
            st.palette.lock().unwrap_or_else(|e| e.into_inner()).temp_pinned = false;
            persist_settings(app, |p| p.palette_pinned = true);
            let auto = st.settings().picker.palette_auto_show_on_drawing;
            if auto {
                ensure_drawing_gate_watch(app);
                if app.get_webview_window(PALETTE_LABEL).is_none() && !drawing_software_running() {
                    spawn_palette_prewarm(app.clone(), Duration::from_millis(120));
                }
            }
            if !st.palette.lock().unwrap_or_else(|e| e.into_inner()).visible {
                // 用户手动选择常驻应立即显示，不再被“打开绘画软件自动弹出”的门控拦住。
                show_for_open(app)?;
            }
        }
        "hold" => {
            st.palette.lock().unwrap_or_else(|e| e.into_inner()).temp_pinned = false;
            st.palette.lock().unwrap_or_else(|e| e.into_inner()).hidden_by_no_drawing = false;
            persist_settings(app, |p| p.palette_pinned = false);
            hide(app);
        }
        other => return Err(format!("未知的固定模式：{other}")),
    }
    emit_state(app);
    Ok(state_json(app))
}

/// 主界面「打开调色面板」按钮：忽略按键保持逻辑，直接显示。
pub fn open(app: &AppHandle) -> Result<Value, String> {
    let st = app.state::<AppState>();
    let long = st.settings().picker.palette_pinned;
    if long {
        let visible = st.palette.lock().unwrap_or_else(|e| e.into_inner()).visible;
        if visible {
            hide(app);
        } else {
            show_for_open(app)?;
        }
    } else {
        show_for_open(app)?;
    }
    Ok(state_json(app))
}

/// 设置「仅绘画软件运行时允许快捷键呼出」，持久化并广播状态。
pub fn set_drawing_only(app: &AppHandle, enabled: bool) -> Value {
    persist_settings(app, |p| p.palette_drawing_only = enabled);
    emit_state(app);
    state_json(app)
}

/// 设置「打开绘画软件自动弹出调色面板」，持久化并立即生效（独立于常驻/跟随呼出方式）。
/// 开启：检测到绘画软件运行自动弹出调色面板，全部退出后自动收起并延迟销毁隐藏窗口；
/// 关闭：不随绘画软件自动弹出/收起，清除自动收起状态并销毁已经隐藏的自动面板，不影响手动呼出。
pub fn set_auto_show_on_drawing(app: &AppHandle, enabled: bool) -> Value {
    persist_settings(app, |p| p.palette_auto_show_on_drawing = enabled);
    let st = app.state::<AppState>();
    if !enabled {
        let was_waiting = {
            let mut p = st.palette.lock().unwrap_or_else(|e| e.into_inner());
            let was = p.hidden_by_no_drawing;
            p.hidden_by_no_drawing = false;
            was
        };
        if was_waiting && !palette_window_is_visible(app) {
            if let Some(win) = app.get_webview_window(PALETTE_LABEL) {
                let _ = win.destroy();
                hide_module_inner(app, true);
            }
        }
    } else {
        ensure_drawing_gate_watch(app);
        if drawing_software_running() {
            let should_show = {
                let p = st.palette.lock().unwrap_or_else(|e| e.into_inner());
                !p.visible && !p.hidden_by_pick
            };
            if should_show {
                if let Err(e) = show_saved_or_default(app) {
                    log::warn!("palette: 开启绘画软件自动弹出后显示调色面板失败: {e}");
                }
            }
        } else {
            let should_hide = {
                let p = st.palette.lock().unwrap_or_else(|e| e.into_inner());
                !p.hidden_by_pick && (p.visible || palette_window_is_visible(app))
            };
            if should_hide {
                hide_with_flag(app, true);
            } else {
                st.palette
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .hidden_by_no_drawing = true;
                if app.get_webview_window(PALETTE_LABEL).is_none() {
                    spawn_palette_prewarm(app.clone(), Duration::from_millis(120));
                }
            }
        }
    }
    emit_state(app);
    state_json(app)
}

/// 设置调色面板外观：主题（跟随系统/深色/浅色）、自定义窗口、背景效果（纯色/高斯模糊/玻璃质感）。
pub fn set_appearance(
    app: &AppHandle,
    theme: Option<String>,
    custom_layout: Option<bool>,
    background: Option<String>,
    follow_anchor: Option<String>,
    open_position: Option<String>,
) -> Result<Value, String> {
    let parsed_theme = match theme.as_deref() {
        None => None,
        Some("system") => Some(artkit_settings::PaletteTheme::System),
        Some("dark") => Some(artkit_settings::PaletteTheme::Dark),
        Some("light") => Some(artkit_settings::PaletteTheme::Light),
        Some(other) => return Err(format!("未知的主题：{other}")),
    };
    let parsed_bg = match background.as_deref() {
        None => None,
        Some("solid") => Some(artkit_settings::PaletteBackground::Solid),
        Some("blur") => Some(artkit_settings::PaletteBackground::Blur),
        Some("glass") => Some(artkit_settings::PaletteBackground::Glass),
        Some("transparent") => Some(artkit_settings::PaletteBackground::Transparent),
        Some(other) => return Err(format!("未知的背景效果：{other}")),
    };
    let parsed_anchor = match follow_anchor.as_deref() {
        None => None,
        Some("auto") => Some(artkit_settings::PaletteFollowAnchor::Auto),
        Some("right") => Some(artkit_settings::PaletteFollowAnchor::Right),
        Some("left") => Some(artkit_settings::PaletteFollowAnchor::Left),
        Some("above") => Some(artkit_settings::PaletteFollowAnchor::Above),
        Some("below") => Some(artkit_settings::PaletteFollowAnchor::Below),
        Some(other) => return Err(format!("未知的跟随位置：{other}")),
    };
    let parsed_open_position = match open_position.as_deref() {
        None => None,
        Some("last") => Some(artkit_settings::PaletteOpenPosition::Last),
        Some("cursor") => Some(artkit_settings::PaletteOpenPosition::Cursor),
        Some(other) => return Err(format!("未知的调色面板打开位置：{other}")),
    };
    persist_settings(app, |p| {
        if let Some(t) = parsed_theme {
            p.palette_theme = t;
        }
        if let Some(v) = custom_layout {
            p.palette_custom_layout = v;
        }
        if let Some(b) = parsed_bg {
            p.palette_background = b;
        }
        if let Some(a) = parsed_anchor {
            p.palette_follow_anchor = a;
        }
        if let Some(pos) = parsed_open_position {
            p.palette_open_position = pos;
        }
    });
    emit_state(app);
    Ok(state_json(app))
}

fn sanitize_column(list: Vec<String>, seen: &mut std::collections::HashSet<String>) -> Vec<String> {
    let mut out = Vec::new();
    for raw in list {
        let id = raw.trim().to_string();
        if id.is_empty() || id.len() > 64 || seen.contains(&id) {
            continue;
        }
        if out.len() >= 40 {
            break;
        }
        seen.insert(id.clone());
        out.push(id);
    }
    out
}

fn sanitize_layout(left: Vec<String>, right: Vec<String>) -> artkit_settings::PaletteLayout {
    let mut seen = std::collections::HashSet::new();
    let left = sanitize_column(left, &mut seen);
    let right = sanitize_column(right, &mut seen);
    artkit_settings::PaletteLayout { left, right }
}

/// 保存调色面板左右两栏的模块布局（宿主控制台与调色面板共用）。
pub fn set_layout(app: &AppHandle, left: Vec<String>, right: Vec<String>) -> Result<Value, String> {
    let next = sanitize_layout(left, right);
    persist_settings(app, |p| p.palette_layout = next);
    emit_state(app);
    Ok(state_json(app))
}

/// 把当前调色面板布局保存为自定义预设（同名覆盖，最多 12 个，不内置预设）。
pub fn save_preset(app: &AppHandle, name: &str) -> Result<Value, String> {
    let name: String = name.trim().chars().take(16).collect();
    if name.is_empty() {
        return Err("请输入预设名称".into());
    }
    let st = app.state::<AppState>();
    let snapshot = st.settings();
    let layout = snapshot.picker.palette_layout.clone();
    if layout.left.is_empty() && layout.right.is_empty() {
        return Err("面板为空，先把至少一个模块拖到左/右面板再保存预设".into());
    }
    let mut presets = snapshot.picker.palette_presets.clone();
    if let Some(existing) = presets.iter_mut().find(|p| p.name == name) {
        existing.layout = layout;
    } else {
        if presets.len() >= 12 {
            return Err("自定义预设最多 12 个，请先删除不用的预设".into());
        }
        let seq = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);
        presets.push(artkit_settings::PalettePreset {
            id: format!("custom-{seq}"),
            name,
            layout,
        });
    }
    persist_settings(app, |p| p.palette_presets = presets);
    emit_state(app);
    Ok(state_json(app))
}

pub fn delete_preset(app: &AppHandle, id: &str) -> Result<Value, String> {
    persist_settings(app, |p| p.palette_presets.retain(|x| x.id != id));
    emit_state(app);
    Ok(state_json(app))
}

pub fn apply_preset(app: &AppHandle, id: &str) -> Result<Value, String> {
    let st = app.state::<AppState>();
    let snapshot = st.settings();
    let preset = snapshot
        .picker
        .palette_presets
        .iter()
        .find(|p| p.id == id)
        .cloned()
        .ok_or_else(|| "预设不存在或已被删除".to_string())?;
    let next = sanitize_layout(preset.layout.left, preset.layout.right);
    persist_settings(app, |p| p.palette_layout = next);
    emit_state(app);
    Ok(state_json(app))
}

pub fn set_live_sync(app: &AppHandle, enabled: bool) -> Result<Value, String> {
    persist_settings(app, |p| p.palette_live_sync = enabled);
    emit_state(app);
    Ok(state_json(app))
}

#[cfg(windows)]
fn shortcut_vk(canonical: &str) -> Option<i32> {
    let key = canonical.rsplit('+').next()?.trim().to_ascii_uppercase();
    if key.len() == 1 {
        let b = key.as_bytes()[0];
        if b.is_ascii_alphanumeric() {
            return Some(b as i32); // VK for A-Z / 0-9
        }
        let punct = match key.as_str() {
            "`" | "~" => Some(0xC0),
            "-" | "_" => Some(0xBD),
            "=" | "+" => Some(0xBB),
            "[" | "{" => Some(0xDB),
            "]" | "}" => Some(0xDD),
            "\\" | "|" => Some(0xDC),
            ";" | ":" => Some(0xBA),
            "'" | "\"" => Some(0xDE),
            "," | "<" => Some(0xBC),
            "." | ">" => Some(0xBE),
            "/" | "?" => Some(0xBF),
            _ => None,
        };
        if punct.is_some() {
            return punct;
        }
    }
    if let Some(rest) = key.strip_prefix('F') {
        if let Ok(n) = rest.parse::<i32>() {
            if (1..=24).contains(&n) {
                return Some(0x70 + n - 1);
            }
        }
    }
    Some(match key.as_str() {
        "SPACE" => 0x20,
        "TAB" => 0x09,
        "ENTER" | "RETURN" => 0x0D,
        "ESC" | "ESCAPE" => 0x1B,
        "BACKSPACE" => 0x08,
        "DELETE" | "DEL" => 0x2E,
        "INSERT" => 0x2D,
        "HOME" => 0x24,
        "END" => 0x23,
        "PAGEUP" => 0x21,
        "PAGEDOWN" => 0x22,
        "LEFT" | "ARROWLEFT" => 0x25,
        "UP" | "ARROWUP" => 0x26,
        "RIGHT" | "ARROWRIGHT" => 0x27,
        "DOWN" | "ARROWDOWN" => 0x28,
        _ => return None,
    })
}

#[cfg(windows)]
fn vk_is_down(vk: i32) -> bool {
    #[link(name = "user32")]
    extern "system" {
        fn GetAsyncKeyState(v_key: i32) -> i16;
    }
    unsafe { (GetAsyncKeyState(vk) as u16 & 0x8000) != 0 }
}

/// 判断快捷键的主键和所有修饰键当前是否都还按着。
#[cfg(windows)]
fn shortcut_keys_down(canonical: &str) -> bool {
    let parts: Vec<&str> = canonical
        .split('+')
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .collect();
    if parts.is_empty() {
        return false;
    }
    let Some(main_vk) = shortcut_vk(canonical) else {
        return false;
    };
    if !vk_is_down(main_vk) {
        return false;
    }
    for part in &parts[..parts.len() - 1] {
        let vk = match part.to_ascii_uppercase().as_str() {
            "ALT" | "OPTION" => 0x12,
            "SHIFT" => 0x10,
            "CTRL" | "CONTROL" => 0x11,
            "SUPER" | "WIN" | "META" | "CMD" | "COMMAND" => 0x5B,
            _ => continue,
        };
        if !vk_is_down(vk) {
            return false;
        }
    }
    true
}

/// 物理按键抬起看门狗：全局快捷键插件在某些键盘/修饰键组合下会漏发 Released，
/// 这里在 hold 模式呼出后直接轮询物理按键状态（主键 + 修饰键），松开任意一个就隐藏。
/// 用代次号绑定本次按下，新的按下 / 隐藏会让旧线程自动退出，避免旧的松开动作把新呼出的面板关掉。
#[cfg(windows)]
fn spawn_hold_watch(app: AppHandle, seq: u64, shortcut: String) {
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(30));
        // WM_HOTKEY 可能早于 GetAsyncKeyState 反映全部修饰键；先等按键确实按下，
        // 超过 450ms 仍未看到按下再按极短点按处理，避免呼出后瞬间闪退。
        let started = Instant::now();
        let mut confirmed = false;
        loop {
            if HOLD_SEQ.load(Ordering::SeqCst) != seq {
                return;
            }
            {
                let st = app.state::<AppState>();
                let long = st.settings().picker.palette_pinned;
                let temp = st.palette.lock().unwrap_or_else(|e| e.into_inner()).temp_pinned;
                if long || temp {
                    if HOLD_SEQ.load(Ordering::SeqCst) == seq {
                        HOLDING.store(false, Ordering::SeqCst);
                    }
                    return;
                }
            }
            let down = shortcut_keys_down(&shortcut);
            if !confirmed {
                if down {
                    confirmed = true;
                } else if started.elapsed() >= Duration::from_millis(450) {
                    if HOLD_SEQ.load(Ordering::SeqCst) != seq {
                        return;
                    }
                    let st = app.state::<AppState>();
                    if st.settings().picker.palette_pinned
                        || st.palette.lock().unwrap_or_else(|e| e.into_inner()).temp_pinned
                    {
                        HOLDING.store(false, Ordering::SeqCst);
                        return;
                    }
                    hide(&app);
                    return;
                } else {
                    std::thread::sleep(Duration::from_millis(18));
                    continue;
                }
            } else if !down {
                std::thread::sleep(Duration::from_millis(22));
                if !shortcut_keys_down(&shortcut) {
                    if HOLD_SEQ.load(Ordering::SeqCst) != seq {
                        return;
                    }
                    let st = app.state::<AppState>();
                    if st.settings().picker.palette_pinned
                        || st.palette.lock().unwrap_or_else(|e| e.into_inner()).temp_pinned
                    {
                        HOLDING.store(false, Ordering::SeqCst);
                        return;
                    }
                    hide(&app);
                    return;
                }
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    });
}

/// 常驻模式按键松开看门狗：长按快捷键时 Windows 会不断重复 WM_HOTKEY / Pressed，
/// 这里只在物理主键完全松开后解除锁存，保证「按一下切换一次」。
#[cfg(windows)]
fn spawn_toggle_release_watch(vk: i32, seq: u64) {
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(25));
        loop {
            if TOGGLE_SEQ.load(Ordering::SeqCst) != seq {
                return;
            }
            if !vk_is_down(vk) {
                std::thread::sleep(Duration::from_millis(15));
                if !vk_is_down(vk) && TOGGLE_SEQ.load(Ordering::SeqCst) == seq {
                    TOGGLE_KEY_DOWN.store(false, Ordering::SeqCst);
                    TOGGLE_VK.store(0, Ordering::SeqCst);
                }
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    });
}

/// 全局快捷键「按下」。
pub fn hotkey_pressed(app: &AppHandle, shortcut: &str) {
    let started = Instant::now();
    let st = app.state::<AppState>();
    if st.settings().picker.palette_drawing_only && !drawing_software_running() {
        log::debug!("palette: 未检测到绘画软件，忽略调色面板快捷键");
        return;
    }
    let s = st.settings();
    let long = s.picker.palette_pinned;
    if long {
        // 常驻模式：按一下切换显示/隐藏；过滤按住不放时系统重复发来的 Pressed。
        #[cfg(windows)]
        if let Some(vk) = shortcut_vk(shortcut) {
            if TOGGLE_KEY_DOWN.load(Ordering::SeqCst) && vk_is_down(vk) {
                return;
            }
            TOGGLE_KEY_DOWN.store(true, Ordering::SeqCst);
            TOGGLE_VK.store(vk, Ordering::SeqCst);
            let seq = TOGGLE_SEQ.fetch_add(1, Ordering::SeqCst) + 1;
            spawn_toggle_release_watch(vk, seq);
        }
        // 防抖：首次呼出若正在准备窗口，用户容易连按；忽略过快的第二次按下，避免刚显示就被关掉。
        let now = now_ms_since_start();
        let last = LAST_TOGGLE_MS.load(Ordering::Relaxed);
        if last != 0 && now.saturating_sub(last) < TOGGLE_DEBOUNCE.as_millis() as u64 {
            log::debug!("palette: 忽略 {}ms 内的重复切换按键", TOGGLE_DEBOUNCE.as_millis());
            return;
        }
        LAST_TOGGLE_MS.store(now.max(1), Ordering::Relaxed);
        HOLD_SEQ.fetch_add(1, Ordering::SeqCst);
        HOLDING.store(false, Ordering::SeqCst);
        let visible = st.palette.lock().unwrap_or_else(|e| e.into_inner()).visible;
        if visible {
            hide(app);
        } else if let Err(e) = show_for_open(app) {
            log::warn!("palette: 显示调色面板失败: {e}");
        }
    } else {
        // 跟随笔尖（跟随鼠标）：只在按住快捷键期间显示，松开后隐藏。
        // Windows 按住快捷键会重复触发 Pressed：按键仍按着时直接忽略，避免反复把面板拉回光标位置。
        #[cfg(windows)]
        if let Some(vk) = shortcut_vk(shortcut) {
            if HOLDING.load(Ordering::SeqCst) && vk_is_down(vk) {
                return;
            }
        }
        let seq = HOLD_SEQ.fetch_add(1, Ordering::SeqCst) + 1;
        HOLDING.store(true, Ordering::SeqCst);
        *HOLD_SHORTCUT.lock().unwrap_or_else(|e| e.into_inner()) = shortcut.to_string();
        if let Err(e) = show_for_open(app) {
            HOLDING.store(false, Ordering::SeqCst);
            log::warn!("palette: 打开调色面板失败: {e}");
        } else {
            #[cfg(windows)]
            {
                if shortcut_vk(shortcut).is_some() {
                    spawn_hold_watch(app.clone(), seq, shortcut.to_string());
                } else {
                    // 不认识的按键交给全局快捷键插件的 Released 事件兜底。
                    HOLDING.store(false, Ordering::SeqCst);
                }
            }
            #[cfg(not(windows))]
            {
                let _ = (shortcut, seq);
            }
        }
    }
    log::info!("palette: 快捷键 {} 处理耗时 {}ms", shortcut, started.elapsed().as_millis());
}

/// 全局快捷键「抬起」：hold 模式自动消失；长期常驻保持显示（下一次按下再切换隐藏）。
pub fn hotkey_released(app: &AppHandle) {
    let st = app.state::<AppState>();
    let long = st.settings().picker.palette_pinned;
    let temp = st.palette.lock().unwrap_or_else(|e| e.into_inner()).temp_pinned;
    if long {
        // 常驻模式：全局快捷键插件的 Released 有时会在物理键仍按住（或系统重复 Pressed
        // 之间）提前到达。此时保留锁存，否则紧跟着的重复 Pressed 会被当成新的一次按键，
        // 把刚呼出的面板立刻关掉。只有物理键确实松开或没有看门狗时才复位锁存。
        #[cfg(windows)]
        {
            let vk = TOGGLE_VK.load(Ordering::SeqCst);
            if vk != 0 && vk_is_down(vk) {
                return;
            }
            TOGGLE_KEY_DOWN.store(false, Ordering::SeqCst);
            TOGGLE_VK.store(0, Ordering::SeqCst);
            TOGGLE_SEQ.fetch_add(1, Ordering::SeqCst);
        }
        return;
    }
    #[cfg(windows)]
    {
        // 跟随模式：若 Released 提前到达但物理键仍按住，交给 hold 看门狗在真正松开时收起；
        // 不能在这里直接隐藏，否则会出现「按下弹出后立刻消失、长按不显示」。
        if HOLDING.load(Ordering::SeqCst) {
            let sc = HOLD_SHORTCUT.lock().unwrap_or_else(|e| e.into_inner()).clone();
            if !sc.is_empty() && shortcut_keys_down(&sc) {
                return;
            }
        }
        TOGGLE_KEY_DOWN.store(false, Ordering::SeqCst);
        TOGGLE_VK.store(0, Ordering::SeqCst);
        TOGGLE_SEQ.fetch_add(1, Ordering::SeqCst);
    }
    if temp {
        return;
    }
    // 即使在极短的点按里 Pressed 还没有被处理，这里也直接收起，保证「没点常驻就不常驻」。
    hide(app);
}

/// 启动恢复：开启「打开绘画软件自动弹出调色面板」时，有绘画软件运行就自动弹出，
/// 未打开绘画软件时先不显示，等绘画软件打开后自动出现；关闭自动弹出时保留手动呼出能力。
/// 所有模式都会在后台预热一个隐藏的调色面板窗口，让首次快捷键呼出直接显示（不再现场冷创建）。
pub fn restore_on_startup(app: &AppHandle) {
    let st = app.state::<AppState>();
    st.palette.lock().unwrap_or_else(|e| e.into_inner()).temp_pinned = false;
    let (pinned, auto) = {
        let s = st.settings();
        (s.picker.palette_pinned, s.picker.palette_auto_show_on_drawing)
    };
    if auto {
        if drawing_software_running() {
            if let Err(e) = show_saved_or_default(app) {
                log::warn!("palette: 启动显示调色面板失败: {e}");
            }
        } else {
            st.palette
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .hidden_by_no_drawing = true;
        }
        ensure_drawing_gate_watch(app);
    } else if pinned {
        st.palette.lock().unwrap_or_else(|e| e.into_inner()).hidden_by_no_drawing = false;
    }
    if app.get_webview_window(PALETTE_LABEL).is_none() {
        spawn_palette_prewarm(app.clone(), PREWARM_DELAY);
    }
}

fn ensure_drawing_gate_watch(app: &AppHandle) {
    if GATE_WATCH_STARTED.swap(true, Ordering::SeqCst) {
        return;
    }
    spawn_drawing_gate_watch(app.clone());
}

/// 绘画软件看门狗：仅在「打开绘画软件自动弹出调色面板」开启时做进程检测。
/// 未检测到绘画软件时每 400ms 检查一次以尽快自动弹出；检测到后放宽到 1.2s 以降低空闲唤醒。
/// 退出绘画软件后自动收起并在 30 秒后销毁隐藏窗口（见 schedule_palette_destroy_if_idle）。
fn spawn_drawing_gate_watch(app: AppHandle) {
    std::thread::spawn(move || {
        let mut last_check: Option<Instant> = None;
        let mut drawing_was_running = false;
        loop {
            let st = app.state::<AppState>();
            let (auto, hidden_no_drawing, hidden_by_pick) = {
                let s = st.settings();
                let p = st.palette.lock().unwrap_or_else(|e| e.into_inner());
                (
                    s.picker.palette_auto_show_on_drawing,
                    p.hidden_by_no_drawing,
                    p.hidden_by_pick,
                )
            };
            if !auto {
                drawing_was_running = false;
                last_check = None;
                if hidden_no_drawing {
                    let mut p = st.palette.lock().unwrap_or_else(|e| e.into_inner());
                    // 关闭自动弹出时清空自动收起标记；自动显示由 set_auto_show_on_drawing 处理。
                    p.hidden_by_no_drawing = false;
                }
                std::thread::sleep(GATE_TICK);
                continue;
            }
            let interval = if drawing_was_running { GATE_POLL_RUNNING } else { GATE_POLL_WAITING };
            if last_check.map_or(true, |t| t.elapsed() >= interval) {
                let running = drawing_software_running();
                last_check = Some(Instant::now());
                if running {
                    if !drawing_was_running {
                        // 绘画软件刚启动：打开自动弹出开关时立即显示调色面板（若不在取色遮罩中）。
                        let should_show = {
                            let p = st.palette.lock().unwrap_or_else(|e| e.into_inner());
                            !p.visible && !p.hidden_by_pick
                        };
                        if should_show && !palette_window_is_visible(&app) {
                            if let Err(e) = show_saved_or_default(&app) {
                                log::warn!("palette: 绘画软件打开后自动弹出调色面板失败: {e}");
                            }
                        }
                    }
                    drawing_was_running = true;
                } else {
                    // 只在“绘画软件从运行变为全部退出”时自动收起；启动时本来就没有绘画软件时
                    // 不隐藏用户手动呼出的面板。
                    if drawing_was_running {
                        let should_hide = {
                            let p = st.palette.lock().unwrap_or_else(|e| e.into_inner());
                            (p.visible || palette_window_is_visible(&app)) && !p.hidden_by_pick
                        };
                        if should_hide {
                            hide_with_flag(&app, true);
                        } else if !hidden_by_pick {
                            let mut p = st.palette.lock().unwrap_or_else(|e| e.into_inner());
                            if !p.visible {
                                p.hidden_by_no_drawing = true;
                            }
                        }
                    }
                    drawing_was_running = false;
                }
            }
            std::thread::sleep(GATE_TICK);
        }
    });
}

/// 取色器功能被禁用 / 卸载时收起面板并清除临时固定（长期固定设置保留）。
pub fn on_picker_unavailable(app: &AppHandle) {
    if let Some(st) = app.try_state::<AppState>() {
        st.palette.lock().unwrap_or_else(|e| e.into_inner()).temp_pinned = false;
    }
    hide(app);
}

/// 打开屏幕取色遮罩前收起调色面板，避免它被截进屏幕快照或压在遮罩上。
pub fn suspend_for_pick(app: &AppHandle) {
    let st = app.state::<AppState>();
    let mut p = st.palette.lock().unwrap_or_else(|e| e.into_inner());
    if p.visible {
        p.hidden_by_pick = true;
        p.visible = false;
        drop(p);
        if let Some(win) = app.get_webview_window(PALETTE_LABEL) {
            hide_webview_window(&win);
        }
        hide_module_inner(app, true);
        emit_state(app);
    }
}

/// 取色结束后恢复：hold 模式保持隐藏；临时 / 长期固定恢复显示。
pub fn resume_after_pick(app: &AppHandle) {
    let st = app.state::<AppState>();
    let (restore, _temp) = {
        let mut p = st.palette.lock().unwrap_or_else(|e| e.into_inner());
        let restore = p.hidden_by_pick;
        p.hidden_by_pick = false;
        (restore, p.temp_pinned)
    };
    if !restore {
        return;
    }
    let long = st.settings().picker.palette_pinned;
    if long || st.palette.lock().unwrap_or_else(|e| e.into_inner()).temp_pinned {
        if let Err(e) = show_for_open(app) {
            log::warn!("palette: 取色后恢复调色面板失败: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capability_covers_palette_and_module_windows() {
        let caps: Value = serde_json::from_str(include_str!("../capabilities/default.json"))
            .expect("capabilities/default.json 必须是合法 JSON");
        let windows: Vec<&str> = caps
            .get("windows")
            .and_then(|v| v.as_array())
            .expect("capability 应包含 windows 列表")
            .iter()
            .filter_map(|v| v.as_str())
            .collect();
        for label in [PALETTE_LABEL, MODULE_LABEL] {
            assert!(
                windows.contains(&label),
                "capabilities/default.json 缺少窗口 `{label}`，该窗口的核心事件/窗口 API 将被 Tauri ACL 拒绝"
            );
        }
    }
}