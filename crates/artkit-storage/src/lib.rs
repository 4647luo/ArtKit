//! SQLite persistence for the ArtKit core.
//!
//! The core database only stores core-owned data: the plugin registry and
//! small key/value metadata. Plugin business data (color history, favorites)
//! lives in each plugin's private data directory (`plugin-data/<id>/`), which
//! keeps plugins isolated from each other.

use std::path::Path;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum StorageError {
    #[error("数据库错误：{0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("数据库初始化失败：{0}")]
    Init(String),
}

/// Row of the `installed_plugins` table.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct InstalledPlugin {
    pub id: String,
    pub version: String,
    pub enabled: bool,
    /// Unix milliseconds.
    pub installed_at: i64,
    /// `bundled` (installed by the installer) or `store` / `local` (added later).
    pub source: String,
    pub install_path: String,
    pub sha256: String,
}

pub fn now_millis() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

pub struct Database {
    conn: Mutex<Connection>,
}

const SCHEMA_VERSION: i64 = 1;

impl Database {
    pub fn open(path: &Path) -> Result<Self, StorageError> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| StorageError::Init(e.to_string()))?;
        }
        let conn = Connection::open(path).map_err(|e| StorageError::Init(e.to_string()))?;
        let db = Self { conn: Mutex::new(conn) };
        db.configure()?;
        db.migrate()?;
        Ok(db)
    }

    pub fn open_in_memory() -> Result<Self, StorageError> {
        let conn = Connection::open_in_memory().map_err(|e| StorageError::Init(e.to_string()))?;
        let db = Self { conn: Mutex::new(conn) };
        db.migrate()?;
        Ok(db)
    }

    fn configure(&self) -> Result<(), StorageError> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        Ok(())
    }

    fn migrate(&self) -> Result<(), StorageError> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        conn.execute_batch(
            r#"
            CREATE TABLE IF NOT EXISTS meta (
                key   TEXT PRIMARY KEY,
                value TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS installed_plugins (
                id           TEXT PRIMARY KEY,
                version      TEXT NOT NULL,
                enabled      INTEGER NOT NULL DEFAULT 1,
                installed_at INTEGER NOT NULL,
                source       TEXT NOT NULL DEFAULT 'store',
                install_path TEXT NOT NULL,
                sha256       TEXT NOT NULL DEFAULT ''
            );
            "#,
        )?;
        let current: Option<i64> = conn
            .query_row("SELECT CAST(value AS INTEGER) FROM meta WHERE key = 'schema_version'", [], |r| r.get(0))
            .optional()?;
        if current.unwrap_or(0) < SCHEMA_VERSION {
            conn.execute(
                "INSERT INTO meta(key, value) VALUES('schema_version', ?1)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                params![SCHEMA_VERSION.to_string()],
            )?;
        }
        Ok(())
    }

    // ---------- metadata ----------

    pub fn get_meta(&self, key: &str) -> Result<Option<String>, StorageError> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let value = conn
            .query_row("SELECT value FROM meta WHERE key = ?1", params![key], |r| r.get::<_, String>(0))
            .optional()?;
        Ok(value)
    }

    pub fn set_meta(&self, key: &str, value: &str) -> Result<(), StorageError> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        conn.execute(
            "INSERT INTO meta(key, value) VALUES(?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )?;
        Ok(())
    }

    // ---------- installed plugins ----------

    pub fn list_installed(&self) -> Result<Vec<InstalledPlugin>, StorageError> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let mut stmt = conn.prepare(
            "SELECT id, version, enabled, installed_at, source, install_path, sha256
             FROM installed_plugins ORDER BY installed_at ASC, id ASC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(InstalledPlugin {
                id: r.get(0)?,
                version: r.get(1)?,
                enabled: r.get::<_, i64>(2)? != 0,
                installed_at: r.get(3)?,
                source: r.get(4)?,
                install_path: r.get(5)?,
                sha256: r.get(6)?,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn get_installed(&self, id: &str) -> Result<Option<InstalledPlugin>, StorageError> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let row = conn
            .query_row(
                "SELECT id, version, enabled, installed_at, source, install_path, sha256
                 FROM installed_plugins WHERE id = ?1",
                params![id],
                |r| {
                    Ok(InstalledPlugin {
                        id: r.get(0)?,
                        version: r.get(1)?,
                        enabled: r.get::<_, i64>(2)? != 0,
                        installed_at: r.get(3)?,
                        source: r.get(4)?,
                        install_path: r.get(5)?,
                        sha256: r.get(6)?,
                    })
                },
            )
            .optional()?;
        Ok(row)
    }

    pub fn upsert_installed(&self, p: &InstalledPlugin) -> Result<(), StorageError> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        conn.execute(
            "INSERT INTO installed_plugins(id, version, enabled, installed_at, source, install_path, sha256)
             VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(id) DO UPDATE SET
                version = excluded.version,
                enabled = excluded.enabled,
                installed_at = excluded.installed_at,
                source = excluded.source,
                install_path = excluded.install_path,
                sha256 = excluded.sha256",
            params![
                p.id,
                p.version,
                if p.enabled { 1 } else { 0 },
                p.installed_at,
                p.source,
                p.install_path,
                p.sha256
            ],
        )?;
        Ok(())
    }

    pub fn set_enabled(&self, id: &str, enabled: bool) -> Result<(), StorageError> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        conn.execute(
            "UPDATE installed_plugins SET enabled = ?2 WHERE id = ?1",
            params![id, if enabled { 1 } else { 0 }],
        )?;
        Ok(())
    }

    pub fn remove_installed(&self, id: &str) -> Result<(), StorageError> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        conn.execute("DELETE FROM installed_plugins WHERE id = ?1", params![id])?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plugin_registry_roundtrip() {
        let db = Database::open_in_memory().unwrap();
        assert!(db.list_installed().unwrap().is_empty());
        let p = InstalledPlugin {
            id: "com.artkit.color-picker".into(),
            version: "1.0.0".into(),
            enabled: true,
            installed_at: now_millis(),
            source: "store".into(),
            install_path: "C:/plugins/com.artkit.color-picker".into(),
            sha256: "abc".into(),
        };
        db.upsert_installed(&p).unwrap();
        assert_eq!(db.get_installed(&p.id).unwrap().unwrap(), p);
        db.set_enabled(&p.id, false).unwrap();
        assert!(!db.get_installed(&p.id).unwrap().unwrap().enabled);
        db.set_meta("k", "v").unwrap();
        assert_eq!(db.get_meta("k").unwrap().as_deref(), Some("v"));
        db.remove_installed(&p.id).unwrap();
        assert!(db.get_installed(&p.id).unwrap().is_none());
    }

    #[test]
    fn persists_to_file() {
        let path = std::env::temp_dir().join(format!("artkit-db-test-{}.db", std::process::id()));
        let _ = std::fs::remove_file(&path);
        {
            let db = Database::open(&path).unwrap();
            db.set_meta("install_dir", "X:/ArtKit").unwrap();
        }
        let db = Database::open(&path).unwrap();
        assert_eq!(db.get_meta("install_dir").unwrap().as_deref(), Some("X:/ArtKit"));
        let _ = std::fs::remove_file(&path);
    }
}