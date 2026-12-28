//! Color picker orchestration: overlay lifecycle, live probing, commit/cancel
//! and the floating result panel. All pixel work happens in the color-picker
//! plugin process; this module only coordinates windows, clipboard, tray and
//! the previously focused drawing application.

use std::time::Duration;
use std::sync::atomic::{AtomicU64, Ordering};

use artkit_color_engine::ColorInfo;
use artkit_core::COLOR_PICKER_ID;
use artkit_plugin_manager::ManagerError;
use artkit_screen_capture::MonitorInfo;
use artkit_settings::Theme;
use artkit_system::{cursor_position, force_foreground_window, foreground_window, restore_foreground_window, window_pid};
use serde_json::{json, Value};
use tauri::{AppHandle, Emitter, LogicalSize, Manager, PhysicalPosition, PhysicalSize, WebviewUrl, WebviewWindowBuilder};

use crate::state::{ActiveSession, AppState};

pub const EV_PICKER_SESSION: &str = "artkit://picker-session";
pub const EV_COLOR_PICKED: &str = "artkit://color-picked";
pub const EV_RESULT_SHOW: &str = "artkit://result-show";
pub const EV_NAVIGATE: &str = "artkit://navigate";

/// Logical size of the floating result panel（色块 + HEX/RGB + 剪贴板/自动应用状态 + 复制）。
pub const RESULT_W: f64 = 320.0;
pub const RESULT_H: f64 = 212.0;

/// Half-size (in physical pixels) of the patch requested from the plugin.
pub const PATCH_RADIUS: i64 = 7;

pub fn resolved_theme(app: &AppHandle) -> &'static str {
    match app.state::<AppState>().settings().general.theme {
        Theme::Dark => "dark",
        Theme::Light => "light",
        Theme::System => match app.get_webview_window("main").and_then(|w| w.theme().ok()) {
            Some(tauri::Theme::Light) => "light",
            _ => "dark",
        },
    }
}

pub fn write_clipboard(app: &AppHandle, text: &str) -> Result<(), String> {
    use tauri_plugin_clipboard_manager::ClipboardExt;
    app.clipboard().write_text(text.to_string()).map_err(|e| e.to_string())
}

/// Ensures the picker plugin is installed, enabled and has a live process.
async fn ensure_picker_running(st: &AppState) -> Result<(), String> {
    let info = st.plugins.info(COLOR_PICKER_ID).map_err(|e| e.to_string())?;
    if !info.installed {
        return Err("屏幕取色功能尚未安装，请重新运行铜锣烧工具箱安装程序并勾选「取色器」后重试。".into());
    }
    if !info.enabled {
        return Err("屏幕取色功能已禁用，请前往 ArtKit 首页启用后重试。".into());
    }
    if !info.running {
        st.plugins
            .activate(COLOR_PICKER_ID)
            .await
            .map_err(|e| format!("取色器功能启动失败：{e}"))?;
    }
    Ok(())
}

/// Calls a picker method, transparently restarting the plugin process once if
/// it died since the last call (crash isolation).
pub async fn invoke_picker(st: &AppState, method: &str, params: Value, timeout: Duration) -> Result<Value, String> {
    match st.plugins.invoke(COLOR_PICKER_ID, method, params.clone(), Some(timeout)).await {
        Ok(v) => Ok(v),
        Err(ManagerError::Runtime(_)) => {
            ensure_picker_running(st).await?;
            st.plugins
                .invoke(COLOR_PICKER_ID, method, params, Some(timeout))
                .await
                .map_err(|e| e.to_string())
        }
        Err(e) => Err(e.to_string()),
    }
}

fn session_payload(st: &AppState, active: bool, index: usize, monitor: Option<&MonitorInfo>) -> Value {
    let p = st.settings().picker;
    // Physical cursor position lets a freshly shown overlay probe immediately
    // (before the user moves the mouse).
    let cursor = if active { cursor_position().map(|(x, y)| json!([x, y])) } else { None };
    json!({
        "active": active,
        "monitorIndex": index,
        "monitor": monitor,
        "cursor": cursor,
        "options": {
            "zoom": p.magnifier_zoom,
            "sizeScale": p.magnifier_size.scale(),
            "sizeLabel": p.magnifier_size.label(),
            "patchRadius": PATCH_RADIUS,
        }
    })
}

