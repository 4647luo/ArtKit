//! Install / uninstall operations performed by the setup wizard.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use artkit_plugin_api::manifest::{is_newer, version_satisfies, PluginStage};
use serde::Serialize;
use tauri::{AppHandle, Emitter};

use crate::payload::{self, PayloadPlugin};

pub const UNINSTALL_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\ArtKit";
const SELFTEST_UNINSTALL_KEY: &str = r"Software\ArtKit\InstallerSelfTest\Uninstall";
static SELFTEST_MODE: AtomicBool = AtomicBool::new(false);

/// 安装器自检必须与真实安装完全隔离：使用独立注册表键、不碰快捷方式和用户真实配置。
pub fn set_selftest_mode(enabled: bool) {
    SELFTEST_MODE.store(enabled, Ordering::SeqCst);
}

pub fn is_selftest_mode() -> bool {
    SELFTEST_MODE.load(Ordering::SeqCst)
}

/// 正常安装写系统卸载键；自检写独立测试键，避免覆盖/删除用户真实安装的注册信息。
pub fn uninstall_key() -> &'static str {
    if is_selftest_mode() { SELFTEST_UNINSTALL_KEY } else { UNINSTALL_KEY }
}

pub const APP_NAME: &str = "铜锣烧工具箱";
pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const APP_PUBLISHER: &str = "铜锣烧工具箱";
pub const APP_TAGLINE: &str = "专业绘画辅助工具箱";
pub const USER_DATA_DIR_NAME: &str = "com.artkit.desktop";

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginOption {
    pub id: String,
    pub folder: String,
    pub name: String,
    pub name_en: Option<String>,
    pub description: String,
    pub version: String,
    pub author: String,
    pub category: String,
    pub category_label: String,
    /// `stable` | `planned`
    pub stage: String,
    pub status_text: Option<String>,
    /// 推荐功能：全新安装时默认勾选。
    pub recommended: bool,
    /// 当前安装目录中已经安装的功能（升级/维护安装时锁定勾选并保留）。
    pub installed: bool,
    pub installed_version: Option<String>,
    /// 已安装版本低于当前安装包内版本：安装时会自动升级，界面提示「可更新 v旧 → v新」。
    pub update_available: bool,
    /// 已安装版本反而高于安装包内版本（例如用旧安装包覆盖新版本）：保留已安装版本不降级。
    pub installed_newer: bool,
    /// 全新安装：推荐功能默认勾选；维护安装：只有已安装功能默认勾选。
    pub default_selected: bool,
    pub size_bytes: u64,
    pub permissions: Vec<String>,
    pub shortcut_default: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InitInfo {
    pub app_version: String,
    pub payload_ready: bool,
    pub payload_version: Option<String>,
    pub payload_built_at: Option<String>,
    /// `true` when launched as the uninstaller (`--uninstall`).
    pub uninstall_mode: bool,
    pub uninstall_dir: Option<String>,
    pub uninstall_version: Option<String>,
    pub default_dir: String,
    pub existing_dir: Option<String>,
    pub existing_version: Option<String>,
    pub user_data_dir: String,
    pub user_data_exists: bool,
    pub plugins: Vec<PluginOption>,
    pub core_bytes: u64,
    pub free_bytes: u64,
    pub is_upgrade: bool,
    /// 已安装主程序版本低于当前安装包版本：欢迎页提示「将从 v旧 更新到 v新」。
    pub core_update_available: bool,
    /// 当前安装目录中已安装的功能名称，用于维护/重新安装提示。
    pub installed_feature_names: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DirStatus {
    pub path: String,
    pub valid: bool,
    pub exists: bool,
    pub is_non_empty: bool,
    pub free_bytes: u64,
    pub message: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstallResult {
    pub ok: bool,
    pub dir: String,
    pub installed_features: Vec<String>,
    /// 本次实际从旧版本升级到安装包版本的功能 ID 列表。
    pub updated_features: Vec<String>,
    pub version: String,
    pub elapsed_ms: u64,
    pub launched: bool,
    pub bytes_written: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UninstallResult {
    pub ok: bool,
    pub dir: String,
    pub removed_user_data: bool,
    pub message: String,
}

pub fn user_data_dir() -> PathBuf {
    let appdata = std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_default();
    appdata.join(USER_DATA_DIR_NAME)
}

/// 将安装向导里选择的界面语言写入应用设置（只合并 general.language，保留已有设置）。
pub fn apply_install_language(language: &str) -> Result<(), String> {
    let lang = match language {
        "zh-CN" | "zh-TW" | "en-US" | "ja-JP" | "ru-RU" | "ko-KR" | "es-ES" | "pt-BR" | "vi-VN" => language,
        _ => "en-US",
    };
    let dir = user_data_dir();
    std::fs::create_dir_all(&dir).map_err(|e| format!("无法创建用户数据目录：{e}"))?;
    let path = dir.join("settings.json");
    let mut value: serde_json::Value = std::fs::read_to_string(&path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .filter(|v: &serde_json::Value| v.is_object())
        .unwrap_or_else(|| serde_json::json!({}));
    let root = value.as_object_mut().ok_or_else(|| "settings.json 格式无效".to_string())?;
    let general = root
        .entry("general".to_string())
        .or_insert_with(|| serde_json::json!({}));
    if !general.is_object() {
        *general = serde_json::json!({});
    }
    if let Some(obj) = general.as_object_mut() {
        obj.insert("language".into(), serde_json::Value::String(lang.into()));
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_string_pretty(&value).unwrap_or_default().as_bytes())
        .map_err(|e| format!("写入语言设置失败：{e}"))?;
    std::fs::rename(&tmp, &path).map_err(|e| format!("保存语言设置失败：{e}"))?;
    Ok(())
}

pub fn default_install_dir() -> PathBuf {
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        PathBuf::from(local).join("Programs").join("ArtKit")
    } else {
        PathBuf::from(r"C:\Program Files\ArtKit")
    }
}

fn start_menu_programs() -> PathBuf {
    let appdata = std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_default();
    appdata.join(r"Microsoft\Windows\Start Menu\Programs")
}

fn desktop_dir() -> PathBuf {
    let profile = std::env::var_os("USERPROFILE").map(PathBuf::from).unwrap_or_default();
    profile.join("Desktop")
}

fn parse_uninstall_args() -> (bool, Option<String>) {
    let args: Vec<String> = std::env::args().collect();
    let mut uninstall = false;
    let mut dir = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--uninstall" => uninstall = true,
            "--dir" => {
                if let Some(v) = args.get(i + 1) {
                    dir = Some(v.trim().trim_matches('"').to_string());
                    i += 1;
                }
            }
            other => {
                if let Some(v) = other.strip_prefix("--dir=") {
                    dir = Some(v.trim().trim_matches('"').to_string());
                }
            }
        }
        i += 1;
    }
    (uninstall, dir)
}

fn registry_install_dir() -> Option<String> {
    artkit_system::reg_get_string(uninstall_key(), "InstallLocation").filter(|s| !s.trim().is_empty())
}

fn existing_from_dir(dir: &Path) -> Option<(String, Option<String>)> {
    if !dir.join("ArtKit.exe").is_file() {
        return None;
    }
    let version = std::fs::read_to_string(dir.join("install.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        .and_then(|v| v.get("version").and_then(|x| x.as_str()).map(|s| s.to_string()))
        .or_else(|| artkit_system::reg_get_string(uninstall_key(), "DisplayVersion"));
    Some((dir.to_string_lossy().to_string(), version))
}

/// 默认功能清单唯一数据源：`resources/default-features.json`（打包脚本、主程序 build.rs、安装器共用）。
#[derive(Debug, Clone, serde::Deserialize)]
struct DefaultFeature {
    folder: String,
    id: String,
    #[serde(default)]
    recommended: bool,
}

fn default_features() -> &'static [DefaultFeature] {
    static FEATURES: std::sync::OnceLock<Vec<DefaultFeature>> = std::sync::OnceLock::new();
    FEATURES.get_or_init(|| {
        let raw = include_str!("../../../resources/default-features.json");
        let value: serde_json::Value =
            serde_json::from_str(raw).expect("resources/default-features.json 必须是合法 JSON");
        let features = value
            .get("features")
            .and_then(|f| f.as_array())
            .expect("resources/default-features.json 缺少 features 数组");
        features
            .iter()
            .filter_map(|f| serde_json::from_value::<DefaultFeature>(f.clone()).ok())
            .collect()
    })
}

#[derive(Debug, Clone)]
struct InstalledFeature {
    id: String,
    name: String,
    version: String,
    folder: String,
}

/// Scans `<installDir>/plugins/*/manifest.json` to detect features that are
/// actually installed. `install.json` is intentionally not trusted as the
/// source of truth because the console may uninstall a feature at runtime.
fn installed_features_in(dir: &Path) -> Vec<InstalledFeature> {
    let mut out = Vec::new();
    let plugins_dir = dir.join("plugins");
    let Ok(rd) = std::fs::read_dir(&plugins_dir) else { return out };
    let mut dirs: Vec<PathBuf> = rd
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir() && !p.file_name().map(|n| n.to_string_lossy().starts_with('.')).unwrap_or(false))
        .collect();
    dirs.sort();
    for folder in dirs {
        let manifest_path = folder.join("manifest.json");
        let Ok(text) = std::fs::read_to_string(&manifest_path) else { continue };
        let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) else { continue };
        let Some(id) = value.get("id").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) else { continue };
        let folder_name = folder
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        out.push(InstalledFeature {
            id: id.to_string(),
            name: value
                .get("name")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .unwrap_or(id)
                .to_string(),
            version: value.get("version").and_then(|v| v.as_str()).unwrap_or("").to_string(),
            folder: folder_name,
        });
    }
    out
}

