use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::manifest::{api_compatible, validate_manifest, PluginManifest, PluginStage};

#[derive(Debug, Error)]
pub enum PackageError {
    #[error("无法读取功能包：{0}")]
    Io(#[from] std::io::Error),
    #[error("功能清单解析失败：{0}")]
    Json(String),
    #[error("功能包无效：{0}")]
    Invalid(String),
    #[error("不支持的功能：{0}")]
    Unsupported(String),
}

/// `plugin.json` – runtime entry description of a plugin package.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PluginEntry {
    /// Only `process` is supported by the v1 runtime.
    #[serde(default = "default_runtime")]
    pub runtime: String,
    /// Executable relative to the package directory (e.g. `bin/plugin.exe`).
    #[serde(default)]
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub capabilities: Vec<String>,
    #[serde(default)]
    pub description: Option<String>,
}

fn default_runtime() -> String {
    "process".to_string()
}

/// A loaded, validated plugin package on disk.
#[derive(Debug, Clone)]
pub struct PluginPackage {
    pub dir: PathBuf,
    pub manifest: PluginManifest,
    pub entry: Option<PluginEntry>,
}

/// Reads only `manifest.json` (tolerates a missing/invalid entry for catalog scans).
pub fn load_manifest(dir: &Path) -> Result<PluginManifest, PackageError> {
    let path = dir.join("manifest.json");
    let text = std::fs::read_to_string(&path)
        .map_err(|e| PackageError::Io(std::io::Error::new(e.kind(), format!("{}: {}", path.display(), e))))?;
    let manifest: PluginManifest =
        serde_json::from_str(&text).map_err(|e| PackageError::Json(format!("{}: {}", path.display(), e)))?;
    Ok(manifest)
}

impl PluginPackage {
    /// Loads and validates a complete package folder.
    pub fn load(dir: &Path) -> Result<Self, PackageError> {
        let manifest = load_manifest(dir)?;
        validate_manifest(&manifest).map_err(PackageError::Invalid)?;

        if manifest.stage == PluginStage::Planned {
            return Ok(Self { dir: dir.to_path_buf(), manifest, entry: None });
        }
        if manifest.entry.trim().is_empty() {
            return Err(PackageError::Invalid("缺少 entry 字段（例如 plugin.json）".into()));
        }
        if manifest.entry.trim().is_empty() || !is_safe_relative_path(&manifest.entry) {
            return Err(PackageError::Invalid("manifest 的 entry 字段无效".into()));
        }
        let entry_path = dir.join(&manifest.entry);
        let text = std::fs::read_to_string(&entry_path)
            .map_err(|_| PackageError::Invalid(format!("找不到入口文件 {}", manifest.entry)))?;
        let entry: PluginEntry =
            serde_json::from_str(&text).map_err(|e| PackageError::Json(format!("{}: {}", manifest.entry, e)))?;
        let mut manifest = manifest;
        // `plugin.json` may also declare capabilities; merge them into the manifest so
        // the host resolves capabilities from a single place.
        for cap in &entry.capabilities {
            if !manifest.capabilities.contains(cap) {
                manifest.capabilities.push(cap.clone());
            }
        }
        if entry.runtime != "process" {
            return Err(PackageError::Unsupported(format!(
                "运行时 “{}” 尚不受支持（当前仅支持独立进程功能 process）",
                entry.runtime
            )));
        }
        if entry.command.trim().is_empty() || !is_safe_relative_path(&entry.command) {
            return Err(PackageError::Invalid("plugin.json 的 command 字段无效".into()));
        }
        if !api_compatible(&manifest.api_version) {
            return Err(PackageError::Unsupported(format!(
                "功能要求 API {}，与当前 ArtKit 不兼容",
                manifest.api_version
            )));
        }
        Ok(Self { dir: dir.to_path_buf(), manifest, entry: Some(entry) })
    }

    /// Resolves the plugin executable.
    ///
    /// 1. `<package>/<command>` (installed / staged packages)
    /// 2. `<exe_dir>/<file name of command>` (development builds, where the
    ///    plugin backend sits next to `ArtKit.exe` in `target/<profile>/`)
    pub fn resolve_command(&self, exe_dir: &Path) -> Option<PathBuf> {
        let entry = self.entry.as_ref()?;
        if !is_safe_relative_path(&entry.command) {
            return None;
        }
        let rel = self.dir.join(&entry.command);
        if rel.is_file() {
            // 规范化后必须仍位于功能包目录内，防止符号链接/联接把命令指向目录外。
            if let (Ok(root), Ok(full)) = (self.dir.canonicalize(), rel.canonicalize()) {
                if full.starts_with(&root) {
                    return Some(rel);
                }
            }
        }
        let file = Path::new(&entry.command).file_name()?;
        let sibling = exe_dir.join(file);
        if sibling.is_file() {
            return Some(sibling);
        }
        None
    }

    /// Total size of all files in the package directory.
    pub fn size_bytes(&self) -> u64 {
        dir_size(&self.dir)
    }
}

/// 合法性：必须是纯相对路径，只允许普通路径段，拒绝盘符/根路径/`..`/Windows 流冒号。
fn is_safe_relative_path(raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.starts_with('/') || trimmed.starts_with('\\') || trimmed.contains(':') {
        return false;
    }
    let normalized = trimmed.replace('\\', "/");
    !normalized.split('/').any(|seg| seg.is_empty() || seg == "." || seg == ".." || seg.contains('\0'))
}

/// Recursively sums file sizes (ignores errors on individual entries).
pub fn dir_size(dir: &Path) -> u64 {
    let mut total = 0u64;
    let Ok(rd) = std::fs::read_dir(dir) else { return 0 };
    for entry in rd.flatten() {
        let path = entry.path();
        match entry.metadata() {
            Ok(meta) if meta.is_dir() => total += dir_size(&path),
            Ok(meta) if meta.is_file() => total += meta.len(),
            _ => {}
        }
    }
    total
}