/// Creates (or repositions) the transparent full-screen overlay for monitor `index`.
pub fn ensure_overlay_window(app: &AppHandle, index: usize, m: &MonitorInfo) -> Result<String, String> {
    let label = format!("overlay-{index}");
    let win = match app.get_webview_window(&label) {
        Some(w) => w,
        None => WebviewWindowBuilder::new(app, &label, WebviewUrl::App("index.html?win=overlay".into()))
            .title("铜锣烧工具箱 · 取色取景器")
            .inner_size(
                (m.width as f64 / m.scale_factor.max(0.5)).max(64.0),
                (m.height as f64 / m.scale_factor.max(0.5)).max(64.0),
            )
            .decorations(false)
            .transparent(true)
            .background_color(tauri::window::Color(0, 0, 0, 0))
            .always_on_top(true)
            .skip_taskbar(true)
            .shadow(false)
            .resizable(false)
            .maximizable(false)
            .minimizable(false)
            .visible(false)
            .focused(false)
            .build()
            .map_err(|e| format!("无法创建取色遮罩窗口：{e}"))?,
    };
    // Physical placement keeps mixed-DPI multi-monitor layouts pixel exact.
    let _ = win.set_position(PhysicalPosition::new(m.x, m.y));
    let _ = win.set_size(PhysicalSize::new(m.width.max(64), m.height.max(64)));
    let _ = win.set_position(PhysicalPosition::new(m.x, m.y));
    let _ = win.set_always_on_top(true);
    // Exclude the overlay from desktop capture so live probes can sample the real screen
    // underneath the crosshair/magnifier without picking up ArtKit's own UI.
    #[cfg(windows)]
    if let Ok(h) = win.hwnd() {
        let _ = artkit_screen_capture::exclude_window_from_capture(h.0 as isize);
    }
    Ok(label)
}

/// Re-applies capture exclusion to every overlay and reports whether all succeeded.
fn apply_overlay_capture_exclusion(app: &AppHandle, labels: &[String]) -> bool {
    let mut all_ok = !labels.is_empty();
    for label in labels {
        let mut ok = false;
        if let Some(win) = app.get_webview_window(label) {
            #[cfg(windows)]
            if let Ok(h) = win.hwnd() {
                ok = artkit_screen_capture::exclude_window_from_capture(h.0 as isize);
            }
        }
        if !ok {
            all_ok = false;
            log::warn!("picker: 遮罩 {label} 无法从屏幕捕获中排除，将沿用冻结快照");
        }
    }
    all_ok
}

/// 每次开始取色 / 延迟销毁都会递增；旧的延迟销毁任务看到代次变化立即放弃。
static OVERLAY_SESSION_GEN: AtomicU64 = AtomicU64::new(0);

/// 显示器减少 / 拔插后，销毁当前显示器数量之外残留的 `overlay-{i}` 窗口，释放其隐藏的 WebView2。
fn cleanup_stale_overlays(app: &AppHandle, active_count: usize) {
    for i in active_count..64 {
        if let Some(win) = app.get_webview_window(&format!("overlay-{i}")) {
            let _ = win.destroy();
        }
    }
}

/// 取色会话结束后延迟销毁遮罩窗口以释放 WebView2 内存；短时间内再次取色会沿用已有窗口，
/// 48 秒内无新会话才真正销毁。设置 ARTKIT_KEEP_OVERLAYS=1 可完全保留遮罩窗口换取最快再次呼出。
fn schedule_overlay_dispose(app: &AppHandle, labels: &[String]) {
    if std::env::var("ARTKIT_KEEP_OVERLAYS").map(|v| v == "1" || v == "true").unwrap_or(false) {
        return;
    }
    let gen = OVERLAY_SESSION_GEN.load(Ordering::SeqCst);
    let app = app.clone();
    let labels = labels.to_vec();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_secs(48)).await;
        if OVERLAY_SESSION_GEN.load(Ordering::SeqCst) != gen {
            return;
        }
        if app.state::<AppState>().picker.is_active_fast() {
            return;
        }
        for label in &labels {
            if let Some(win) = app.get_webview_window(label) {
                if !win.is_visible().unwrap_or(false) {
                    let _ = win.destroy();
                }
            }
        }
    });
}

