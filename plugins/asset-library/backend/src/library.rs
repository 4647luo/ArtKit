//! 素材库本地存储：SQLite 索引 + `originals/` 原图（原始字节，不重新压缩）+ `thumbs/` 缩略图缓存。
//!
//! 设计要点：
//! - 素材 ID 由原图 SHA-256 前 16 位派生（`a<hex>`），同一张图重复导入时返回已有素材并补充分类 / 标签；
//! - 所有文件操作都限制在插件自己的数据目录内，导入时只读取用户选择的本地路径；
//! - 列表查询不内嵌图片数据，缩略图通过 `thumb()` 按需返回并在内存里做小型 LRU 缓存。

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use base64::Engine;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

pub const MAX_IMAGE_BYTES: usize = 80 * 1024 * 1024; // 80 MB / 张
pub const THUMB_MAX_EDGE: u32 = 480;
pub const THUMB_CACHE_MAX_BYTES: usize = 16 * 1024 * 1024;
pub const THUMB_CACHE_MAX_ENTRIES: usize = 180;
pub const DEFAULT_SEED_FOLDERS: &[&str] = &["人物", "场景", "建筑", "服装", "材质", "产品设计"];

fn now_millis() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

fn db_err(e: rusqlite::Error) -> String {
    format!("素材库数据库错误：{e}")
}

/// 把 SQLite 唯一约束错误转换成面向用户的可读提示。
fn map_name_conflict(e: rusqlite::Error, friendly: &str) -> String {
    if let rusqlite::Error::SqliteFailure(err, msg) = &e {
        if err.code == rusqlite::ErrorCode::ConstraintViolation {
            let text = msg.clone().unwrap_or_default();
            if text.contains("tags.name") || text.contains("UNIQUE") {
                return friendly.to_string();
            }
        }
    }
    db_err(e)
}

fn cut(s: &str, max: usize) -> String {
    s.trim().chars().take(max).collect()
}

fn clean_url(s: &str) -> String {
    let t = s.trim();
    if t.starts_with("https://") || t.starts_with("http://") {
        t.chars().take(400).collect()
    } else {
        String::new()
    }
}

