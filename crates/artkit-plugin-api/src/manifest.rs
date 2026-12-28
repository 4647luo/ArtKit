use serde::{Deserialize, Serialize};

/// The plugin API version implemented by this build of ArtKit.
pub const SUPPORTED_API_VERSION: &str = "1.0";

/// Host application version this build of the plugin API ships with (the
/// workspace version is shared by the host and the API crate).
pub const HOST_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Host event pushed to a plugin process when another plugin (or the host on
/// behalf of a plugin) sends a message through the ArtKit message bus.
pub const EVENT_COMM_MESSAGE: &str = "comm.message";

fn default_true() -> bool {
    true
}

/// Plugin categories shown in the plugin center.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum PluginCategory {
    Color,
    Painting,
    Image,
    Productivity,
}

impl PluginCategory {
    pub fn label(&self) -> &'static str {
        match self {
            PluginCategory::Color => "颜色工具",
            PluginCategory::Painting => "绘画辅助",
            PluginCategory::Image => "图片工具",
            PluginCategory::Productivity => "效率工具",
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            PluginCategory::Color => "color",
            PluginCategory::Painting => "painting",
            PluginCategory::Image => "image",
            PluginCategory::Productivity => "productivity",
        }
    }
}

/// `stable` plugins are installable; `planned` plugins are only listed in the
/// plugin center as "coming soon" and can never be installed.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum PluginStage {
    #[default]
    Stable,
    Planned,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PluginDependency {
    pub id: String,
    #[serde(default)]
    pub version: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ShortcutDecl {
    /// Action identifier, e.g. `picker.start`.
    pub action: String,
    /// Human readable label, e.g. `开始取色`.
    pub label: String,
    /// Default shortcut in ArtKit notation, e.g. `Alt+Shift+C`.
    pub default: String,
    #[serde(default = "default_true")]
    pub global: bool,
}

/// `manifest.json` of a plugin package.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PluginManifest {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name_en: Option<String>,
    pub version: String,
    pub description: String,
    #[serde(default)]
    pub author: String,
    pub category: PluginCategory,
    /// Lucide icon name used by the frontend.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    /// Entry file relative to the package directory (e.g. `plugin.json`).
    #[serde(default)]
    pub entry: String,
    pub api_version: String,
    #[serde(default)]
    pub permissions: Vec<String>,
    #[serde(default)]
    pub dependencies: Vec<PluginDependency>,
    /// Capabilities this plugin provides to other plugins through the host
    /// message bus (e.g. `board.reference.open`). Never hard-code plugin IDs:
    /// senders are routed by capability.
    #[serde(default)]
    pub capabilities: Vec<String>,
    /// Minimum ArtKit host version required, e.g. `0.1.0`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_host_version: Option<String>,
    #[serde(default)]
    pub stage: PluginStage,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status_text: Option<String>,
    #[serde(default)]
    pub shortcuts: Vec<ShortcutDecl>,
    #[serde(default)]
    pub compatibility: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frontend: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub website: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changelog: Option<String>,
}

/// Returns `Ok(())` when the manifest is structurally valid.
pub fn validate_manifest(m: &PluginManifest) -> Result<(), String> {
    if m.id.is_empty() || m.id.len() > 96 {
        return Err("功能 ID 不能为空且长度不能超过 96".into());
    }
    if !m
        .id
        .chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '.' || c == '-' || c == '_')
    {
        return Err(format!("功能 ID “{}” 含有非法字符（仅允许小写字母、数字、. - _）", m.id));
    }
    if m.name.trim().is_empty() {
        return Err("功能名称不能为空".into());
    }
    if parse_version(&m.version).is_none() {
        return Err(format!("功能版本号 “{}” 不是有效的 x.y.z 格式", m.version));
    }
    if !api_compatible(&m.api_version) {
        return Err(format!(
            "功能要求 Plugin API {}，当前 ArtKit 仅支持 {}",
            m.api_version, SUPPORTED_API_VERSION
        ));
    }
    if m.entry.contains("..") || m.entry.starts_with('/') || m.entry.starts_with('\\') {
        return Err("entry 字段不能跳出功能目录".into());
    }
    if let Some(min) = &m.min_host_version {
        if parse_version(min).is_none() {
            return Err(format!("min_host_version “{min}” 不是有效的 x.y.z 版本号"));
        }
        if is_newer(min, HOST_VERSION) {
            return Err(format!(
                "功能需要 ArtKit {min} 或更高版本，当前主程序为 {HOST_VERSION}，请先升级 ArtKit"
            ));
        }
    }
    for cap in &m.capabilities {
        if cap.trim().is_empty() || cap.len() > 64 {
            return Err("capabilities 中存在空的能力标识或超长标识".into());
        }
    }
    Ok(())
}

/// `true` when `have` satisfies the requirement `need` (`>= need`).
pub fn version_satisfies(have: &str, need: &str) -> bool {
    if need.trim().is_empty() {
        return true;
    }
    match (parse_version(have), parse_version(need)) {
        (Some(a), Some(b)) => a >= b,
        _ => false,
    }
}

/// Major-version compatibility check: ArtKit 1.x accepts plugins built for 1.y.
pub fn api_compatible(required: &str) -> bool {
    let major = |s: &str| -> Option<u32> { s.trim().split('.').next()?.parse::<u32>().ok() };
    match (major(required), major(SUPPORTED_API_VERSION)) {
        (Some(a), Some(b)) => a == b,
        _ => false,
    }
}

