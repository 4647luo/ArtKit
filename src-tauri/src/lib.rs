//! ArtKit main application (Tauri 2) — a **plugin host**.
//!
//! The host only provides the runtime environment for plugins: application
//! lifecycle, plugin discovery/installation/lifecycle (via
//! `artkit-plugin-manager`), the plugin message bus (`comm.rs`), generic
//! plugin floating windows (`plugin_windows.rs`), the full-screen picking
//! session pipeline (`picker.rs` — system capability adapter), tray, settings,
//! logging and IPC commands. Concrete tool logic lives in plugins.

pub mod commands;
pub mod comm;
pub mod hotkeys;
pub mod palette;
pub mod picker;
pub mod plugin_windows;
pub mod selftest;
pub mod shortcuts;
pub mod state;
pub mod tray;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};

use artkit_core::logging;
use artkit_core::paths::AppPaths;
use artkit_core::{APP_NAME, APP_VERSION, COLOR_PICKER_ID};
use artkit_plugin_manager::{ManagerEvent, PluginManager};
use artkit_settings::SettingsStore;
use artkit_storage::Database;
use serde_json::{json, Value};
use tauri::{AppHandle, Emitter, LogicalSize, Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder, WindowEvent};

use crate::state::{AppState, PaletteState, PickerController, ShortcutState as ShortcutRegState, UpdateState};

fn strip_verbatim(p: PathBuf) -> PathBuf {
    let s = p.to_string_lossy();
    if let Some(rest) = s.strip_prefix(r"\\?\") {
        PathBuf::from(rest)
    } else {
        p
    }
}

/// Finds the plugin store: `ARTKIT_STORE_DIR` → `<exe>/store` →
/// `<resource>/store` → repository `plugins/` (development fallback).
pub fn resolve_store_dir(app: &AppHandle, exe_dir: &Path) -> PathBuf {
    if let Some(p) = std::env::var_os("ARTKIT_STORE_DIR") {
        let p = PathBuf::from(p);
        if p.is_dir() {
            return strip_verbatim(p.canonicalize().unwrap_or(p));
        }
    }
    let next_to_exe = exe_dir.join("store");
    if next_to_exe.is_dir() {
        return next_to_exe;
    }
    if let Ok(res) = app.path().resource_dir() {
        let r = res.join("store");
        if r.is_dir() {
            return r;
        }
    }
    // Only debug/dev builds may fall back to the source tree's `plugins/`. A
    // release build installed by ArtKitSetup has no store: installed features
    // come exclusively from the installer-selected `<exe>/plugins/` packages.
    if cfg!(debug_assertions) {
        // 从 <repo>/target/debug/ArtKit.exe 反推 <repo>/plugins，避免把构建机绝对路径写进二进制。
        if let Some(dev) = exe_dir.parent().and_then(|p| p.parent()).map(|p| p.join("plugins")) {
            if dev.is_dir() {
                return strip_verbatim(dev.canonicalize().unwrap_or(dev));
            }
        }
    }
    next_to_exe
}

/// Registers (or unregisters) all global shortcuts declared by enabled plugins
/// (see `hotkeys.rs`). Kept as a thin wrapper for existing call sites.
pub fn apply_shortcut(app: &AppHandle, register: bool) -> Result<(), String> {
    hotkeys::apply(app, register)
}

/// Shows an error to the user without crashing: toast in the main window
/// (bringing it up when it is hidden in the tray).
pub fn notify_error(app: &AppHandle, message: String) {
    log::warn!("用户提示（错误）: {message}");
    let _ = app.emit("artkit://toast", json!({ "kind": "error", "message": message }));
    if let Some(win) = app.get_webview_window("main") {
        if !win.is_visible().unwrap_or(false) {
            let _ = win.show();
        }
    }
}

pub fn ensure_result_window(app: &AppHandle) -> tauri::Result<WebviewWindow> {
    if let Some(win) = app.get_webview_window("result") {
        return Ok(win);
    }
    let win = WebviewWindowBuilder::new(app, "result", WebviewUrl::App("index.html".into()))
        .title("铜锣烧工具箱 · 取色结果")
        .inner_size(picker::RESULT_W, picker::RESULT_H)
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
        .build()?;
    // Never steal focus from the drawing application when the panel pops up.
    if let Ok(h) = win.hwnd() {
        artkit_system::set_no_activate(h.0 as isize);
    }
    let _ = win.set_size(LogicalSize::new(picker::RESULT_W, picker::RESULT_H));
    Ok(win)
}