#[path = "media.rs"]
mod media;
use media::*;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AssetMeta {
    pub id: String,
    pub name: String,
    pub note: String,
    pub mime: String,
    pub ext: String,
    pub width: u32,
    pub height: u32,
    pub bytes: i64,
    pub folder_id: Option<i64>,
    pub favorite: bool,
    pub rating: i64,
    pub tags: Vec<String>,
    pub project_ids: Vec<i64>,
    pub source: String,
    pub source_url: String,
    pub author: String,
    pub author_url: String,
    pub page_url: String,
    pub license: String,
    pub imported_from: String,
    pub created_at: i64,
    pub updated_at: i64,
    pub has_thumb: bool,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ImportOptions {
    pub folder_id: Option<i64>,
    pub tags: Vec<String>,
    pub note: String,
    pub source: String,
    pub source_url: String,
    pub author: String,
    pub author_url: String,
    pub page_url: String,
    pub license: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AssetPatch {
    pub name: Option<String>,
    pub note: Option<String>,
    /// `Some(0)` 表示移动到「未分类」；`None` 表示不修改。
    pub folder_id: Option<i64>,
    pub tags: Option<Vec<String>>,
    pub project_ids: Option<Vec<i64>>,
    pub favorite: Option<bool>,
    pub rating: Option<i64>,
    pub source: Option<String>,
    pub source_url: Option<String>,
    pub author: Option<String>,
    pub author_url: Option<String>,
    pub page_url: Option<String>,
    pub license: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct BatchPatch {
    pub folder_id: Option<i64>,
    pub add_tags: Vec<String>,
    pub favorite: Option<bool>,
    pub rating: Option<i64>,
    pub project_id: Option<i64>,
    pub remove_project_id: Option<i64>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Query {
    pub search: Option<String>,
    pub folder_id: Option<i64>,
    pub uncategorized: Option<bool>,
    pub favorite: Option<bool>,
    pub min_rating: Option<i64>,
    pub project_id: Option<i64>,
    pub tag_id: Option<i64>,
    pub quick: Option<String>,
    pub sort: Option<String>,
    pub limit: Option<u32>,
    pub offset: Option<u32>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportOutcome {
    pub asset: AssetMeta,
    pub duplicate: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportPathsResult {
    pub items: Vec<AssetMeta>,
    pub imported: usize,
    pub duplicates: usize,
    pub errors: Vec<Value>,
}

pub struct Library {
    data_dir: PathBuf,
    /// 素材文件保存根目录（用户首次使用时选择；未配置时回退到插件数据目录）。
    /// `originals/` 与 `thumbs/` 都在该目录下。
    root_dir: Mutex<PathBuf>,
    db: Mutex<Connection>,
    thumb_cache: Mutex<HashMap<String, String>>,
    thumb_cache_bytes: Mutex<usize>,
}

impl Library {
    pub fn open(data_dir: &Path) -> Result<Self, String> {
        fs::create_dir_all(data_dir).map_err(|e| format!("无法创建素材库数据目录：{e}"))?;
        let conn = Connection::open(data_dir.join("library.db")).map_err(|e| format!("无法打开素材库数据库：{e}"))?;
        conn.execute_batch(
            r#"
            PRAGMA journal_mode = WAL;
            PRAGMA foreign_keys = ON;
            PRAGMA synchronous = NORMAL;
            CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
            CREATE TABLE IF NOT EXISTS folders (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                name TEXT NOT NULL,
                parent_id INTEGER REFERENCES folders(id) ON DELETE SET NULL,
                created_at INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS tags (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                name TEXT NOT NULL UNIQUE COLLATE NOCASE,
                created_at INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS projects (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                name TEXT NOT NULL,
                description TEXT NOT NULL DEFAULT '',
                created_at INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS assets (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                note TEXT NOT NULL DEFAULT '',
                file TEXT NOT NULL,
                thumb TEXT NOT NULL DEFAULT '',
                mirror TEXT NOT NULL DEFAULT '',
                mime TEXT NOT NULL,
                ext TEXT NOT NULL,
                width INTEGER NOT NULL DEFAULT 0,
                height INTEGER NOT NULL DEFAULT 0,
                bytes INTEGER NOT NULL DEFAULT 0,
                sha256 TEXT NOT NULL UNIQUE,
                folder_id INTEGER REFERENCES folders(id) ON DELETE SET NULL,
                favorite INTEGER NOT NULL DEFAULT 0,
                rating INTEGER NOT NULL DEFAULT 0,
                source TEXT NOT NULL DEFAULT '',
                source_url TEXT NOT NULL DEFAULT '',
                author TEXT NOT NULL DEFAULT '',
                author_url TEXT NOT NULL DEFAULT '',
                page_url TEXT NOT NULL DEFAULT '',
                license TEXT NOT NULL DEFAULT '',
                imported_from TEXT NOT NULL DEFAULT 'local',
                created_at INTEGER NOT NULL,
                updated_at INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_assets_folder ON assets(folder_id);
            CREATE INDEX IF NOT EXISTS idx_assets_created ON assets(created_at DESC);
            CREATE INDEX IF NOT EXISTS idx_assets_rating ON assets(rating DESC);
            CREATE TABLE IF NOT EXISTS asset_tags (
                asset_id TEXT NOT NULL REFERENCES assets(id) ON DELETE CASCADE,
                tag_id INTEGER NOT NULL REFERENCES tags(id) ON DELETE CASCADE,
                PRIMARY KEY (asset_id, tag_id)
            );
            CREATE TABLE IF NOT EXISTS project_assets (
                project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
                asset_id TEXT NOT NULL REFERENCES assets(id) ON DELETE CASCADE,
                added_at INTEGER NOT NULL,
                PRIMARY KEY (project_id, asset_id)
            );
            "#,
        )
        .map_err(db_err)?;
        Self::seed_defaults(&conn).map_err(db_err)?;
        // 旧库迁移：补上分类镜像相对路径字段；升级后自动把已有素材整理进分类文件夹。
        let has_mirror = {
            let mut stmt = conn.prepare("PRAGMA table_info(assets)").map_err(db_err)?;
            let rows = stmt.query_map([], |r| r.get::<_, String>(1)).map_err(db_err)?;
            let mut found = false;
            for name in rows.flatten() {
                if name == "mirror" {
                    found = true;
                    break;
                }
            }
            found
        };
        if !has_mirror {
            conn.execute("ALTER TABLE assets ADD COLUMN mirror TEXT NOT NULL DEFAULT ''", []).map_err(db_err)?;
        }
        let saved_root: Option<String> = conn
            .query_row("SELECT value FROM meta WHERE key = 'storage_root'", [], |r| r.get(0))
            .optional()
            .map_err(db_err)?;
        let mut root = saved_root
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| data_dir.to_path_buf());
        if fs::create_dir_all(root.join("originals")).is_err() || fs::create_dir_all(root.join("thumbs")).is_err() {
            root = data_dir.to_path_buf();
        }
        fs::create_dir_all(root.join("originals")).map_err(|e| format!("无法创建素材原图目录：{e}"))?;
        fs::create_dir_all(root.join("thumbs")).map_err(|e| format!("无法创建缩略图目录：{e}"))?;
        let lib = Self {
            data_dir: data_dir.to_path_buf(),
            root_dir: Mutex::new(root),
            db: Mutex::new(conn),
            thumb_cache: Mutex::new(HashMap::new()),
            thumb_cache_bytes: Mutex::new(0),
        };
        {
            let conn = lib.lock_db();
            let _ = lib.reconcile_mirrors(&conn);
        }
        Ok(lib)
    }

}

#[path = "storage.rs"]
mod storage;

impl Library {
    fn folder_exists(conn: &Connection, id: i64) -> Result<bool, String> {
        conn.query_row("SELECT 1 FROM folders WHERE id = ?1", params![id], |_| Ok(())).optional().map(|v| v.is_some()).map_err(db_err)
    }

    fn normalize_folder(conn: &Connection, raw: Option<i64>) -> Result<Option<i64>, String> {
        match raw {
            None | Some(0) => Ok(None),
            Some(n) if n < 0 => Ok(None),
            Some(n) => {
                if Self::folder_exists(conn, n)? {
                    Ok(Some(n))
                } else {
                    Err("所选分类不存在或已被删除".into())
                }
            }
        }
    }

    fn ensure_tag(conn: &Connection, raw: &str) -> Result<Option<i64>, String> {
        let name = cut(raw, 30);
        if name.is_empty() {
            return Ok(None);
        }
        conn.execute(
            "INSERT INTO tags(name, created_at) VALUES (?1, ?2) ON CONFLICT(name) DO NOTHING",
            params![name, now_millis()],
        )
        .map_err(db_err)?;
        let id: i64 = conn
            .query_row("SELECT id FROM tags WHERE name = ?1 COLLATE NOCASE", params![name], |r| r.get(0))
            .map_err(db_err)?;
        Ok(Some(id))
    }

    fn attach_tags(conn: &Connection, asset_id: &str, tags: &[String]) -> Result<(), String> {
        for raw in tags.iter().take(24) {
            if let Some(tid) = Self::ensure_tag(conn, raw)? {
                conn.execute(
                    "INSERT INTO asset_tags(asset_id, tag_id) VALUES (?1, ?2) ON CONFLICT(asset_id, tag_id) DO NOTHING",
                    params![asset_id, tid],
                )
                .map_err(db_err)?;
            }
        }
        Ok(())
    }

    fn set_tags(conn: &Connection, asset_id: &str, tags: &[String]) -> Result<(), String> {
        conn.execute("DELETE FROM asset_tags WHERE asset_id = ?1", params![asset_id]).map_err(db_err)?;
        Self::attach_tags(conn, asset_id, tags)
    }

    fn set_projects(conn: &Connection, asset_id: &str, project_ids: &[i64]) -> Result<(), String> {
        conn.execute("DELETE FROM project_assets WHERE asset_id = ?1", params![asset_id]).map_err(db_err)?;
        let now = now_millis();
        for pid in project_ids {
            let exists: Option<i64> = conn.query_row("SELECT id FROM projects WHERE id = ?1", params![pid], |r| r.get(0)).optional().map_err(db_err)?;
            if exists.is_some() {
                conn.execute(
                    "INSERT INTO project_assets(project_id, asset_id, added_at) VALUES (?1, ?2, ?3) ON CONFLICT(project_id, asset_id) DO NOTHING",
                    params![pid, asset_id, now],
                )
                .map_err(db_err)?;
            }
        }
        Ok(())
    }

    fn row_to_meta(row: &rusqlite::Row<'_>) -> rusqlite::Result<AssetMeta> {
        let thumb: String = row.get("thumb")?;
        Ok(AssetMeta {
            id: row.get("id")?,
            name: row.get("name")?,
            note: row.get("note")?,
            mime: row.get("mime")?,
            ext: row.get("ext")?,
            width: row.get::<_, i64>("width")?.max(0) as u32,
            height: row.get::<_, i64>("height")?.max(0) as u32,
            bytes: row.get("bytes")?,
            folder_id: row.get("folder_id")?,
            favorite: row.get::<_, i64>("favorite")? != 0,
            rating: row.get("rating")?,
            tags: Vec::new(),
            project_ids: Vec::new(),
            source: row.get("source")?,
            source_url: row.get("source_url")?,
            author: row.get("author")?,
            author_url: row.get("author_url")?,
            page_url: row.get("page_url")?,
            license: row.get("license")?,
            imported_from: row.get("imported_from")?,
            created_at: row.get("created_at")?,
            updated_at: row.get("updated_at")?,
            has_thumb: !thumb.is_empty(),
        })
    }

    fn fill_relations(conn: &Connection, meta: &mut AssetMeta) -> Result<(), String> {
        let mut stmt = conn
            .prepare_cached(
                "SELECT t.name FROM asset_tags at JOIN tags t ON t.id = at.tag_id WHERE at.asset_id = ?1 ORDER BY t.name COLLATE NOCASE",
            )
            .map_err(db_err)?;
        let rows = stmt.query_map(params![meta.id], |r| r.get::<_, String>(0)).map_err(db_err)?;
        meta.tags = rows.filter_map(|r| r.ok()).collect();
        let mut stmt = conn
            .prepare_cached("SELECT project_id FROM project_assets WHERE asset_id = ?1 ORDER BY project_id")
            .map_err(db_err)?;
        let rows = stmt.query_map(params![meta.id], |r| r.get::<_, i64>(0)).map_err(db_err)?;
        meta.project_ids = rows.filter_map(|r| r.ok()).collect();
        Ok(())
    }

    /// 批量补齐标签与项目关联，避免列表查询逐条 N+1。
    fn fill_relations_bulk(conn: &Connection, items: &mut [AssetMeta]) -> Result<(), String> {
        if items.is_empty() {
            return Ok(());
        }
        let ids: Vec<String> = items.iter().map(|m| m.id.clone()).collect();
        let mut tags_map: HashMap<String, Vec<String>> = HashMap::new();
        let mut proj_map: HashMap<String, Vec<i64>> = HashMap::new();
        for chunk in ids.chunks(400) {
            let ph = vec!["?"; chunk.len()].join(", ");
            let tag_sql = format!(
                "SELECT at.asset_id, t.name FROM asset_tags at JOIN tags t ON t.id = at.tag_id \
                 WHERE at.asset_id IN ({ph}) ORDER BY t.name COLLATE NOCASE"
            );
            let mut stmt = conn.prepare(&tag_sql).map_err(db_err)?;
            let args = chunk.iter().map(|s| rusqlite::types::Value::Text(s.clone()));
            let rows = stmt
                .query_map(rusqlite::params_from_iter(args), |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
                .map_err(db_err)?;
            for row in rows {
                let (aid, tag) = row.map_err(db_err)?;
                tags_map.entry(aid).or_default().push(tag);
            }
            let proj_sql = format!(
                "SELECT asset_id, project_id FROM project_assets WHERE asset_id IN ({ph}) ORDER BY project_id"
            );
            let mut stmt = conn.prepare(&proj_sql).map_err(db_err)?;
            let args = chunk.iter().map(|s| rusqlite::types::Value::Text(s.clone()));
            let rows = stmt
                .query_map(rusqlite::params_from_iter(args), |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))
                .map_err(db_err)?;
            for row in rows {
                let (aid, pid) = row.map_err(db_err)?;
                proj_map.entry(aid).or_default().push(pid);
            }
        }
        for m in items.iter_mut() {
            if let Some(tags) = tags_map.remove(&m.id) {
                m.tags = tags;
            }
            if let Some(projects) = proj_map.remove(&m.id) {
                m.project_ids = projects;
            }
        }
        Ok(())
    }

    fn meta_by_id(conn: &Connection, id: &str) -> Result<AssetMeta, String> {
        let mut meta = conn
            .query_row("SELECT * FROM assets WHERE id = ?1", params![id], Self::row_to_meta)
            .optional()
            .map_err(db_err)?
            .ok_or_else(|| "素材不存在或已被删除".to_string())?;
        Self::fill_relations(conn, &mut meta)?;
        Ok(meta)
    }

    /* ------------------------------- 分类 / 标签 / 项目 ------------------------------- */

    pub fn taxonomy(&self) -> Result<Value, String> {
        let conn = self.lock_db();
        let folders: Vec<Value> = {
            let mut stmt = conn
                .prepare(
                    "SELECT f.id, f.name, f.parent_id, (SELECT COUNT(*) FROM assets a WHERE a.folder_id = f.id)
                     FROM folders f ORDER BY f.name COLLATE NOCASE, f.id",
                )
                .map_err(db_err)?;
            let rows = stmt
                .query_map([], |r| {
                    Ok(json!({
                        "id": r.get::<_, i64>(0)?,
                        "name": r.get::<_, String>(1)?,
                        "parentId": r.get::<_, Option<i64>>(2)?,
                        "count": r.get::<_, i64>(3)?,
                    }))
                })
                .map_err(db_err)?;
            rows.filter_map(|r| r.ok()).collect()
        };
        let tags: Vec<Value> = {
            let mut stmt = conn
                .prepare(
                    "SELECT t.id, t.name, (SELECT COUNT(*) FROM asset_tags at WHERE at.tag_id = t.id)
                     FROM tags t ORDER BY t.name COLLATE NOCASE, t.id",
                )
                .map_err(db_err)?;
            let rows = stmt
                .query_map([], |r| {
                    Ok(json!({
                        "id": r.get::<_, i64>(0)?,
                        "name": r.get::<_, String>(1)?,
                        "count": r.get::<_, i64>(2)?,
                    }))
                })
                .map_err(db_err)?;
            rows.filter_map(|r| r.ok()).collect()
        };
        let projects: Vec<Value> = {
            let mut stmt = conn
                .prepare(
                    "SELECT p.id, p.name, p.description, (SELECT COUNT(*) FROM project_assets pa WHERE pa.project_id = p.id)
                     FROM projects p ORDER BY p.created_at DESC, p.id DESC",
                )
                .map_err(db_err)?;
            let rows = stmt
                .query_map([], |r| {
                    Ok(json!({
                        "id": r.get::<_, i64>(0)?,
                        "name": r.get::<_, String>(1)?,
                        "description": r.get::<_, String>(2)?,
                        "count": r.get::<_, i64>(3)?,
                    }))
                })
                .map_err(db_err)?;
            rows.filter_map(|r| r.ok()).collect()
        };
        let total: i64 = conn.query_row("SELECT COUNT(*) FROM assets", [], |r| r.get(0)).map_err(db_err)?;
        let uncategorized: i64 = conn
            .query_row("SELECT COUNT(*) FROM assets WHERE folder_id IS NULL", [], |r| r.get(0))
            .map_err(db_err)?;
        let favorites: i64 = conn
            .query_row("SELECT COUNT(*) FROM assets WHERE favorite = 1", [], |r| r.get(0))
            .map_err(db_err)?;
        Ok(json!({
            "folders": folders,
            "tags": tags,
            "projects": projects,
            "stats": { "total": total, "uncategorized": uncategorized, "favorites": favorites },
        }))
    }

    pub fn folder_create(&self, name: &str, parent_id: Option<i64>) -> Result<Value, String> {
        let name = cut(name, 40);
        if name.is_empty() {
            return Err("分类名称不能为空".into());
        }
        let conn = self.lock_db();
        let parent = Self::normalize_folder(&conn, parent_id)?;
        if let Err(e) = conn.execute("INSERT INTO folders(name, parent_id, created_at) VALUES (?1, ?2, ?3)", params![name, parent, now_millis()]) {
            return Err(map_name_conflict(e, "同一层级下已存在同名分类"));
        }
        let id = conn.last_insert_rowid();
        let _ = self.reconcile_mirrors(&conn);
        Ok(json!({ "id": id, "name": name, "parentId": parent, "count": 0 }))
    }

    pub fn folder_rename(&self, id: i64, name: &str) -> Result<Value, String> {
        let name = cut(name, 40);
        if name.is_empty() {
            return Err("分类名称不能为空".into());
        }
        let conn = self.lock_db();
        let n = conn.execute("UPDATE folders SET name = ?1 WHERE id = ?2", params![name, id]).map_err(db_err)?;
        if n == 0 {
            return Err("分类不存在".into());
        }
        let _ = self.reconcile_mirrors(&conn);
        Ok(json!({ "ok": true, "id": id, "name": name }))
    }

    /// 删除分类：子分类与其中的素材上移到父分类（没有父分类则归为未分类），不会删除任何图片。
    pub fn folder_delete(&self, id: i64) -> Result<Value, String> {
        let mut conn = self.lock_db();
        let tx = conn.transaction().map_err(db_err)?;
        let parent: Option<i64> = tx
            .query_row("SELECT parent_id FROM folders WHERE id = ?1", params![id], |r| r.get(0))
            .optional()
            .map_err(db_err)?
            .ok_or_else(|| "分类不存在".to_string())?;
        let moved_assets = tx.execute("UPDATE assets SET folder_id = ?1 WHERE folder_id = ?2", params![parent, id]).map_err(db_err)?;
        tx.execute("UPDATE folders SET parent_id = ?1 WHERE parent_id = ?2", params![parent, id]).map_err(db_err)?;
        tx.execute("DELETE FROM folders WHERE id = ?1", params![id]).map_err(db_err)?;
        tx.commit().map_err(db_err)?;
        let _ = self.reconcile_mirrors(&conn);
        Ok(json!({ "ok": true, "movedAssets": moved_assets }))
    }

    pub fn tag_create(&self, name: &str) -> Result<Value, String> {
        let name = cut(name, 30);
        if name.is_empty() {
            return Err("标签名称不能为空".into());
        }
        let conn = self.lock_db();
        if let Err(e) = conn.execute("INSERT INTO tags(name, created_at) VALUES (?1, ?2)", params![name, now_millis()]) {
            return Err(map_name_conflict(e, "已存在同名标签"));
        }
        Ok(json!({ "id": conn.last_insert_rowid(), "name": name, "count": 0 }))
    }

    pub fn tag_rename(&self, id: i64, name: &str) -> Result<Value, String> {
        let name = cut(name, 30);
        if name.is_empty() {
            return Err("标签名称不能为空".into());
        }
        let conn = self.lock_db();
        let n = match conn.execute("UPDATE tags SET name = ?1 WHERE id = ?2", params![name, id]) {
            Ok(n) => n,
            Err(e) => return Err(map_name_conflict(e, "已存在同名标签")),
        };
        if n == 0 {
            return Err("标签不存在".into());
        }
        Ok(json!({ "ok": true, "id": id, "name": name }))
    }

    pub fn tag_delete(&self, id: i64) -> Result<Value, String> {
        let conn = self.lock_db();
        conn.execute("DELETE FROM tags WHERE id = ?1", params![id]).map_err(db_err)?;
        Ok(json!({ "ok": true }))
    }

    pub fn project_create(&self, name: &str, description: &str) -> Result<Value, String> {
        let name = cut(name, 60);
        if name.is_empty() {
            return Err("项目名称不能为空".into());
        }
        let desc = cut(description, 300);
        let conn = self.lock_db();
        conn.execute("INSERT INTO projects(name, description, created_at) VALUES (?1, ?2, ?3)", params![name, desc, now_millis()])
            .map_err(db_err)?;
        Ok(json!({ "id": conn.last_insert_rowid(), "name": name, "description": desc, "count": 0 }))
    }

    pub fn project_update(&self, id: i64, name: Option<&str>, description: Option<&str>) -> Result<Value, String> {
        let conn = self.lock_db();
        let cur: Option<(String, String)> = conn
            .query_row("SELECT name, description FROM projects WHERE id = ?1", params![id], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()
            .map_err(db_err)?;
        let Some((cur_name, cur_desc)) = cur else {
            return Err("项目不存在".into());
        };
        let next_name = name.map(|n| cut(n, 60)).filter(|n| !n.is_empty()).unwrap_or(cur_name);
        let next_desc = description.map(|d| cut(d, 300)).unwrap_or(cur_desc);
        conn.execute("UPDATE projects SET name = ?1, description = ?2 WHERE id = ?3", params![next_name, next_desc, id])
            .map_err(db_err)?;
        Ok(json!({ "ok": true, "id": id, "name": next_name, "description": next_desc }))
    }

    pub fn project_delete(&self, id: i64) -> Result<Value, String> {
        let conn = self.lock_db();
        conn.execute("DELETE FROM projects WHERE id = ?1", params![id]).map_err(db_err)?;
        Ok(json!({ "ok": true }))
    }

    /* --------------------------------- 导入与更新 --------------------------------- */

    fn merge_existing(&self, conn: &Connection, existing_id: &str, opts: &ImportOptions) -> Result<AssetMeta, String> {
        let folder = Self::normalize_folder(conn, opts.folder_id)?;
        if let Some(fid) = folder {
            conn.execute("UPDATE assets SET folder_id = ?1, updated_at = ?2 WHERE id = ?3", params![fid, now_millis(), existing_id])
                .map_err(db_err)?;
        }
        Self::attach_tags(conn, existing_id, &opts.tags)?;
        let note = cut(&opts.note, 2000);
        if !note.is_empty() {
            conn.execute("UPDATE assets SET note = ?1, updated_at = ?2 WHERE id = ?3", params![note, now_millis(), existing_id])
                .map_err(db_err)?;
        }
        let source_url = clean_url(if !opts.source_url.trim().is_empty() { &opts.source_url } else { &opts.page_url });
        conn.execute(
            "UPDATE assets SET
                source = CASE WHEN source = '' THEN ?1 ELSE source END,
                author = CASE WHEN author = '' THEN ?2 ELSE author END,
                author_url = CASE WHEN author_url = '' THEN ?3 ELSE author_url END,
                page_url = CASE WHEN page_url = '' THEN ?4 ELSE page_url END,
                source_url = CASE WHEN source_url = '' THEN ?5 ELSE source_url END,
                license = CASE WHEN license = '' THEN ?6 ELSE license END,
                updated_at = ?7
             WHERE id = ?8",
            params![
                cut(&opts.source, 24),
                cut(&opts.author, 80),
                clean_url(&opts.author_url),
                clean_url(&opts.page_url),
                source_url,
                cut(&opts.license, 80),
                now_millis(),
                existing_id
            ],
        )
        .map_err(db_err)?;
        let _ = &self.data_dir;
        Self::meta_by_id(conn, existing_id)
    }

    pub fn import_bytes(&self, bytes: Vec<u8>, orig_name: &str, opts: ImportOptions, imported_from: &str) -> Result<ImportOutcome, String> {
        if bytes.is_empty() {
            return Err("图片内容为空".into());
        }
        if bytes.len() > MAX_IMAGE_BYTES {
            return Err(format!("图片过大（{} MB），单张上限 80 MB", bytes.len() / 1048576));
        }
        let Some((ext_static, mime_static)) = sniff(&bytes) else {
            return Err("不支持的图片格式（支持 PNG / JPG / WebP / GIF / BMP / SVG）".into());
        };
        let sha = hex::encode(Sha256::digest(&bytes));
        let ext = ext_static.to_string();
        let mime = mime_static.to_string();
        let id = format!("a{}", &sha[..16]);
        let file = format!("{id}.{ext}");
        // 图片解码、缩放生成缩略图都在数据库锁之外完成，避免大图导入阻塞其它素材库操作。
        let thumb_bytes = if mime == "image/svg+xml" { None } else { Some(thumbnail_bytes(&bytes)?) };
        let thumb_name = if mime == "image/svg+xml" { String::new() } else { format!("{id}.jpg") };
        let thumb_path = self.thumbs_dir().join(&thumb_name);
        let (width, height) = image_dimensions(&bytes, &mime);
        let stem = Path::new(orig_name).file_stem().and_then(|s| s.to_str()).unwrap_or("").trim();
        let name = if stem.is_empty() { format!("素材 {}", &id[1..7]) } else { cut(stem, 120) };

        let conn = self.lock_db();
        // 同一内容复用同一条索引（SHA-256 相同 → 素材 ID 相同）。
        let existing: Option<(String, String, String)> = conn
            .query_row("SELECT id, file, thumb FROM assets WHERE sha256 = ?1", params![sha], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .optional()
            .map_err(db_err)?;
        if let Some((existing_id, existing_file, existing_thumb)) = existing {
            // 如果素材库托管原图被手动删掉，这里顺手用原始字节补回（仍是同一份字节，不压缩）。
            let orig_path = self.originals_dir().join(&existing_file);
            if !orig_path.is_file() {
                fs::write(&orig_path, &bytes).map_err(|e| format!("恢复素材原图失败：{e}"))?;
            }
            let cur_thumb_name = if existing_thumb.is_empty() { thumb_name.clone() } else { existing_thumb.clone() };
            let cur_thumb_path = self.thumbs_dir().join(&cur_thumb_name);
            if mime != "image/svg+xml" && !cur_thumb_path.is_file() {
                if let Some(tb) = &thumb_bytes {
                    fs::write(&cur_thumb_path, tb).map_err(|e| format!("写入缩略图失败：{e}"))?;
                }
                if existing_thumb.is_empty() {
                    conn.execute("UPDATE assets SET thumb = ?1 WHERE id = ?2", params![thumb_name, existing_id]).map_err(db_err)?;
                }
            }
            let asset = self.merge_existing(&conn, &existing_id, &opts)?;
            let _ = self.reconcile_mirrors(&conn);
            return Ok(ImportOutcome { asset, duplicate: true });
        }

        // 极小概率前 16 位碰撞时拒绝，避免覆盖已有索引。
        let id_taken: Option<String> = conn
            .query_row("SELECT sha256 FROM assets WHERE id = ?1", params![id], |r| r.get(0))
            .optional()
            .map_err(db_err)?;
        if let Some(other) = id_taken {
            if other != sha {
                return Err("素材索引冲突，请重试".into());
            }
        }
        let orig_path = self.originals_dir().join(&file);
        fs::write(&orig_path, &bytes).map_err(|e| format!("保存原图失败：{e}"))?;
        let thumb = if mime == "image/svg+xml" {
            String::new()
        } else {
            if let Some(tb) = &thumb_bytes {
                if let Err(e) = fs::write(&thumb_path, tb).map_err(|e| format!("写入缩略图失败：{e}")) {
                    let _ = fs::remove_file(&orig_path);
                    return Err(e);
                }
            }
            thumb_name.clone()
        };
        let folder = match Self::normalize_folder(&conn, opts.folder_id) {
            Ok(f) => f,
            Err(e) => {
                let _ = fs::remove_file(&orig_path);
                if !thumb.is_empty() {
                    let _ = fs::remove_file(self.thumbs_dir().join(&thumb));
                }
                return Err(e);
            }
        };
        let now = now_millis();
        let note = cut(&opts.note, 2000);
        let source_url = clean_url(if !opts.source_url.trim().is_empty() { &opts.source_url } else { &opts.page_url });
        let insert = (|| -> Result<(), String> {
            let tx = conn.unchecked_transaction().map_err(db_err)?;
            tx.execute(
                "INSERT INTO assets(id, name, note, file, thumb, mime, ext, width, height, bytes, sha256, folder_id, favorite, rating,
                    source, source_url, author, author_url, page_url, license, imported_from, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, 0, 0, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21)",
                params![
                    id,
                    name,
                    note,
                    file,
                    thumb,
                    mime,
                    ext,
                    width as i64,
                    height as i64,
                    bytes.len() as i64,
                    sha,
                    folder,
                    cut(&opts.source, 24),
                    source_url,
                    cut(&opts.author, 80),
                    clean_url(&opts.author_url),
                    clean_url(&opts.page_url),
                    cut(&opts.license, 80),
                    cut(if imported_from.is_empty() { "local" } else { imported_from }, 24),
                    now,
                    now
                ],
            )
            .map_err(db_err)?;
            Self::attach_tags(&tx, &id, &opts.tags)?;
            tx.commit().map_err(db_err)?;
            Ok(())
        })();
        if let Err(e) = insert {
            let _ = fs::remove_file(&orig_path);
            if !thumb.is_empty() {
                let _ = fs::remove_file(self.thumbs_dir().join(&thumb));
            }
            return Err(e);
        }
        let _ = self.reconcile_mirrors(&conn);
        let asset = Self::meta_by_id(&conn, &id)?;
        Ok(ImportOutcome { asset, duplicate: false })
    }

    pub fn import_paths(&self, paths: &[String], opts: ImportOptions) -> Result<ImportPathsResult, String> {
        if paths.len() > 200 {
            return Err("一次最多导入 200 张图片".into());
        }
        let mut items = Vec::new();
        let mut errors = Vec::new();
        let mut imported = 0usize;
        let mut duplicates = 0usize;
        for raw in paths {
            let p = Path::new(raw.trim());
            let res: Result<ImportOutcome, String> = (|| {
                let meta = fs::metadata(p).map_err(|e| format!("无法读取文件：{e}"))?;
                if !meta.is_file() {
                    return Err("所选路径不是文件".into());
                }
                if meta.len() as usize > MAX_IMAGE_BYTES {
                    return Err(format!("图片过大（{} MB），单张上限 80 MB", meta.len() / 1048576));
                }
                let bytes = fs::read(p).map_err(|e| format!("读取文件失败：{e}"))?;
                let name = p.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| "素材".into());
                self.import_bytes(bytes, &name, opts.clone(), "local-import")
            })();
            match res {
                Ok(out) => {
                    if out.duplicate { duplicates += 1 } else { imported += 1 }
                    items.push(out.asset);
                }
                Err(e) => errors.push(json!({ "path": raw, "error": e })),
            }
        }
        Ok(ImportPathsResult { items, imported, duplicates, errors })
    }

    pub fn import_data_url(&self, data_url: &str, name: &str, opts: ImportOptions, imported_from: &str) -> Result<ImportOutcome, String> {
        let Some((head, b64)) = data_url.split_once(',') else {
            return Err("无效的图片数据（缺少 data URL 头）".into());
        };
        if !head.to_ascii_lowercase().contains(";base64") {
            return Err("仅支持 base64 编码的图片 data URL".into());
        }
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(b64.trim())
            .map_err(|e| format!("无法解码图片数据：{e}"))?;
        let default_name = if imported_from == "reference-board" { "画布图片" } else { "素材" };
        let name = if name.trim().is_empty() { default_name.to_string() } else { name.trim().to_string() };
        self.import_bytes(bytes, &name, opts, imported_from)
    }

    pub fn get_asset(&self, id: &str) -> Result<AssetMeta, String> {
        Self::meta_by_id(&self.lock_db(), id)
    }

    pub fn update_asset(&self, id: &str, patch: AssetPatch) -> Result<AssetMeta, String> {
        let conn = self.lock_db();
        let exists: Option<i64> = conn
            .query_row("SELECT 1 FROM assets WHERE id = ?1", params![id], |r| r.get(0))
            .optional()
            .map_err(db_err)?;
        if exists.is_none() {
            return Err("素材不存在或已被删除".into());
        }
        if let Some(name) = &patch.name {
            let n = cut(name, 120);
            if n.is_empty() {
                return Err("素材名称不能为空".into());
            }
            conn.execute("UPDATE assets SET name = ?1 WHERE id = ?2", params![n, id]).map_err(db_err)?;
        }
        if let Some(note) = &patch.note {
            conn.execute("UPDATE assets SET note = ?1 WHERE id = ?2", params![cut(note, 2000), id]).map_err(db_err)?;
        }
        if let Some(raw_folder) = patch.folder_id {
            let folder = Self::normalize_folder(&conn, Some(raw_folder))?;
            conn.execute("UPDATE assets SET folder_id = ?1 WHERE id = ?2", params![folder, id]).map_err(db_err)?;
        }
        if let Some(tags) = &patch.tags {
            Self::set_tags(&conn, id, tags)?;
        }
        if let Some(pids) = &patch.project_ids {
            Self::set_projects(&conn, id, pids)?;
        }
        if let Some(fav) = patch.favorite {
            conn.execute("UPDATE assets SET favorite = ?1 WHERE id = ?2", params![if fav { 1 } else { 0 }, id]).map_err(db_err)?;
        }
        if let Some(rating) = patch.rating {
            conn.execute("UPDATE assets SET rating = ?1 WHERE id = ?2", params![rating.clamp(0, 5), id]).map_err(db_err)?;
        }
        if let Some(s) = &patch.source {
            conn.execute("UPDATE assets SET source = ?1 WHERE id = ?2", params![cut(s, 24), id]).map_err(db_err)?;
        }
        if let Some(s) = &patch.author {
            conn.execute("UPDATE assets SET author = ?1 WHERE id = ?2", params![cut(s, 80), id]).map_err(db_err)?;
        }
        if let Some(s) = &patch.license {
            conn.execute("UPDATE assets SET license = ?1 WHERE id = ?2", params![cut(s, 80), id]).map_err(db_err)?;
        }
        for (col, val) in [
            ("source_url", patch.source_url.as_deref()),
            ("author_url", patch.author_url.as_deref()),
            ("page_url", patch.page_url.as_deref()),
        ] {
            if let Some(v) = val {
                let cleaned = clean_url(v);
                let sql = format!("UPDATE assets SET {col} = ?1 WHERE id = ?2");
                conn.execute(&sql, params![cleaned, id]).map_err(db_err)?;
            }
        }
        conn.execute("UPDATE assets SET updated_at = ?1 WHERE id = ?2", params![now_millis(), id]).map_err(db_err)?;
        let _ = self.reconcile_mirrors(&conn);
        Self::meta_by_id(&conn, id)
    }

    pub fn batch_update(&self, ids: &[String], patch: BatchPatch) -> Result<Value, String> {
        if ids.is_empty() {
            return Err("请先选择素材".into());
        }
        let mut conn = self.lock_db();
        let tx = conn.transaction().map_err(db_err)?;
        let folder = if patch.folder_id.is_some() { Self::normalize_folder(&tx, patch.folder_id)? } else { None };
        let now = now_millis();
        let mut updated = 0usize;
        for id in ids {
            let exists: Option<i64> = tx.query_row("SELECT 1 FROM assets WHERE id = ?1", params![id], |r| r.get(0)).optional().map_err(db_err)?;
            if exists.is_none() {
                continue;
            }
            if patch.folder_id.is_some() {
                tx.execute("UPDATE assets SET folder_id = ?1, updated_at = ?2 WHERE id = ?3", params![folder, now, id]).map_err(db_err)?;
            }
            if !patch.add_tags.is_empty() {
                Self::attach_tags(&tx, id, &patch.add_tags)?;
            }
            if let Some(fav) = patch.favorite {
                tx.execute("UPDATE assets SET favorite = ?1, updated_at = ?2 WHERE id = ?3", params![if fav { 1 } else { 0 }, now, id]).map_err(db_err)?;
            }
            if let Some(rating) = patch.rating {
                tx.execute("UPDATE assets SET rating = ?1, updated_at = ?2 WHERE id = ?3", params![rating.clamp(0, 5), now, id]).map_err(db_err)?;
            }
            if let Some(pid) = patch.project_id {
                tx.execute(
                    "INSERT INTO project_assets(project_id, asset_id, added_at) SELECT ?1, ?2, ?3 WHERE EXISTS (SELECT 1 FROM projects WHERE id = ?1) ON CONFLICT(project_id, asset_id) DO NOTHING",
                    params![pid, id, now],
                )
                .map_err(db_err)?;
            }
            if let Some(pid) = patch.remove_project_id {
                tx.execute("DELETE FROM project_assets WHERE project_id = ?1 AND asset_id = ?2", params![pid, id]).map_err(db_err)?;
            }
            tx.execute("UPDATE assets SET updated_at = ?1 WHERE id = ?2", params![now, id]).map_err(db_err)?;
            updated += 1;
        }
        tx.commit().map_err(db_err)?;
        let _ = self.reconcile_mirrors(&conn);
        Ok(json!({ "ok": true, "updated": updated }))
    }

    /// 删除素材：`delete_files = false` 只删索引并保留 `originals/` 里的原图文件；`true` 同时删除原图与缩略图。
    pub fn remove(&self, ids: &[String], delete_files: bool) -> Result<Value, String> {
        if ids.is_empty() {
            return Err("请先选择素材".into());
        }
        let mut conn = self.lock_db();
        let tx = conn.transaction().map_err(db_err)?;
        let mut removed = 0usize;
        let mut deleted_files = 0usize;
        let mut pending_originals: Vec<PathBuf> = Vec::new();
        let mut pending_thumbs: Vec<PathBuf> = Vec::new();
        let mut pending_mirrors: Vec<PathBuf> = Vec::new();
        let mut kept = 0usize;
        let root = self.root_dir.lock().unwrap_or_else(|e| e.into_inner()).clone();
        for id in ids {
            let row: Option<(String, String, String)> = tx
                .query_row("SELECT file, thumb, mirror FROM assets WHERE id = ?1", params![id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                .optional()
                .map_err(db_err)?;
            let Some((file, thumb, mirror)) = row else { continue };
            tx.execute("DELETE FROM assets WHERE id = ?1", params![id]).map_err(db_err)?;
            removed += 1;
            if !thumb.is_empty() {
                pending_thumbs.push(self.thumbs_dir().join(Path::new(&thumb).file_name().unwrap_or_default()));
            }
            let orig = self.originals_dir().join(Path::new(&file).file_name().unwrap_or_default());
            if delete_files {
                pending_originals.push(orig);
                if !mirror.trim().is_empty() {
                    pending_mirrors.push(root.join(mirror.replace('/', std::path::MAIN_SEPARATOR_STR)));
                }
            } else if orig.is_file() {
                kept += 1;
            }
        }
        tx.commit().map_err(db_err)?;
        for p in pending_mirrors {
            let _ = fs::remove_file(p);
        }
        // 数据库事务成功后再删除磁盘文件，避免提交失败时文件先丢。
        for p in pending_thumbs {
            let _ = fs::remove_file(p);
        }
        for p in pending_originals {
            if fs::remove_file(p).is_ok() {
                deleted_files += 1;
            }
        }
        for id in ids {
            if let Some(v) = self.thumb_cache.lock().unwrap_or_else(|e| e.into_inner()).remove(id) {
                let mut b = self.thumb_cache_bytes.lock().unwrap_or_else(|e| e.into_inner());
                *b = b.saturating_sub(v.len());
            }
        }
        Ok(json!({
            "ok": true,
            "removed": removed,
            "deletedFiles": deleted_files,
            "keptOriginalFiles": if delete_files { 0 } else { kept },
        }))
    }

    /* ---------------------------------- 查询与读图 ---------------------------------- */

    pub fn query(&self, q: &Query) -> Result<Value, String> {
        let conn = self.lock_db();
        let mut where_sql: Vec<String> = vec!["1 = 1".into()];
        let mut args: Vec<rusqlite::types::Value> = Vec::new();
        let quick = q.quick.clone().unwrap_or_else(|| "all".into());
        if quick == "uncategorized" || q.uncategorized == Some(true) {
            where_sql.push("a.folder_id IS NULL".into());
        }
        if quick == "favorites" || q.favorite == Some(true) {
            where_sql.push("a.favorite = 1".into());
        }
        if let Some(fid) = q.folder_id {
            if fid > 0 {
                where_sql.push("a.folder_id = ?".into());
                args.push(rusqlite::types::Value::Integer(fid));
            }
        }
        if let Some(min) = q.min_rating {
            if min > 0 {
                where_sql.push("a.rating >= ?".into());
                args.push(rusqlite::types::Value::Integer(min.clamp(0, 5)));
            }
        }
        if let Some(pid) = q.project_id {
            where_sql.push("a.id IN (SELECT asset_id FROM project_assets WHERE project_id = ?)".into());
            args.push(rusqlite::types::Value::Integer(pid));
        }
        if let Some(tid) = q.tag_id {
            where_sql.push("a.id IN (SELECT asset_id FROM asset_tags WHERE tag_id = ?)".into());
            args.push(rusqlite::types::Value::Integer(tid));
        }
        if let Some(raw) = &q.search {
            let s = raw.trim();
            if !s.is_empty() {
                let pat = format!("%{}%", s.replace('%', "").replace('_', ""));
                where_sql.push(
                    "(a.name LIKE ? OR a.note LIKE ? OR a.source LIKE ? OR a.author LIKE ? \
                      OR EXISTS (SELECT 1 FROM asset_tags at JOIN tags t ON t.id = at.tag_id WHERE at.asset_id = a.id AND t.name LIKE ?) \
                      OR EXISTS (SELECT 1 FROM folders f WHERE f.id = a.folder_id AND f.name LIKE ?))"
                        .into(),
                );
                for _ in 0..6 {
                    args.push(rusqlite::types::Value::Text(pat.clone()));
                }
            }
        }
        let where_clause = where_sql.join(" AND ");
        let order = match q.sort.as_deref().unwrap_or("newest") {
            "oldest" => "a.created_at ASC, a.id ASC",
            "name" => "a.name COLLATE NOCASE ASC, a.id ASC",
            "rating_desc" => "a.rating DESC, a.favorite DESC, a.created_at DESC",
            "rating_asc" => "a.rating ASC, a.created_at DESC",
            "updated" => "a.updated_at DESC, a.id DESC",
            _ => "a.created_at DESC, a.id DESC",
        };
        let count_sql = format!("SELECT COUNT(*) FROM assets a WHERE {where_clause}");
        let total: i64 = conn
            .query_row(&count_sql, rusqlite::params_from_iter(args.iter()), |r| r.get(0))
            .map_err(db_err)?;
        let limit = q.limit.unwrap_or(300).clamp(1, 1000) as i64;
        let offset = q.offset.unwrap_or(0).max(0) as i64;
        let mut list_args = args.clone();
        list_args.push(rusqlite::types::Value::Integer(limit));
        list_args.push(rusqlite::types::Value::Integer(offset));
        let sql = format!("SELECT a.* FROM assets a WHERE {where_clause} ORDER BY {order} LIMIT ? OFFSET ?");
        let mut stmt = conn.prepare(&sql).map_err(db_err)?;
        let rows = stmt.query_map(rusqlite::params_from_iter(list_args.iter()), Self::row_to_meta).map_err(db_err)?;
        let mut items = Vec::new();
        for row in rows {
            items.push(row.map_err(db_err)?);
        }
        drop(stmt);
        Self::fill_relations_bulk(&conn, &mut items)?;
        Ok(json!({ "items": items, "total": total, "offset": offset, "limit": limit }))
    }

    pub fn thumb_data_url(&self, id: &str) -> Result<String, String> {
        if let Some(hit) = self.thumb_cache.lock().unwrap_or_else(|e| e.into_inner()).get(id).cloned() {
            return Ok(hit);
        }
        let conn = self.lock_db();
        let row: Option<(String, String, String)> = conn
            .query_row("SELECT file, thumb, mime FROM assets WHERE id = ?1", params![id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .optional()
            .map_err(db_err)?;
        drop(conn);
        let Some((file, thumb, mime)) = row else {
            return Err("素材不存在或已被删除".into());
        };
        let url = if !thumb.is_empty() {
            let p = self.thumbs_dir().join(Path::new(&thumb).file_name().unwrap_or_default());
            let bytes = fs::read(&p).map_err(|e| format!("缩略图缓存文件缺失：{e}"))?;
            format!("data:image/jpeg;base64,{}", base64::engine::general_purpose::STANDARD.encode(bytes))
        } else {
            let p = self.originals_dir().join(Path::new(&file).file_name().unwrap_or_default());
            let bytes = fs::read(&p).map_err(|e| format!("原图文件缺失：{e}"))?;
            format!("data:{mime};base64,{}", base64::engine::general_purpose::STANDARD.encode(bytes))
        };
        let mut cache = self.thumb_cache.lock().unwrap_or_else(|e| e.into_inner());
        let mut cache_bytes = self.thumb_cache_bytes.lock().unwrap_or_else(|e| e.into_inner());
        if cache.len() >= THUMB_CACHE_MAX_ENTRIES || *cache_bytes + url.len() > THUMB_CACHE_MAX_BYTES {
            cache.clear();
            *cache_bytes = 0;
        }
        *cache_bytes += url.len();
        cache.insert(id.to_string(), url.clone());
        Ok(url)
    }

    pub fn original_data_url(&self, id: &str) -> Result<Value, String> {
        let conn = self.lock_db();
        let row: Option<(String, String)> = conn
            .query_row("SELECT file, mime FROM assets WHERE id = ?1", params![id], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()
            .map_err(db_err)?;
        drop(conn);
        let Some((file, mime)) = row else {
            return Err("素材不存在或已被删除".into());
        };
        let p = self.originals_dir().join(Path::new(&file).file_name().unwrap_or_default());
        let bytes = fs::read(&p).map_err(|e| format!("原图文件缺失：{e}"))?;
        let data_url = format!("data:{mime};base64,{}", base64::engine::general_purpose::STANDARD.encode(bytes));
        Ok(json!({ "dataUrl": data_url, "mime": mime, "file": file }))
    }

    pub fn stats(&self) -> Result<Value, String> {
        let tax = self.taxonomy()?;
        Ok(tax["stats"].clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("artkit-al-test-{tag}-{}-{}", std::process::id(), now_millis()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    fn write_png(path: &Path, w: u32, h: u32, seed: u8) {
        let mut img = image::RgbImage::new(w, h);
        for (x, y, px) in img.enumerate_pixels_mut() {
            *px = image::Rgb([(x * 37 + seed as u32 * 11) as u8, (y * 53 + seed as u32 * 7) as u8, seed.wrapping_mul(29)]);
        }
        img.save(path).unwrap();
    }

    #[test]
    fn full_library_flow() {
        let dir = temp("flow");
        let lib_dir = dir.join("plugin-data");
        let lib = Library::open(&lib_dir).unwrap();

        let tax = lib.taxonomy().unwrap();
        assert_eq!(tax["folders"].as_array().unwrap().len(), 6);
        let people_id = tax["folders"].as_array().unwrap().iter().find(|f| f["name"] == "人物").unwrap()["id"].as_i64().unwrap();
        let head = lib.folder_create("头部", Some(people_id)).unwrap();
        let head_id = head["id"].as_i64().unwrap();
        assert_eq!(head["parentId"].as_i64().unwrap(), people_id);

        // 1) 本地导入：原图字节原样保存 + 缩略图 + 分类 / 标签 / 备注 / 来源信息
        let src1 = dir.join("角色参考.png");
        write_png(&src1, 32, 24, 3);
        let src1_bytes = fs::read(&src1).unwrap();
        let mut o1 = ImportOptions { folder_id: Some(head_id), ..Default::default() };
        o1.tags = vec!["女性".into(), " 剑 ".into(), "女性".into()];
        o1.note = "侧脸参考，注意盔甲反光".into();
        o1.source = "Pixiv".into();
        o1.author = "画师甲".into();
        o1.author_url = "https://www.pixiv.net/users/7".into();
        o1.page_url = "https://www.pixiv.net/artworks/100".into();
        o1.license = "版权归作者所有".into();
        let res = lib.import_paths(&[src1.to_string_lossy().to_string()], o1.clone()).unwrap();
        assert_eq!(res.imported, 1);
        assert_eq!(res.duplicates, 0);
        assert!(res.errors.is_empty());
        let a1 = &res.items[0];
        assert_eq!(a1.name, "角色参考");
        assert_eq!((a1.width, a1.height), (32, 24));
        assert_eq!(a1.folder_id, Some(head_id));
        assert_eq!(a1.tags, vec!["剑".to_string(), "女性".to_string()]);
        assert!(a1.has_thumb);
        let stored = fs::read(lib_dir.join("originals").join(format!("{}.png", a1.id))).unwrap();
        assert_eq!(stored, src1_bytes);
        assert!(lib_dir.join("thumbs").join(format!("{}.jpg", a1.id)).is_file());
        assert_eq!(a1.author, "画师甲");
        assert_eq!(a1.page_url, "https://www.pixiv.net/artworks/100");
        assert!(lib.thumb_data_url(&a1.id).unwrap().starts_with("data:image/jpeg;base64,"));
        assert!(lib.original_data_url(&a1.id).unwrap()["dataUrl"].as_str().unwrap().starts_with("data:image/png;base64,"));

        // 重复导入同内容 → 不新增记录，补标签
        let mut o1b = ImportOptions::default();
        o1b.tags = vec!["盔甲".into()];
        let dup = lib.import_paths(&[src1.to_string_lossy().to_string()], o1b).unwrap();
        assert_eq!(dup.imported, 0);
        assert_eq!(dup.duplicates, 1);
        assert_eq!(dup.items[0].id, a1.id);
        assert!(dup.items[0].tags.contains(&"盔甲".to_string()));

        // 2) 收藏 + 评分 + 项目集合
        let proj = lib.project_create("指见 · 毕设", "视障指环").unwrap();
        let pid = proj["id"].as_i64().unwrap();
        let upd = lib
            .update_asset(&a1.id, AssetPatch { favorite: Some(true), rating: Some(5), project_ids: Some(vec![pid]), ..Default::default() })
            .unwrap();
        assert!(upd.favorite);
        assert_eq!(upd.rating, 5);
        assert_eq!(upd.project_ids, vec![pid]);

        // 3) dataURL 导入（来自查图画布）+ 来源信息保留
        let src2 = dir.join("场景.png");
        write_png(&src2, 20, 30, 9);
        let b64 = base64::engine::general_purpose::STANDARD.encode(fs::read(&src2).unwrap());
        let board_opts = ImportOptions {
            folder_id: None,
            tags: vec!["场景".into()],
            note: "画布保存".into(),
            source: "artstation".into(),
            author: "Artist B".into(),
            page_url: "https://www.artstation.com/artwork/xyz".into(),
            license: "All rights reserved".into(),
            ..Default::default()
        };
        let out2 = lib.import_data_url(&format!("data:image/png;base64,{b64}"), "山城", board_opts, "reference-board").unwrap();
        let a2 = out2.asset.clone();
        assert!(!out2.duplicate);
        assert_eq!(a2.imported_from, "reference-board");
        assert_eq!(a2.source, "artstation");
        assert_eq!(a2.author, "Artist B");
        assert_eq!(a2.page_url, "https://www.artstation.com/artwork/xyz");

        // 4) 搜索：名称 / 分类 / 标签 / 备注
        assert_eq!(lib.query(&Query { search: Some("角色".into()), ..Default::default() }).unwrap()["total"], 1);
        assert_eq!(lib.query(&Query { search: Some("头部".into()), ..Default::default() }).unwrap()["total"], 1);
        assert_eq!(lib.query(&Query { search: Some("盔甲".into()), ..Default::default() }).unwrap()["total"], 1);
        assert_eq!(lib.query(&Query { search: Some("反光".into()), ..Default::default() }).unwrap()["total"], 1);
        assert_eq!(lib.query(&Query { search: Some("山城".into()), ..Default::default() }).unwrap()["total"], 1);

        // 5) 筛选与排序
        assert_eq!(lib.query(&Query { favorite: Some(true), ..Default::default() }).unwrap()["total"], 1);
        assert_eq!(lib.query(&Query { min_rating: Some(4), sort: Some("rating_desc".into()), ..Default::default() }).unwrap()["total"], 1);
        assert_eq!(lib.query(&Query { project_id: Some(pid), ..Default::default() }).unwrap()["total"], 1);
        let uncat = lib.query(&Query { quick: Some("uncategorized".into()), ..Default::default() }).unwrap();
        assert_eq!(uncat["total"], 1);
        assert_eq!(uncat["items"][0]["id"], a2.id.as_str());
        assert_eq!(lib.query(&Query { folder_id: Some(head_id), ..Default::default() }).unwrap()["total"], 1);
        let sorted = lib.query(&Query { sort: Some("oldest".into()), ..Default::default() }).unwrap();
        assert_eq!(sorted["items"][0]["id"], a1.id.as_str());

        // 6) 批量操作
        let sub = lib.folder_create("场景/建筑", None).unwrap();
        let sub_id = sub["id"].as_i64().unwrap();
        let batch = lib
            .batch_update(
                &[a1.id.clone(), a2.id.clone()],
                BatchPatch {
                    folder_id: Some(sub_id),
                    add_tags: vec!["批量标签".into()],
                    favorite: Some(true),
                    rating: Some(4),
                    project_id: Some(pid),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(batch["updated"], 2);
        let g = lib.get_asset(&a2.id).unwrap();
        assert_eq!(g.folder_id, Some(sub_id));
        assert!(g.tags.contains(&"批量标签".to_string()));
        assert!(g.favorite);
        assert_eq!(g.rating, 4);
        assert!(g.project_ids.contains(&pid));

        // 7) 删除分类不丢图片：直接子分类上移到根级，子分类里的素材保留在原分类
        lib.folder_delete(people_id).unwrap();
        assert_eq!(lib.get_asset(&a1.id).unwrap().folder_id, Some(sub_id));
        let tax2 = lib.taxonomy().unwrap();
        assert!(tax2["folders"].as_array().unwrap().iter().all(|f| f["name"] != "人物"));
        let head_row = tax2["folders"].as_array().unwrap().iter().find(|f| f["name"] == "头部").unwrap();
        assert!(head_row["parentId"].is_null());

        // 8) 移除 vs 彻底删除
        let remove1 = lib.remove(&[a1.id.clone(), a2.id.clone()], false).unwrap();
        assert_eq!(remove1["removed"], 2);
        assert_eq!(remove1["deletedFiles"], 0);
        assert!(lib_dir.join("originals").join(format!("{}.png", a1.id)).is_file());
        assert!(lib_dir.join("originals").join(format!("{}.png", a2.id)).is_file());
        assert!(lib.get_asset(&a1.id).is_err());
        // 重新导入 → 稳定 ID 不变
        let again = lib.import_paths(&[src2.to_string_lossy().to_string()], ImportOptions::default()).unwrap();
        assert_eq!(again.items[0].id, a2.id);
        // 彻底删除 → 索引与本地文件一起删除
        let remove2 = lib.remove(&[a2.id.clone()], true).unwrap();
        assert_eq!(remove2["removed"], 1);
        assert_eq!(remove2["deletedFiles"], 1);
        assert!(!lib_dir.join("originals").join(format!("{}.png", a2.id)).exists());
        assert!(!lib_dir.join("thumbs").join(format!("{}.jpg", a2.id)).exists());
        assert!(lib.get_asset(&a2.id).is_err());
        // 把 a1 重新导入（同文件 → 同 ID），再验证重启后的持久化
        let re1 = lib.import_paths(&[src1.to_string_lossy().to_string()], ImportOptions { folder_id: Some(head_id), ..Default::default() }).unwrap();
        assert_eq!(re1.items[0].id, a1.id);

        // 9) 重启后数据仍在
        let lib2 = Library::open(&lib_dir).unwrap();
        let tax3 = lib2.taxonomy().unwrap();
        assert_eq!(tax3["stats"]["total"], 1);
        assert!(tax3["projects"].as_array().unwrap().iter().any(|p| p["name"] == "指见 · 毕设"));
        assert!(tax3["tags"].as_array().unwrap().iter().any(|t| t["name"] == "批量标签"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn rejects_bad_inputs_and_handles_svg() {
        let dir = temp("bad");
        let lib = Library::open(&dir.join("data")).unwrap();
        let bad = dir.join("note.txt");
        fs::write(&bad, b"hello").unwrap();
        let res = lib.import_paths(&[bad.to_string_lossy().to_string()], ImportOptions::default()).unwrap();
        assert_eq!(res.imported, 0);
        assert_eq!(res.errors.len(), 1);
        assert!(lib.import_data_url("data:image/png,abc", "x", ImportOptions::default(), "x").is_err());
        let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><rect width="10" height="10" fill="red"/></svg>"#;
        let b64 = base64::engine::general_purpose::STANDARD.encode(svg);
        let out = lib.import_data_url(&format!("data:image/svg+xml;base64,{b64}"), "图标", ImportOptions::default(), "local").unwrap();
        assert!(!out.asset.has_thumb);
        assert_eq!(out.asset.mime, "image/svg+xml");
        assert!(lib.thumb_data_url(&out.asset.id).unwrap().starts_with("data:image/svg+xml;base64,"));
        let src = dir.join("ok.png");
        write_png(&src, 5, 5, 2);
        let r = lib.import_paths(&[src.to_string_lossy().to_string()], ImportOptions { folder_id: Some(9999), ..Default::default() }).unwrap();
        assert_eq!(r.imported, 0);
        assert_eq!(r.errors.len(), 1);
        assert_eq!(lib.stats().unwrap()["total"], 1); // 只有上面的 SVG
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn storage_root_conflict_aborts_without_switching_root() {
        let dir = temp("rootconflict");
        let lib_dir = dir.join("data");
        let lib = Library::open(&lib_dir).unwrap();
        let src = dir.join("pic.png");
        write_png(&src, 6, 6, 3);
        let imported = lib.import_paths(&[src.to_string_lossy().to_string()], ImportOptions::default()).unwrap();
        let id = imported.items[0].id.clone();
        let old_file = lib_dir.join("originals").join(format!("{id}.png"));
        assert!(old_file.is_file());

        // 目标目录已有同名但内容不同的文件：必须拒绝切换，原目录与数据库保持不变。
        let target = dir.join("target");
        fs::create_dir_all(target.join("originals")).unwrap();
        fs::create_dir_all(target.join("thumbs")).unwrap();
        fs::write(target.join("originals").join(format!("{id}.png")), b"not the same image").unwrap();
        let err = lib.set_storage_root(&target.to_string_lossy()).unwrap_err();
        assert!(err.contains("迁移素材文件失败"), "{err}");
        assert_eq!(lib.storage_info()["root"], lib_dir.to_string_lossy().as_ref());
        assert!(old_file.is_file());
        assert!(lib.get_asset(&id).is_ok());
        assert_eq!(lib.stats().unwrap()["total"], 1);

        // 清理冲突文件后可正常迁移；迁移完成后新目录有原图、旧目录不再保留。
        fs::remove_file(target.join("originals").join(format!("{id}.png"))).unwrap();
        lib.set_storage_root(&target.to_string_lossy()).unwrap();
        assert_eq!(lib.storage_info()["root"], target.to_string_lossy().as_ref());
        assert!(target.join("originals").join(format!("{id}.png")).is_file());
        assert!(!old_file.exists());
        assert!(lib.get_asset(&id).is_ok());
        let _ = fs::remove_dir_all(&dir);
    }
    #[test]
    fn category_folders_are_real_and_follow_moves() {
        let dir = temp("folders");
        let lib_dir = dir.join("data");
        let lib = Library::open(&lib_dir).unwrap();
        // 默认分类在打开时就建立真实文件夹；新建分类也立刻有目录。
        assert!(lib_dir.join("人物").is_dir());
        let nested = lib.folder_create("头像", Some(1)).unwrap();
        let nested_id = nested["id"].as_i64().unwrap();
        assert!(lib_dir.join("人物").join("头像").is_dir());
        let src = dir.join("角色参考.png");
        write_png(&src, 7, 7, 9);
        let out = lib
            .import_paths(&[src.to_string_lossy().to_string()], ImportOptions { folder_id: Some(nested_id), ..Default::default() })
            .unwrap();
        let id = out.items[0].id.clone();
        let in_nested = lib_dir.join("人物").join("头像").join("角色参考.png");
        assert!(in_nested.is_file(), "分类文件夹里应直接看到素材文件");
        assert_eq!(fs::read(&in_nested).unwrap(), fs::read(lib_dir.join("originals").join(format!("{id}.png"))).unwrap());

        // 改名分类后，文件夹和其中的图片一起迁移。
        lib.folder_rename(1, "人物设定").unwrap();
        assert!(lib_dir.join("人物设定").join("头像").join("角色参考.png").is_file());
        assert!(!lib_dir.join("人物").exists());

        // 移动素材到其它分类，旧分类文件移走，新分类可见。
        lib.update_asset(&id, AssetPatch { folder_id: Some(2), ..Default::default() }).unwrap();
        assert!(!lib_dir.join("人物设定").join("头像").join("角色参考.png").exists());
        assert!(lib_dir.join("场景").join("角色参考.png").is_file());

        // 删除索引且删除磁盘文件时，分类文件夹里的镜像也一并清理，原图同步删除。
        lib.remove(&[id.clone()], true).unwrap();
        assert!(!lib_dir.join("场景").join("角色参考.png").exists());
        assert!(!lib_dir.join("originals").join(format!("{id}.png")).exists());
        let _ = fs::remove_dir_all(&dir);
    }

}

