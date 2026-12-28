use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex as StdMutex, Weak};
use std::time::Duration;

use artkit_core::paths::AppPaths;
use artkit_plugin_api::integrity::sha256_of_dir;
use artkit_plugin_api::manifest::is_newer;
use artkit_plugin_api::package::{dir_size, PluginPackage};
use artkit_plugin_api::PluginStage;
use artkit_storage::{now_millis, Database, InstalledPlugin};
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::sync::{broadcast, Mutex as AsyncMutex};

use crate::error::ManagerError;
use crate::process::PluginProcess;

/// Default RPC timeout for regular plugin methods.
pub const RPC_TIMEOUT: Duration = Duration::from_secs(12);
/// Timeout used while activating a plugin process.
pub const ACTIVATE_TIMEOUT: Duration = Duration::from_secs(10);
const DEACTIVATE_GRACE: Duration = Duration::from_millis(1500);

#[derive(Debug, Clone)]
pub enum ManagerEvent {
    /// A plugin pushed an event (`color.picked`, …).
    Notification { plugin_id: String, event: String, data: Value },
    /// Installed/enabled/running state of a plugin changed.
    StateChanged { plugin_id: String },
    /// A plugin process died unexpectedly.
    Crashed { plugin_id: String, message: String },
}

/// View model of a plugin for the UI (catalog + installed + runtime state).
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginInfo {
    pub manifest: artkit_plugin_api::PluginManifest,
    pub installed: bool,
    pub installed_version: Option<String>,
    pub enabled: bool,
    pub running: bool,
    pub has_update: bool,
    pub available_version: Option<String>,
    pub install_path: Option<String>,
    /// `not_installed` | `enabled` | `disabled` | `crashed` | `planned`
    pub state: String,
    pub size_bytes: Option<u64>,
    pub sha256: Option<String>,
    pub installed_at: Option<i64>,
    pub error: Option<String>,
    pub data_dir: Option<String>,
    pub source: Option<String>,
    pub pid: Option<u32>,
}

#[derive(Debug, Clone, Deserialize)]
struct StoreCatalog {
    #[serde(default)]
    packages: Vec<StoreCatalogEntry>,
}

#[derive(Debug, Clone, Deserialize)]
struct StoreCatalogEntry {
    id: String,
    version: String,
    sha256: String,
}

/// Returned after an install / update with the computed package fingerprint.
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstallOutcome {
    pub info: PluginInfo,
    pub sha256: String,
    pub verified_against_store: bool,
}

pub struct PluginManager {
    paths: AppPaths,
    db: Arc<Database>,
    events: broadcast::Sender<ManagerEvent>,
    processes: AsyncMutex<HashMap<String, Arc<PluginProcess>>>,
    /// 每个功能一把启动锁：并发 `activate` 时第二个调用等待并复用第一个启动的进程，避免拉起孤儿进程。
    activate_locks: StdMutex<HashMap<String, Arc<AsyncMutex<()>>>>,
    /// Last activation/runtime error per plugin id (cleared on successful activate).
    last_errors: StdMutex<HashMap<String, String>>,
}

impl PluginManager {
    pub fn new(paths: AppPaths, db: Arc<Database>) -> Result<Arc<Self>, ManagerError> {
        std::fs::create_dir_all(&paths.user_plugins_dir)?;
        std::fs::create_dir_all(&paths.plugins_data_dir)?;
        let (events, _) = broadcast::channel(128);
        let mgr = Arc::new(Self {
            paths,
            db,
            events,
            processes: AsyncMutex::new(HashMap::new()),
            activate_locks: StdMutex::new(HashMap::new()),
            last_errors: StdMutex::new(HashMap::new()),
        });
        if let Err(e) = mgr.sync_bundled() {
            log::warn!("plugin-manager: 同步内置功能失败：{e}");
        }
        Ok(mgr)
    }