fn feature_sort_key(folder: &str) -> usize {
    default_features()
        .iter()
        .position(|f| f.folder == folder)
        .unwrap_or(usize::MAX - 1)
}

fn feature_options(installed: &[InstalledFeature], has_existing_install: bool) -> Vec<PluginOption> {
    let mut list: Vec<PayloadPlugin> = payload::plugins()
        .into_iter()
        .filter(|p| p.manifest.stage == PluginStage::Stable)
        .collect();
    list.sort_by_key(|p| (feature_sort_key(&p.folder), p.manifest.name.clone()));
    let installed_by_id: HashMap<&str, &InstalledFeature> = installed.iter().map(|f| (f.id.as_str(), f)).collect();
    list.into_iter()
        .map(|p| {
            let m = p.manifest;
            let installed_entry = installed_by_id.get(m.id.as_str());
            let is_installed = installed_entry.is_some();
            let installed_ver = installed_entry.map(|f| f.version.as_str()).unwrap_or("");
            let update_available = is_installed && !installed_ver.is_empty() && is_newer(&m.version, installed_ver);
            let installed_newer = is_installed && !installed_ver.is_empty() && is_newer(installed_ver, &m.version);
            let recommended = default_features()
                .iter()
                .any(|f| f.id == m.id && f.recommended);
            let default_selected = if has_existing_install { is_installed } else { recommended };
            PluginOption {
                id: m.id,
                folder: p.folder,
                name: m.name,
                name_en: m.name_en,
                description: m.description,
                version: m.version,
                author: m.author,
                category: m.category.as_str().to_string(),
                category_label: m.category.label().to_string(),
                stage: "stable".into(),
                status_text: Some(if recommended { "推荐".into() } else { "可选".into() }),
                recommended,
                installed: is_installed,
                installed_version: installed_entry.map(|f| f.version.clone()),
                update_available,
                installed_newer,
                default_selected,
                size_bytes: p.size_bytes,
                permissions: m.permissions,
                shortcut_default: m.shortcuts.first().map(|s| s.default.clone()),
            }
        })
        .collect()
}