/// Pre-creates overlays for all current monitors so the first hotkey press is instant.
pub fn precreate_overlays(app: &AppHandle) {
    let monitors = app.state::<AppState>().monitors.lock().unwrap_or_else(|e| e.into_inner()).clone();
    for (i, m) in monitors.iter().enumerate() {
        if let Err(e) = ensure_overlay_window(app, i, m) {
            log::warn!("picker: 预创建遮罩失败: {e}");
        }
    }
}

/// Hotkey / tray entry: starts picking, or cancels when a session is active.
pub async fn toggle(app: &AppHandle) -> Result<(), String> {
    let st = app.state::<AppState>();
    if st.picker.is_active().await {
        cancel(app).await?;
        Ok(())
    } else {
        begin(app).await
    }
}

pub async fn begin(app: &AppHandle) -> Result<(), String> {
    // 取消尚未执行的延迟销毁：本次会话继续复用现有遮罩窗口。
    OVERLAY_SESSION_GEN.fetch_add(1, Ordering::SeqCst);
    let st = app.state::<AppState>();
    if st.picker.is_active().await {
        cancel(app).await?;
    }

    ensure_picker_running(&st).await?;
    // Hide the floating panel first so it can never end up inside the snapshot.
    hide_result(app);
    crate::palette::suspend_for_pick(app);
    // Also hide the main window if it is visibly on screen. Starting picking from the ArtKit
    // button used to capture ArtKit's own UI (and treated ArtKit as the foreground app);
    // hiding it reveals the drawing app behind and routes the picked colour correctly.
    let mut main_hidden = false;
    if let Some(main) = app.get_webview_window("main") {
        let visible = main.is_visible().unwrap_or(false);
        let minimized = main.is_minimized().unwrap_or(false);
        if visible && !minimized && main.hide().is_ok() {
            main_hidden = true;
            // Let DWM/Windows finish removing the window before GDI snapshot capture.
            std::thread::sleep(Duration::from_millis(16));
        }
    }

    let prev_fg = foreground_window();
    let res = match invoke_picker(&st, "picker.begin", json!({}), Duration::from_secs(8)).await {
        Ok(r) => r,
        Err(e) => {
            if main_hidden {
                if let Some(main) = app.get_webview_window("main") {
                    let _ = main.show();
                }
            }
            crate::palette::resume_after_pick(app);
            return Err(e);
        }
    };
    let monitors: Vec<MonitorInfo> = match serde_json::from_value(
        res.get("monitors").cloned().unwrap_or(Value::Null),
    ) {
        Ok(m) => m,
        Err(e) => {
            let _ = invoke_picker(&st, "picker.cancel", json!({}), Duration::from_secs(2)).await;
            if main_hidden {
                if let Some(main) = app.get_webview_window("main") {
                    let _ = main.show();
                }
            }
            crate::palette::resume_after_pick(app);
            return Err(format!("取色器返回的显示器信息无效：{e}"));
        }
    };
    if monitors.is_empty() {
        let _ = invoke_picker(&st, "picker.cancel", json!({}), Duration::from_secs(2)).await;
        if main_hidden {
            if let Some(main) = app.get_webview_window("main") {
                let _ = main.show();
            }
        }
        crate::palette::resume_after_pick(app);
        return Err("未检测到可用的显示器".into());
    }
    *st.monitors.lock().unwrap_or_else(|e| e.into_inner()) = monitors.clone();

    let mut labels = Vec::with_capacity(monitors.len());
    for (i, m) in monitors.iter().enumerate() {
        match ensure_overlay_window(app, i, m) {
            Ok(label) => labels.push(label),
            Err(e) => {
                let _ = invoke_picker(&st, "picker.cancel", json!({}), Duration::from_secs(2)).await;
                if main_hidden {
                    if let Some(main) = app.get_webview_window("main") {
                        let _ = main.show();
                    }
                }
                crate::palette::resume_after_pick(app);
                return Err(e);
            }
        }
    }
    // 当前显示器数量之外的旧遮罩（例如副屏被拔掉）立即销毁，避免残留隐藏的 WebView2。
    cleanup_stale_overlays(app, labels.len());
    let live_capture = apply_overlay_capture_exclusion(app, &labels);
    st.picker.set_live_capture(live_capture);
    log::info!("picker: 实时屏幕采样 {}", if live_capture { "已启用（遮罩已从捕获排除）" } else { "不可用，沿用冻结快照" });

    let cursor = cursor_position().unwrap_or((monitors[0].x + 10, monitors[0].y + 10));
    let cursor_monitor = monitors.iter().position(|m| m.contains(cursor.0, cursor.1)).unwrap_or(0);

    // Show overlays on every monitor; focus the one under the cursor so ESC works.
    for (i, label) in labels.iter().enumerate() {
        if let Some(win) = app.get_webview_window(label) {
            let _ = win.set_position(PhysicalPosition::new(monitors[i].x, monitors[i].y));
            let _ = win.set_size(PhysicalSize::new(monitors[i].width.max(64), monitors[i].height.max(64)));
            let _ = win.set_position(PhysicalPosition::new(monitors[i].x, monitors[i].y));
            let _ = win.show();
        }
    }
    if let Some(win) = app.get_webview_window(&labels[cursor_monitor]) {
        let _ = win.set_focus();
        // Windows' foreground lock can silently reject `set_focus()` after the first session
        // (the drawing app was foreground before the hotkey). Without focus the overlay can
        // still draw the live magnifier but the first click is swallowed as an activation click.
        if let Ok(h) = win.hwnd() {
            let ok = force_foreground_window(h.0 as isize);
            log::info!("picker: 遮罩前台焦点 {}", if ok { "已获取" } else { "获取失败（沿用系统当前前台）" });
        }
    }
    for (i, label) in labels.iter().enumerate() {
        let _ = app.emit_to(label.as_str(), EV_PICKER_SESSION, session_payload(&st, true, i, Some(&monitors[i])));
    }

    *st.picker.inner.lock().await = Some(ActiveSession {
        prev_fg,
        cursor_monitor,
        monitor_labels: labels,
        main_hidden,
        started: std::time::Instant::now(),
    });
    st.picker.set_active(true);
    // 实时同步会话：取色遮罩移动时把颜色实时写入取色前的前台绘画软件（或已连接的软件）。
    // 插件端只入队立即返回，真正的写色由插件后台线程合并最新颜色完成，不拖慢放大镜。
    let fg_pid = window_pid(prev_fg);
    if let Err(e) = invoke_picker(
        &st,
        "picker.preview.begin",
        json!({ "foregroundPid": fg_pid, "autoApply": true }),
        Duration::from_millis(3000),
    )
    .await
    {
        log::warn!("picker: 实时预览未能启动（将只在确认时应用颜色）: {e}");
    }
    log::info!(
        "picker: 取色会话开始（{} 台显示器，光标位于 {} @({}, {})）",
        monitors.len(),
        monitors[cursor_monitor].name,
        cursor.0,
        cursor.1
    );
    Ok(())
}