/// Tolerant `x.y.z` parser (ignores a leading `v` and any pre-release suffix).
pub fn parse_version(v: &str) -> Option<(u32, u32, u32)> {
    let v = v.trim().trim_start_matches('v');
    let core = v.split(['-', '+']).next()?;
    let mut parts = core.split('.');
    let a = parts.next()?.parse::<u32>().ok()?;
    let b = parts.next().unwrap_or("0").parse::<u32>().ok()?;
    let c = parts.next().unwrap_or("0").parse::<u32>().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some((a, b, c))
}

/// Returns true when `candidate` is a newer version than `current`.
pub fn is_newer(candidate: &str, current: &str) -> bool {
    match (parse_version(candidate), parse_version(current)) {
        (Some(a), Some(b)) => a > b,
        _ => false,
    }
}

/// Human readable description of a permission key.
pub fn permission_label(key: &str) -> (&'static str, &'static str) {
    match key {
        "screen_capture" => ("屏幕捕获", "读取屏幕最终显示的像素，用于取色、标尺等"),
        "clipboard" => ("剪贴板", "将颜色值写入系统剪贴板"),
        "global_shortcut" => ("全局快捷键", "在其他软件处于前台时响应快捷键"),
        "storage" => ("本地存储", "在功能专属目录中保存历史与配置，不与其他功能共享"),
        "file_dialog" => ("文件读写", "通过用户选择的路径导入或导出数据"),
        "overlay_window" => ("取色遮罩", "显示全屏取色遮罩与放大镜"),
        "network" => ("联网访问", "访问互联网上的图片搜索服务，不会上传本地图片或绘画文件"),
        "file_write" => ("下载与保存", "把下载的图片保存到功能自己的数据目录"),
        "floating_window" => ("悬浮窗口", "创建置顶的独立参考图/画板窗口"),
        "click_through" => ("鼠标穿透", "让悬浮窗口忽略鼠标操作，避免遮挡绘画软件"),
        "plugin_comm" => ("功能通信", "通过 ArtKit 消息总线向其他功能发送消息（如“发送到绘画辅助”）"),
        _ => ("未知权限", "当前版本无法识别的权限，安装前请谨慎确认"),
    }
}

/// Human readable label + description of a capability key.
pub fn capability_label(key: &str) -> (&'static str, &'static str) {
    match key {
        "board.reference.open" => ("打开参考图画板", "接收其他功能发送的单张或多张参考图并在悬浮画板中显示"),
        "search.images" => ("图片搜索", "对外提供联网图片搜索能力"),
        "library.references" => ("本地参考图库", "对外提供已保存参考图的读取"),
        _ => ("功能能力", "功能通过 ArtKit 消息总线对外提供的自定义能力"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_compare() {
        assert!(is_newer("1.2.0", "1.1.9"));
        assert!(!is_newer("1.0.0", "1.0.0"));
        assert!(!is_newer("1.0.0", "1.0.1"));
        assert_eq!(parse_version("v1.2.3-beta.1"), Some((1, 2, 3)));
    }

    #[test]
    fn api_compat() {
        assert!(api_compatible("1.0"));
        assert!(api_compatible("1.7"));
        assert!(!api_compatible("2.0"));
        assert!(!api_compatible("abc"));
    }

    #[test]
    fn dependency_version_gate() {
        assert!(version_satisfies("1.0.0", "1.0.0"));
        assert!(version_satisfies("1.4.2", "1.0.0"));
        assert!(!version_satisfies("0.9.9", "1.0.0"));
        assert!(!version_satisfies("foo", "1.0.0"));
    }

    fn manifest_json(min_host: Option<&str>) -> serde_json::Value {
        let mut v = serde_json::json!({
            "id": "com.example.demo",
            "name": "演示功能",
            "version": "1.0.0",
            "description": "demo",
            "author": "tester",
            "category": "painting",
            "entry": "plugin.json",
            "api_version": "1.0"
        });
        if let Some(m) = min_host {
            v["min_host_version"] = serde_json::Value::String(m.into());
        }
        v
    }

    #[test]
    fn min_host_version_is_enforced() {
        // 与当前主程序版本相同 → 可以加载并校验通过
        let ok: PluginManifest = serde_json::from_value(manifest_json(Some(HOST_VERSION))).unwrap();
        assert_eq!(ok.min_host_version.as_deref(), Some(HOST_VERSION));
        assert!(validate_manifest(&ok).is_ok());
        // 要求更高的主程序 → 校验拒绝并给出中文提示
        let too_new: PluginManifest = serde_json::from_value(manifest_json(Some("99.0.0"))).unwrap();
        let err = validate_manifest(&too_new).unwrap_err();
        assert!(err.contains("需要 ArtKit 99.0.0 或更高版本"), "unexpected: {err}");
        // 低于当前主程序 → 可以加载；未声明 → 默认兼容
        let older: PluginManifest = serde_json::from_value(manifest_json(Some("0.0.1"))).unwrap();
        assert!(validate_manifest(&older).is_ok());
        let none: PluginManifest = serde_json::from_value(manifest_json(None)).unwrap();
        assert!(validate_manifest(&none).is_ok());
        // 非法版本号 → 拒绝
        let bad: PluginManifest = serde_json::from_value(manifest_json(Some("abc"))).unwrap();
        let bad_err = validate_manifest(&bad).unwrap_err();
        assert!(bad_err.contains("不是有效的 x.y.z 版本号"), "unexpected: {bad_err}");
    }

    #[test]
    fn capabilities_default_to_empty() {
        let m: PluginManifest = serde_json::from_value(manifest_json(None)).unwrap();
        assert!(m.capabilities.is_empty());
        assert!(validate_manifest(&m).is_ok());
    }
}