pub fn init_info() -> InitInfo {
    let (uninstall_mode, arg_dir) = parse_uninstall_args();
    let default_dir = default_install_dir();
    let reg_dir = registry_install_dir();
    let existing = reg_dir
        .as_deref()
        .map(PathBuf::from)
        .and_then(|p| existing_from_dir(&p))
        .or_else(|| existing_from_dir(&default_dir));

    let meta = payload::payload_json();
    let payload_version = meta.as_ref().and_then(|v| v.get("version")).and_then(|x| x.as_str()).map(String::from);
    let payload_built_at = meta.as_ref().and_then(|v| v.get("builtAt")).and_then(|x| x.as_str()).map(String::from);

    let user_data = user_data_dir();
    let uninstall_dir = arg_dir.clone().or_else(registry_install_dir).or_else(|| existing.as_ref().map(|(d, _)| d.clone()));
    let uninstall_version = uninstall_dir
        .as_deref()
        .map(PathBuf::from)
        .and_then(|p| existing_from_dir(&p))
        .and_then(|(_, v)| v)
        .or_else(|| artkit_system::reg_get_string(uninstall_key(), "DisplayVersion"));

    let free = artkit_system::available_space(&default_dir);
    let existing_version = existing.as_ref().and_then(|(_, v)| v.clone());
    let core_update_available = match (&payload_version, &existing_version) {
        (Some(new), Some(old)) if !old.is_empty() => is_newer(new, old),
        _ => false,
    };
    let installed_features = existing
        .as_ref()
        .map(|(d, _)| installed_features_in(Path::new(d)))
        .unwrap_or_default();
    let installed_feature_names: Vec<String> = installed_features.iter().map(|f| f.name.clone()).collect();
    let plugins = feature_options(&installed_features, existing.is_some());

    InitInfo {
        app_version: APP_VERSION.to_string(),
        payload_ready: payload::is_ready(),
        payload_version,
        payload_built_at,
        uninstall_mode,
        uninstall_dir,
        uninstall_version,
        default_dir: existing.as_ref().map(|(d, _)| d.clone()).unwrap_or_else(|| default_dir.to_string_lossy().to_string()),
        is_upgrade: existing.is_some(),
        core_update_available,
        existing_dir: existing.as_ref().map(|(d, _)| d.clone()),
        existing_version,
        user_data_dir: user_data.to_string_lossy().to_string(),
        user_data_exists: user_data.is_dir(),
        plugins,
        core_bytes: payload::core_bytes(),
        free_bytes: free,
        installed_feature_names,
    }
}

/// Validates a user-supplied installation path.
pub fn check_dir(raw: &str) -> DirStatus {
    let path = PathBuf::from(raw.trim().trim_matches('"'));
    let text = path.to_string_lossy().to_string();
    let fail = |msg: &str, free: u64| DirStatus {
        path: text.clone(),
        valid: false,
        exists: path.exists(),
        is_non_empty: false,
        free_bytes: free,
        message: msg.to_string(),
    };
    if raw.trim().is_empty() {
        return fail("请输入安装路径", 0);
    }
    if !path.is_absolute() {
        return fail("安装路径必须是绝对路径（例如 D:\\Software\\ArtKit（程序目录））", 0);
    }
    if text.starts_with(r"\\") && !text.starts_with(r"\\?\") {
        return fail("暂不支持网络共享路径，请选择本地磁盘目录", 0);
    }
    let lower = text.to_ascii_lowercase();
    if let Some(bad) = ["<", ">", "|", "?", "*", "\""].iter().find(|c| lower.contains(**c)) {
        return fail(&format!("路径包含非法字符 {bad}"), 0);
    }
    // Refuse a drive root such as `C:\`.
    if path.parent().is_none() || text.trim_end_matches(['\\', '/']).len() <= 2 {
        return fail("不能直接安装到磁盘根目录，请指定一个文件夹", 0);
    }
    if path.exists() && !path.is_dir() {
        return fail("目标路径已存在同名文件，请换一个目录", 0);
    }
    let non_empty = path.is_dir()
        && std::fs::read_dir(&path).map(|mut d| d.next().is_some()).unwrap_or(false);
    if non_empty && !path.join("ArtKit.exe").is_file() && !path.join("install.json").is_file() {
        return fail("目标文件夹非空且不是 ArtKit 安装目录，为避免覆盖其他文件，请选择空文件夹", 0);
    }
    let free = artkit_system::available_space(&path);
    DirStatus {
        path: text,
        valid: true,
        exists: path.exists(),
        is_non_empty: non_empty,
        free_bytes: free,
        message: if non_empty { "将覆盖现有 ArtKit 安装（保留用户数据）".into() } else { "路径可用".into() },
    }
}

