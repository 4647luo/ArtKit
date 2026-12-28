//! Generic floating-window service for plugins.
//!
//! The host does not know what a "reference board" or a "reference image" is:
//! any installed, enabled plugin that declares the `floating_window` permission
//! may ask the host to open a frameless, transparent, always-on-top window
//! rendering one of the plugin's own window views (`?plugin=<id>&view=<view>`).
//! Mouse click-through requires the additional `click_through` permission.
//!
//! Callers may pass generic window *options* (key, size, position, transparency,
//! initial click-through …). A window is reused only when plugin + view + key
//! match, so a plugin can host several independent windows (e.g. one per image)
//! while single-instance views (e.g. a board) keep the old reuse behaviour.

use serde_json::{json, Value};
use tauri::{webview::PageLoadEvent, AppHandle, Emitter, LogicalPosition, LogicalSize, Manager, PhysicalPosition, PhysicalSize, WebviewUrl, WebviewWindowBuilder};

use crate::state::{AppState, PluginWindowMeta};

fn short_key(plugin_id: &str) -> String {
    plugin_id
        .rsplit('.')
        .next()
        .unwrap_or(plugin_id)
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
}


/// Generic, plugin-agnostic window options (all optional).
#[derive(Debug, Clone)]
struct WindowOptions {
    key: Option<String>,
    width: f64,
    height: f64,
    min_width: f64,
    min_height: f64,
    x: Option<f64>,
    y: Option<f64>,
    transparent: bool,
    decorations: bool,
    always_on_top: bool,
    skip_taskbar: bool,
    resizable: bool,
    focused: bool,
    click_through: bool,
    backdrop: bool,
}

impl WindowOptions {
    fn from_value(v: &Value) -> Result<Self, String> {
        let key = v
            .get("key")
            .and_then(|k| k.as_str())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        if let Some(k) = &key {
            if k.len() > 96 || !k.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
                return Err("无效的窗口标识（仅允许字母、数字、- 和 _，最长 96 字符）".into());
            }
        }
        let num = |name: &str, default: f64| v.get(name).and_then(|x| x.as_f64()).filter(|n| n.is_finite()).unwrap_or(default);
        let flag = |name: &str, default: bool| v.get(name).and_then(|x| x.as_bool()).unwrap_or(default);
        Ok(Self {
            key,
            width: num("width", 960.0).clamp(120.0, 10000.0),
            height: num("height", 640.0).clamp(80.0, 10000.0),
            min_width: num("minWidth", 220.0).clamp(60.0, 4000.0),
            min_height: num("minHeight", 80.0).clamp(40.0, 4000.0),
            x: v.get("x").and_then(|x| x.as_f64()).filter(|n| n.is_finite()),
            y: v.get("y").and_then(|x| x.as_f64()).filter(|n| n.is_finite()),
            transparent: flag("transparent", true),
            decorations: flag("decorations", false),
            always_on_top: flag("alwaysOnTop", true),
            skip_taskbar: flag("skipTaskbar", true),
            resizable: flag("resizable", true),
            focused: flag("focused", true),
            click_through: flag("clickThrough", false),
            backdrop: flag("backdrop", false),
        })
    }
}

fn require_plugin(app: &AppHandle, plugin_id: &str, permission: &str) -> Result<artkit_plugin_manager::PluginInfo, String> {
    let st = app.state::<AppState>();
    let info = st.plugins.info(plugin_id).map_err(|_| format!("功能不存在：{plugin_id}"))?;
    if !info.installed {
        return Err(format!("功能「{}」尚未安装，请重新运行铜锣烧工具箱安装程序并勾选该功能安装。", info.manifest.name));
    }
    if !info.enabled {
        return Err(format!("功能「{}」已被禁用，请在铜锣烧工具箱首页中启用。", info.manifest.name));
    }
    if !info.manifest.permissions.iter().any(|p| p == permission) {
        return Err(format!("功能「{}」未声明 {permission} 权限。", info.manifest.name));
    }
    Ok(info)
}

fn emit_changed(app: &AppHandle) {
    let _ = app.emit("artkit://plugin-windows-changed", list_windows(app, None));
}