pub async fn probe(app: &AppHandle, x: i32, y: i32, event_ms: Option<f64>, rpc_sent_at_ms: Option<f64>) -> Result<Value, String> {
    let st = app.state::<AppState>();
    if !st.picker.is_active_fast() {
        return Err("取色会话尚未开始".into());
    }
    invoke_picker(
        &st,
        "picker.probe",
        json!({
            "x": x,
            "y": y,
            "eventMs": event_ms,
            "rpcSentAtMs": rpc_sent_at_ms,
            "preview": true,
            "liveCapture": st.picker.live_capture(),
        }),
        Duration::from_millis(2000),
    )
    .await
}

/// Live preview while the pointer moves: sample (x, y) and hand the colour to the plugin's
/// background live writer. Returns immediately after sampling; never waits for the drawing app.
pub async fn preview(app: &AppHandle, x: i32, y: i32) -> Result<Value, String> {
    let st = app.state::<AppState>();
    if !st.picker.is_active_fast() {
        return Err("取色会话尚未开始".into());
    }
    invoke_picker(
        &st,
        "picker.preview",
        json!({ "x": x, "y": y, "liveCapture": st.picker.live_capture() }),
        Duration::from_millis(1200),
    )
    .await
}

/// Session info for an overlay window (used when the overlay finishes loading
/// after the session event was emitted).
pub fn session_info_for_window(app: &AppHandle, label: &str) -> Value {
    let st = app.state::<AppState>();
    let index: usize = label.strip_prefix("overlay-").and_then(|s| s.parse().ok()).unwrap_or(0);
    let monitors = st.monitors.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let monitor = monitors.get(index).cloned();
    let active = st.picker.inner.try_lock().map(|g| g.is_some()).unwrap_or(false);
    session_payload(&st, active, index, monitor.as_ref())
}