pub fn free_bytes_for(path: &str) -> u64 {
    artkit_system::available_space(Path::new(path))
}

fn emit_progress(app: Option<&AppHandle>, percent: f64, stage: &str, message: &str) {
    if let Some(app) = app {
        let _ = app.emit(
        "installer://progress",
            serde_json::json!({ "percent": percent, "stage": stage, "message": message }),
        );
    }
}

/// Windows 上杀毒/索引器或刚退出的进程可能短暂占用目标文件，重命名失败时退避重试。
fn rename_with_retry(from: &Path, to: &Path) -> std::io::Result<()> {
    let mut last_err = None;
    for attempt in 0..16 {
        match std::fs::rename(from, to) {
            Ok(()) => return Ok(()),
            Err(e) => {
                last_err = Some(e);
                std::thread::sleep(std::time::Duration::from_millis(120 + attempt * 40));
            }
        }
    }
    Err(last_err.unwrap_or_else(|| std::io::Error::other("rename failed")))
}

fn write_file(path: &Path, bytes: &[u8]) -> Result<(), String> {
    use std::io::Write;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("无法创建目录 {}：{e}", parent.display()))?;
    }
    let name = path.file_name().and_then(|s| s.to_str()).unwrap_or("file");
    let tmp = path.with_file_name(format!(".{name}.{}.new", std::process::id()));
    let res = (|| -> std::io::Result<()> {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        Ok(())
    })();
    if let Err(e) = res {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("写入 {} 失败：{e}", path.display()));
    }
    if let Err(e) = rename_with_retry(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("写入 {} 失败：{e}", path.display()));
    }
    Ok(())
}

/// 原子替换核心文件：先把新内容写为临时文件，再把旧文件改名为 `.old` 备份并替换。
/// 返回旧文件备份路径（原先不存在则为 None），供整个安装事务失败时回滚。
fn write_file_with_backup(path: &Path, bytes: &[u8]) -> Result<Option<PathBuf>, String> {
    use std::io::Write;
    let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
        return Err("无效的安装文件名".into());
    };
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("无法创建目录 {}：{e}", parent.display()))?;
    }
    let tmp = path.with_file_name(format!(".{name}.{}.new", std::process::id()));
    let res = (|| -> std::io::Result<()> {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        Ok(())
    })();
    if let Err(e) = res {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("写入 {} 失败：{e}", path.display()));
    }
    let bak = path.with_file_name(format!("{name}.old"));
    let had_old = path.is_file();
    if had_old {
        let _ = std::fs::remove_file(&bak);
        if let Err(e) = rename_with_retry(path, &bak) {
            let _ = std::fs::remove_file(&tmp);
            return Err(format!("备份旧文件 {} 失败：{e}", path.display()));
        }
    }
    if let Err(e) = rename_with_retry(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        if had_old {
            let _ = rename_with_retry(&bak, path);
        }
        return Err(format!("替换 {} 失败：{e}", path.display()));
    }
    Ok(if had_old { Some(bak) } else { None })
}

/// Copies hidden_command-like helper: spawn without flashing a console window.
fn quiet_command(program: &str, args: &[&str]) -> std::process::Command {
    let mut cmd = std::process::Command::new(program);
    cmd.args(args);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

fn kill_image(image: &str) {
    let _ = quiet_command("taskkill", &["/F", "/IM", image])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
}

fn collect_exe_names(dir: &Path, out: &mut Vec<String>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for entry in rd.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_exe_names(&path, out);
        } else if path.extension().and_then(|e| e.to_str()).map(|e| e.eq_ignore_ascii_case("exe")).unwrap_or(false) {
            if let Some(name) = path.file_name() {
                out.push(name.to_string_lossy().to_string());
            }
        }
    }
}

/// Stops ArtKit and every feature process installed under `dir` before an
/// upgrade/reinstall/uninstall touches program files or registry data.
fn kill_running_app(dir: &Path) {
    kill_image("ArtKit.exe");
    let mut names = Vec::new();
    collect_exe_names(&dir.join("plugins"), &mut names);
    collect_exe_names(&dir.join("store"), &mut names);
    names.sort();
    names.dedup();
    for image in names {
        if !image.eq_ignore_ascii_case("ArtKit.exe") {
            kill_image(&image);
        }
    }
    std::thread::sleep(std::time::Duration::from_millis(350));
}

