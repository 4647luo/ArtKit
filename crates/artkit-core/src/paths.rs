use std::path::{Path, PathBuf};

/// Well known directories used by ArtKit.
///
/// Program files (the app, bundled plugins and the plugin store) live next to
/// the executable; user data lives in `%APPDATA%\com.artkit.desktop` so that
/// updating or uninstalling the app never touches history, favorites or
/// settings, and plugin program files stay separate from user data.
#[derive(Debug, Clone)]
pub struct AppPaths {
    /// User data root (settings.json, artkit.db, logs/, plugins/, plugin-data/).
    pub data_dir: PathBuf,
    /// Directory of the running `ArtKit.exe` (or `<install>/` once installed).
    pub exe_dir: PathBuf,
    /// Folder that holds all available plugin packages (installed or not).
    pub store_dir: PathBuf,
    /// Runtime-installed plugins (plugins added later through the plugin center).
    pub user_plugins_dir: PathBuf,
    /// Per-plugin private data directories (`plugin-data/<plugin-id>/`).
    pub plugins_data_dir: PathBuf,
    pub logs_dir: PathBuf,
    pub cache_dir: PathBuf,
    pub db_path: PathBuf,
    pub settings_path: PathBuf,
}

impl AppPaths {
    pub fn new(data_dir: PathBuf, exe_dir: PathBuf, store_dir: PathBuf) -> Self {
        let logs_dir = data_dir.join("logs");
        let cache_dir = data_dir.join("cache");
        Self {
            db_path: data_dir.join("artkit.db"),
            settings_path: data_dir.join("settings.json"),
            user_plugins_dir: data_dir.join("plugins"),
            plugins_data_dir: data_dir.join("plugin-data"),
            logs_dir,
            cache_dir,
            data_dir,
            exe_dir,
            store_dir,
        }
    }

    /// Directory that holds plugins bundled by the installer (`<install>/plugins/<id>`).
    pub fn bundled_plugins_dir(&self) -> PathBuf {
        self.exe_dir.join("plugins")
    }

    pub fn plugin_data_dir(&self, plugin_id: &str) -> PathBuf {
        self.plugins_data_dir.join(plugin_id)
    }

    /// Temporary area where new/updated plugin packages are assembled and
    /// validated before they replace an installed package (`plugins/.staging/`).
    pub fn staging_dir(&self) -> PathBuf {
        self.user_plugins_dir.join(".staging")
    }

    /// Previous versions kept during a package swap so a failed update can be
    /// rolled back (`plugins/.backup/`). Removed after a successful commit.
    pub fn backup_dir(&self) -> PathBuf {
        self.user_plugins_dir.join(".backup")
    }

    /// Creates every directory ArtKit writes to.
    pub fn ensure_dirs(&self) -> std::io::Result<()> {
        for dir in [
            &self.data_dir,
            &self.user_plugins_dir,
            &self.plugins_data_dir,
            &self.logs_dir,
            &self.cache_dir,
            &self.staging_dir(),
            &self.backup_dir(),
        ] {
            std::fs::create_dir_all(dir)?;
        }
        Ok(())
    }

    pub fn log_file(&self) -> PathBuf {
        self.logs_dir.join("artkit.log")
    }

    /// Best-effort recursive size of a directory (0 when missing).
    pub fn dir_size(dir: &Path) -> u64 {
        let mut total = 0u64;
        let Ok(rd) = std::fs::read_dir(dir) else { return 0 };
        for entry in rd.flatten() {
            let path = entry.path();
            match entry.metadata() {
                Ok(meta) if meta.is_dir() => total += Self::dir_size(&path),
                Ok(meta) if meta.is_file() => total += meta.len(),
                _ => {}
            }
        }
        total
    }
}