fn hide_session_overlays(app: &AppHandle, session: &ActiveSession) {
    for label in &session.monitor_labels {
        let _ = app.emit_to(label.as_str(), EV_PICKER_SESSION, json!({ "active": false }));
        if let Some(win) = app.get_webview_window(label) {
            let _ = win.hide();
        }
    }
}

fn restore_after_session(app: &AppHandle, session: &ActiveSession, restore_fg: bool) {
    if session.main_hidden {
        if let Some(main) = app.get_webview_window("main") {
            let _ = main.show();
        }
    }
    if restore_fg && session.prev_fg != 0 {
        let _ = restore_foreground_window(session.prev_fg);
    }
    crate::palette::resume_after_pick(app);
    schedule_overlay_dispose(app, &session.monitor_labels);
}

fn finish_session(app: &AppHandle, session: ActiveSession, restore_fg: bool) {
    hide_session_overlays(app, &session);
    restore_after_session(app, &session, restore_fg);
}

pub async fn commit(app: &AppHandle, x: i32, y: i32, event_ms: Option<f64>) -> Result<Value, String> {
    let st = app.state::<AppState>();
    let session = st.picker.inner.lock().await.take();
    st.picker.set_active(false);
    let live_capture = st.picker.live_capture();
    st.picker.set_live_capture(false);
    let Some(session) = session else {
        return Err("取色会话尚未开始".into());
    };
    // The window that was foreground before the overlay opened: this is the drawing
    // application the user came from, so the picked colour is applied to exactly that app.
    let fg_pid = window_pid(session.prev_fg);
    // 先收起遮罩并恢复绘画软件前台，但暂不显示 ArtKit 主窗/调色面板：实时采样必须在
    // 这些窗口重新盖住光标之前读取屏幕，保证取到用户点击位置真正的底层像素。
    hide_session_overlays(app, &session);
    if session.prev_fg != 0 {
        let _ = restore_foreground_window(session.prev_fg);
    }
    let res = invoke_picker(
        &st,
        "picker.commit",
        json!({
            "x": x,
            "y": y,
            "format": "hex",
            "saveHistory": true,
            "foregroundPid": fg_pid,
            "autoApply": true,
            "eventMs": event_ms,
            "liveCapture": live_capture,
        }),
        Duration::from_secs(8),
    )
    .await;
    restore_after_session(app, &session, true);
    let res = res?;

    let color: ColorInfo = serde_json::from_value(res.get("color").cloned().unwrap_or(Value::Null))
        .map_err(|e| format!("取色结果解析失败：{e}"))?;
    // 极简取色流程：确认后立即把 HEX 写入系统剪贴板（作为自动应用失败时的兜底）。
    let formatted = color.hex.clone();
    let favorite = res.get("favorite").and_then(|v| v.as_bool()).unwrap_or(false);
    let saved = res.get("saved").and_then(|v| v.as_bool()).unwrap_or(false);

    let mut copied = false;
    match write_clipboard(app, &formatted) {
        Ok(()) => copied = true,
        Err(e) => log::warn!("picker: 写入剪贴板失败: {e}"),
    }

    // Auto-apply outcome from the plugin: applied / not_running / not_connected / failed /
    // clipboard_only. Never upgraded to "applied" on the host side.
    let mut auto_apply = res.get("autoApply").cloned().unwrap_or_else(|| {
        json!({
            "status": "clipboard_only",
            "applied": false,
            "clipboard": copied,
            "fallback": "clipboard",
            "hex": color.hex,
            "message": "仅复制到剪贴板，尚未应用。",
            "targets": [],
            "results": [],
        })
    });
    if let Some(o) = auto_apply.as_object_mut() {
        // The clipboard is written by the host after the plugin returns: report the real
        // result so the UI never claims a copy that did not happen.
        o.insert("clipboard".into(), json!(copied));
    }

    let payload = json!({
        "color": color,
        "hex": color.hex,
        "formatted": formatted,
        "format": "hex",
        "formatLabel": "HEX",
        "copied": copied,
        "favorite": favorite,
        "saved": saved,
        "source": "picker",
        "pickedAt": artkit_storage::now_millis(),
        "autoClose": true,
        "foregroundPid": fg_pid,
        "autoApply": auto_apply,
    });
    crate::tray::push_recent(&st, color.clone());
    let picked_hex = format!("#{:02X}{:02X}{:02X}", color.r, color.g, color.b);
    // 先记录到调色面板状态并广播，再广播取色事件：即使面板窗口在取色期间被隐藏/稍后重建，
    // 重新显示时也会通过状态快照同步到这次取色结果。
    crate::palette::note_picked_color(app, &picked_hex);
    let _ = app.emit(EV_COLOR_PICKED, payload.clone());

    // Refresh the tray "recent colors" submenu from the plugin history.
    let app_for_tray = app.clone();
    tauri::async_runtime::spawn(async move {
        crate::tray::refresh_recent_from_plugin(&app_for_tray).await;
    });

    // 屏幕取色不再自动弹出结果小窗（避免白闪）；颜色已复制剪贴板、写入历史并实时同步绘画软件。
    hide_result(app);
    log::info!(
        "picker: 取色 {}（{}），剪贴板：{}，自动应用：{}（{}），已保存历史：{}",
        color.hex,
        formatted,
        copied,
        payload["autoApply"]["status"].as_str().unwrap_or("?"),
        payload["autoApply"]["message"].as_str().unwrap_or(""),
        saved
    );
    Ok(payload)
}

