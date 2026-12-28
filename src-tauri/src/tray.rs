//! Windows system tray: quick access menu with live recent colors.

use std::sync::atomic::Ordering;

use artkit_color_engine::ColorInfo;
use artkit_core::COLOR_PICKER_ID;
use artkit_system::cursor_position;
use serde_json::{json, Value};
use tauri::image::Image;
use tauri::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem, Submenu};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, Wry};

use crate::picker;
use crate::state::AppState;

pub const TRAY_ID: &str = "artkit-main-tray";
const MAX_RECENT: usize = 8;

/// Builds the full tray menu, embedding the current recent-color list.
fn build_menu(app: &AppHandle, recent: &[ColorInfo]) -> tauri::Result<(Menu<Wry>, Submenu<Wry>)> {
    let show_item = MenuItem::with_id(app, "tray.show", "打开 ArtKit", true, None::<&str>)?;
    let pick_item = MenuItem::with_id(app, "tray.pick", "启动取色器", true, None::<&str>)?;
    let recent_menu = Submenu::with_id(app, "tray.recent", "最近取色", true)?;
    if recent.is_empty() {
        let empty = MenuItem::with_id(app, "tray.recent.empty", "暂无取色记录", false, None::<&str>)?;
        recent_menu.append(&empty)?;
    } else {
        for (i, c) in recent.iter().enumerate() {
            let text = format!("● {}   RGB {}, {}, {}", c.hex, c.r, c.g, c.b);
            let item = MenuItem::with_id(app, format!("tray.recent.{i}"), text, true, None::<&str>)?;
            recent_menu.append(&item)?;
        }
    }
    let plugins_item = MenuItem::with_id(app, "tray.plugins", "工具与功能", true, None::<&str>)?;
    let settings_item = MenuItem::with_id(app, "tray.settings", "设置", true, None::<&str>)?;
    let sep1 = PredefinedMenuItem::separator(app)?;
    let sep2 = PredefinedMenuItem::separator(app)?;
    let quit_item = MenuItem::with_id(app, "tray.quit", "退出软件", true, None::<&str>)?;

    let menu = Menu::with_items(
        app,
        &[&show_item, &pick_item, &recent_menu, &sep1, &plugins_item, &settings_item, &sep2, &quit_item],
    )?;
    Ok((menu, recent_menu))
}

pub fn setup_tray(app: &AppHandle) -> tauri::Result<()> {
    let st = app.state::<AppState>();
    if app.tray_by_id(TRAY_ID).is_some() {
        st.tray_present.store(true, Ordering::SeqCst);
        refresh_recent_menu(app);
        return Ok(());
    }

    let recent = st.recent.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let (menu, recent_menu) = build_menu(app, &recent)?;
    let icon = Image::from_bytes(include_bytes!("../icons/32x32.png"))?;

    TrayIconBuilder::with_id(TRAY_ID)
        .icon(icon)
        .tooltip("铜锣烧工具箱 — 专业绘画辅助工具箱")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(on_menu_event)
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = event {
                show_main(tray.app_handle());
            }
        })
        .build(app)?;

    *st.recent_menu.lock().unwrap_or_else(|e| e.into_inner()) = Some(recent_menu);
    st.tray_present.store(true, Ordering::SeqCst);
    Ok(())
}

pub fn destroy_tray(app: &AppHandle) {
    let _ = app.remove_tray_by_id(TRAY_ID);
    let st = app.state::<AppState>();
    *st.recent_menu.lock().unwrap_or_else(|e| e.into_inner()) = None;
    st.tray_present.store(false, Ordering::SeqCst);
}

pub fn show_main(app: &AppHandle) {
    if let Some(win) = app.get_webview_window("main") {
        let _ = win.show();
        let _ = win.unminimize();
        let _ = win.set_focus();
    }
}

pub fn show_main_page(app: &AppHandle, page: &str, params: Value) {
    show_main(app);
    let _ = app.emit(picker::EV_NAVIGATE, json!({ "page": page, "params": params }));
}