fn cleanup_picker_after_plugin_gone(app: &AppHandle) {
    palette::on_picker_unavailable(app);
    let app3 = app.clone();
    tauri::async_runtime::spawn(async move {
        let active = app3.state::<AppState>().picker.is_active().await;
        if active {
            let _ = picker::cancel(&app3).await;
        }
    });
}

fn spawn_manager_events(app: AppHandle) {
    let Some(st) = app.try_state::<AppState>() else { return };
    let mut rx = st.plugins.subscribe();
    tauri::async_runtime::spawn(async move {
        loop {
            match rx.recv().await {
                Ok(ManagerEvent::Notification { plugin_id, event, data }) => {
                    // Plugin-initiated bus message: plugin emits `comm.request`
                    // { action, payload } → host validates and routes it like
                    // any other plugin message (permission + capability table).
                    if event == "comm.request" {
                        let action = data.get("action").and_then(|v| v.as_str()).unwrap_or("").to_string();
                        let payload = data.get("payload").cloned().unwrap_or(Value::Null);
                        let app2 = app.clone();
                        let from = plugin_id.clone();
                        tauri::async_runtime::spawn(async move {
                            let res = comm::send(&app2, Some(from), &action, payload).await;
                            if !res.ok {
                                log::warn!("comm.request {action} 未送达：{}", res.message);
                            }
                        });
                        continue;
                    }
                    let _ = app.emit(
                        "artkit://plugin-event",
                        json!({ "pluginId": plugin_id, "event": event, "data": data }),
                    );
                }
                Ok(ManagerEvent::StateChanged { plugin_id }) => {
                    let _ = app.emit("artkit://plugins-changed", json!({ "pluginId": plugin_id }));
                    // Disabled / uninstalled plugins must not keep floating windows around.
                    // 卸载流程会先删除数据库记录再发 StateChanged，此时 info() 返回 Err，必须按“已移除”处理。
                    let mut disabled_or_removed = false;
                    if let Some(st) = app.try_state::<AppState>() {
                        disabled_or_removed = match st.plugins.info(&plugin_id) {
                            Ok(info) => !info.installed || !info.enabled,
                            Err(_) => true,
                        };
                        if disabled_or_removed {
                            plugin_windows::close_for_plugin(&app, &plugin_id);
                        }
                    } else {
                        plugin_windows::close_for_plugin(&app, &plugin_id);
                    }
                    // The color picker's overlay session is a host system adapter: if the
                    // plugin goes away mid-session, close the overlays and release them.
                    if disabled_or_removed && plugin_id == COLOR_PICKER_ID {
                        cleanup_picker_after_plugin_gone(&app);
                    }
                    // Enable/disable of any plugin re-evaluates its declared global shortcuts.
                    let _ = hotkeys::apply(&app, true);
                    tray::refresh_recent_from_plugin(&app).await;
                }
                Ok(ManagerEvent::Crashed { plugin_id, message }) => {
                    log::error!("功能进程异常退出：{plugin_id} — {message}");
                    plugin_windows::close_for_plugin(&app, &plugin_id);
                    if plugin_id == COLOR_PICKER_ID {
                        cleanup_picker_after_plugin_gone(&app);
                    }
                    let _ = app.emit(
                        "artkit://toast",
                        json!({
                            "kind": "error",
                            "message": format!("功能进程异常退出（{plugin_id}），主程序不受影响；再次使用时会自动重启该功能。")
                        }),
                    );
                    let _ = app.emit("artkit://plugins-changed", json!({ "pluginId": plugin_id }));
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            }
        }
    });
}

fn bootstrap(app: &mut tauri::App) -> Result<(), Box<dyn std::error::Error>> {
    let handle = app.handle().clone();
    // `ARTKIT_DATA_DIR` is a QA/portable override so acceptance tests can run
    // against a throwaway profile without touching the user's real data.
    let data_dir = match std::env::var_os("ARTKIT_DATA_DIR") {
        Some(p) if !p.is_empty() => PathBuf::from(p),
        _ => strip_verbatim(app.path().app_data_dir()?),
    };
    let exe = std::env::current_exe()?;
    let exe_dir = exe.parent().map(|p| p.to_path_buf()).unwrap_or_else(|| PathBuf::from("."));
    let store_dir = resolve_store_dir(&handle, &exe_dir);
    let paths = AppPaths::new(data_dir, exe_dir, store_dir);
    paths.ensure_dirs()?;
    let _ = logging::init(&paths.logs_dir);
    log::info!("==== {APP_NAME} v{APP_VERSION} 启动 ====");
    log::info!(
        "data_dir={} | exe_dir={} | store_dir={}",
        paths.data_dir.display(),
        paths.exe_dir.display(),
        paths.store_dir.display()
    );

    let db = Arc::new(Database::open(&paths.db_path)?);
    let settings_store = SettingsStore::new(paths.settings_path.clone());
    let settings = settings_store.load();
    let _ = settings_store.save(&settings);

    let plugins = PluginManager::new(paths.clone(), db.clone())?;
    plugins.watch_crashes();

    let monitors = artkit_screen_capture::list_monitors().unwrap_or_default();
    log::info!("检测到 {} 台显示器", monitors.len());

    let state = AppState {
        paths,
        db,
        settings_store,
        settings: RwLock::new(settings.clone()),
        settings_write: Mutex::new(()),
        plugins: plugins.clone(),
        picker: PickerController::new(),
        palette: Mutex::new(PaletteState::default()),
        plugin_windows: Mutex::new(std::collections::HashMap::new()),
        shortcut: Mutex::new(ShortcutRegState::default()),
        hotkey_state: Mutex::new(crate::hotkeys::HotkeyRegistry::default()),
        updates: Mutex::new(UpdateState::default()),
        monitors: Mutex::new(monitors),
        recent: Mutex::new(Vec::new()),
        result_payload: Mutex::new(None),
        recent_menu: Mutex::new(None),
        tray_present: AtomicBool::new(false),
        shutting_down: AtomicBool::new(false),
    };
    app.manage(state);

    // 启动时默认不再预创建隐藏的调色面板与取色遮罩窗口：WebView2 窗口各自会拉起渲染进程，
    // 未打开面板就常驻会白白占用几百 MB 内存。改为首次呼出 / 取色时由各入口懒创建；
    // 需要排障或回退时可用 ARTKIT_PREWARM_WINDOWS=1 恢复旧的预热行为。
    let prewarm_windows = std::env::var("ARTKIT_PREWARM_WINDOWS").map(|v| v == "1" || v == "true").unwrap_or(false);
    if prewarm_windows {
        if let Err(e) = palette::create_window(&handle) {
            log::warn!("创建调色面板窗口失败: {e}");
        }
        picker::precreate_overlays(&handle);
    }
    palette::restore_on_startup(&handle);

    if settings.general.tray_enabled {
        if let Err(e) = tray::setup_tray(&handle) {
            log::warn!("初始化系统托盘失败: {e}");
        }
    }

    // Launched by Windows autostart: stay in the tray without showing the window.
    // 若用户关闭了托盘图标，则保持主窗口可见，避免自启动后程序“隐身”无法操作。
    if std::env::args().any(|a| a == "--minimized") && settings.general.tray_enabled {
        if let Some(w) = handle.get_webview_window("main") {
            let _ = w.hide();
        }
    }

    // Async startup work: plugin activation, shortcuts, tray recent colors.
    let h2 = handle.clone();
    tauri::async_runtime::spawn(async move {
        spawn_manager_events(h2.clone());
        let st = h2.state::<AppState>();
        // 只常驻启动取色器后端（需要全局快捷键、实时取色与颜色互通）；
        // 其余功能改为首次打开 / 被调用时由 plugin_invoke / deliver 懒激活，避免空转占用内存。
        let failures = st.plugins.restore_enabled_subset(&[COLOR_PICKER_ID]).await;
        for (id, err) in failures {
            log::warn!("功能 {id} 激活失败: {err}");
        }
        let s = st.settings();
        st.plugins
            .broadcast_configure(json!({
                "historyLimit": s.data.history_limit,
                "autoSaveHistory": s.picker.auto_save_history,
            }))
            .await;
        if let Err(e) = apply_shortcut(&h2, true) {
            log::warn!("{e}");
        }
        tray::refresh_recent_from_plugin(&h2).await;
        let _ = h2.emit("artkit://plugins-changed", json!({ "pluginId": Value::Null }));
    });

    Ok(())
}

pub fn run() {
    // Physical-pixel coordinates everywhere: request Per-Monitor-V2 before any window exists.
    artkit_screen_capture::dpi::ensure_per_monitor_v2();

    let builder = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            tray::show_main(app);
        }))
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(|app, shortcut, event| {
                    let app = app.clone();
                    let shortcut = *shortcut;
                    let state = event.state();
                    tauri::async_runtime::spawn(async move {
                        if let Err(e) = hotkeys::dispatch(&app, &shortcut, state).await {
                            notify_error(&app, e);
                        }
                    });
                })
                .build(),
        )
        .plugin(tauri_plugin_clipboard_manager::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            Some(vec!["--minimized"]),
        ))
        .invoke_handler(tauri::generate_handler![
            commands::app_bootstrap,
            commands::update_settings,
            commands::list_plugins,
            commands::plugin_install,
            commands::plugin_install_local,
            commands::plugin_uninstall,
            commands::plugin_enable,
            commands::plugin_disable,
            commands::plugin_update,
            commands::plugin_invoke,
            commands::comm_send,
            commands::plugin_window_open,
            commands::plugin_window_cmd,
            commands::plugin_window_list,
            commands::copy_text,
            commands::picker_begin,
            commands::picker_probe,
            commands::picker_preview,
            commands::picker_confirm,
            commands::picker_cancel,
            commands::picker_session_info,
            commands::result_hide,
            commands::result_pickup,
            commands::palette_get_state,
            commands::palette_open,
            commands::palette_hide,
            commands::palette_open_module,
            commands::palette_resize_module,
            commands::palette_close_module,
            commands::palette_set_pin,
            commands::palette_set_drawing_only,
            commands::palette_set_auto_show_on_drawing,
            commands::palette_set_appearance,
            commands::palette_set_layout,
            commands::palette_save_preset,
            commands::palette_delete_preset,
            commands::palette_apply_preset,
            commands::palette_set_live_sync,
            commands::palette_set_size,
            commands::palette_mark_ready,
            commands::palette_save_bounds,
            commands::palette_focus_main,
            commands::open_main_page,
            commands::open_dir,
            commands::open_url,
            commands::fetch_public_text,
            commands::prepare_feedback_log,
            commands::export_feedback_log,
            commands::open_path_in_explorer,
            commands::uninstall_app,
            commands::dialog_open_folder,
            commands::validate_shortcut,
            commands::list_shortcuts,
            commands::set_plugin_shortcut,
            commands::dialog_open_file,
            commands::dialog_open_files,
            commands::dialog_save_file,
        ])
        .setup(|app| {
            if let Err(e) = bootstrap(app) {
                log::error!("启动初始化失败: {e}");
                eprintln!("铜锣烧工具箱启动失败: {e}");
                return Err(e);
            }
            Ok(())
        })
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                let label = window.label().to_string();
                let app = window.app_handle();
                let Some(st) = app.try_state::<AppState>() else { return };
                if label == "main" {
                    if st.shutting_down.load(Ordering::SeqCst) {
                        return;
                    }
                    let s = st.settings();
                    if s.general.tray_enabled && s.general.minimize_to_tray {
                        api.prevent_close();
                        let _ = window.hide();
                    } else {
                        st.shutting_down.store(true, Ordering::SeqCst);
                        let plugins = st.plugins.clone();
                        tauri::async_runtime::block_on(plugins.shutdown_all());
                        app.exit(0);
                    }
                } else if label.starts_with("overlay-") {
                    // 取色遮罩没有系统标题栏；Alt+F4 等关闭请求应当取消本次取色并隐藏遮罩，
                    // 而不是被 prevent_close 吞掉后毫无反应。
                    api.prevent_close();
                    let app_handle = app.clone();
                    tauri::async_runtime::spawn(async move {
                        if let Err(e) = picker::cancel(&app_handle).await {
                            log::warn!("overlay close: 取消取色失败: {e}");
                        }
                    });
                } else if label == "result" {
                    // 结果面板预创建复用，关闭请求按隐藏处理。
                    api.prevent_close();
                    picker::hide_result(app);
                } else if label == "palette" {
                    // 调色面板不销毁，交给快捷键 / 固定模式管理显隐；Alt+F4 仅隐藏。
                    api.prevent_close();
                    palette::hide(app);
                } else if label == "palette-module" {
                    // 模块弹窗同样预创建复用；隐藏并通知宿主已关闭。
                    api.prevent_close();
                    palette::close_module(app);
                } else if label.starts_with("pw-") {
                    st.plugin_windows.lock().unwrap_or_else(|e| e.into_inner()).remove(&label);
                    let _ = app.emit("artkit://plugin-windows-changed", plugin_windows::list_windows(app, None));
                }
            }
        });

    match builder.build(tauri::generate_context!()) {
        Ok(app) => {
            app.run(|app_handle, event| {
                if let tauri::RunEvent::Exit = event {
                    commands::shutdown_plugins(app_handle);
                    log::info!("==== ArtKit 退出 ====");
                    logging::shutdown();
                }
            });
        }
        Err(e) => {
            eprintln!("铜锣烧工具箱启动失败: {e}");
        }
    }
}