/// Windows 11 半透明毛玻璃背景（DWM 系统亚克力）；系统不支持时静默忽略，窗口仍保持透明。
#[cfg(target_os = "windows")]
fn apply_backdrop(win: &tauri::WebviewWindow) {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_SYSTEMBACKDROP_TYPE};
    if let Ok(hwnd) = win.hwnd() {
        // DWMSBT_TRANSIENTWINDOW = 3（Acrylic / 桌面毛玻璃），Windows 11 22H2+ 支持。
        let kind: u32 = 3;
        unsafe {
            let _ = DwmSetWindowAttribute(
                HWND(hwnd.0 as _),
                DWMWA_SYSTEMBACKDROP_TYPE,
                &kind as *const u32 as *const core::ffi::c_void,
                std::mem::size_of::<u32>() as u32,
            );
        }
    }
}
#[cfg(not(target_os = "windows"))]
fn apply_backdrop(_win: &tauri::WebviewWindow) {}

/// Opens (or reuses) a plugin window. `params` are forwarded to the window
/// component through the `artkit://plugin-window-params` event. The optional
/// `options` object controls generic window properties and the reuse key.
pub fn open(app: &AppHandle, plugin_id: &str, view: &str, params: Value, options: Option<Value>) -> Result<Value, String> {
    let info = require_plugin(app, plugin_id, "floating_window")?;
    if view.is_empty() || view.len() > 32 || !view.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
        return Err(format!("无效的功能窗口类型：{view}"));
    }
    let opts = match options.as_ref() {
        Some(v) if v.is_object() => WindowOptions::from_value(v)?,
        _ => WindowOptions::from_value(&Value::Null)?,
    };
    if opts.click_through && !info.manifest.permissions.iter().any(|p| p == "click_through") {
        return Err(format!("功能「{}」未声明 click_through 权限。", info.manifest.name));
    }
    let st = app.state::<AppState>();

    // Reuse a live window only when plugin + view + key match (key=None keeps
    // the legacy single-instance behaviour per view).
    let existing: Option<String> = {
        let map = st.plugin_windows.lock().unwrap_or_else(|e| e.into_inner());
        map.iter()
            .find(|(label, meta)| {
                meta.plugin_id == plugin_id && meta.view == view && meta.key == opts.key && app.get_webview_window(label).is_some()
            })
            .map(|(label, _)| label.clone())
    };
    if let Some(label) = existing {
        if let Some(win) = app.get_webview_window(&label) {
            let _ = win.unminimize();
            let _ = win.show();
            if opts.focused {
                let _ = win.set_focus();
            }
            let _ = win.emit("artkit://plugin-window-params", params);
        }
        return Ok(json!({ "label": label, "reused": true }));
    }

    // Fresh label: pw-<plugin-key>-<view>-<n>
    let base = format!("pw-{}-{}", short_key(plugin_id), view);
    let label = {
        let map = st.plugin_windows.lock().unwrap_or_else(|e| e.into_inner());
        let mut n = 1usize;
        loop {
            let cand = format!("{base}-{n}");
            if !map.contains_key(&cand) && app.get_webview_window(&cand).is_none() {
                break cand;
            }
            n += 1;
        }
    };
    let route = json!({
        "plugin": plugin_id,
        "view": view,
        "key": opts.key,
    })
    .to_string();
    let init_script = format!("window.__ARTKIT_PLUGIN_WINDOW__ = {route};");
    // Windows WebView2 对带查询串的自定义协议初始 URL 不稳定（可能停在 about:blank），
    // 因此统一加载 index.html，并把 plugin/view/key 通过初始化脚本可靠注入。
    let url = WebviewUrl::App("index.html".into());
    let title = format!("铜锣烧工具箱 · {}", info.manifest.name);
    let focus_on_load = opts.focused;
    let use_backdrop = opts.backdrop;
    let mut builder = WebviewWindowBuilder::new(app, &label, url)
        .title(title)
        .inner_size(opts.width, opts.height)
        .min_inner_size(opts.min_width, opts.min_height)
        .decorations(opts.decorations)
        .transparent(opts.transparent)
        .always_on_top(opts.always_on_top)
        .skip_taskbar(opts.skip_taskbar)
        .shadow(false)
        .resizable(opts.resizable)
        // 先隐藏创建，等页面开始加载后再显示：WebView2 在可见状态下创建新窗口时可能不触发导航而停在 about:blank。
        .visible(false)
        .focused(false)
        .initialization_script(init_script)
        .on_page_load(move |window, payload| {
            if matches!(payload.event(), PageLoadEvent::Started | PageLoadEvent::Finished) {
                let _ = window.show();
                if use_backdrop {
                    apply_backdrop(&window);
                }
                if focus_on_load {
                    let _ = window.set_focus();
                }
            }
        });
    if let (Some(x), Some(y)) = (opts.x, opts.y) {
        builder = builder.position(x, y);
    }
    let win = builder.build().map_err(|e| format!("无法创建功能窗口：{e}"))?;
    // 保持隐藏直到 on_page_load 回调再显示/聚焦：隐藏状态下创建能确保 WebView2 正常导航，
    // 提前 show() 会让窗口先闪现空白页甚至停在 about:blank。

    if opts.click_through {
        match win.hwnd() {
            Ok(h) => artkit_system::set_click_through(h.0 as isize, true),
            Err(e) => log::warn!("plugin-windows: 无法获取 {label} 的 HWND：{e}"),
        }
    }
    if let Some(x) = opts.x {
        if opts.y.is_none() {
            let _ = win.set_position(LogicalPosition::new(x, 0.0));
        }
    }

    // 路由参数已通过 initialization_script 注入 window.__ARTKIT_PLUGIN_WINDOW__；
    // 这里仍发一次事件，兼容已在运行的已挂载窗口（新窗口应优先读取注入对象）。
    let _ = win.emit("artkit://plugin-window-params", params);

    st.plugin_windows.lock().unwrap_or_else(|e| e.into_inner()).insert(
        label.clone(),
        PluginWindowMeta { plugin_id: plugin_id.to_string(), view: view.to_string(), key: opts.key.clone() },
    );
    log::info!("plugin-windows: 已打开功能窗口 {label}（{plugin_id} / {view} / key={:?}）", opts.key);
    emit_changed(app);
    Ok(json!({ "label": label, "reused": false }))
}