/// Resolves the checked features and all of their declared dependencies against
/// the stable packages embedded in this installer. Missing or too-old
/// dependencies fail with a clear message instead of producing a broken install.
fn resolve_features(selected_ids: &[String]) -> Result<Vec<PayloadPlugin>, String> {
    let available: Vec<PayloadPlugin> = payload::plugins()
        .into_iter()
        .filter(|p| p.manifest.stage == PluginStage::Stable)
        .collect();
    let requested: HashSet<String> = selected_ids.iter().cloned().collect();
    let mut queue: VecDeque<String> = selected_ids.iter().cloned().collect();
    let mut done: HashSet<String> = HashSet::new();
    let mut chosen: Vec<PayloadPlugin> = Vec::new();
    while let Some(id) = queue.pop_front() {
        if done.contains(&id) {
            continue;
        }
        let Some(pkg) = available.iter().find(|p| p.manifest.id == id) else {
            if requested.contains(&id) {
                return Err(format!("所选功能不在当前安装包中：{id}"));
            }
            return Err(format!("缺少依赖功能：{id}，无法完成安装。"));
        };
        for dep in &pkg.manifest.dependencies {
            let Some(dep_pkg) = available.iter().find(|p| p.manifest.id == dep.id) else {
                return Err(format!(
                    "功能「{}」依赖的「{}」未包含在当前安装包中，无法安装。",
                    pkg.manifest.name, dep.id
                ));
            };
            if !version_satisfies(&dep_pkg.manifest.version, &dep.version) {
                return Err(format!(
                    "功能「{}」需要「{}」v{} 或更高版本（当前安装包为 v{}）。",
                    pkg.manifest.name, dep_pkg.manifest.name, dep.version, dep_pkg.manifest.version
                ));
            }
            if !done.contains(&dep.id) {
                queue.push_back(dep.id.clone());
            }
        }
        done.insert(id);
        chosen.push(pkg.clone());
    }
    Ok(chosen)
}