    /// Spawns a background thread that records crashes reported by plugin processes.
    ///
    /// Runs on its own thread + current-thread runtime so it can be called from sync
    /// startup code (Tauri `setup`) where no Tokio reactor is active yet.
    pub fn watch_crashes(self: &Arc<Self>) {
        let rx = self.subscribe();
        let weak: Weak<Self> = Arc::downgrade(self);
        let spawned = std::thread::Builder::new().name("artkit-crash-watch".into()).spawn(move || {
            let Ok(rt) = tokio::runtime::Builder::new_current_thread().enable_time().build() else { return };
            rt.block_on(async move {
                let mut rx = rx;
                loop {
                    match rx.recv().await {
                        Ok(ManagerEvent::Crashed { plugin_id, message }) => {
                            if let Some(mgr) = weak.upgrade() {
                                mgr.last_errors.lock().unwrap_or_else(|e| e.into_inner()).insert(plugin_id, message);
                            }
                        }
                        Ok(_) => {}
                        Err(broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(broadcast::error::RecvError::Closed) => break,
                    }
                }
            });
        });
        if let Err(e) = spawned {
            log::warn!("plugin-manager: 无法启动崩溃监听线程：{e}");
        }
    }

    pub fn subscribe(&self) -> broadcast::Receiver<ManagerEvent> {
        self.events.subscribe()
    }

    pub fn paths(&self) -> &AppPaths {
        &self.paths
    }

    fn emit(&self, event: ManagerEvent) {
        let _ = self.events.send(event);
    }

    fn set_error(&self, id: &str, message: Option<String>) {
        let mut map = self.last_errors.lock().unwrap_or_else(|e| e.into_inner());
        match message {
            Some(m) => {
                map.insert(id.to_string(), m);
            }
            None => {
                map.remove(id);
            }
        }
    }

    fn last_error(&self, id: &str) -> Option<String> {
        self.last_errors.lock().unwrap_or_else(|e| e.into_inner()).get(id).cloned()
    }

    // ------------------------------------------------------------------
    // Store & package discovery
    // ------------------------------------------------------------------

    /// All packages in the plugin store (stable + planned), sorted by folder name.
    pub fn store_packages(&self) -> Vec<PluginPackage> {
        let mut out = Vec::new();
        let store = &self.paths.store_dir;
        let Ok(rd) = std::fs::read_dir(store) else {
            // Installed copies no longer ship a store: installed features come
            // from `<exe>/plugins`, so a missing store is expected, not a fault.
            log::debug!("plugin-manager: 功能仓库目录不存在：{}", store.display());
            return out;
        };
        let mut dirs: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
        dirs.sort();
        for dir in dirs {
            if !dir.join("manifest.json").is_file() {
                continue;
            }
            match PluginPackage::load(&dir) {
                Ok(pkg) => out.push(pkg),
                Err(e) => log::warn!("plugin-manager: 跳过 {}：{e}", dir.display()),
            }
        }
        out
    }

    fn store_catalog(&self) -> Option<StoreCatalog> {
        let path = self.paths.store_dir.join("catalog.json");
        let text = std::fs::read_to_string(&path).ok()?;
        serde_json::from_str(&text).ok()
    }

    /// Reconciles the database with plugins bundled by the installer (`<exe>/plugins`).
    pub fn sync_bundled(&self) -> Result<(), ManagerError> {
        let bundled_dir = self.paths.bundled_plugins_dir();
        let installed = self.db.list_installed()?;
        let mut seen: HashSet<String> = HashSet::new();

        if bundled_dir.is_dir() {
            let mut dirs: Vec<PathBuf> =
                std::fs::read_dir(&bundled_dir)?.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
            dirs.sort();
            for dir in dirs {
                if !dir.join("manifest.json").is_file() {
                    continue;
                }
                let pkg = match PluginPackage::load(&dir) {
                    Ok(p) => p,
                    Err(e) => {
                        log::warn!("plugin-manager: 忽略无效的内置功能 {}：{e}", dir.display());
                        continue;
                    }
                };
                if pkg.manifest.stage == PluginStage::Planned {
                    continue;
                }
                let id = pkg.manifest.id.clone();
                seen.insert(id.clone());
                let existing = installed.iter().find(|p| p.id == id);
                let sha = sha256_of_dir(&dir).unwrap_or_default();
                match existing {
                    None => {
                        let row = InstalledPlugin {
                            id: id.clone(),
                            version: pkg.manifest.version.clone(),
                            enabled: true,
                            installed_at: now_millis(),
                            source: "bundled".into(),
                            install_path: dir.to_string_lossy().to_string(),
                            sha256: sha,
                        };
                        self.db.upsert_installed(&row)?;
                        log::info!("plugin-manager: 登记安装器内置功能 {} v{}", id, row.version);
                    }
                    Some(old) => {
                        let dir_str = dir.to_string_lossy().to_string();
                        let moved = old.install_path != dir_str || old.source != "bundled";
                        let changed = moved
                            || old.version != pkg.manifest.version
                            || old.sha256 != sha;
                        if changed {
                            let row = InstalledPlugin {
                                version: pkg.manifest.version.clone(),
                                sha256: sha,
                                enabled: old.enabled,
                                source: "bundled".into(),
                                install_path: dir_str,
                                ..old.clone()
                            };
                            self.db.upsert_installed(&row)?;
                            if moved {
                                log::info!("plugin-manager: 功能 {} 已切换为安装器管理（{}）", id, row.install_path);
                                // Remove the legacy per-user program copy; user data lives
                                // separately under plugin-data/ and is never touched here.
                                let legacy_dir = PathBuf::from(&old.install_path);
                                if legacy_dir != dir
                                    && legacy_dir.starts_with(&self.paths.user_plugins_dir)
                                    && legacy_dir.is_dir()
                                {
                                    let _ = std::fs::remove_dir_all(&legacy_dir);
                                }
                            } else {
                                log::info!("plugin-manager: 内置功能 {} 已由安装器更新到 v{}", id, row.version);
                            }
                        }
                    }
                }
            }
        }

        // Drop registry rows whose program files disappeared.
        let installed_deployment = self.paths.exe_dir.join("install.json").is_file() || bundled_dir.is_dir();
        for row in &installed {
            if seen.contains(&row.id) {
                if row.source == "bundled" && !Path::new(&row.install_path).is_dir() {
                    self.db.remove_installed(&row.id)?;
                    log::info!("plugin-manager: 移除已失效的内置功能登记 {}", row.id);
                }
                continue;
            }
            if installed_deployment {
                // Installed ArtKit treats `<exe>/plugins` (what the setup program copied)
                // as the only source of installed features. Any leftover row from a
                // previous dev/runtime install must not reappear in 功能管理 — keep its
                // user data under plugin-data/, remove only the stale program copy.
                self.db.remove_installed(&row.id)?;
                let legacy_dir = PathBuf::from(&row.install_path);
                if legacy_dir != bundled_dir && legacy_dir.starts_with(&self.paths.user_plugins_dir) && legacy_dir.is_dir() {
                    let _ = std::fs::remove_dir_all(&legacy_dir);
                }
                log::info!("plugin-manager: 移除当前安装中不存在的功能登记 {}", row.id);
            } else if row.source == "bundled" && !Path::new(&row.install_path).is_dir() {
                self.db.remove_installed(&row.id)?;
                log::info!("plugin-manager: 移除已失效的内置功能登记 {}", row.id);
            }
        }
        Ok(())
    }

    // ------------------------------------------------------------------
    // Catalog / views
    // ------------------------------------------------------------------

    pub fn catalog(&self) -> Result<Vec<PluginInfo>, ManagerError> {
        let store = self.store_packages();
        let installed = self.db.list_installed()?;
        let running: HashSet<String> = {
            // Non-blocking peek at running processes is fine here because the
            // lock is only held for a HashMap scan.
            let map = self.processes.try_lock();
            match map {
                Ok(m) => m.iter().filter(|(_, p)| p.is_alive()).map(|(k, _)| k.clone()).collect(),
                Err(_) => HashSet::new(),
            }
        };
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        for pkg in &store {
            let inst = installed.iter().find(|i| i.id == pkg.manifest.id);
            out.push(self.build_info(pkg, Some(pkg), inst, &running));
            seen.insert(pkg.manifest.id.clone());
        }
        for inst in &installed {
            if seen.contains(&inst.id) {
                continue;
            }
            let dir = PathBuf::from(&inst.install_path);
            if let Ok(pkg) = PluginPackage::load(&dir) {
                out.push(self.build_info(&pkg, Some(&pkg), Some(inst), &running));
            }
        }
        Ok(out)
    }

    fn build_info(
        &self,
        manifest_src: &PluginPackage,
        store_pkg: Option<&PluginPackage>,
        inst: Option<&InstalledPlugin>,
        running: &HashSet<String>,
    ) -> PluginInfo {
        let manifest = manifest_src.manifest.clone();
        let id = manifest.id.clone();

        if manifest.stage == PluginStage::Planned {
            return PluginInfo {
                manifest,
                installed: false,
                installed_version: None,
                enabled: false,
                running: false,
                has_update: false,
                available_version: None,
                install_path: None,
                state: "planned".into(),
                size_bytes: None,
                sha256: None,
                installed_at: None,
                error: None,
                data_dir: None,
                source: None,
                pid: None,
            };
        }

        let available_version = store_pkg.map(|p| p.manifest.version.clone());
        let size_bytes = store_pkg.map(|p| p.size_bytes());

        match inst {
            None => PluginInfo {
                manifest,
                installed: false,
                installed_version: None,
                enabled: false,
                running: false,
                has_update: false,
                available_version,
                install_path: None,
                state: "not_installed".into(),
                size_bytes,
                sha256: None,
                installed_at: None,
                error: None,
                data_dir: None,
                source: None,
                pid: None,
            },
            Some(row) => {
                let is_running = running.contains(&id);
                let error = self.last_error(&id);
                let state = if !row.enabled {
                    "disabled"
                } else if error.is_some() && !is_running {
                    "crashed"
                } else {
                    "enabled"
                };
                let has_update = is_newer(&manifest.version, &row.version);
                PluginInfo {
                    manifest,
                    installed: true,
                    installed_version: Some(row.version.clone()),
                    enabled: row.enabled,
                    running: is_running,
                    has_update,
                    available_version,
                    install_path: Some(row.install_path.clone()),
                    state: state.into(),
                    size_bytes: Some(size_bytes.unwrap_or_else(|| dir_size(Path::new(&row.install_path)))),
                    sha256: Some(row.sha256.clone()),
                    installed_at: Some(row.installed_at),
                    error,
                    data_dir: Some(self.paths.plugin_data_dir(&id).to_string_lossy().to_string()),
                    source: Some(row.source.clone()),
                    pid: self.process_pid(&id),
                }
            }
        }
    }

    fn process_pid(&self, id: &str) -> Option<u32> {
        let map = self.processes.try_lock().ok()?;
        let p = map.get(id)?;
        if p.is_alive() {
            Some(p.pid)
        } else {
            None
        }
    }

    pub fn info(&self, id: &str) -> Result<PluginInfo, ManagerError> {
        self.catalog()?
            .into_iter()
            .find(|p| p.manifest.id == id)
            .ok_or_else(|| ManagerError::NotFound(id.to_string()))
    }

    // ------------------------------------------------------------------
    // Install / uninstall / update
    // ------------------------------------------------------------------

    fn find_store_package(&self, id: &str) -> Result<PluginPackage, ManagerError> {
        self.store_packages()
            .into_iter()
            .find(|p| p.manifest.id == id)
            .ok_or_else(|| ManagerError::NotFound(id.to_string()))
    }

    /// Verifies a freshly copied store package against `store/catalog.json`.
    fn verify_store_integrity(&self, id: &str, version: &str, sha: &str) -> Result<bool, ManagerError> {
        let Some(catalog) = self.store_catalog() else {
            return Ok(false);
        };
        let Some(entry) = catalog.packages.iter().find(|p| p.id == id && p.version == version) else {
            return Ok(false);
        };
        if !entry.sha256.eq_ignore_ascii_case(sha) {
            return Err(ManagerError::Integrity(format!(
                "{} 的 SHA-256 与仓库清单不一致（期望 {}…，实际 {}…）",
                id,
                &entry.sha256[..entry.sha256.len().min(12)],
                &sha[..sha.len().min(12)]
            )));
        }
        Ok(true)
    }

    /// Checks that every declared dependency is installed, satisfies the version
    /// requirement and is currently enabled. Returns a readable error otherwise.
    pub fn check_dependencies(&self, manifest: &artkit_plugin_api::PluginManifest) -> Result<(), ManagerError> {
        for dep in &manifest.dependencies {
            let Some(row) = self.db.get_installed(&dep.id)? else {
                let pretty = self
                    .store_packages()
                    .into_iter()
                    .find(|p| p.manifest.id == dep.id)
                    .map(|p| p.manifest.name)
                    .unwrap_or_else(|| dep.id.clone());
                let need = if dep.version.trim().is_empty() { String::new() } else { format!("（需要 v{} 或更高）", dep.version) };
                return Err(ManagerError::Dependency(format!("缺少依赖功能「{pretty}」{need}，请先安装后再试")));
            };
            if !artkit_plugin_api::manifest::version_satisfies(&row.version, &dep.version) {
                return Err(ManagerError::Dependency(format!(
                    "依赖功能 {} 版本过低：已安装 v{}，需要 v{} 或更高",
                    dep.id, row.version, dep.version
                )));
            }
            if !row.enabled {
                return Err(ManagerError::Dependency(format!("依赖功能「{}」已被禁用，请先启用后再试", dep.id)));
            }
        }
        Ok(())
    }

    /// Copies `src_dir` into `plugins/.staging/<id>-<stamp>` and validates the copy
    /// (manifest, entry, SHA-256) before anything installed is touched.
    fn stage_package(&self, id: &str, src_dir: &Path) -> Result<(PathBuf, PluginPackage, String), ManagerError> {
        let staging_root = self.paths.staging_dir();
        std::fs::create_dir_all(&staging_root)?;
        let stage = staging_root.join(format!("{}-{}", id, now_millis()));
        if stage.exists() {
            let _ = std::fs::remove_dir_all(&stage);
        }
        artkit_system::copy_dir_all(src_dir, &stage)?;
        let pkg = match PluginPackage::load(&stage) {
            Ok(p) => p,
            Err(e) => {
                let _ = std::fs::remove_dir_all(&stage);
                return Err(e.into());
            }
        };
        if pkg.manifest.id != id {
            let _ = std::fs::remove_dir_all(&stage);
            return Err(ManagerError::InvalidPackage(format!(
                "功能包声明的 ID（{}）与目标功能（{}）不一致",
                pkg.manifest.id, id
            )));
        }
        let sha = match sha256_of_dir(&stage) {
            Ok(s) => s,
            Err(e) => {
                let _ = std::fs::remove_dir_all(&stage);
                return Err(e.into());
            }
        };
        Ok((stage, pkg, sha))
    }

    /// Moves the staged package into `target`. An existing `target` is first moved
    /// aside into `plugins/.backup/<id>-<stamp>` so the caller can roll back.
    /// Returns the backup path (if there was a previous directory).
    fn swap_package(&self, id: &str, stage_dir: &Path, target: &Path) -> Result<Option<PathBuf>, ManagerError> {
        let backup_root = self.paths.backup_dir();
        std::fs::create_dir_all(&backup_root)?;
        let backup = backup_root.join(format!("{}-{}", id, now_millis()));
        let had_old = target.exists();
        if had_old {
            if std::fs::rename(target, &backup).is_err() {
                artkit_system::copy_dir_all(target, &backup)
                    .map_err(|e| ManagerError::Runtime(format!("无法备份旧版本（{e}），更新已中止")))?;
                std::fs::remove_dir_all(target)
                    .map_err(|e| ManagerError::Runtime(format!("无法替换旧版本目录：{e}")))?;
            }
        }
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent)?;
        }
        if let Err(e) = std::fs::rename(stage_dir, target) {
            if had_old {
                let _ = std::fs::rename(&backup, target);
            }
            let _ = std::fs::remove_dir_all(stage_dir);
            return Err(ManagerError::Runtime(format!("无法写入功能目录：{e}")));
        }
        Ok(if had_old { Some(backup) } else { None })
    }

    /// Restores the backup produced by [`Self::swap_package`] (used when an update fails).
    fn rollback_package(&self, target: &Path, backup: Option<&Path>) {
        if target.exists() {
            let _ = std::fs::remove_dir_all(target);
        }
        if let Some(b) = backup {
            if b.exists() {
                if std::fs::rename(b, target).is_err() {
                    let _ = artkit_system::copy_dir_all(b, target);
                    let _ = std::fs::remove_dir_all(b);
                }
            }
        }
    }

    /// Deletes the backup of a successful update/install.
    fn commit_package(&self, backup: Option<PathBuf>) {
        if let Some(b) = backup {
            let _ = std::fs::remove_dir_all(b);
        }
    }

    /// Installs a plugin from the local plugin store and activates it.
    pub async fn install_from_store(self: &Arc<Self>, id: &str) -> Result<InstallOutcome, ManagerError> {
        let store_pkg = self.find_store_package(id)?;
        if store_pkg.manifest.stage == PluginStage::Planned {
            return Err(ManagerError::Planned);
        }
        self.check_dependencies(&store_pkg.manifest)?;
        if let Some(existing) = self.db.get_installed(id)? {
            if !is_newer(&store_pkg.manifest.version, &existing.version) {
                return Err(ManagerError::InvalidPackage(format!(
                    "{} 已安装（v{}），无需重复安装",
                    id, existing.version
                )));
            }
            return self.update(id).await;
        }

        // Stage + validate + verify integrity before touching the installed directory.
        let (stage, staged_pkg, sha) = self.stage_package(id, &store_pkg.dir)?;
        let verified = match self.verify_store_integrity(id, &staged_pkg.manifest.version, &sha) {
            Ok(v) => v,
            Err(e) => {
                let _ = std::fs::remove_dir_all(&stage);
                return Err(e);
            }
        };
        let target = self.paths.user_plugins_dir.join(id);
        let backup = self.swap_package(id, &stage, &target)?;
        let row = InstalledPlugin {
            id: id.to_string(),
            version: staged_pkg.manifest.version.clone(),
            enabled: true,
            installed_at: now_millis(),
            source: "store".into(),
            install_path: target.to_string_lossy().to_string(),
            sha256: sha.clone(),
        };
        if let Err(e) = self.db.upsert_installed(&row) {
            self.rollback_package(&target, backup.as_deref());
            return Err(e.into());
        }
        self.commit_package(backup);
        log::info!(
            "plugin-manager: 已安装 {} v{}（sha256 {}…，仓库校验：{}）",
            id,
            row.version,
            &sha[..sha.len().min(12)],
            if verified { "通过" } else { "未提供清单" }
        );
        self.emit(ManagerEvent::StateChanged { plugin_id: id.to_string() });

        if let Err(e) = self.activate(id).await {
            return Err(ManagerError::Runtime(format!("功能已安装，但启动失败：{e}")));
        }
        let info = self.info(id)?;
        Ok(InstallOutcome { info, sha256: sha, verified_against_store: verified })
    }

    /// Installs a plugin from a local package folder or `.zip` archive.
    pub async fn install_from_local(self: &Arc<Self>, path: &Path) -> Result<InstallOutcome, ManagerError> {
        let mut temp_dir: Option<PathBuf> = None;
        let pkg_dir: PathBuf = if path.is_file() {
            let stamp = now_millis();
            let dest = self.paths.cache_dir.join(format!("import-{stamp}"));
            std::fs::create_dir_all(&dest)?;
            if let Err(e) = extract_zip(path, &dest) {
                let _ = std::fs::remove_dir_all(&dest);
                return Err(ManagerError::InvalidPackage(format!("无法解压功能包：{e}")));
            }
            temp_dir = Some(dest.clone());
            // The manifest may be at the archive root or inside one top folder.
            if dest.join("manifest.json").is_file() {
                dest
            } else {
                let nested = std::fs::read_dir(&dest)?.flatten().map(|e| e.path()).find(|p| p.join("manifest.json").is_file());
                match nested {
                    Some(p) => p,
                    None => {
                        let _ = std::fs::remove_dir_all(&dest);
                        return Err(ManagerError::InvalidPackage("压缩包内未找到 manifest.json".into()));
                    }
                }
            }
        } else if path.is_dir() {
            path.to_path_buf()
        } else {
            return Err(ManagerError::InvalidPackage(format!("路径不存在：{}", path.display())));
        };

        let result = self.install_from_loaded_dir(&pkg_dir).await;
        if let Some(tmp) = temp_dir {
            let _ = std::fs::remove_dir_all(&tmp);
        }
        result
    }

    async fn install_from_loaded_dir(self: &Arc<Self>, pkg_dir: &Path) -> Result<InstallOutcome, ManagerError> {
        let pkg = PluginPackage::load(pkg_dir)?;
        if pkg.manifest.stage == PluginStage::Planned {
            return Err(ManagerError::Planned);
        }
        let id = pkg.manifest.id.clone();
        self.check_dependencies(&pkg.manifest)?;
        if let Some(existing) = self.db.get_installed(&id)? {
            if is_newer(&pkg.manifest.version, &existing.version) {
                // Upgrade path from a local package: atomic swap with rollback, keeps enabled state.
                return self.replace_package(&id, &existing, pkg_dir, "local", false).await;
            }
            return Err(ManagerError::InvalidPackage(format!(
                "{} 已安装（v{}），本地功能包版本（v{}）并不更新",
                id, existing.version, pkg.manifest.version
            )));
        }

        let (stage, staged_pkg, sha) = self.stage_package(&id, pkg_dir)?;
        let target = self.paths.user_plugins_dir.join(&id);
        let backup = self.swap_package(&id, &stage, &target)?;
        let row = InstalledPlugin {
            id: id.clone(),
            version: staged_pkg.manifest.version.clone(),
            enabled: true,
            installed_at: now_millis(),
            source: "local".into(),
            install_path: target.to_string_lossy().to_string(),
            sha256: sha.clone(),
        };
        if let Err(e) = self.db.upsert_installed(&row) {
            self.rollback_package(&target, backup.as_deref());
            return Err(e.into());
        }
        self.commit_package(backup);
        log::info!("plugin-manager: 已从本地功能包安装 {} v{}（sha256 {}…）", id, row.version, &sha[..sha.len().min(12)]);
        self.emit(ManagerEvent::StateChanged { plugin_id: id.clone() });
        if let Err(e) = self.activate(&id).await {
            return Err(ManagerError::Runtime(format!("功能已安装，但启动失败：{e}")));
        }
        let info = self.info(&id)?;
        Ok(InstallOutcome { info, sha256: sha, verified_against_store: false })
    }

    /// Replaces an installed plugin with the newer package from the store.
    /// New files are staged and verified first; if activation of the new
    /// version fails the previous version is restored and re-activated.
    pub async fn update(self: &Arc<Self>, id: &str) -> Result<InstallOutcome, ManagerError> {
        let row = self.db.get_installed(id)?.ok_or_else(|| ManagerError::NotInstalled(id.to_string()))?;
        let store_pkg = self.find_store_package(id)?;
        if store_pkg.manifest.stage == PluginStage::Planned {
            return Err(ManagerError::Planned);
        }
        if !is_newer(&store_pkg.manifest.version, &row.version) {
            return Err(ManagerError::InvalidPackage("当前已是最新版本".into()));
        }
        self.check_dependencies(&store_pkg.manifest)?;
        self.replace_package(id, &row, &store_pkg.dir, &row.source.clone(), true).await
    }

    async fn replace_package(
        self: &Arc<Self>,
        id: &str,
        old: &InstalledPlugin,
        src_dir: &Path,
        source: &str,
        verify_against_store: bool,
    ) -> Result<InstallOutcome, ManagerError> {
        let (stage, staged_pkg, sha) = self.stage_package(id, src_dir)?;
        let verified = if verify_against_store {
            match self.verify_store_integrity(id, &staged_pkg.manifest.version, &sha) {
                Ok(v) => v,
                Err(e) => {
                    let _ = std::fs::remove_dir_all(&stage);
                    return Err(e);
                }
            }
        } else {
            false
        };

        // Stop the old process first so its executable can be replaced on Windows.
        self.deactivate(id).await;
        let target = PathBuf::from(&old.install_path);
        let backup = match self.swap_package(id, &stage, &target) {
            Ok(b) => b,
            Err(e) => {
                if old.enabled {
                    let _ = self.activate(id).await;
                }
                return Err(e);
            }
        };
        let new_row = InstalledPlugin {
            id: id.to_string(),
            version: staged_pkg.manifest.version.clone(),
            enabled: old.enabled,
            installed_at: now_millis(),
            source: source.to_string(),
            install_path: target.to_string_lossy().to_string(),
            sha256: sha.clone(),
        };
        if let Err(e) = self.db.upsert_installed(&new_row) {
            self.rollback_package(&target, backup.as_deref());
            if old.enabled {
                let _ = self.activate(id).await;
            }
            return Err(e.into());
        }

        if old.enabled {
            if let Err(e) = self.activate(id).await {
                log::error!(
                    "plugin-manager: 更新 {id} 到 v{} 后启动失败，回滚到 v{}：{e}",
                    new_row.version,
                    old.version
                );
                self.deactivate(id).await;
                self.rollback_package(&target, backup.as_deref());
                let _ = self.db.upsert_installed(old);
                self.set_error(id, None);
                // Best effort: bring the previous version back up.
                let _ = self.activate(id).await;
                self.emit(ManagerEvent::StateChanged { plugin_id: id.to_string() });
                return Err(ManagerError::Runtime(format!(
                    "更新失败，已回滚到 v{}：{e}",
                    old.version
                )));
            }
        }
        self.commit_package(backup);
        self.set_error(id, None);
        log::info!("plugin-manager: 已更新 {id} v{} → v{}", old.version, new_row.version);
        self.emit(ManagerEvent::StateChanged { plugin_id: id.to_string() });
        let info = self.info(id)?;
        Ok(InstallOutcome { info, sha256: sha, verified_against_store: verified })
    }

    /// Returns `(id, name, enabled)` for installed features that declare a
    /// dependency on `target_id`. When `only_enabled` is true, disabled
    /// dependents are ignored (used by `disable`).
    fn dependent_features(&self, target_id: &str, only_enabled: bool) -> Vec<(String, String, bool)> {
        let mut out = Vec::new();
        let Ok(rows) = self.db.list_installed() else { return out };
        for row in rows {
            if row.id == target_id || (only_enabled && !row.enabled) {
                continue;
            }
            let dir = PathBuf::from(&row.install_path);
            let Ok(pkg) = PluginPackage::load(&dir) else { continue };
            if pkg.manifest.dependencies.iter().any(|d| d.id == target_id) {
                out.push((row.id, pkg.manifest.name, row.enabled));
            }
        }
        out.sort_by(|a, b| a.1.cmp(&b.1));
        out
    }

    /// Keeps `<exeDir>/install.json` in sync after a console uninstall so the
    /// installer and external tooling never see a removed feature as installed.
    fn remove_from_install_manifest(&self, id: &str) {
        let path = self.paths.exe_dir.join("install.json");
        let Ok(text) = std::fs::read_to_string(&path) else { return };
        let Ok(mut value) = serde_json::from_str::<Value>(&text) else { return };
        let mut changed = false;
        if let Some(arr) = value.get_mut("features").and_then(|v| v.as_array_mut()) {
            let before = arr.len();
            arr.retain(|x| x.get("id").and_then(|v| v.as_str()) != Some(id));
            changed |= arr.len() != before;
        }
        if let Some(arr) = value.get_mut("plugins").and_then(|v| v.as_array_mut()) {
            let before = arr.len();
            arr.retain(|x| x.get("id").and_then(|v| v.as_str()) != Some(id));
            changed |= arr.len() != before;
        }
        if changed {
            if let Ok(out) = serde_json::to_string_pretty(&value) {
                let _ = std::fs::write(&path, out);
            }
        }
    }

    /// Checks reverse dependencies before an uninstall starts. Kept public so the
    /// host command can report a meaningful progress stage before stopping the process.
    pub fn ensure_uninstall_allowed(&self, id: &str) -> Result<(), ManagerError> {
        let row = self.db.get_installed(id)?.ok_or_else(|| ManagerError::NotInstalled(id.to_string()))?;
        let dependents = self.dependent_features(id, false);
        if !dependents.is_empty() {
            let names: Vec<String> = dependents.iter().map(|(_, name, _)| name.clone()).collect();
            let self_name = PluginPackage::load(Path::new(&row.install_path))
                .map(|p| p.manifest.name)
                .unwrap_or_else(|_| id.to_string());
            return Err(ManagerError::Dependency(format!(
                "无法卸载「{self_name}」：已安装的功能「{}」仍依赖它，请先卸载这些功能后再试。",
                names.join("」「")
            )));
        }
        Ok(())
    }

    /// Stops the plugin, removes its program files and deregisters it.
    /// The plugin's private data directory (`plugin-data/<id>`) is kept unless
    /// `remove_data` is `true` — the UI asks the user explicitly.
    pub async fn uninstall(&self, id: &str, remove_data: bool) -> Result<(), ManagerError> {
        self.ensure_uninstall_allowed(id)?;
        let row = self.db.get_installed(id)?.ok_or_else(|| ManagerError::NotInstalled(id.to_string()))?;
        self.deactivate(id).await;
        let dir = PathBuf::from(&row.install_path);
        if dir.is_dir() {
            std::fs::remove_dir_all(&dir).map_err(|e| {
                ManagerError::Runtime(format!(
                    "无法删除功能目录 {}：{e}（请确认没有其他程序占用该功能的文件，或重启 ArtKit 后重试）",
                    dir.display()
                ))
            })?;
        }
        let data_dir = self.paths.plugin_data_dir(id);
        if remove_data {
            if data_dir.is_dir() {
                let _ = std::fs::remove_dir_all(&data_dir);
                log::info!("plugin-manager: 已删除 {id} 的用户数据 {}", data_dir.display());
            }
        } else if data_dir.is_dir() {
            log::info!("plugin-manager: 卸载 {id} 时保留用户数据 {}", data_dir.display());
        }
        self.db.remove_installed(id)?;
        self.set_error(id, None);
        self.remove_from_install_manifest(id);
        log::info!("plugin-manager: 已卸载 {id}");
        self.emit(ManagerEvent::StateChanged { plugin_id: id.to_string() });
        Ok(())
    }

    // ------------------------------------------------------------------
    // Messaging between plugins (host-relayed, capability based)
    // ------------------------------------------------------------------

    /// All plugins whose manifest declares `capability` (planned plugins excluded).
    pub fn find_by_capability(&self, capability: &str) -> Vec<PluginInfo> {
        self.catalog()
            .map(|list| {
                list.into_iter()
                    .filter(|p| p.manifest.stage != PluginStage::Planned && p.manifest.capabilities.iter().any(|c| c == capability))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Delivers a host-relayed event (e.g. `comm.message`) to a plugin process,
    /// activating the plugin first when it is enabled but not running yet.
    pub async fn deliver(self: &Arc<Self>, id: &str, event: &str, data: Value) -> Result<(), ManagerError> {
        let proc = match self.get_process(id).await {
            Some(p) => p,
            None => {
                self.activate(id).await?;
                self.get_process(id).await.ok_or_else(|| ManagerError::Runtime("功能未能启动".into()))?
            }
        };
        proc.push_event(event, data).await
    }

    // ------------------------------------------------------------------
    // Lifecycle
    // ------------------------------------------------------------------

    pub async fn enable(self: &Arc<Self>, id: &str) -> Result<PluginInfo, ManagerError> {
        let row = self.db.get_installed(id)?.ok_or_else(|| ManagerError::NotInstalled(id.to_string()))?;
        if !Path::new(&row.install_path).is_dir() {
            return Err(ManagerError::NotInstalled(format!("{}（程序目录缺失）", id)));
        }
        let pkg = PluginPackage::load(Path::new(&row.install_path))?;
        self.check_dependencies(&pkg.manifest)?;
        self.db.set_enabled(id, true)?;
        self.set_error(id, None);
        let res = self.activate(id).await;
        self.emit(ManagerEvent::StateChanged { plugin_id: id.to_string() });
        match res {
            Ok(()) => self.info(id),
            Err(e) => Err(e),
        }
    }

    pub async fn disable(&self, id: &str) -> Result<PluginInfo, ManagerError> {
        let _row = self.db.get_installed(id)?.ok_or_else(|| ManagerError::NotInstalled(id.to_string()))?;
        let dependents = self.dependent_features(id, true);
        if !dependents.is_empty() {
            let names: Vec<String> = dependents.iter().map(|(_, name, _)| name.clone()).collect();
            let self_name = self.info(id).map(|p| p.manifest.name).unwrap_or_else(|_| id.to_string());
            return Err(ManagerError::Dependency(format!(
                "无法禁用「{self_name}」：功能「{}」正在使用它，请先禁用或卸载依赖它的功能。",
                names.join("」「")
            )));
        }
        self.deactivate(id).await;
        self.db.set_enabled(id, false)?;
        self.set_error(id, None);
        self.emit(ManagerEvent::StateChanged { plugin_id: id.to_string() });
        self.info(id)
    }

    fn activate_lock(&self, id: &str) -> Arc<AsyncMutex<()>> {
        let mut map = self.activate_locks.lock().unwrap_or_else(|e| e.into_inner());
        Arc::clone(map.entry(id.to_string()).or_insert_with(|| Arc::new(AsyncMutex::new(()))))
    }

    /// Spawns the plugin process (if needed) and runs `lifecycle.activate`.
    pub async fn activate(self: &Arc<Self>, id: &str) -> Result<(), ManagerError> {
        let activation = self.activate_lock(id);
        let _activation_guard = activation.lock().await;
        let row = self.db.get_installed(id)?.ok_or_else(|| ManagerError::NotInstalled(id.to_string()))?;
        if !row.enabled {
            return Err(ManagerError::Disabled(id.to_string()));
        }
        if let Some(proc) = self.get_process(id).await {
            if proc.is_alive() {
                return Ok(());
            }
            self.processes.lock().await.remove(id);
        }

        let pkg = PluginPackage::load(Path::new(&row.install_path))?;
        let program = pkg.resolve_command(&self.paths.exe_dir).ok_or_else(|| {
            ManagerError::Spawn(format!(
                "找不到功能可执行文件 {}（请重新安装该功能）",
                pkg.entry.as_ref().map(|e| e.command.as_str()).unwrap_or("?")
            ))
        })?;
        let args = pkg.entry.as_ref().map(|e| e.args.clone()).unwrap_or_default();
        let data_dir = self.paths.plugin_data_dir(id);
        let proc = PluginProcess::spawn(
            id.to_string(),
            &program,
            &args,
            Path::new(&row.install_path),
            &data_dir,
            self.events.clone(),
        )?;
        self.processes.lock().await.insert(id.to_string(), proc.clone());

        let params = json!({
            "apiVersion": artkit_plugin_api::SUPPORTED_API_VERSION,
            "appVersion": env!("CARGO_PKG_VERSION"),
            "pluginVersion": row.version,
            "dataDir": data_dir.to_string_lossy(),
        });
        match proc.request("lifecycle.activate", params, ACTIVATE_TIMEOUT).await {
            Ok(_) => {
                self.set_error(id, None);
                log::info!("plugin-manager: 功能已激活 {id}（pid {}）", proc.pid);
                self.emit(ManagerEvent::StateChanged { plugin_id: id.to_string() });
                Ok(())
            }
            Err(e) => {
                proc.shutdown(Duration::from_millis(300)).await;
                self.processes.lock().await.remove(id);
                self.set_error(id, Some(e.to_string()));
                log::error!("plugin-manager: 激活 {id} 失败：{e}");
                self.emit(ManagerEvent::StateChanged { plugin_id: id.to_string() });
                Err(e)
            }
        }
    }

    pub async fn deactivate(&self, id: &str) {
        let proc = self.processes.lock().await.remove(id);
        if let Some(p) = proc {
            p.shutdown(DEACTIVATE_GRACE).await;
            log::info!("plugin-manager: 已停用功能进程 {id}");
        }
    }

    async fn get_process(&self, id: &str) -> Option<Arc<PluginProcess>> {
        let map = self.processes.lock().await;
        map.get(id).filter(|p| p.is_alive()).cloned()
    }

    /// Activates every installed & enabled plugin (called at app startup).
    pub async fn restore_enabled(self: &Arc<Self>) -> Vec<(String, String)> {
        let mut failures = Vec::new();
        let rows = match self.db.list_installed() {
            Ok(r) => r,
            Err(e) => return vec![("storage".into(), e.to_string())],
        };
        for row in rows {
            if !row.enabled {
                continue;
            }
            if let Err(e) = self.activate(&row.id).await {
                failures.push((row.id.clone(), e.to_string()));
            }
        }
        failures
    }

    /// Activates only the listed installed & enabled plugins (startup memory optimization).
    pub async fn restore_enabled_subset(self: &Arc<Self>, ids: &[&str]) -> Vec<(String, String)> {
        let mut failures = Vec::new();
        let rows = match self.db.list_installed() {
            Ok(r) => r,
            Err(e) => return vec![("storage".into(), e.to_string())],
        };
        for row in rows {
            if !row.enabled || !ids.contains(&row.id.as_str()) {
                continue;
            }
            if let Err(e) = self.activate(&row.id).await {
                failures.push((row.id.clone(), e.to_string()));
            }
        }
        failures
    }

    /// Pushes a configuration object to every running plugin (`lifecycle.configure`).
    pub async fn broadcast_configure(&self, params: Value) {
        let procs: Vec<Arc<PluginProcess>> = {
            let map = self.processes.lock().await;
            map.values().filter(|p| p.is_alive()).cloned().collect()
        };
        for p in procs {
            let _ = p.request("lifecycle.configure", params.clone(), Duration::from_millis(1500)).await;
        }
    }

    /// Calls a plugin method. Lazily activates the plugin when it is enabled
    /// but not running yet (for example after recovering from a crash).
    pub async fn invoke(&self, id: &str, method: &str, params: Value, timeout: Option<Duration>) -> Result<Value, ManagerError> {
        let proc = match self.get_process(id).await {
            Some(p) => p,
            None => {
                let row = self.db.get_installed(id)?.ok_or_else(|| ManagerError::NotInstalled(id.to_string()))?;
                if !row.enabled {
                    return Err(ManagerError::Disabled(id.to_string()));
                }
                // Re-activate lazily. `activate` needs Arc<Self>, so it is done by the caller layer;
                // here we re-check once after a short delay.
                return Err(ManagerError::Runtime("功能未在运行，请先启用该功能".into()));
            }
        };
        let result = proc.request(method, params, timeout.unwrap_or(RPC_TIMEOUT)).await;
        if let Err(e) = &result {
            if !proc.is_alive() {
                self.set_error(id, Some(e.to_string()));
            }
        }
        result
    }

    pub fn is_running(&self, id: &str) -> bool {
        self.process_pid(id).is_some()
    }

    pub async fn shutdown_all(&self) {
        let procs: Vec<(String, Arc<PluginProcess>)> = {
            let mut map = self.processes.lock().await;
            map.drain().collect()
        };
        for (_, p) in procs {
            p.shutdown(Duration::from_millis(600)).await;
        }
    }
}

fn extract_zip(zip_path: &Path, dest: &Path) -> Result<(), String> {
    use std::io::Read;
    const MAX_ENTRIES: usize = 5_000;
    const MAX_ENTRY_BYTES: u64 = 128 * 1024 * 1024; // 单个文件 128 MB
    const MAX_TOTAL_BYTES: u64 = 512 * 1024 * 1024; // 整包解压总量 512 MB
    let file = std::fs::File::open(zip_path).map_err(|e| e.to_string())?;
    let mut archive = zip::ZipArchive::new(file).map_err(|e| e.to_string())?;
    if archive.len() > MAX_ENTRIES {
        return Err(format!("功能包文件数量过多（{}，上限 {}）", archive.len(), MAX_ENTRIES));
    }
    let mut total_written: u64 = 0;
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).map_err(|e| e.to_string())?;
        let Some(rel) = entry.enclosed_name() else { continue };
        let out_path = dest.join(rel);
        if entry.is_dir() {
            std::fs::create_dir_all(&out_path).map_err(|e| e.to_string())?;
        } else {
            let declared = entry.size();
            if declared > MAX_ENTRY_BYTES {
                return Err(format!(
                    "功能包内文件 {} 过大（{} MB，上限 {} MB）",
                    entry.name(),
                    declared / (1024 * 1024),
                    MAX_ENTRY_BYTES / (1024 * 1024)
                ));
            }
            if total_written.saturating_add(declared) > MAX_TOTAL_BYTES {
                return Err(format!(
                    "功能包解压后总大小超过上限（{} MB）",
                    MAX_TOTAL_BYTES / (1024 * 1024)
                ));
            }
            if let Some(parent) = out_path.parent() {
                std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
            let mut out = std::fs::File::create(&out_path).map_err(|e| e.to_string())?;
            // 不信任 zip 头里的未压缩大小：按实际写出的字节计数并设置硬上限。
            let remaining = MAX_TOTAL_BYTES.saturating_sub(total_written);
            let entry_limit = remaining.min(MAX_ENTRY_BYTES);
            let written = std::io::copy(&mut (&mut entry).take(entry_limit + 1), &mut out).map_err(|e| e.to_string())?;
            if written > MAX_ENTRY_BYTES {
                return Err(format!(
                    "功能包内文件 {} 解压后超过单文件上限（{} MB）",
                    entry.name(),
                    MAX_ENTRY_BYTES / (1024 * 1024)
                ));
            }
            if written > remaining {
                return Err(format!(
                    "功能包解压后总大小超过上限（{} MB）",
                    MAX_TOTAL_BYTES / (1024 * 1024)
                ));
            }
            total_written += written;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extract_zip_rejects_too_many_entries_before_writing() {
        use std::io::Write;
        let root = std::env::temp_dir().join(format!("artkit-zip-limit-{}-{}", std::process::id(), now_millis()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let zip_path = root.join("many.zip");
        let file = std::fs::File::create(&zip_path).unwrap();
        let mut writer = zip::ZipWriter::new(file);
        let options = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
        for i in 0..5_001 {
            writer.start_file(format!("f{i}.txt"), options).unwrap();
            writer.write_all(b"").unwrap();
        }
        writer.finish().unwrap();
        let dest = root.join("out");
        std::fs::create_dir_all(&dest).unwrap();
        let err = extract_zip(&zip_path, &dest).unwrap_err();
        assert!(err.contains("文件数量过多"), "unexpected error: {err}");
        assert_eq!(std::fs::read_dir(&dest).unwrap().count(), 0);
        let _ = std::fs::remove_dir_all(&root);
    }
}