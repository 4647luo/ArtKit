//! Generic global shortcut manager for host + plugins.
//!
//! Shortcuts are declared by plugins in `manifest.shortcuts`
//! (`{ action, label, default, global }`), so adding a plugin with shortcuts
//! never requires touching the host. Bindings are keyed `"<pluginId>:<action>"`;
//! user overrides live in `settings.hotkeys` (an empty string disables a
//! binding). `picker.start` keeps reading `settings.picker.shortcut` for
//! backwards compatibility with the legacy settings page.
//!
//! Pressing a shortcut either runs the host's own picker pipeline
//! (`picker.start`) or emits `artkit://plugin-action { pluginId, action }` to
//! the frontend, where the owning plugin's UI performs the action through its
//! own backend RPC.

use std::collections::HashMap;

use artkit_settings::AppSettings;
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut, ShortcutState};

use crate::state::AppState;

/// 取色器调色面板（按住呼出 / 松开隐藏；长期固定时切换显示）。
pub const PALETTE_ACTION: &str = "picker.palette";

pub fn binding_key(plugin_id: &str, action: &str) -> String {
    format!("{plugin_id}:{action}")
}

/// Effective shortcut (ArtKit notation) for a manifest declaration, honouring
/// user overrides. Empty string = disabled.
pub fn effective_shortcut(settings: &AppSettings, plugin_id: &str, action: &str, default: &str) -> String {
    let key = binding_key(plugin_id, action);
    if let Some(v) = settings.hotkeys.get(&key) {
        return v.clone();
    }
    if plugin_id == artkit_core::COLOR_PICKER_ID && action == "picker.start" {
        let legacy = settings.picker.shortcut.trim();
        if !legacy.is_empty() {
            return legacy.to_string();
        }
    }
    default.to_string()
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Binding {
    pub key: String,
    pub plugin_id: String,
    pub plugin_name: String,
    pub action: String,
    pub label: String,
    pub default: String,
    /// Configured shortcut in ArtKit notation ("" = disabled by user).
    pub shortcut: String,
    /// ArtKit-notation shortcut currently registered with the OS, if any.
    pub active: Option<String>,
    pub registered: bool,
    pub global: bool,
    pub error: Option<String>,
}

/// Snapshots all shortcut declarations of installed & enabled plugins together
/// with their live registration state.
pub fn list_bindings(app: &AppHandle) -> Vec<Binding> {
    let st = app.state::<AppState>();
    let settings = st.settings();
    let catalog = st.plugins.catalog().unwrap_or_default();
    let state = st.hotkey_state.lock().unwrap_or_else(|e| e.into_inner());
    let mut out = Vec::new();
    for info in catalog {
        if !info.installed || !info.enabled {
            continue;
        }
        for decl in &info.manifest.shortcuts {
            let key = binding_key(&info.manifest.id, &decl.action);
            let shortcut = effective_shortcut(&settings, &info.manifest.id, &decl.action, &decl.default);
            let reg = state.registered.get(&key);
            out.push(Binding {
                key: key.clone(),
                plugin_id: info.manifest.id.clone(),
                plugin_name: info.manifest.name.clone(),
                action: decl.action.clone(),
                label: decl.label.clone(),
                default: decl.default.clone(),
                shortcut,
                active: reg.map(|r| r.1.clone()),
                registered: reg.is_some(),
                global: decl.global,
                error: state.errors.get(&key).cloned(),
            });
        }
    }
    out
}

#[derive(Default)]
pub struct HotkeyRegistry {
    /// binding key → (registered tauri accelerator, canonical ArtKit notation)
    pub registered: HashMap<String, (String, String)>,
    pub errors: HashMap<String, String>,
}

/// Re-registers every global shortcut declared by currently enabled plugins.
/// `register == false` unregisters them all (used on shutdown).
pub fn apply(app: &AppHandle, register: bool) -> Result<(), String> {
    let st = app.state::<AppState>();
    let settings = st.settings();
    let catalog = st.plugins.catalog().unwrap_or_default();
    let gs = app.global_shortcut();

    // 1) Unregister everything previously registered by us.
    {
        let mut state = st.hotkey_state.lock().unwrap_or_else(|e| e.into_inner());
        for (_k, (fmt, _canon)) in state.registered.drain() {
            let _ = gs.unregister(fmt.as_str());
        }
        state.errors.clear();
    }
    // Legacy single-shortcut view kept in sync for `bootstrap.shortcut`.
    {
        let mut sc = st.shortcut.lock().unwrap_or_else(|e| e.into_inner());
        sc.registered = None;
        sc.active_canonical = None;
        sc.action = None;
        sc.error = None;
    }

    let mut first_error: Option<String> = None;
    if register {
        for info in &catalog {
            if !info.installed || !info.enabled {
                continue;
            }
            for decl in &info.manifest.shortcuts {
                if !decl.global {
                    continue;
                }
                let key = binding_key(&info.manifest.id, &decl.action);
                let raw = effective_shortcut(&settings, &info.manifest.id, &decl.action, &decl.default);
                if raw.trim().is_empty() {
                    continue; // disabled by user
                }
                let canonical = match crate::shortcuts::normalize_shortcut(&raw) {
                    Ok(c) => c,
                    Err(e) => {
                        let msg = format!("快捷键 “{raw}” 无效：{e}");
                        st.hotkey_state.lock().unwrap_or_else(|e| e.into_inner()).errors.insert(key, msg.clone());
                        if first_error.is_none() {
                            first_error = Some(msg);
                        }
                        continue;
                    }
                };
                let fmt = crate::shortcuts::to_tauri_shortcut(&canonical);
                match gs.register(fmt.as_str()) {
                    Ok(_) => {
                        st.hotkey_state
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .registered
                            .insert(key.clone(), (fmt.clone(), canonical.clone()));
                        if info.manifest.id == artkit_core::COLOR_PICKER_ID && decl.action == "picker.start" {
                            let mut sc = st.shortcut.lock().unwrap_or_else(|e| e.into_inner());
                            sc.registered = Some(fmt);
                            sc.active_canonical = Some(canonical);
                            sc.action = Some(decl.action.clone());
                        }
                    }
                    Err(e) => {
                        let msg = format!("全局快捷键 {canonical}（{}）注册失败，可能已被其他程序占用（{e}）", decl.label);
                        st.hotkey_state.lock().unwrap_or_else(|e| e.into_inner()).errors.insert(key.clone(), msg.clone());
                        if info.manifest.id == artkit_core::COLOR_PICKER_ID && decl.action == "picker.start" {
                            st.shortcut.lock().unwrap_or_else(|e| e.into_inner()).error = Some(msg.clone());
                        }
                        if first_error.is_none() {
                            first_error = Some(msg);
                        }
                    }
                }
            }
        }
    }
    let info = st.shortcut_info();
    let bindings = list_bindings(app);
    drop(st);
    let _ = app.emit("artkit://shortcut-changed", info);
    let _ = app.emit("artkit://shortcuts-changed", &bindings);
    match first_error {
        Some(e) => Err(e),
        None => Ok(()),
    }
}

/// Called from the global shortcut handler when a registered accelerator fires.
/// `state` distinguishes key-down (default actions) from key-up (the palette's
/// hold-to-show mode hides on release).
pub async fn dispatch(app: &AppHandle, pressed: &Shortcut, state: ShortcutState) -> Result<(), String> {
    let fmt = pressed.to_string();
    let target: Option<(String, String, String)> = {
        let st = app.state::<AppState>();
        let state = st.hotkey_state.lock().unwrap_or_else(|e| e.into_inner());
        state
            .registered
            .iter()
            .find(|(_, (f, _))| {
                // The event's Display form is not byte-identical to what we registered:
                // `shift+alt+KeyC` vs `Alt+Shift+KeyC` (modifier order/case differ), so parse
                // both strings into Shortcut values and compare the resulting accelerators.
                match std::str::FromStr::from_str(f) {
                    Ok(registered) => *pressed == registered,
                    Err(_) => f.eq_ignore_ascii_case(&fmt),
                }
            })
            .map(|(key, (_, canon))| (key.clone(), canon.clone(), String::new()))
    };
    let Some((key, canon, _)) = target else {
        log::warn!("hotkeys: 收到未登记的快捷键 {fmt}");
        return Ok(());
    };

    if key == binding_key(artkit_core::COLOR_PICKER_ID, "picker.start") {
        if state != ShortcutState::Pressed {
            return Ok(());
        }
        return crate::picker::toggle(app).await;
    }
    if key == binding_key(artkit_core::COLOR_PICKER_ID, PALETTE_ACTION) {
        match state {
            ShortcutState::Pressed => crate::palette::hotkey_pressed(app, &canon),
            ShortcutState::Released => crate::palette::hotkey_released(app),
        }
        return Ok(());
    }
    if state != ShortcutState::Pressed {
        return Ok(());
    }
    let (plugin_id, action) = key.split_once(':').unwrap_or(("", ""));
    log::info!("hotkeys: {key} 触发");
    let _ = app.emit(
        "artkit://plugin-action",
        serde_json::json!({ "pluginId": plugin_id, "action": action }),
    );
    Ok(())
}

/// Updates the shortcut bound to `pluginId:action` (None/empty string = disable,
/// `Some(default)` handled by the caller passing the manifest default).
pub fn set_binding(app: &AppHandle, plugin_id: &str, action: &str, shortcut: Option<String>) -> Result<Vec<Binding>, String> {
    let st = app.state::<AppState>();
    let _write = st.settings_write.lock().unwrap_or_else(|e| e.into_inner());
    let old = st.settings();
    let mut next = old.clone();
    let key = binding_key(plugin_id, action);
    let Some(decl) = st
        .plugins
        .catalog()
        .unwrap_or_default()
        .into_iter()
        .find(|p| p.manifest.id == plugin_id)
        .and_then(|p| p.manifest.shortcuts.into_iter().find(|s| s.action == action))
    else {
        return Err(format!("功能未声明快捷键动作：{action}"));
    };

    let raw = shortcut.unwrap_or_default();
    let raw = raw.trim().to_string();
    if raw.is_empty() {
        next.hotkeys.insert(key.clone(), String::new());
        if plugin_id == artkit_core::COLOR_PICKER_ID && action == "picker.start" {
            return Err("开始取色快捷键不能为空".into());
        }
    } else {
        let canonical = crate::shortcuts::normalize_shortcut(&raw)?;
        // Conflict check against other currently registered bindings.
        {
            let catalog = st.plugins.catalog().unwrap_or_default();
            for info in &catalog {
                if !info.installed || !info.enabled {
                    continue;
                }
                for d in &info.manifest.shortcuts {
                    let other_key = binding_key(&info.manifest.id, &d.action);
                    if other_key == key {
                        continue;
                    }
                    let other_raw = effective_shortcut(&old, &info.manifest.id, &d.action, &d.default);
                    if let Ok(other_c) = crate::shortcuts::normalize_shortcut(&other_raw) {
                        if other_c == canonical {
                            return Err(format!("该快捷键已被「{} · {}」占用", info.manifest.name, d.label));
                        }
                    }
                }
            }
        }
        next.hotkeys.insert(key.clone(), canonical.clone());
        if plugin_id == artkit_core::COLOR_PICKER_ID && action == "picker.start" {
            next.picker.shortcut = canonical;
        }
    }
    let _ = decl;

    *st.settings.write().unwrap_or_else(|e| e.into_inner()) = next.clone();
    if let Err(e) = st.settings_store.save(&next) {
        *st.settings.write().unwrap_or_else(|e| e.into_inner()) = old;
        return Err(format!("保存快捷键设置失败：{e}"));
    }
    if let Err(e) = apply(app, true) {
        // Roll back: restore previous settings and re-apply.
        *st.settings.write().unwrap_or_else(|e| e.into_inner()) = old;
        let _ = st.settings_store.save(&st.settings());
        let _ = apply(app, true);
        return Err(e);
    }
    let new_settings = st.settings();
    let _ = app.emit("artkit://settings-changed", &new_settings);
    Ok(list_bindings(app))
}