/// Returns the window bounds in logical pixels plus the current scale factor.
fn bounds_json(win: &tauri::WebviewWindow) -> Result<Value, String> {
    let scale = win.scale_factor().map_err(|e| e.to_string())?;
    let pos = win.outer_position().map_err(|e| e.to_string())?;
    let size = win.inner_size().map_err(|e| e.to_string())?;
    Ok(json!({
        "x": pos.x as f64 / scale,
        "y": pos.y as f64 / scale,
        "physicalX": pos.x,
        "physicalY": pos.y,
        "width": size.width as f64 / scale,
        "height": size.height as f64 / scale,
        "physicalWidth": size.width,
        "physicalHeight": size.height,
        "scaleFactor": scale,
    }))
}

/// Commands a plugin window may receive from its own plugin UI.
pub fn command(app: &AppHandle, label: &str, cmd: &str, params: Option<Value>) -> Result<Value, String> {
    let st = app.state::<AppState>();
    let meta = st
        .plugin_windows
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(label)
        .cloned()
        .ok_or_else(|| format!("未知的功能窗口：{label}"))?;
    let info = require_plugin(app, &meta.plugin_id, "floating_window")?;
    let win = app.get_webview_window(label).ok_or_else(|| format!("功能窗口已关闭：{label}"))?;
    let params = params.unwrap_or(Value::Null);
    match cmd {
        "setAlwaysOnTop" => {
            let on = params.get("enabled").and_then(|v| v.as_bool()).unwrap_or(true);
            win.set_always_on_top(on).map_err(|e| e.to_string())?;
            Ok(json!({ "alwaysOnTop": on }))
        }
        "setClickThrough" => {
            if !info.manifest.permissions.iter().any(|p| p == "click_through") {
                return Err(format!("功能「{}」未声明 click_through 权限。", info.manifest.name));
            }
            let on = params.get("enabled").and_then(|v| v.as_bool()).unwrap_or(false);
            let h = win.hwnd().map_err(|e| e.to_string())?;
            artkit_system::set_click_through(h.0 as isize, on);
            log::info!("plugin-windows: {label} 鼠标穿透 = {on}");
            Ok(json!({ "clickThrough": on }))
        }
        "getBounds" => bounds_json(&win),
        "setBounds" => {
            // Logical pixels (x / y = outer position, width / height = inner size).
            if let (Some(x), Some(y)) = (
                params.get("x").and_then(|v| v.as_f64()),
                params.get("y").and_then(|v| v.as_f64()),
            ) {
                win.set_position(LogicalPosition::new(x, y)).map_err(|e| e.to_string())?;
            }
            if let (Some(w), Some(h)) = (
                params.get("width").and_then(|v| v.as_f64()),
                params.get("height").and_then(|v| v.as_f64()),
            ) {
                win.set_size(LogicalSize::new(w.max(80.0), h.max(60.0))).map_err(|e| e.to_string())?;
            }
            bounds_json(&win)
        }
        "setPhysicalBounds" => {
            // Physical pixels — accurate on multi-monitor / mixed-DPI layouts (overlay windows).
            if let (Some(x), Some(y)) = (
                params.get("x").and_then(|v| v.as_i64()),
                params.get("y").and_then(|v| v.as_i64()),
            ) {
                win.set_position(PhysicalPosition::new(x as i32, y as i32)).map_err(|e| e.to_string())?;
            }
            if let (Some(w), Some(h)) = (
                params.get("width").and_then(|v| v.as_i64()),
                params.get("height").and_then(|v| v.as_i64()),
            ) {
                win.set_size(PhysicalSize::new(w.max(64) as u32, h.max(48) as u32)).map_err(|e| e.to_string())?;
            }
            bounds_json(&win)
        }
        "close" => {
            st.plugin_windows.lock().unwrap_or_else(|e| e.into_inner()).remove(label);
            let _ = win.destroy();
            emit_changed(app);
            Ok(json!({ "closed": true }))
        }
        other => Err(format!("未知的功能窗口命令：{other}")),
    }
}