/// 取色器功能被禁用/更新/卸载前调用：若有活动取色会话，先取消并隐藏遮罩，
/// 避免功能进程退出后全屏覆盖层仍留在屏幕上且确认操作失败。
pub async fn abort_if_active(app: &AppHandle) {
    let st = app.state::<AppState>();
    let active = st.picker.inner.lock().await.is_some();
    if active {
        let _ = cancel(app).await;
    }
}

pub async fn cancel(app: &AppHandle) -> Result<(), String> {
    let st = app.state::<AppState>();
    let session = st.picker.inner.lock().await.take();
    st.picker.set_active(false);
    st.picker.set_live_capture(false);
    if let Some(session) = &session {
        // Dismiss the overlay immediately; restoring the previewed colour inside the plugin
        // may wait for one final write/readback and must not keep the full-screen mask visible.
        for label in &session.monitor_labels {
            let _ = app.emit_to(label.as_str(), EV_PICKER_SESSION, json!({ "active": false }));
            if let Some(win) = app.get_webview_window(label) {
                let _ = win.hide();
            }
        }
    }
    // 取消可能包含把软件前景色恢复为取色前原色的完整写入/回读，给足适配器超时余量。
    let _ = invoke_picker(&st, "picker.cancel", json!({}), Duration::from_secs(5)).await;
    if let Some(session) = session {
        let elapsed_ms = session.started.elapsed().as_millis();
        finish_session(app, session, true);
        log::info!("picker: 取色已取消（用时 {elapsed_ms} ms）");
    }
    Ok(())
}