/// Inserts a freshly picked color at the front of the recent list.
pub fn push_recent(st: &AppState, color: ColorInfo) {
    let mut list = st.recent.lock().unwrap_or_else(|e| e.into_inner());
    list.retain(|c| c.hex != color.hex);
    list.insert(0, color);
    list.truncate(MAX_RECENT);
}

/// Reloads the tray recent list from the color picker plugin's history.
pub async fn refresh_recent_from_plugin(app: &AppHandle) {
    let st = app.state::<AppState>();
    let Ok(info) = st.plugins.info(COLOR_PICKER_ID) else { return };
    if !info.installed || !info.enabled || !info.running {
        return;
    }
    let Ok(res) = st
        .plugins
        .invoke(COLOR_PICKER_ID, "history.list", json!({ "limit": MAX_RECENT }), Some(std::time::Duration::from_secs(3)))
        .await
    else {
        return;
    };
    let mut colors: Vec<ColorInfo> = Vec::new();
    if let Some(entries) = res.get("entries").and_then(|e| e.as_array()) {
        for e in entries {
            let r = e.get("r").and_then(|v| v.as_u64()).unwrap_or(0) as u8;
            let g = e.get("g").and_then(|v| v.as_u64()).unwrap_or(0) as u8;
            let b = e.get("b").and_then(|v| v.as_u64()).unwrap_or(0) as u8;
            let a = e.get("a").and_then(|v| v.as_u64()).unwrap_or(255) as u8;
            let color = ColorInfo::from_rgba(r, g, b, a);
            if !colors.iter().any(|c| c.hex == color.hex) {
                colors.push(color);
            }
        }
    }
    *st.recent.lock().unwrap_or_else(|e| e.into_inner()) = colors;
    refresh_recent_menu(app);
}

/// Rebuilds the tray menu so the "最近取色" submenu reflects `AppState::recent`.
pub fn refresh_recent_menu(app: &AppHandle) {
    let st = app.state::<AppState>();
    let recent = st.recent.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let Ok((menu, submenu)) = build_menu(app, &recent) else { return };
    if let Some(tray) = app.tray_by_id(TRAY_ID) {
        let _ = tray.set_menu(Some(menu));
    }
    *st.recent_menu.lock().unwrap_or_else(|e| e.into_inner()) = Some(submenu);
}

fn on_menu_event(app: &AppHandle, event: MenuEvent) {
    let id = event.id().as_ref().to_string();
    match id.as_str() {
        "tray.show" => show_main(app),
        "tray.pick" => {
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                if let Err(e) = picker::toggle(&app).await {
                    crate::notify_error(&app, e);
                }
            });
        }
        "tray.plugins" => show_main_page(app, "home", Value::Null),
        "tray.settings" => show_main_page(app, "settings", Value::Null),
        "tray.quit" => {
            let st = app.state::<AppState>();
            st.shutting_down.store(true, Ordering::SeqCst);
            tauri::async_runtime::block_on(st.plugins.shutdown_all());
            app.exit(0);
        }
        other if other.starts_with("tray.recent.") => {
            let index: usize = other.trim_start_matches("tray.recent.").parse().unwrap_or(usize::MAX);
            let st = app.state::<AppState>();
            let color = st.recent.lock().unwrap_or_else(|e| e.into_inner()).get(index).cloned();
            let Some(color) = color else { return };
            let copied = picker::write_clipboard(app, &color.hex).is_ok();
            let payload = picker::recent_payload(&color, copied);
            let (x, y) = cursor_position().unwrap_or((200, 200));
            // 结果小窗按需创建；不能在托盘菜单事件（主线程）里同步建窗，否则会阻塞主线程。
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                if let Err(e) = picker::show_result_panel(&app, x, y, &payload) {
                    log::warn!("tray: 无法显示结果面板: {e}");
                }
            });
        }
        _ => {}
    }
}