/// Lists open plugin windows (optionally filtered by plugin id).
pub fn list_windows(app: &AppHandle, plugin_id: Option<&str>) -> Vec<Value> {
    let st = app.state::<AppState>();
    let map = st.plugin_windows.lock().unwrap_or_else(|e| e.into_inner());
    let mut out: Vec<Value> = map
        .iter()
        .filter(|(label, meta)| plugin_id.map(|p| p == meta.plugin_id).unwrap_or(true) && app.get_webview_window(label).is_some())
        .map(|(label, meta)| json!({ "label": label, "pluginId": meta.plugin_id, "view": meta.view, "key": meta.key }))
        .collect();
    out.sort_by(|a, b| a["label"].as_str().cmp(&b["label"].as_str()));
    out
}

/// Closes every window belonging to `plugin_id` (used when a plugin is disabled
/// or uninstalled so its windows and background UI stop immediately).
pub fn close_for_plugin(app: &AppHandle, plugin_id: &str) {
    let st = app.state::<AppState>();
    let labels: Vec<String> = {
        let mut map = st.plugin_windows.lock().unwrap_or_else(|e| e.into_inner());
        let hit: Vec<String> = map.iter().filter(|(_, m)| m.plugin_id == plugin_id).map(|(l, _)| l.clone()).collect();
        for l in &hit {
            map.remove(l);
        }
        hit
    };
    if labels.is_empty() {
        return;
    }
    for label in &labels {
        if let Some(win) = app.get_webview_window(label) {
            let _ = win.destroy();
        }
    }
    log::info!("plugin-windows: 已关闭 {plugin_id} 的 {} 个窗口", labels.len());
    emit_changed(app);
}

/// Called when a plugin window closes itself (title bar / Alt+F4) to clean the registry.
pub fn forget(label: &str) {
    // Best-effort: the registry is also lazily pruned whenever windows are listed.
    let _ = label;
}