pub fn perform_install(
    app: Option<&AppHandle>,
    dir_raw: &str,
    plugin_ids: &[String],
    desktop_shortcut: bool,
    create_shortcuts: bool,
    launch_after: bool,
) -> Result<InstallResult, String> {
    let started = Instant::now();
    if !payload::is_ready() {
        return Err("安装包内未包含安装负载（payload）。请运行 `npm run build:release` 重新生成安装程序。".into());
    }
    let status = check_dir(dir_raw);
    if !status.valid {
        return Err(status.message);
    }
    let dir = PathBuf::from(status.path.clone());

    // Resolve the checked features plus all declared dependencies against the
    // stable packages embedded in this installer.
    let chosen = resolve_features(plugin_ids)?;
    let chosen_bytes_total: u64 = chosen.iter().map(|p| p.size_bytes).sum();

    let required = payload::core_bytes() + chosen_bytes_total;
    let free = free_bytes_for(&status.path);
    if free < required + 32 * 1024 * 1024 {
        return Err(format!(
            "磁盘空间不足：需要约 {}，可用 {}。请更换安装目录或清理磁盘。",
            human_bytes(required),
            human_bytes(free)
        ));
    }

    let fresh = !dir.join("ArtKit.exe").is_file() && !dir.join("install.json").is_file();
    let version = payload::payload_json()
        .and_then(|v| v.get("version").and_then(|x| x.as_str()).map(String::from))
        .unwrap_or_else(|| APP_VERSION.to_string());
    let total_bytes: u64 = payload::core_bytes() + chosen_bytes_total;
    let mut written: u64 = 0;

    let rollback = |dir: &Path, fresh: bool| {
        if fresh {
            let _ = std::fs::remove_dir_all(dir);
        }
    };
    // 核心文件替换时保留的 .old 备份；中途失败用于恢复旧版本。
    let mut core_backups: Vec<(PathBuf, PathBuf)> = Vec::new();

    let result = (|| -> Result<(Vec<String>, Vec<String>, PathBuf), String> {
        emit_progress(app, 2.0, "prepare", "正在准备安装目录…");
        std::fs::create_dir_all(&dir).map_err(|e| format!("无法创建安装目录 {}：{e}", dir.display()))?;
        // Stop an existing ArtKit and its feature processes so the main exe and
        // selected feature binaries can be replaced safely.
        if dir.join("ArtKit.exe").is_file() {
            emit_progress(app, 3.0, "prepare", "正在关闭正在运行的 ArtKit 与功能进程…");
            kill_running_app(&dir);
        }

        // 1) Core: ArtKit.exe only (installed features live in <dir>/plugins)
        let core_total = payload::core_bytes().max(1);
        let mut core_done: u64 = 0;
        for (rel, enc, _) in payload::PAYLOAD_FILES
            .iter()
            .filter(|(rel, _, _)| rel.starts_with("core/") && !rel.starts_with("core/store/"))
        {
            let bytes = payload::decrypt(enc);
            let target_rel = rel.strip_prefix("core/").unwrap_or(rel);
            let target = dir.join(target_rel);
            match write_file_with_backup(&target, &bytes) {
                Ok(Some(bak)) => core_backups.push((target.clone(), bak)),
                Ok(None) => {}
                Err(e) => return Err(e),
            }
            core_done += bytes.len() as u64;
            written += bytes.len() as u64;
            emit_progress(
                app,
                4.0 + 56.0 * (core_done as f64 / core_total as f64),
                "core",
                &format!("正在写入主程序：{target_rel}"),
            );
        }

        // 2) Selected features (and auto-resolved dependencies) only.
        // Existing installed features that were not selected stay untouched.
        let plugins_root = dir.join("plugins");
        std::fs::create_dir_all(&plugins_root).map_err(|e| format!("无法创建功能目录 {}：{e}", plugins_root.display()))?;
        let chosen_bytes: u64 = chosen_bytes_total.max(1);
        let mut plugin_done: u64 = 0;
        let before_versions: HashMap<String, String> = installed_features_in(&dir)
            .into_iter()
            .map(|f| (f.id, f.version))
            .collect();
        let mut updated_features: Vec<String> = Vec::new();
        for p in &chosen {
            // 已安装的版本反而比安装包内更新（例如退回旧版安装器）：保留已安装版本，不做降级覆盖。
            if let Some(cur) = before_versions.get(&p.manifest.id) {
                if is_newer(cur, &p.manifest.version) {
                    emit_progress(
                        app,
                        61.0 + 14.0 * (plugin_done as f64 / chosen_bytes as f64),
                        "plugins",
                        &format!("保留较新版本功能：{} v{}（安装包内为 v{}）", p.manifest.name, cur, p.manifest.version),
                    );
                    plugin_done += p.size_bytes.max(1);
                    continue;
                }
            }
            emit_progress(
                app,
                61.0 + 14.0 * (plugin_done as f64 / chosen_bytes as f64),
                "plugins",
                &format!("正在安装功能：{}…", p.manifest.name),
            );
            let prefix = format!("plugins/{}/", p.folder);
            let stamp = chrono::Local::now().timestamp_millis();
            let stage = plugins_root.join(format!(".stage-{}-{}", p.folder, stamp));
            if stage.exists() {
                let _ = std::fs::remove_dir_all(&stage);
            }
            for (rel, enc, _) in payload::PAYLOAD_FILES.iter().filter(|(rel, _, _)| rel.starts_with(&prefix)) {
                let bytes = payload::decrypt(enc);
                let target_rel = rel.strip_prefix(&prefix).unwrap_or(rel);
                let target = stage.join(target_rel);
                write_file(&target, &bytes)?;
                plugin_done += bytes.len() as u64;
                written += bytes.len() as u64;
            }
            let target = plugins_root.join(&p.folder);
            let backup = plugins_root.join(format!(".old-{}-{}", p.folder, stamp));
            if target.exists() {
                if backup.exists() {
                    let _ = std::fs::remove_dir_all(&backup);
                }
                std::fs::rename(&target, &backup).map_err(|e| {
                    let _ = std::fs::remove_dir_all(&stage);
                    format!("无法替换功能「{}」的旧程序文件：{e}", p.manifest.name)
                })?;
            }
            if let Err(e) = std::fs::rename(&stage, &target) {
                if backup.exists() {
                    let _ = std::fs::rename(&backup, &target);
                }
                let _ = std::fs::remove_dir_all(&stage);
                return Err(format!("无法写入功能「{}」的程序文件：{e}", p.manifest.name));
            }
            if backup.exists() {
                let _ = std::fs::remove_dir_all(&backup);
            }
            if before_versions
                .get(&p.manifest.id)
                .map(|old| is_newer(&p.manifest.version, old))
                .unwrap_or(false)
            {
                updated_features.push(p.manifest.id.clone());
            }
        }
        emit_progress(app, 78.0, "shortcuts", "正在写入安装信息与快捷方式…");

        // 3) install.json — reflects the full installed feature set (including
        // previously installed features that were preserved during a reinstall).
        let installed_features = installed_features_in(&dir);
        let installed_folders: Vec<serde_json::Value> = installed_features
            .iter()
            .map(|f| {
                serde_json::json!({
                    "id": f.id,
                    "name": f.name,
                    "version": f.version,
                    "folder": f.folder,
                })
            })
            .collect();
        let manifest = serde_json::json!({
            "app": "铜锣烧工具箱",
            "version": version,
            "installedAt": chrono::Local::now().to_rfc3339(),
            "installDir": dir.to_string_lossy(),
            "features": installed_folders,
        });
        write_file(&dir.join("install.json"), serde_json::to_string_pretty(&manifest).unwrap_or_default().as_bytes())?;

        // 4) Uninstaller = copy of this setup executable
        let self_exe = std::env::current_exe().map_err(|e| format!("无法定位安装程序自身：{e}"))?;
        let uninstaller = dir.join("uninstall.exe");
        if self_exe != uninstaller {
            std::fs::copy(&self_exe, &uninstaller).map_err(|e| format!("写入卸载程序失败：{e}"))?;
        }
        let app_exe = dir.join("ArtKit.exe");
        if !app_exe.is_file() {
            return Err(format!("安装未完成：未找到 {}", app_exe.display()));
        }

        if create_shortcuts {
            let start_dir = start_menu_programs().join("ArtKit");
            let _ = std::fs::remove_dir_all(&start_dir);
            artkit_system::create_shortcut(
                &start_dir.join("ArtKit.lnk"),
                &app_exe,
                "",
                &dir,
                Some(&app_exe),
                "铜锣烧工具箱 — 专业绘画辅助工具箱",
            )?;
            let _ = artkit_system::create_shortcut(
                &start_dir.join("卸载铜锣烧工具箱.lnk"),
                &uninstaller,
                &format!("--uninstall --dir \"{}\"", dir.to_string_lossy()),
                &dir,
                Some(&uninstaller),
                "卸载铜锣烧工具箱",
            );
            if desktop_shortcut {
                let _ = artkit_system::create_shortcut(
                    &desktop_dir().join("ArtKit.lnk"),
                    &app_exe,
                    "",
                    &dir,
                    Some(&app_exe),
                    "铜锣烧工具箱 — 专业绘画辅助工具箱",
                );
            } else {
                let _ = artkit_system::remove_file_if_exists(&desktop_dir().join("ArtKit.lnk"));
            }
        }

        // 5) Uninstall registry entry (per-user, no admin required)
        emit_progress(app, 86.0, "registry", "正在注册卸载信息…");
        let display_name = "铜锣烧工具箱";
        let icon = format!("{},0", app_exe.to_string_lossy());
        let uninstall_cmd = format!("\"{}\" --uninstall --dir \"{}\"", uninstaller.to_string_lossy(), dir.to_string_lossy());
        let est_kb = ((written.max(total_bytes) / 1024).min(u32::MAX as u64)) as u32;
        let reg_key = uninstall_key();
        artkit_system::reg_set_string(reg_key, "DisplayName", display_name)?;
        artkit_system::reg_set_string(reg_key, "DisplayVersion", &version)?;
        artkit_system::reg_set_string(reg_key, "Publisher", APP_PUBLISHER)?;
        artkit_system::reg_set_string(reg_key, "InstallLocation", &dir.to_string_lossy())?;
        artkit_system::reg_set_string(reg_key, "DisplayIcon", &icon)?;
        artkit_system::reg_set_string(reg_key, "UninstallString", &uninstall_cmd)?;
        artkit_system::reg_set_string(reg_key, "QuietUninstallString", &uninstall_cmd)?;
        // 这些值必须是 REG_DWORD，否则 Windows 设置的「已安装的应用」可能整项忽略
        artkit_system::reg_set_dword(reg_key, "NoModify", 1)?;
        artkit_system::reg_set_dword(reg_key, "NoRepair", 1)?;
        artkit_system::reg_set_dword(reg_key, "EstimatedSize", est_kb)?;
        artkit_system::reg_set_string(reg_key, "InstallDate", &chrono::Local::now().format("%Y%m%d").to_string())?;
        artkit_system::reg_set_string(reg_key, "Comments", APP_TAGLINE)?;
        let _ = artkit_system::reg_delete_value(reg_key, "URLInfoAbout");

        let installed_ids: Vec<String> = installed_features.into_iter().map(|f| f.id).collect();
        Ok((installed_ids, updated_features, app_exe))
    })();

    let (installed_features, updated_features, app_exe) = match result {
        Ok(v) => {
            // 安装完整成功后再清理 .old 备份。
            for (_, bak) in &core_backups {
                let _ = std::fs::remove_file(bak);
            }
            v
        }
        Err(e) => {
            // 升级/重装中途失败：恢复旧核心文件，再按是否全新安装决定是否清理目录。
            for (target, bak) in core_backups.iter().rev() {
                let _ = std::fs::remove_file(target);
                if bak.is_file() {
                    let _ = std::fs::rename(bak, target);
                }
            }
            rollback(&dir, fresh);
            return Err(e);
        }
    };

    let mut launched = false;
    if launch_after {
        emit_progress(app, 96.0, "launch", "正在启动铜锣烧工具箱…");
        match std::process::Command::new(&app_exe).current_dir(&dir).spawn() {
            Ok(_) => launched = true,
            Err(e) => payload::log_line(&format!("启动铜锣烧工具箱失败: {e}")),
        }
    }
    emit_progress(app, 100.0, "done", "安装完成");
    Ok(InstallResult {
        ok: true,
        dir: dir.to_string_lossy().to_string(),
        installed_features,
        updated_features,
        version,
        elapsed_ms: started.elapsed().as_millis() as u64,
        launched,
        bytes_written: written,
    })
}

