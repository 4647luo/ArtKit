//! Tauri commands exposed to the React frontend.

use std::io::Read;
use std::sync::atomic::Ordering;
use std::time::Duration;

use artkit_core::{APP_TAGLINE, APP_VERSION};
use artkit_plugin_manager::{ManagerError, PluginInfo};
use artkit_screen_capture::MonitorInfo;
use artkit_settings::AppSettings;
use artkit_storage::now_millis;
use artkit_system::open_in_explorer;
use serde::Serialize;
use serde_json::{json, Value};
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_global_shortcut::GlobalShortcutExt;

use crate::picker;
use crate::state::{AppState, ShortcutInfo, UpdateState};
use crate::{shortcuts, tray};

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Bootstrap {
    pub app_version: String,
    pub app_tagline: String,
    pub settings: AppSettings,
    pub plugins: Vec<PluginInfo>,
    pub monitors: Vec<MonitorInfo>,
    pub data_dir: String,
    pub exe_dir: String,
    pub store_dir: String,
    pub logs_dir: String,
    pub plugin_store_dir: String,
    pub autostart_enabled: bool,
    pub shortcut: ShortcutInfo,
    /// All global shortcut bindings declared by enabled plugins (host + plugins).
    pub shortcuts: Vec<crate::hotkeys::Binding>,
    pub update_state: UpdateState,
    pub platform: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SettingsUpdateResult {
    pub settings: AppSettings,
    pub warnings: Vec<String>,
    pub shortcut: ShortcutInfo,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ShortcutValidation {
    pub ok: bool,
    pub normalized: String,
    pub message: String,
}

#[cfg(windows)]
const AUTOSTART_RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
#[cfg(windows)]
const AUTOSTART_VALUE_NAME: &str = "ArtKit";

/// 开机自启动直接写入 HKCU Run，避免 tauri-plugin-autostart 在部分机器上启用无提示失败。
#[cfg(windows)]
fn windows_autostart_command() -> Result<String, String> {
    let exe = std::env::current_exe().map_err(|e| format!("无法获取程序路径：{e}"))?;
    Ok(format!("\"{}\" --minimized", exe.display()))
}

#[cfg(windows)]
pub fn set_autostart_enabled(enabled: bool) -> Result<(), String> {
    if enabled {
        let cmd = windows_autostart_command()?;
        artkit_system::reg_set_string(AUTOSTART_RUN_KEY, AUTOSTART_VALUE_NAME, &cmd)
    } else {
        match artkit_system::reg_delete_value(AUTOSTART_RUN_KEY, AUTOSTART_VALUE_NAME) {
            Ok(()) => Ok(()),
            // 值本来就不存在视为关闭成功。
            Err(e) if e.contains("找不到指定的注册表项") || e.contains("The system cannot find") => Ok(()),
            Err(e) => Err(e),
        }
    }
}

#[cfg(not(windows))]
fn set_autostart_enabled(enabled: bool) -> Result<(), String> {
    Err(format!("当前平台不支持直接设置开机启动：{enabled}"))
}

#[cfg(windows)]
fn autostart_is_enabled() -> bool {
    artkit_system::reg_get_string(AUTOSTART_RUN_KEY, AUTOSTART_VALUE_NAME).is_some()
}

#[cfg(not(windows))]
fn autostart_is_enabled() -> bool {
    false
}

#[tauri::command]
pub async fn app_bootstrap(app: AppHandle) -> Result<Bootstrap, String> {
    let st = app.state::<AppState>();
    let mut settings = st.settings();
    let plugins = st.plugins.catalog().map_err(|e| e.to_string())?;
    let monitors = st.monitors.lock().unwrap_or_else(|e| e.into_inner()).clone();
    // 开机启动以注册表实际状态为准并自动校错：旧版本可能只把开关存到了 settings.json，
    // 注册表里没有对应项；或程序升级/移动目录后路径过期。启动时按当前设置强制同步。
    #[cfg(windows)]
    let autostart_enabled = if settings.general.launch_at_startup {
        match set_autostart_enabled(true) {
            Ok(()) => true,
            Err(e) => {
                log::warn!("开机自启动写入失败，已关闭该设置: {e}");
                settings.general.launch_at_startup = false;
                *st.settings.write().unwrap_or_else(|e| e.into_inner()) = settings.clone();
                let _ = st.settings_store.save(&settings);
                false
            }
        }
    } else {
        // 用户已关闭开机启动：清掉可能残留的旧注册表项。
        if autostart_is_enabled() {
            let _ = set_autostart_enabled(false);
        }
        false
    };
    #[cfg(not(windows))]
    let autostart_enabled = {
        use tauri_plugin_autostart::ManagerExt;
        app.autolaunch().is_enabled().unwrap_or(settings.general.launch_at_startup)
    };
    // 极简宿主：启动时不再主动调用取色器的业务 RPC（统计/收藏预览由功能自己的页面按需读取）。
    let update_state = st.updates.lock().unwrap_or_else(|e| e.into_inner()).clone();
    Ok(Bootstrap {
        app_version: APP_VERSION.to_string(),
        app_tagline: APP_TAGLINE.to_string(),
        settings,
        plugins,
        monitors,
        data_dir: st.paths.data_dir.to_string_lossy().to_string(),
        exe_dir: st.paths.exe_dir.to_string_lossy().to_string(),
        store_dir: st.paths.store_dir.to_string_lossy().to_string(),
        logs_dir: st.paths.logs_dir.to_string_lossy().to_string(),
        plugin_store_dir: st.paths.store_dir.to_string_lossy().to_string(),
        autostart_enabled,
        shortcut: st.shortcut_info(),
        shortcuts: crate::hotkeys::list_bindings(&app),
        update_state,
        platform: format!("{} {}", std::env::consts::OS, std::env::consts::ARCH),
    })
}

fn apply_autostart(app: &AppHandle, enabled: bool) -> Result<(), String> {
    #[cfg(windows)]
    {
        let _ = app;
        set_autostart_enabled(enabled)
    }
    #[cfg(not(windows))]
    {
        use tauri_plugin_autostart::ManagerExt;
        let al = app.autolaunch();
        if enabled { al.enable() } else { al.disable() }.map_err(|e| e.to_string())
    }
}

#[tauri::command]
pub async fn update_settings(app: AppHandle, settings: AppSettings) -> Result<SettingsUpdateResult, String> {
    update_settings_sync(&app, settings)
}

fn update_settings_sync(app: &AppHandle, incoming: AppSettings) -> Result<SettingsUpdateResult, String> {
    let st = app.state::<AppState>();
    // 主设置页只拥有 general / hotkeys / picker.shortcut；调色面板字段由后端面板命令维护。
    // 持写锁做“读最新快照 → 合并 → 落盘”，避免旧前端快照覆盖调色面板刚保存的字段。
    let _write = st.settings_write.lock().unwrap_or_else(|e| e.into_inner());
    let old = st.settings();
    let mut settings = old.clone();
    settings.general = incoming.general;
    settings.hotkeys = incoming.hotkeys;
    settings.picker.shortcut = incoming.picker.shortcut;
    // 功能设置里的取色器行为项（调色面板字段仍只由后端面板命令维护，避免旧快照覆盖）。
    settings.picker.magnifier_zoom = incoming.picker.magnifier_zoom;
    settings.picker.magnifier_size = incoming.picker.magnifier_size;
    settings.plugins = incoming.plugins;
    settings.data = incoming.data;
    let mut warnings = settings.sanitize();

    // ---- launch at startup ----
    // Windows 下只要开关为开启就重新写入一次注册表，防止运行期间被清理或路径过期。
    let need_autostart_sync = settings.general.launch_at_startup != old.general.launch_at_startup
        || settings.general.launch_at_startup;
    if need_autostart_sync {
        if let Err(e) = apply_autostart(app, settings.general.launch_at_startup) {
            warnings.push(format!("开机启动设置失败：{e}"));
            settings.general.launch_at_startup = old.general.launch_at_startup;
        }
    }

    // ---- persist first (shortcut registration reads settings) ----
    {
        *st.settings.write().unwrap_or_else(|e| e.into_inner()) = settings.clone();
    }
    st.settings_store.save(&settings).map_err(|e| {
        // 落盘失败时回滚内存态与开机启动副作用，避免界面显示与磁盘配置不一致。
        *st.settings.write().unwrap_or_else(|e| e.into_inner()) = old.clone();
        if settings.general.launch_at_startup != old.general.launch_at_startup {
            let _ = apply_autostart(app, old.general.launch_at_startup);
        }
        e.to_string()
    })?;

    // ---- global shortcuts (all bindings declared by enabled plugins) ----
    let shortcut_changed = settings.picker.shortcut != old.picker.shortcut || settings.hotkeys != old.hotkeys;
    if shortcut_changed {
        if let Err(e) = crate::hotkeys::apply(app, true) {
            // Roll back to the previous shortcut configuration.
            *st.settings.write().unwrap_or_else(|e| e.into_inner()) = old.clone();
            let _ = st.settings_store.save(&old);
            // 开机启动的注册表副作用也要一起回滚，避免设置文件与系统状态不一致。
            if settings.general.launch_at_startup != old.general.launch_at_startup {
                let _ = apply_autostart(app, old.general.launch_at_startup);
            }
            let _ = crate::hotkeys::apply(app, true);
            return Err(e);
        }
    }

    // ---- tray ----
    if settings.general.tray_enabled != old.general.tray_enabled {
        if settings.general.tray_enabled {
            if let Err(e) = tray::setup_tray(app) {
                warnings.push(format!("无法启用系统托盘：{e}"));
            }
        } else {
            tray::destroy_tray(app);
        }
    }

    // ---- push picker-related settings to plugins ----
    if settings.data.history_limit != old.data.history_limit
        || settings.picker.auto_save_history != old.picker.auto_save_history
    {
        let plugins = st.plugins.clone();
        let cfg = json!({
            "historyLimit": settings.data.history_limit,
            "autoSaveHistory": settings.picker.auto_save_history,
        });
        tauri::async_runtime::spawn(async move {
            plugins.broadcast_configure(cfg).await;
        });
    }

    let _ = app.emit("artkit://settings-changed", &settings);
    Ok(SettingsUpdateResult { settings, warnings, shortcut: st.shortcut_info() })
}

#[tauri::command]
pub fn list_plugins(app: AppHandle) -> Result<Vec<PluginInfo>, String> {
    app.state::<AppState>().plugins.catalog().map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn plugin_install(app: AppHandle, id: String) -> Result<PluginInfo, String> {
    let st = app.state::<AppState>();
    let outcome = st.plugins.install_from_store(&id).await.map_err(|e| e.to_string())?;
    log::info!("已安装功能 {}（sha256 {}…）", id, &outcome.sha256[..outcome.sha256.len().min(12)]);
    let _ = app.emit("artkit://plugins-changed", json!({ "pluginId": id }));
    Ok(outcome.info)
}

#[tauri::command]
pub async fn plugin_install_local(app: AppHandle, path: String) -> Result<PluginInfo, String> {
    let st = app.state::<AppState>();
    let outcome = st
        .plugins
        .install_from_local(std::path::Path::new(&path))
        .await
        .map_err(|e| e.to_string())?;
    let id = outcome.info.manifest.id.clone();
    log::info!("已从本地功能包安装 {id}（sha256 {}…）", &outcome.sha256[..outcome.sha256.len().min(12)]);
    let _ = app.emit("artkit://plugins-changed", json!({ "pluginId": id }));
    Ok(outcome.info)
}

#[tauri::command]
pub async fn plugin_uninstall(app: AppHandle, id: String, remove_data: Option<bool>) -> Result<(), String> {
    let st = app.state::<AppState>();
    let emit_progress = |percent: f64, message: &str| {
        let _ = app.emit(
            "artkit://uninstall-progress",
            json!({ "pluginId": id, "percent": percent, "message": message }),
        );
    };
    emit_progress(10.0, "正在检查功能依赖…");
    st.plugins.ensure_uninstall_allowed(&id).map_err(|e| e.to_string())?;
    if id == artkit_core::COLOR_PICKER_ID {
        crate::picker::abort_if_active(&app).await;
    }
    emit_progress(35.0, "正在停止功能进程…");
    st.plugins.deactivate(&id).await;
    emit_progress(65.0, "正在删除程序文件并清理登记信息…");
    // User data is preserved unless the user explicitly opts in to deleting it.
    let remove = remove_data.unwrap_or(false);
    st.plugins
        .uninstall(&id, remove)
        .await
        .map_err(|e| e.to_string())?;
    emit_progress(100.0, "功能卸载完成");
    let _ = app.emit("artkit://plugins-changed", json!({ "pluginId": id }));
    Ok(())
}

/// Sends a message to another plugin through the ArtKit host message bus.
/// `from` is the sending plugin's id (permission-checked for `plugin_comm`).
#[tauri::command]
pub async fn comm_send(
    app: AppHandle,
    from: Option<String>,
    action: String,
    payload: Option<Value>,
) -> Result<crate::comm::CommResult, String> {
    Ok(crate::comm::send(&app, from, &action, payload.unwrap_or(Value::Null)).await)
}

/// Opens (or reuses) a floating window contributed by a plugin (`?plugin=<id>&view=<view>`).
#[tauri::command]
pub async fn plugin_window_open(
    app: AppHandle,
    plugin_id: String,
    view: String,
    params: Option<Value>,
    options: Option<Value>,
) -> Result<Value, String> {
    // 必须是 async：同步命令在主线程执行时，创建 WebView2 窗口会等待主线程完成初始化而卡住，
    // 表现为新窗口停在 about:blank 或长期不可见。
    crate::plugin_windows::open(&app, &plugin_id, &view, params.unwrap_or(Value::Null), options)
}

/// Generic multi-file open dialog (used e.g. for batch image import).
#[tauri::command]
pub async fn dialog_open_files(
    app: AppHandle,
    title: Option<String>,
    extensions: Option<Vec<String>>,
) -> Vec<String> {
    use tauri_plugin_dialog::DialogExt;
    let (tx, rx) = tokio::sync::oneshot::channel();
    let mut builder = app.dialog().file();
    if let Some(t) = title {
        builder = builder.set_title(t);
    }
    if let Some(exts) = extensions {
        let owned: Vec<String> = exts.into_iter().filter(|e| !e.trim().is_empty()).collect();
        if !owned.is_empty() {
            let refs: Vec<&str> = owned.iter().map(|s| s.as_str()).collect();
            builder = builder.add_filter("支持的文件", &refs);
        }
    }
    builder.pick_files(move |p| {
        let files = p
            .map(|list| list.into_iter().filter_map(file_path_to_string).collect::<Vec<_>>())
            .unwrap_or_default();
        let _ = tx.send(files);
    });
    rx.await.unwrap_or_default()
}

/// Sends a window command (`setAlwaysOnTop`, `setClickThrough`, `close`) for a plugin window.
#[tauri::command]
pub fn plugin_window_cmd(app: AppHandle, label: String, cmd: String, params: Option<Value>) -> Result<Value, String> {
    crate::plugin_windows::command(&app, &label, &cmd, params)
}

/// Lists open plugin windows, optionally only those of one plugin.
#[tauri::command]
pub fn plugin_window_list(app: AppHandle, plugin_id: Option<String>) -> Vec<Value> {
    crate::plugin_windows::list_windows(&app, plugin_id.as_deref())
}

#[tauri::command]
pub async fn plugin_enable(app: AppHandle, id: String) -> Result<PluginInfo, String> {
    let st = app.state::<AppState>();
    let res = st.plugins.enable(&id).await;
    let _ = app.emit("artkit://plugins-changed", json!({ "pluginId": id }));
    res.map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn plugin_disable(app: AppHandle, id: String) -> Result<PluginInfo, String> {
    let st = app.state::<AppState>();
    if id == artkit_core::COLOR_PICKER_ID {
        crate::picker::abort_if_active(&app).await;
    }
    let res = st.plugins.disable(&id).await.map_err(|e| e.to_string())?;
    let _ = app.emit("artkit://plugins-changed", json!({ "pluginId": id }));
    Ok(res)
}

#[tauri::command]
pub async fn plugin_update(app: AppHandle, id: String) -> Result<PluginInfo, String> {
    let st = app.state::<AppState>();
    if id == artkit_core::COLOR_PICKER_ID {
        crate::picker::abort_if_active(&app).await;
    }
    let outcome = st.plugins.update(&id).await.map_err(|e| e.to_string())?;
    let _ = app.emit("artkit://plugins-changed", json!({ "pluginId": id }));
    Ok(outcome.info)
}

#[tauri::command]
pub async fn plugin_invoke(
    app: AppHandle,
    id: String,
    method: String,
    params: Option<Value>,
    timeout_ms: Option<u64>,
) -> Result<Value, String> {
    let st = app.state::<AppState>();
    let params = params.unwrap_or(Value::Null);
    let timeout = timeout_ms.map(Duration::from_millis);
    match st.plugins.invoke(&id, &method, params.clone(), timeout).await {
        Ok(v) => Ok(v),
        Err(ManagerError::Runtime(msg)) => {
            // The plugin process may have crashed or not been started yet:
            // restart it once for installed & enabled plugins, then retry.
            if let Ok(info) = st.plugins.info(&id) {
                if info.installed && info.enabled && !info.running {
                    st.plugins.activate(&id).await.map_err(|e| e.to_string())?;
                    let _ = app.emit("artkit://plugins-changed", json!({ "pluginId": id }));
                    return st.plugins.invoke(&id, &method, params, timeout).await.map_err(|e| e.to_string());
                }
            }
            Err(msg)
        }
        Err(e) => Err(e.to_string()),
    }
}

#[tauri::command]
pub fn copy_text(app: AppHandle, text: String) -> Result<(), String> {
    picker::write_clipboard(&app, &text)
}

#[tauri::command]
pub async fn picker_begin(app: AppHandle) -> Result<(), String> {
    picker::begin(&app).await
}

#[tauri::command]
pub async fn picker_probe(app: AppHandle, x: i32, y: i32, event_ms: Option<f64>, rpc_sent_at_ms: Option<f64>) -> Result<Value, String> {
    picker::probe(&app, x, y, event_ms, rpc_sent_at_ms).await
}

#[tauri::command]
pub async fn picker_preview(app: AppHandle, x: i32, y: i32) -> Result<Value, String> {
    picker::preview(&app, x, y).await
}

#[tauri::command]
pub async fn picker_confirm(app: AppHandle, x: i32, y: i32, event_ms: Option<f64>) -> Result<Value, String> {
    picker::commit(&app, x, y, event_ms).await
}

#[tauri::command]
pub async fn picker_cancel(app: AppHandle) -> Result<(), String> {
    picker::cancel(&app).await
}

/// Session description for the calling overlay window.
#[tauri::command]
pub fn picker_session_info(app: AppHandle, window: tauri::WebviewWindow) -> Value {
    picker::session_info_for_window(&app, window.label())
}

#[tauri::command]
pub fn result_hide(app: AppHandle) {
    picker::hide_result(&app);
}

/// 结果小窗按需创建后，挂载时取回最近一次载荷（避免事件早于 React 监听注册而丢失）。
#[tauri::command]
pub fn result_pickup(app: AppHandle) -> Option<Value> {
    app.state::<AppState>().result_payload.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

#[tauri::command]
pub fn palette_get_state(app: AppHandle) -> Value {
    crate::palette::state_json(&app)
}

#[tauri::command]
pub async fn palette_open(app: AppHandle) -> Result<Value, String> {
    // 异步命令：首次打开需要创建 WebView2 调色窗口，同步命令会在宿主主线程执行并死锁，
    // 表现为点击「调色面板」后整个应用未响应。
    crate::palette::open(&app)
}

#[tauri::command]
pub fn palette_hide(app: AppHandle) {
    crate::palette::hide(&app);
}

#[tauri::command]
pub async fn palette_open_module(
    app: AppHandle,
    module_id: String,
    width: Option<f64>,
    height: Option<f64>,
) -> Result<Value, String> {
    // 异步命令：模块窗口按需创建 WebView2 时不能阻塞宿主主线程（否则会卡住宿主 UI 与 CDP）。
    crate::palette::open_module(&app, &module_id, width, height)
}

#[tauri::command]
pub fn palette_resize_module(app: AppHandle, width: f64, height: f64) -> Result<Value, String> {
    crate::palette::resize_module(&app, width, height)
}

#[tauri::command]
pub fn palette_close_module(app: AppHandle) -> Value {
    crate::palette::close_module(&app)
}

#[tauri::command]
pub async fn palette_set_pin(app: AppHandle, mode: String) -> Result<Value, String> {
    // 切换固定模式时可能按需创建调色面板 WebView2，必须离开宿主主线程执行。
    crate::palette::set_pin_mode(&app, &mode)
}

#[tauri::command]
pub fn palette_set_drawing_only(app: AppHandle, enabled: bool) -> Value {
    crate::palette::set_drawing_only(&app, enabled)
}

#[tauri::command]
pub fn palette_set_auto_show_on_drawing(app: AppHandle, enabled: bool) -> Value {
    crate::palette::set_auto_show_on_drawing(&app, enabled)
}

#[tauri::command]
pub fn palette_set_appearance(
    app: AppHandle,
    theme: Option<String>,
    custom_layout: Option<bool>,
    background: Option<String>,
    follow_anchor: Option<String>,
    open_position: Option<String>,
) -> Result<Value, String> {
    crate::palette::set_appearance(&app, theme, custom_layout, background, follow_anchor, open_position)
}

#[tauri::command]
pub fn palette_set_layout(app: AppHandle, left: Vec<String>, right: Vec<String>) -> Result<Value, String> {
    crate::palette::set_layout(&app, left, right)
}

#[tauri::command]
pub fn palette_save_preset(app: AppHandle, name: String) -> Result<Value, String> {
    crate::palette::save_preset(&app, &name)
}

#[tauri::command]
pub fn palette_delete_preset(app: AppHandle, id: String) -> Result<Value, String> {
    crate::palette::delete_preset(&app, &id)
}

#[tauri::command]
pub fn palette_apply_preset(app: AppHandle, id: String) -> Result<Value, String> {
    crate::palette::apply_preset(&app, &id)
}

#[tauri::command]
pub fn palette_set_live_sync(app: AppHandle, enabled: bool) -> Result<Value, String> {
    crate::palette::set_live_sync(&app, enabled)
}

#[tauri::command]
pub fn palette_set_size(app: AppHandle, width: Option<f64>, height: Option<f64>) -> Result<Value, String> {
    crate::palette::set_size(&app, width, height)
}

#[tauri::command]
pub fn palette_mark_ready() {
    crate::palette::mark_ready();
}

#[tauri::command]
pub fn palette_save_bounds(app: AppHandle) {
    crate::palette::save_bounds(&app);
}

#[tauri::command]
pub fn palette_focus_main(app: AppHandle) {
    tray::show_main(&app);
}

#[tauri::command]
pub fn open_main_page(app: AppHandle, page: String, params: Option<Value>) {
    tray::show_main_page(&app, &page, params.unwrap_or(Value::Null));
}

#[tauri::command]
pub fn open_dir(app: AppHandle, kind: String) -> Result<(), String> {
    let st = app.state::<AppState>();
    let path = match kind.as_str() {
        "data" => st.paths.data_dir.clone(),
        "logs" => st.paths.logs_dir.clone(),
        "plugins" => st.paths.user_plugins_dir.clone(),
        "store" => st.paths.store_dir.clone(),
        "plugin-data" => st.paths.plugins_data_dir.clone(),
        "install" => st.paths.exe_dir.clone(),
        other => return Err(format!("未知目录类型：{other}")),
    };
    if !path.exists() {
        std::fs::create_dir_all(&path).map_err(|e| e.to_string())?;
    }
    open_in_explorer(&path);
    Ok(())
}

/// 生成问题反馈日志文件（已脱敏，去除用户名与邮箱），返回文件绝对路径。
#[tauri::command]
pub fn prepare_feedback_log(app: AppHandle, extra: Option<String>) -> Result<String, String> {
    let st = app.state::<AppState>();
    let log_dir = st.paths.logs_dir.clone();
    artkit_core::logging::prepare_feedback_bundle(&log_dir, extra.as_deref().unwrap_or(""), APP_VERSION)
        .map(|p| p.to_string_lossy().to_string())
        .map_err(|e| format!("生成日志文件失败：{e}"))
}

/// 生成脱敏反馈日志并另存到用户指定路径（供“下载日志文件”自行发送）。
#[tauri::command]
pub fn export_feedback_log(app: AppHandle, extra: Option<String>, dest: String) -> Result<String, String> {
    let st = app.state::<AppState>();
    let log_dir = st.paths.logs_dir.clone();
    let src = artkit_core::logging::prepare_feedback_bundle(&log_dir, extra.as_deref().unwrap_or(""), APP_VERSION)
        .map_err(|e| format!("生成日志文件失败：{e}"))?;
    let dest_path = std::path::PathBuf::from(dest.trim());
    if let Some(parent) = dest_path.parent() {
        if !parent.exists() {
            std::fs::create_dir_all(parent).map_err(|e| format!("创建保存目录失败：{e}"))?;
        }
    }
    std::fs::copy(&src, &dest_path).map_err(|e| format!("保存日志文件失败：{e}"))?;
    Ok(dest_path.to_string_lossy().to_string())
}

const SUPPORTERS_FETCH_MAX_BYTES: usize = 512 * 1024;

/// 只允许公网 HTTPS 名单链接，避免读取本机/内网地址。
fn validate_public_https_url(raw: &str) -> Result<String, String> {
    let u = raw.trim();
    if u.is_empty() {
        return Err("请填写名单链接".into());
    }
    if u.len() > 2048 {
        return Err("名单链接过长".into());
    }
    if !u.starts_with("https://") {
        return Err("名单链接必须以 https:// 开头".into());
    }
    if u.chars().any(|c| c.is_whitespace() || c.is_control() || matches!(c, '"' | '\'' | '<' | '>')) {
        return Err("名单链接包含非法字符".into());
    }
    let rest = &u["https://".len()..];
    let authority = rest.split(|c| matches!(c, '/' | '?' | '#')).next().unwrap_or("");
    let host_port = authority.rsplit('@').next().unwrap_or("");
    if host_port.starts_with('[') {
        return Err("暂不支持 IPv6 名单链接，请使用域名链接".into());
    }
    let host = host_port.split(':').next().unwrap_or("").to_ascii_lowercase();
    if host.is_empty()
        || !host.contains('.')
        || host.chars().any(|c| !(c.is_ascii_alphanumeric() || c == '.' || c == '-'))
    {
        return Err("名单链接的域名无效".into());
    }
    if host == "localhost"
        || host.ends_with(".localhost")
        || host == "0.0.0.0"
        || host.starts_with("127.")
        || host.starts_with("10.")
        || host.starts_with("192.168.")
        || host.starts_with("169.254.")
    {
        return Err("名单链接不能指向本机或内网地址".into());
    }
    if let Some(second) = host.split('.').nth(1) {
        if host.starts_with("172.") {
            if let Ok(n) = second.parse::<u8>() {
                if (16..=31).contains(&n) {
                    return Err("名单链接不能指向本机或内网地址".into());
                }
            }
        }
    }
    Ok(u.to_string())
}

/// 赞赏名单远程读取：只在用户打开「赞赏」页或点刷新时调用一次；不后台轮询。
#[tauri::command]
pub async fn fetch_public_text(url: String) -> Result<String, String> {
    let url = validate_public_https_url(&url)?;
    tokio::task::spawn_blocking(move || -> Result<String, String> {
        let agent = ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(5))
            .timeout(Duration::from_secs(10))
            .redirects(3)
            .user_agent(concat!("ArtKit/", env!("CARGO_PKG_VERSION")))
            .build();
        let resp = match agent.get(&url).call() {
            Ok(r) => r,
            Err(ureq::Error::Status(code, _)) => return Err(format!("远程名单返回 HTTP {code}")),
            Err(e) => return Err(format!("获取远程名单失败：{e}")),
        };
        if resp.status() != 200 {
            return Err(format!("远程名单返回 HTTP {}", resp.status()));
        }
        if let Some(len) = resp
            .header("Content-Length")
            .and_then(|s| s.trim().parse::<usize>().ok())
        {
            if len > SUPPORTERS_FETCH_MAX_BYTES {
                return Err("远程名单超过 512 KB 上限".into());
            }
        }
        let mut buf = Vec::new();
        resp.into_reader()
            .take((SUPPORTERS_FETCH_MAX_BYTES + 1) as u64)
            .read_to_end(&mut buf)
            .map_err(|e| format!("读取远程名单失败：{e}"))?;
        if buf.len() > SUPPORTERS_FETCH_MAX_BYTES {
            return Err("远程名单超过 512 KB 上限".into());
        }
        let text = String::from_utf8_lossy(&buf).trim_start_matches('\u{feff}').to_string();
        if text.trim().is_empty() {
            return Err("远程名单内容为空".into());
        }
        Ok(text)
    })
    .await
    .map_err(|e| format!("读取名单任务失败：{e}"))?
}

/// Generic host capability: open an http/https/mailto link in the system default browser.
/// Used by plugins (e.g. Reference Finder "打开来源网页") without needing shell access.
#[tauri::command]
pub fn open_url(url: String) -> Result<(), String> {
    let u = url.trim();
    let lower = u.to_ascii_lowercase();
    if !(lower.starts_with("http://") || lower.starts_with("https://") || lower.starts_with("mailto:")) {
        return Err("只允许打开 http/https/mailto 链接".into());
    }
    if u.chars().any(|c| c == '\n' || c == '\r' || c == '"') {
        return Err("链接包含非法字符".into());
    }
    #[cfg(target_os = "windows")]
    {
        std::process::Command::new("rundll32")
            .args(["url.dll,FileProtocolHandler", u])
            .spawn()
            .map_err(|e| format!("无法打开浏览器：{e}"))?;
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open").arg(u).spawn().map_err(|e| format!("无法打开浏览器：{e}"))?;
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        std::process::Command::new("xdg-open").arg(u).spawn().map_err(|e| format!("无法打开浏览器：{e}"))?;
    }
    Ok(())
}

/// Generic host capability: reveal a file or folder in the system file manager.
#[tauri::command]
pub fn open_path_in_explorer(path: String) -> Result<(), String> {
    let p = std::path::PathBuf::from(path.trim());
    if !p.exists() {
        return Err("路径不存在".into());
    }
    open_in_explorer(&p);
    Ok(())
}

/// Generic host capability: native folder picker. Returns the chosen absolute path or null.
#[tauri::command]
pub async fn dialog_open_folder(app: AppHandle, title: Option<String>) -> Option<String> {
    use tauri_plugin_dialog::DialogExt;
    let (tx, rx) = tokio::sync::oneshot::channel();
    let mut builder = app.dialog().file();
    if let Some(t) = title {
        builder = builder.set_title(t);
    }
    builder.pick_folder(move |p| {
        let _ = tx.send(p.and_then(file_path_to_string));
    });
    rx.await.ok().flatten()
}

#[tauri::command]
pub fn validate_shortcut(app: AppHandle, shortcut: String) -> ShortcutValidation {
    let normalized = match shortcuts::normalize_shortcut(&shortcut) {
        Ok(n) => n,
        Err(e) => return ShortcutValidation { ok: false, normalized: shortcut, message: e },
    };
    let st = app.state::<AppState>();
    {
        let state = st.hotkey_state.lock().unwrap_or_else(|e| e.into_inner());
        if state.registered.values().any(|(_, c)| c == &normalized) {
            return ShortcutValidation { ok: true, normalized, message: "该快捷键当前已生效".into() };
        }
    }
    let fmt = shortcuts::to_tauri_shortcut(&normalized);
    let gs = app.global_shortcut();
    match gs.register(fmt.as_str()) {
        Ok(_) => {
            let _ = gs.unregister(fmt.as_str());
            ShortcutValidation { ok: true, normalized, message: "快捷键可用".into() }
        }
        Err(e) => ShortcutValidation {
            ok: false,
            normalized,
            message: format!("该快捷键可能已被其他程序占用（{e}）"),
        },
    }
}

/// Lists all global shortcut bindings (host + enabled plugins).
#[tauri::command]
pub fn list_shortcuts(app: AppHandle) -> Vec<crate::hotkeys::Binding> {
    crate::hotkeys::list_bindings(&app)
}

/// Sets (or clears, when `shortcut` is empty) the shortcut bound to a plugin action.
/// Normalizes, checks conflicts, persists and re-registers; rolls back on failure.
#[tauri::command]
pub fn set_plugin_shortcut(
    app: AppHandle,
    plugin_id: String,
    action: String,
    shortcut: Option<String>,
) -> Result<Vec<crate::hotkeys::Binding>, String> {
    crate::hotkeys::set_binding(&app, &plugin_id, &action, shortcut)
}

fn file_path_to_string(p: tauri_plugin_dialog::FilePath) -> Option<String> {
    match p {
        tauri_plugin_dialog::FilePath::Path(pb) => Some(pb.to_string_lossy().to_string()),
        tauri_plugin_dialog::FilePath::Url(u) => u.to_file_path().ok().map(|pb| pb.to_string_lossy().to_string()),
    }
}

/// Generic host file-open dialog. Returns the chosen absolute path, or None if cancelled.
#[tauri::command]
pub async fn dialog_open_file(
    app: AppHandle,
    title: Option<String>,
    extensions: Option<Vec<String>>,
) -> Option<String> {
    use tauri_plugin_dialog::DialogExt;
    let (tx, rx) = tokio::sync::oneshot::channel();
    let mut builder = app.dialog().file();
    if let Some(t) = title {
        builder = builder.set_title(t);
    }
    if let Some(exts) = extensions {
        let owned: Vec<String> = exts.into_iter().filter(|e| !e.trim().is_empty()).collect();
        if !owned.is_empty() {
            let refs: Vec<&str> = owned.iter().map(|s| s.as_str()).collect();
            builder = builder.add_filter("支持的文件", &refs);
        }
    }
    builder.pick_file(move |p| {
        let _ = tx.send(p.and_then(file_path_to_string));
    });
    rx.await.ok().flatten()
}

/// Generic host file-save dialog. Returns the chosen absolute path, or None if cancelled.
#[tauri::command]
pub async fn dialog_save_file(
    app: AppHandle,
    title: Option<String>,
    default_name: Option<String>,
    extensions: Option<Vec<String>>,
) -> Option<String> {
    use tauri_plugin_dialog::DialogExt;
    let (tx, rx) = tokio::sync::oneshot::channel();
    let mut builder = app.dialog().file();
    if let Some(t) = title {
        builder = builder.set_title(t);
    }
    if let Some(name) = default_name {
        builder = builder.set_file_name(name);
    }
    if let Some(exts) = extensions {
        let owned: Vec<String> = exts.into_iter().filter(|e| !e.trim().is_empty()).collect();
        if !owned.is_empty() {
            let refs: Vec<&str> = owned.iter().map(|s| s.as_str()).collect();
            builder = builder.add_filter("支持的文件", &refs);
        }
    }
    builder.save_file(move |p| {
        let _ = tx.send(p.and_then(file_path_to_string));
    });
    rx.await.ok().flatten()
}

/// 删除应用：仅允许对真正通过安装程序安装的目录执行（开发目录 / target 产物会被拒绝），
/// 退出后由分离的 PowerShell 清理进程、快捷方式、卸载注册表项、安装目录，按需删除用户数据。
#[tauri::command]
pub async fn uninstall_app(app: AppHandle, remove_data: bool) -> Result<(), String> {
    let st = app.state::<AppState>();
    let exe_dir = st.paths.exe_dir.clone();
    let exe_dir = exe_dir
        .canonicalize()
        .unwrap_or(exe_dir);
    if !exe_dir.join("uninstall.exe").is_file() || !exe_dir.join("install.json").is_file() {
        return Err("当前运行的是开发/测试版本，不是已安装的铜锣烧工具箱，无法执行删除应用。".into());
    }
    let data_dir = st.paths.data_dir.clone();
    let appdata = std::env::var_os("APPDATA").map(std::path::PathBuf::from).unwrap_or_default();
    let userprofile = std::env::var_os("USERPROFILE").map(std::path::PathBuf::from).unwrap_or_default();
    let start_menu = appdata.join(r"Microsoft\Windows\Start Menu\Programs\ArtKit");
    let desktop_lnk = userprofile.join(r"Desktop\ArtKit.lnk");
    let q = |p: &std::path::Path| p.to_string_lossy().replace('\'', "''");
    let mut script = String::from("\u{FEFF}");
    script.push_str("Start-Sleep -Milliseconds 1500; ");
    script.push_str("Get-Process -Name 'ArtKit','artkit-plugin-*' -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue; ");
    script.push_str("Start-Sleep -Milliseconds 350; ");
    script.push_str("Remove-Item -LiteralPath 'HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\ArtKit' -Recurse -Force -ErrorAction SilentlyContinue; ");
    script.push_str(&format!("Remove-Item -LiteralPath '{}' -Recurse -Force -ErrorAction SilentlyContinue; ", q(&start_menu)));
    script.push_str(&format!("Remove-Item -LiteralPath '{}' -Force -ErrorAction SilentlyContinue; ", q(&desktop_lnk)));
    script.push_str(&format!("Remove-Item -LiteralPath '{}' -Recurse -Force -ErrorAction SilentlyContinue; ", q(&exe_dir)));
    if remove_data {
        script.push_str(&format!("Remove-Item -LiteralPath '{}' -Recurse -Force -ErrorAction SilentlyContinue; ", q(&data_dir)));
    }
    script.push_str("Remove-Item -LiteralPath $MyInvocation.MyCommand.Path -Force -ErrorAction SilentlyContinue;");
    let script_path = std::env::temp_dir().join(format!("artkit-uninstall-{}.ps1", std::process::id()));
    std::fs::write(&script_path, script.as_bytes()).map_err(|e| format!("无法准备卸载脚本：{e}"))?;
    {
        let mut cmd = std::process::Command::new("powershell.exe");
        cmd.args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-WindowStyle", "Hidden", "-File", script_path.to_string_lossy().as_ref()]);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const DETACHED_PROCESS: u32 = 0x0000_0008;
            const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
            cmd.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
        }
        cmd.spawn().map_err(|e| format!("无法启动卸载清理进程：{e}"))?;
    }
    let app_for_exit = app.clone();
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(500));
        app_for_exit.exit(0);
    });
    Ok(())
}

/// Called from `RunEvent::Exit` to stop plugin processes cleanly.
pub fn shutdown_plugins(app: &AppHandle) {
    let st = app.state::<AppState>();
    if !st.shutting_down.swap(true, Ordering::SeqCst) {
        tauri::async_runtime::block_on(st.plugins.shutdown_all());
    }
}
#[cfg(test)]
mod tests {
    use super::validate_public_https_url;

    #[test]
    fn public_https_url_validation_blocks_private_targets() {
        assert!(validate_public_https_url("https://cdn.jsdelivr.net/gh/demo/repo@main/supporters.json").is_ok());
        assert!(validate_public_https_url("http://example.com/supporters.json").is_err());
        assert!(validate_public_https_url("https://localhost/supporters.json").is_err());
        assert!(validate_public_https_url("https://127.0.0.1/supporters.json").is_err());
        assert!(validate_public_https_url("https://192.168.1.8/supporters.json").is_err());
        assert!(validate_public_https_url("https://172.20.1.8/supporters.json").is_err());
        assert!(validate_public_https_url("https://example.com/a b.json").is_err());
    }
}