static RESULT_GEN: AtomicU64 = AtomicU64::new(0);

pub fn hide_result(app: &AppHandle) {
    if let Some(win) = app.get_webview_window("result") {
        let _ = win.hide();
        let gen = RESULT_GEN.load(Ordering::SeqCst);
        // 结果小窗按需创建；隐藏后异步销毁其 WebView2 渲染进程以释放内存。
        // 若这段时间内又被重新呼出（代次变化），则放弃销毁，避免关掉新弹出的面板。
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(Duration::from_millis(150)).await;
            if RESULT_GEN.load(Ordering::SeqCst) != gen {
                return;
            }
            if let Some(w) = app.get_webview_window("result") {
                if !w.is_visible().unwrap_or(false) {
                    let _ = w.destroy();
                }
            }
        });
    }
}

/// Shows the floating result panel next to (x, y) physical cursor coordinates,
/// flipping and clamping so it stays inside the monitor work area.
pub fn show_result_panel(app: &AppHandle, x: i32, y: i32, payload: &Value) -> Result<(), String> {
    RESULT_GEN.fetch_add(1, Ordering::SeqCst);
    let st = app.state::<AppState>();
    let win = crate::ensure_result_window(app).map_err(|e| format!("创建结果面板窗口失败：{e}"))?;
    let monitors = st.monitors.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let monitor = monitors
        .iter()
        .find(|m| m.contains(x, y))
        .or_else(|| monitors.first())
        .cloned();
    let scale = monitor.as_ref().map(|m| m.scale_factor).unwrap_or(1.0);
    let pw = (RESULT_W * scale).round() as i32;
    let ph = (RESULT_H * scale).round() as i32;
    let (wx, wy, ww, wh) = match &monitor {
        Some(m) if m.work_width > 0 => (m.work_x, m.work_y, m.work_width as i32, m.work_height as i32),
        _ => (0, 0, 1920, 1080),
    };
    let gap = (18.0 * scale) as i32;
    let mut px = x + gap;
    let mut py = y + gap + (4.0 * scale) as i32;
    if px + pw > wx + ww - 8 {
        px = x - gap - pw;
    }
    if py + ph > wy + wh - 8 {
        py = y - gap - ph;
    }
    px = px.clamp(wx + 4, (wx + ww - pw - 4).max(wx + 4));
    py = py.clamp(wy + 4, (wy + wh - ph - 4).max(wy + 4));

    let mut p = payload.clone();
    if let Some(obj) = p.as_object_mut() {
        obj.insert("theme".into(), json!(resolved_theme(app)));
        obj.insert("scale".into(), json!(scale));
    }
    *st.result_payload.lock().unwrap_or_else(|e| e.into_inner()) = Some(p.clone());
    let _ = win.set_size(LogicalSize::new(RESULT_W, RESULT_H));
    let _ = win.set_position(PhysicalPosition::new(px, py));
    let _ = app.emit_to("result", EV_RESULT_SHOW, p);
    win.show().map_err(|e| e.to_string())?;
    Ok(())
}

/// Builds the payload used by the tray "recent colors" items.
pub fn recent_payload(color: &ColorInfo, copied: bool) -> Value {
    json!({
        "color": color,
        "hex": color.hex,
        "formatted": color.hex,
        "format": "hex",
        "formatLabel": "HEX",
        "copied": copied,
        "favorite": false,
        "saved": false,
        "source": "tray",
        "pickedAt": artkit_storage::now_millis(),
        "autoClose": true,
        // Re-copying from the tray never writes to a drawing application.
        "autoApply": {
            "status": "clipboard_only",
            "applied": false,
            "clipboard": copied,
            "fallback": "clipboard",
            "hex": color.hex,
            "message": if copied { "仅复制到剪贴板，尚未应用（来自托盘最近颜色）。" } else { "复制失败，尚未应用。" },
            "targets": [],
            "results": [],
        },
    })
}