/// 卸载前严格确认目标确实是 ArtKit 安装目录，防止 `--dir` 被误用/篡改后删除任意目录。
fn validate_uninstall_dir(raw: &str) -> Result<PathBuf, String> {
    let path = PathBuf::from(raw.trim().trim_matches('"'));
    if raw.trim().is_empty() || !path.is_absolute() {
        return Err("拒绝卸载：安装目录必须是绝对路径。".into());
    }
    let text = path.to_string_lossy();
    if text.starts_with(r"\\") && !text.starts_with(r"\\?\") {
        return Err("拒绝卸载：不支持网络共享路径。".into());
    }
    let canon = path
        .canonicalize()
        .map_err(|e| format!("拒绝卸载：无法访问安装目录 {}（{e}）", path.display()))?;
    if !canon.is_dir() || canon.parent().is_none() {
        return Err("拒绝卸载：目标不是有效的安装目录。".into());
    }
    if let Some(profile) = std::env::var_os("USERPROFILE") {
        if let Ok(profile) = PathBuf::from(profile).canonicalize() {
            if canon == profile {
                return Err("拒绝卸载：目标目录是用户主目录，已停止删除。".into());
            }
        }
    }
    if let Ok(windir) = std::env::var("SystemRoot") {
        if let Ok(windir) = PathBuf::from(windir).canonicalize() {
            if canon == windir || windir.starts_with(&canon) {
                return Err("拒绝卸载：目标目录包含系统目录，已停止删除。".into());
            }
        }
    }
    let has_exe = canon.join("ArtKit.exe").is_file();
    let marker_ok = std::fs::read_to_string(canon.join("install.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        .map(|v| v.get("app").and_then(|x| x.as_str()) == Some("铜锣烧工具箱"))
        .unwrap_or(false);
    if !(has_exe && (marker_ok || canon.join("uninstall.exe").is_file())) {
        return Err(format!(
            "拒绝卸载：{} 不包含有效的 ArtKit 安装标记（ArtKit.exe / install.json），已停止删除。",
            canon.display()
        ));
    }
    Ok(canon)
}

pub fn perform_uninstall(app: Option<&AppHandle>, dir_arg: Option<String>, remove_user_data: bool) -> Result<UninstallResult, String> {
    let raw_dir = dir_arg
        .filter(|s| !s.trim().is_empty())
        .or_else(registry_install_dir)
        .or_else(|| existing_from_dir(&default_install_dir()).map(|(d, _)| d))
        .ok_or_else(|| "未找到 ArtKit 的安装位置，可能已经被卸载。".to_string())?;
    let dir_path = validate_uninstall_dir(&raw_dir)?;
    let dir = dir_path.to_string_lossy().to_string();
    emit_progress(app, 10.0, "kill", "正在关闭正在运行的 ArtKit 与功能进程…");
    kill_running_app(&dir_path);

    emit_progress(app, 30.0, "shortcuts", "正在移除快捷方式与注册表项…");
    if !is_selftest_mode() {
        let _ = std::fs::remove_dir_all(start_menu_programs().join("ArtKit"));
        let _ = artkit_system::remove_file_if_exists(&desktop_dir().join("ArtKit.lnk"));
    }
    let _ = artkit_system::reg_delete_tree(uninstall_key());

    let mut removed_user_data = false;
    if remove_user_data {
        emit_progress(app, 45.0, "data", "正在删除用户数据（历史、收藏、设置）…");
        let data = user_data_dir();
        if data.is_dir() && std::fs::remove_dir_all(&data).is_ok() {
            removed_user_data = true;
        }
    }

    emit_progress(app, 60.0, "files", "正在删除程序文件…");
    let self_exe = std::env::current_exe().ok();
    let self_in_dir = self_exe
        .as_ref()
        .and_then(|p| p.parent())
        .map(|p| same_dir(p, &dir_path))
        .unwrap_or(false);

    if dir_path.is_dir() {
        if self_in_dir {
            // Delete everything except the running uninstaller, then schedule its own removal.
            if let Ok(rd) = std::fs::read_dir(&dir_path) {
                for entry in rd.flatten() {
                    let p = entry.path();
                    if self_exe.as_ref().map(|s| same_file(s, &p)).unwrap_or(false) {
                        continue;
                    }
                    if p.is_dir() {
                        let _ = std::fs::remove_dir_all(&p);
                    } else {
                        let _ = std::fs::remove_file(&p);
                    }
                }
            }
            schedule_self_delete(&dir_path, self_exe.as_ref().unwrap());
        } else {
            std::fs::remove_dir_all(&dir_path).map_err(|e| format!("删除安装目录失败：{e}"))?;
        }
    }
    emit_progress(app, 100.0, "done", "卸载完成");
    Ok(UninstallResult {
        ok: true,
        dir,
        removed_user_data,
        message: if remove_user_data {
            "铜锣烧工具箱已卸载，用户数据已一并清除。".into()
        } else {
            "铜锣烧工具箱已卸载，取色历史、参考图库、素材库与设置已保留，重新安装后仍可使用。".into()
        },
    })
}

fn same_dir(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(x), Ok(y)) => x == y,
        _ => a == b,
    }
}

