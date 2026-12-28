//! ArtKit host message bus between plugins.
//!
//! Plugins never call each other directly and never read each other's data
//! directory. The sender asks the host to deliver `{ action, payload }`; the
//! host resolves the receiving plugin **by manifest capability** (never by a
//! hard-coded plugin id), pushes a `comm.message` event to the receiver's
//! backend process and broadcasts the same message to the frontend so the
//! receiver's UI (e.g. a floating board window) can react immediately.
//!
//! The action → capability routing table lives here, in the host, so adding a
//! new collaborating plugin never requires touching `artkit-plugin-manager`.

use artkit_plugin_api::EVENT_COMM_MESSAGE;
use artkit_plugin_manager::PluginInfo;
use serde::Serialize;
use serde_json::{json, Value};
use tauri::{AppHandle, Emitter, Manager};

use crate::state::AppState;

/// Resolves which manifest capability can handle a bus action.
/// `None` means the action is unknown to this host build.
pub fn required_capability(action: &str) -> Option<&'static str> {
    match action {
        // Reference Finder → Drawing Assistant: send single image / many images / a whole board / a group.
        "OPEN_REFERENCE_IMAGE"
        | "reference.image.send"
        | "reference.images.send"
        | "reference.board.send"
        | "reference.group.send" => Some("board.reference.open"),
        // Color data flowing between plugins (Reference Finder / Drawing Assistant → Color Picker).
        "COLOR_PICKED" | "COLOR_UPDATED" | "COLOR_ADDED_TO_PALETTE" | "COLOR_COPIED" => Some("color.receive"),
        // Reference Finder → Color Picker: send an image for palette extraction.
        "reference.image.selected" | "reference.palette.extract" => Some("color.receive"),
        // Reference Finder → Color Picker: ask which palette is currently active.
        "reference.palette.request" => Some("color.receive"),
        // Reference Finder / Drawing Assistant → Color Picker: send an actual image for smart color extraction (v2.0).
        "IMAGE_SENT_TO_COLOR_PICKER" => Some("color.receive"),
        // Another plugin asking the color library to inject a color into a drawing app.
        "COLOR_INJECTION_REQUESTED" => Some("color.inject"),
        // Color Picker → Drawing Assistant (marker / on-board color info).
        "COLOR_MARKER_SET" | "COLOR_INJECTION_COMPLETED" => Some("board.color.marker"),
        // 已清理的旧版无主路由（当前默认功能清单及其清单能力均不再声明对应接收方）：
// - color.palette.created / color.palette.active → palette.receive
// - color.selected / color.harmony.generated / color.search.request / reference.color.search → search.color.reference
// - drawing.reference.added / drawing.reference.updated / drawing.reference.favorite → library.references
// 以上动作继续走 `required_capability` 会返回 None（unknown_action），不再制造 “没有功能提供该能力” 的假象。
// 保留真实存在的跨功能联动：找参考 / 参考画布 ↔ 素材库，取色器 ↔ 其它功能颜色联动。
        // Reference Finder → Asset Library: save a board image (with optional category / tags / note).
        "ASSET_SAVE_FROM_BOARD" => Some("asset.library"),
        // Asset Library → Reference Finder: add an asset image back onto the reference board.
        "ASSET_ADD_TO_REFERENCE_BOARD" => Some("reference.board"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::required_capability;

    #[test]
    fn action_routing_table_is_capability_based() {
        assert_eq!(required_capability("OPEN_REFERENCE_IMAGE"), Some("board.reference.open"));
        assert_eq!(required_capability("COLOR_PICKED"), Some("color.receive"));
        assert_eq!(required_capability("COLOR_ADDED_TO_PALETTE"), Some("color.receive"));
        assert_eq!(required_capability("COLOR_INJECTION_REQUESTED"), Some("color.inject"));
        assert_eq!(required_capability("COLOR_MARKER_SET"), Some("board.color.marker"));
        assert_eq!(required_capability("COLOR_INJECTION_COMPLETED"), Some("board.color.marker"));
        // v2.0 reference workflow actions
        assert_eq!(required_capability("reference.image.send"), Some("board.reference.open"));
        assert_eq!(required_capability("reference.images.send"), Some("board.reference.open"));
        assert_eq!(required_capability("reference.board.send"), Some("board.reference.open"));
        assert_eq!(required_capability("reference.group.send"), Some("board.reference.open"));
        assert_eq!(required_capability("reference.image.selected"), Some("color.receive"));
        assert_eq!(required_capability("reference.palette.extract"), Some("color.receive"));
        assert_eq!(required_capability("reference.palette.request"), Some("color.receive"));
        assert_eq!(required_capability("IMAGE_SENT_TO_COLOR_PICKER"), Some("color.receive"));
        // 旧版无主路由已清理：不再伪装成有接收方，统一按未知动作拒绝。
        assert_eq!(required_capability("color.palette.created"), None);
        assert_eq!(required_capability("color.palette.active"), None);
        assert_eq!(required_capability("color.selected"), None);
        assert_eq!(required_capability("color.harmony.generated"), None);
        assert_eq!(required_capability("color.search.request"), None);
        assert_eq!(required_capability("reference.color.search"), None);
        assert_eq!(required_capability("drawing.reference.added"), None);
        assert_eq!(required_capability("drawing.reference.updated"), None);
        assert_eq!(required_capability("drawing.reference.favorite"), None);
        // 素材库跨功能联动
        assert_eq!(required_capability("ASSET_SAVE_FROM_BOARD"), Some("asset.library"));
        assert_eq!(required_capability("ASSET_ADD_TO_REFERENCE_BOARD"), Some("reference.board"));
        assert_eq!(required_capability("SOMETHING_UNKNOWN"), None);
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Delivered {
    pub plugin_id: String,
    pub name: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CommResult {
    pub ok: bool,
    pub action: String,
    pub delivered: Vec<Delivered>,
    /// `unknown_action` | `permission_denied` | `no_provider` | `not_installed`
    /// | `disabled` | `not_running`
    pub reason: Option<String>,
    pub message: String,
}

fn fail(action: &str, reason: &str, message: String) -> CommResult {
    CommResult {
        ok: false,
        action: action.to_string(),
        delivered: Vec::new(),
        reason: Some(reason.to_string()),
        message,
    }
}

/// Sends a plugin-to-plugin message through the host.
pub async fn send(app: &AppHandle, from: Option<String>, action: &str, payload: Value) -> CommResult {
    let Some(cap) = required_capability(action) else {
        return fail(action, "unknown_action", format!("未知的功能消息动作：{action}"));
    };
    let st = app.state::<AppState>();

    // Permission gate: a plugin may only use the bus when its manifest declares `plugin_comm`.
    if let Some(from_id) = from.as_deref() {
        if let Ok(info) = st.plugins.info(from_id) {
            if !info.manifest.permissions.iter().any(|p| p == "plugin_comm") {
                return fail(
                    action,
                    "permission_denied",
                    format!("功能「{}」未声明 plugin_comm 权限，不能通过消息总线发送消息。", info.manifest.name),
                );
            }
        }
    }

    let candidates: Vec<PluginInfo> = st.plugins.find_by_capability(cap);
    if candidates.is_empty() {
        return fail(action, "no_provider", "当前没有可用的功能提供这项能力。".into());
    }
    let installed: Vec<&PluginInfo> = candidates.iter().filter(|p| p.installed).collect();
    if installed.is_empty() {
        let names: Vec<String> = candidates.iter().map(|p| format!("「{}」", p.manifest.name)).collect();
        return fail(
            action,
            "not_installed",
            format!("需要先安装{}功能才能使用，请重新运行铜锣烧工具箱安装程序并勾选相应功能后重试。", names.join("或")),
        );
    }
    let target = match installed.iter().find(|p| p.enabled) {
        Some(t) => *t,
        None => {
            return fail(
                action,
                "disabled",
                format!("功能「{}」已被禁用，请在铜锣烧工具箱首页中启用后再试。", installed[0].manifest.name),
            );
        }
    };
    let target_id = target.manifest.id.clone();
    let target_name = target.manifest.name.clone();
    let message = json!({
        "action": action,
        "payload": payload,
        "from": from.clone().unwrap_or_else(|| "artkit.host".into()),
        "targetPluginId": target_id,
    });

    // 1) Deliver to the receiving plugin's backend process (activates it if enabled but stopped).
    if let Err(e) = st.plugins.deliver(&target_id, EVENT_COMM_MESSAGE, message.clone()).await {
        return fail(action, "not_running", format!("功能「{target_name}」当前无法接收消息：{e}"));
    }
    // 2) Broadcast to frontend windows: the target plugin's UI listens for its `targetPluginId`.
    let _ = app.emit("artkit://comm-message", message);
    let _ = app.emit("artkit://plugins-changed", json!({ "pluginId": target_id }));
    log::info!(
        "comm: {action} · {} → {target_id}（{target_name}）",
        from.as_deref().unwrap_or("artkit.ui")
    );
    CommResult {
        ok: true,
        action: action.to_string(),
        delivered: vec![Delivered { plugin_id: target_id, name: target_name.clone() }],
        reason: None,
        message: format!("已发送到「{target_name}」"),
    }
}