fn same_file(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(x), Ok(y)) => x == y,
        _ => a == b,
    }
}

/// Spawns a detached `cmd.exe` that waits for this process to exit, then removes the
/// install directory (including the running `uninstall.exe`).
fn schedule_self_delete(dir: &Path, self_exe: &Path) {
    let dir_s = dir.to_string_lossy().to_string();
    let exe_s = self_exe.to_string_lossy().to_string();
    let script = format!("ping -n 3 127.0.0.1 >nul & del /f /q \"{exe_s}\" >nul 2>nul & rmdir /s /q \"{dir_s}\" >nul 2>nul");
    let _ = quiet_command("cmd.exe", &["/C", &script]).spawn();
}

pub fn human_bytes(n: u64) -> String {
    const MB: f64 = 1024.0 * 1024.0;
    if n >= 1024 * 1024 * 1024 {
        format!("{:.2} GB", n as f64 / (1024.0 * MB))
    } else {
        format!("{:.1} MB", n as f64 / MB)
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn feature_options_flags_updates_and_newer_installed() {
        let Some(sample) = payload::plugins()
            .into_iter()
            .find(|p| p.manifest.stage == PluginStage::Stable)
        else {
            return;
        };
        let id = sample.manifest.id.clone();
        let folder = sample.folder.clone();
        let name = sample.manifest.name.clone();

        let old = vec![InstalledFeature { id: id.clone(), name: name.clone(), version: "0.0.1".into(), folder: folder.clone() }];
        let opts = feature_options(&old, true);
        let o = opts.iter().find(|p| p.id == id).expect("sample present");
        assert!(o.installed);
        assert!(o.update_available, "installed older version must be flagged as updatable");
        assert!(!o.installed_newer);

        let same = vec![InstalledFeature { id: id.clone(), name: name.clone(), version: sample.manifest.version.clone(), folder: folder.clone() }];
        let o_same = feature_options(&same, true).into_iter().find(|p| p.id == id).expect("sample present");
        assert!(!o_same.update_available);
        assert!(!o_same.installed_newer);

        let newer = vec![InstalledFeature { id: id.clone(), name, version: "99.0.0".into(), folder }];
        let o_new = feature_options(&newer, true).into_iter().find(|p| p.id == id).expect("sample present");
        assert!(!o_new.update_available);
        assert!(o_new.installed_newer, "installed newer version must be preserved instead of downgraded");
    }
}