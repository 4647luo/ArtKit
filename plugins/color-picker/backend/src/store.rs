//! SQLite persistence for the Color Picker plugin.
//!
//! Lives in the plugin's private data directory (`plugin-data/com.artkit.color-picker/colorpicker.db`),
//! so other plugins can never read or modify the picker's history/favorites.

use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

pub fn now_millis() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryEntry {
    pub id: i64,
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
    pub hex: String,
    pub created_at: i64,
    pub favorite: bool,
    /// Where the color came from: `screen`（屏幕取色）| `reference-finder` | `drawing-assistant` | `manual`.
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub source_image: String,
    #[serde(default)]
    pub name: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Folder {
    pub id: i64,
    pub name: String,
    pub color_count: i64,
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FavoriteColor {
    pub id: i64,
    pub folder_id: i64,
    pub folder_name: String,
    pub hex: String,
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
    pub created_at: i64,
    /// 自定义颜色名称。
    #[serde(default)]
    pub name: String,
    /// 备注。
    #[serde(default)]
    pub note: String,
    /// 分类（如 人物肤色 / 服装配色 / 品牌色）。
    #[serde(default)]
    pub category: String,
    /// 逗号分隔标签。
    #[serde(default)]
    pub tags: String,
}

#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Stats {
    pub history_count: i64,
    pub favorite_count: i64,
    pub folder_count: i64,
    pub latest_hex: Option<String>,
    #[serde(default)]
    pub palette_count: i64,
    #[serde(default)]
    pub palette_color_count: i64,
}

// ---------- backup / export format ----------

pub const BACKUP_APP: &str = "ArtKit.ColorPicker";
pub const BACKUP_VERSION: u32 = 1;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupFile {
    pub app: String,
    pub version: u32,
    pub exported_at: i64,
    #[serde(default)]
    pub history: Vec<BackupHistory>,
    #[serde(default)]
    pub favorites: Option<BackupFavorites>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupHistory {
    pub hex: String,
    #[serde(default)]
    pub created_at: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupFavorites {
    #[serde(default)]
    pub folders: Vec<BackupFolder>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupFolder {
    pub name: String,
    #[serde(default)]
    pub colors: Vec<BackupColor>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupColor {
    pub hex: String,
    #[serde(default)]
    pub created_at: i64,
}

#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportResult {
    pub imported_history: usize,
    pub imported_colors: usize,
    pub created_folders: usize,
    pub history_count: i64,
    pub favorite_count: i64,
}

pub struct ColorStore {
    pub(crate) conn: Connection,
}

impl ColorStore {
    pub fn open(data_dir: &Path) -> Result<Self, String> {
        std::fs::create_dir_all(data_dir).map_err(|e| format!("无法创建插件数据目录：{e}"))?;
        let conn = Connection::open(data_dir.join("colorpicker.db")).map_err(|e| format!("无法打开取色数据库：{e}"))?;
        let store = Self { conn };
        store.init()?;
        Ok(store)
    }

    fn init(&self) -> Result<(), String> {
        self.conn
            .execute_batch(
                r#"
                PRAGMA journal_mode = WAL;
                PRAGMA synchronous = NORMAL;
                PRAGMA foreign_keys = ON;
                CREATE TABLE IF NOT EXISTS history (
                    id         INTEGER PRIMARY KEY AUTOINCREMENT,
                    r          INTEGER NOT NULL,
                    g          INTEGER NOT NULL,
                    b          INTEGER NOT NULL,
                    a          INTEGER NOT NULL DEFAULT 255,
                    hex        TEXT NOT NULL,
                    created_at INTEGER NOT NULL
                );
                CREATE INDEX IF NOT EXISTS idx_history_created ON history(created_at DESC, id DESC);
                CREATE TABLE IF NOT EXISTS favorite_folders (
                    id         INTEGER PRIMARY KEY AUTOINCREMENT,
                    name       TEXT NOT NULL UNIQUE,
                    created_at INTEGER NOT NULL
                );
                CREATE TABLE IF NOT EXISTS favorite_colors (
                    id         INTEGER PRIMARY KEY AUTOINCREMENT,
                    folder_id  INTEGER NOT NULL REFERENCES favorite_folders(id) ON DELETE CASCADE,
                    r          INTEGER NOT NULL,
                    g          INTEGER NOT NULL,
                    b          INTEGER NOT NULL,
                    a          INTEGER NOT NULL DEFAULT 255,
                    hex        TEXT NOT NULL,
                    created_at INTEGER NOT NULL,
                    UNIQUE(folder_id, hex)
                );
                CREATE TABLE IF NOT EXISTS palettes (
                    id         INTEGER PRIMARY KEY AUTOINCREMENT,
                    name       TEXT NOT NULL UNIQUE,
                    note       TEXT NOT NULL DEFAULT '',
                    favorite   INTEGER NOT NULL DEFAULT 0,
                    is_default INTEGER NOT NULL DEFAULT 0,
                    group_name TEXT NOT NULL DEFAULT '',
                    created_at INTEGER NOT NULL,
                    updated_at INTEGER NOT NULL
                );
                CREATE TABLE IF NOT EXISTS palette_items (
                    id         INTEGER PRIMARY KEY AUTOINCREMENT,
                    palette_id INTEGER NOT NULL REFERENCES palettes(id) ON DELETE CASCADE,
                    r          INTEGER NOT NULL,
                    g          INTEGER NOT NULL,
                    b          INTEGER NOT NULL,
                    a          INTEGER NOT NULL DEFAULT 255,
                    hex        TEXT NOT NULL,
                    name       TEXT NOT NULL DEFAULT '',
                    note       TEXT NOT NULL DEFAULT '',
                    position   INTEGER NOT NULL DEFAULT 0,
                    created_at INTEGER NOT NULL,
                    UNIQUE(palette_id, hex)
                );
                CREATE INDEX IF NOT EXISTS idx_palette_items_pos ON palette_items(palette_id, position, id);
                -- ---- v2.0 色彩工作站：渐变 / 设计规范 Token / 操作记录 ----
                CREATE TABLE IF NOT EXISTS gradients (
                    id            INTEGER PRIMARY KEY AUTOINCREMENT,
                    name          TEXT NOT NULL,
                    kind          TEXT NOT NULL DEFAULT 'linear',
                    angle         REAL NOT NULL DEFAULT 90,
                    center_x      REAL NOT NULL DEFAULT 0.5,
                    center_y      REAL NOT NULL DEFAULT 0.5,
                    extent        REAL NOT NULL DEFAULT 1,
                    interpolation TEXT NOT NULL DEFAULT 'srgb',
                    stops_json    TEXT NOT NULL,
                    created_at    INTEGER NOT NULL,
                    updated_at    INTEGER NOT NULL
                );
                CREATE TABLE IF NOT EXISTS design_specs (
                    id          INTEGER PRIMARY KEY AUTOINCREMENT,
                    name        TEXT NOT NULL UNIQUE,
                    description TEXT NOT NULL DEFAULT '',
                    created_at  INTEGER NOT NULL,
                    updated_at  INTEGER NOT NULL
                );
                CREATE TABLE IF NOT EXISTS design_tokens (
                    id         INTEGER PRIMARY KEY AUTOINCREMENT,
                    spec_id    INTEGER NOT NULL REFERENCES design_specs(id) ON DELETE CASCADE,
                    token_key  TEXT NOT NULL,
                    name       TEXT NOT NULL DEFAULT '',
                    category   TEXT NOT NULL DEFAULT 'brand',
                    hex        TEXT NOT NULL,
                    note       TEXT NOT NULL DEFAULT '',
                    position   INTEGER NOT NULL DEFAULT 0,
                    updated_at INTEGER NOT NULL,
                    UNIQUE(spec_id, token_key)
                );
                CREATE INDEX IF NOT EXISTS idx_design_tokens_spec ON design_tokens(spec_id, position, id);
                CREATE TABLE IF NOT EXISTS token_history (
                    id         INTEGER PRIMARY KEY AUTOINCREMENT,
                    spec_id    INTEGER NOT NULL REFERENCES design_specs(id) ON DELETE CASCADE,
                    token_key  TEXT NOT NULL,
                    old_hex    TEXT NOT NULL DEFAULT '',
                    new_hex    TEXT NOT NULL,
                    action     TEXT NOT NULL DEFAULT 'edit',
                    changed_at INTEGER NOT NULL
                );
                CREATE TABLE IF NOT EXISTS color_ops (
                    id         INTEGER PRIMARY KEY AUTOINCREMENT,
                    slot       TEXT NOT NULL DEFAULT 'fg',
                    before_hex TEXT NOT NULL DEFAULT '',
                    after_hex  TEXT NOT NULL,
                    mode       TEXT NOT NULL DEFAULT '',
                    synced     INTEGER NOT NULL DEFAULT 0,
                    note       TEXT NOT NULL DEFAULT '',
                    created_at INTEGER NOT NULL
                );
                CREATE INDEX IF NOT EXISTS idx_color_ops_created ON color_ops(created_at DESC, id DESC);
                "#,
            )
            .map_err(|e| e.to_string())?;
        // ---- incremental migrations (v1.0 → v1.1) ----
        // history: where the color came from (screen / reference-finder / drawing-assistant)
        for (col, ddl) in [
            ("source", "ALTER TABLE history ADD COLUMN source TEXT NOT NULL DEFAULT 'screen'"),
            ("source_image", "ALTER TABLE history ADD COLUMN source_image TEXT NOT NULL DEFAULT ''"),
            ("name", "ALTER TABLE history ADD COLUMN name TEXT NOT NULL DEFAULT ''"),
        ] {
            if !self.has_column("history", col)? {
                self.conn.execute_batch(ddl).map_err(|e| e.to_string())?;
            }
        }
        // favorite_colors: name / note / category / tags
        for (col, ddl) in [
            ("name", "ALTER TABLE favorite_colors ADD COLUMN name TEXT NOT NULL DEFAULT ''"),
            ("note", "ALTER TABLE favorite_colors ADD COLUMN note TEXT NOT NULL DEFAULT ''"),
            ("category", "ALTER TABLE favorite_colors ADD COLUMN category TEXT NOT NULL DEFAULT ''"),
            ("tags", "ALTER TABLE favorite_colors ADD COLUMN tags TEXT NOT NULL DEFAULT ''"),
        ] {
            if !self.has_column("favorite_colors", col)? {
                self.conn.execute_batch(ddl).map_err(|e| e.to_string())?;
            }
        }
        // ---- incremental migrations (v1.2 → v1.3): palette favorite/default flags + favorite ordering ----
        for (col, ddl) in [
            ("favorite", "ALTER TABLE palettes ADD COLUMN favorite INTEGER NOT NULL DEFAULT 0"),
            ("is_default", "ALTER TABLE palettes ADD COLUMN is_default INTEGER NOT NULL DEFAULT 0"),
            ("group_name", "ALTER TABLE palettes ADD COLUMN group_name TEXT NOT NULL DEFAULT ''"),
        ] {
            if !self.has_column("palettes", col)? {
                self.conn.execute_batch(ddl).map_err(|e| e.to_string())?;
            }
        }
        if !self.has_column("favorite_colors", "position")? {
            self.conn
                .execute_batch("ALTER TABLE favorite_colors ADD COLUMN position INTEGER NOT NULL DEFAULT 0")
                .map_err(|e| e.to_string())?;
            // Backfill: keep the previous display order (newest first) as explicit positions.
            let _ = self.conn.execute_batch(
                "UPDATE favorite_colors SET position = (
                     SELECT rn FROM (SELECT id, ROW_NUMBER() OVER (ORDER BY created_at DESC, id DESC) AS rn FROM favorite_colors) t
                     WHERE t.id = favorite_colors.id) WHERE position = 0;",
            );
        }
        // Guarantee a default palette exists.
        let palette_count: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM palettes", [], |r| r.get(0))
            .map_err(|e| e.to_string())?;
        if palette_count == 0 {
            let now = now_millis();
            self.conn
                .execute(
                    "INSERT INTO palettes(name, note, is_default, created_at, updated_at) VALUES('默认色板', '', 1, ?1, ?1)",
                    params![now],
                )
                .map_err(|e| e.to_string())?;
        }
        let default_count: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM palettes WHERE is_default = 1", [], |r| r.get(0))
            .map_err(|e| e.to_string())?;
        if default_count == 0 {
            self.conn
                .execute("UPDATE palettes SET is_default = 1 WHERE id = (SELECT MIN(id) FROM palettes)", [])
                .map_err(|e| e.to_string())?;
        }
        // Guarantee a default folder always exists.
        let has_any: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM favorite_folders", [], |r| r.get(0))
            .map_err(|e| e.to_string())?;
        if has_any == 0 {
            self.conn
                .execute(
                    "INSERT INTO favorite_folders(name, created_at) VALUES('默认收藏', ?1)",
                    params![now_millis()],
                )
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    fn has_column(&self, table: &str, column: &str) -> Result<bool, String> {
        let mut stmt = self.conn.prepare(&format!("PRAGMA table_info({table})")).map_err(|e| e.to_string())?;
        let mut rows = stmt.query([]).map_err(|e| e.to_string())?;
        while let Some(row) = rows.next().map_err(|e| e.to_string())? {
            let name: String = row.get(1).map_err(|e| e.to_string())?;
            if name == column {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub fn default_folder_id(&self) -> Result<i64, String> {
        self.conn
            .query_row("SELECT id FROM favorite_folders ORDER BY id ASC LIMIT 1", [], |r| r.get(0))
            .map_err(|e| e.to_string())
    }

    // ---------- history ----------

    pub fn add_history(&self, r: u8, g: u8, b: u8, a: u8, hex: &str, created_at: i64, limit: u32) -> Result<HistoryEntry, String> {
        self.add_history_full(r, g, b, a, hex, created_at, limit, "screen", "", "")
    }

    /// Adds a history entry with provenance (`source`, `source_image`, `name`).
    #[allow(clippy::too_many_arguments)]
    pub fn add_history_full(
        &self,
        r: u8,
        g: u8,
        b: u8,
        a: u8,
        hex: &str,
        created_at: i64,
        limit: u32,
        source: &str,
        source_image: &str,
        name: &str,
    ) -> Result<HistoryEntry, String> {
        self.conn
            .execute(
                "INSERT INTO history(r, g, b, a, hex, created_at, source, source_image, name) VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![r, g, b, a, hex, created_at, source, source_image, name],
            )
            .map_err(|e| e.to_string())?;
        let id = self.conn.last_insert_rowid();
        self.trim_history(limit)?;
        Ok(HistoryEntry {
            id,
            r,
            g,
            b,
            a,
            hex: hex.to_string(),
            created_at,
            favorite: false,
            source: source.to_string(),
            source_image: source_image.to_string(),
            name: name.to_string(),
        })
    }

    pub fn trim_history(&self, limit: u32) -> Result<(), String> {
        let limit = limit.clamp(10, 500) as i64;
        self.conn
            .execute(
                "DELETE FROM history WHERE id NOT IN (SELECT id FROM history ORDER BY created_at DESC, id DESC LIMIT ?1)",
                params![limit],
            )
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn list_history(&self, query: &str, only_favorite: bool, limit: u32, offset: u32) -> Result<(Vec<HistoryEntry>, i64), String> {
        let like = format!("%{}%", query);
        let fav_sql = "EXISTS(SELECT 1 FROM favorite_colors f WHERE f.hex = h.hex)";
        let where_sql = format!(
            "WHERE (?1 = '%%' OR h.hex LIKE ?1) AND (?2 = 0 OR {fav_sql})"
        );
        let total: i64 = self
            .conn
            .query_row(
                &format!("SELECT COUNT(*) FROM history h {where_sql}"),
                params![like, if only_favorite { 1 } else { 0 }],
                |r| r.get(0),
            )
            .map_err(|e| e.to_string())?;
        let sql = format!(
            "SELECT h.id, h.r, h.g, h.b, h.a, h.hex, h.created_at, {fav_sql} AS fav, h.source, h.source_image, h.name
             FROM history h {where_sql}
             ORDER BY h.created_at DESC, h.id DESC LIMIT ?3 OFFSET ?4"
        );
        let mut stmt = self.conn.prepare(&sql).map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(
                params![like, if only_favorite { 1 } else { 0 }, limit as i64, offset as i64],
                |r| {
                    Ok(HistoryEntry {
                        id: r.get(0)?,
                        r: r.get(1)?,
                        g: r.get(2)?,
                        b: r.get(3)?,
                        a: r.get(4)?,
                        hex: r.get(5)?,
                        created_at: r.get(6)?,
                        favorite: r.get::<_, i64>(7)? != 0,
                        source: r.get(8)?,
                        source_image: r.get(9)?,
                        name: r.get(10)?,
                    })
                },
            )
            .map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(|e| e.to_string())?);
        }
        Ok((out, total))
    }

    pub fn delete_history(&self, id: i64) -> Result<bool, String> {
        let n = self.conn.execute("DELETE FROM history WHERE id = ?1", params![id]).map_err(|e| e.to_string())?;
        Ok(n > 0)
    }

    pub fn clear_history(&self) -> Result<usize, String> {
        let n = self.conn.execute("DELETE FROM history", []).map_err(|e| e.to_string())?;
        Ok(n)
    }

    // ---------- favorites ----------

    /// Toggles `hex` in favorites. With `folder_id = None` it removes the hex
    /// from every folder, or adds it to the default folder.
    pub fn toggle_favorite(&self, hex: &str, r: u8, g: u8, b: u8, a: u8, folder_id: Option<i64>) -> Result<(bool, i64), String> {
        let exists: Option<i64> = match folder_id {
            Some(fid) => self
                .conn
                .query_row(
                    "SELECT id FROM favorite_colors WHERE folder_id = ?1 AND hex = ?2",
                    params![fid, hex],
                    |row| row.get(0),
                )
                .optional()
                .map_err(|e| e.to_string())?,
            None => self
                .conn
                .query_row("SELECT id FROM favorite_colors WHERE hex = ?1 LIMIT 1", params![hex], |row| row.get(0))
                .optional()
                .map_err(|e| e.to_string())?,
        };
        if exists.is_some() {
            match folder_id {
                Some(fid) => {
                    self.conn
                        .execute("DELETE FROM favorite_colors WHERE folder_id = ?1 AND hex = ?2", params![fid, hex])
                        .map_err(|e| e.to_string())?;
                }
                None => {
                    self.conn.execute("DELETE FROM favorite_colors WHERE hex = ?1", params![hex]).map_err(|e| e.to_string())?;
                }
            }
            return Ok((false, folder_id.unwrap_or_else(|| self.default_folder_id().unwrap_or(1))));
        }
        let fid = match folder_id {
            Some(fid) => fid,
            None => self.default_folder_id()?,
        };
        let folder_exists: Option<i64> = self
            .conn
            .query_row("SELECT id FROM favorite_folders WHERE id = ?1", params![fid], |row| row.get(0))
            .optional()
            .map_err(|e| e.to_string())?;
        if folder_exists.is_none() {
            return Err(format!("收藏夹不存在（id={fid}）"));
        }
        let next_pos: i64 = self
            .conn
            .query_row("SELECT COALESCE(MAX(position), 0) + 1 FROM favorite_colors", [], |r| r.get(0))
            .map_err(|e| e.to_string())?;
        self.conn
            .execute(
                "INSERT OR IGNORE INTO favorite_colors(folder_id, r, g, b, a, hex, created_at, position) VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![fid, r, g, b, a, hex, now_millis(), next_pos],
            )
            .map_err(|e| e.to_string())?;
        Ok((true, fid))
    }

    pub fn is_favorite(&self, hex: &str) -> Result<bool, String> {
        let n: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM favorite_colors WHERE hex = ?1", params![hex], |r| r.get(0))
            .map_err(|e| e.to_string())?;
        Ok(n > 0)
    }

    pub fn list_folders(&self) -> Result<Vec<Folder>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT f.id, f.name, f.created_at,
                        (SELECT COUNT(*) FROM favorite_colors c WHERE c.folder_id = f.id)
                 FROM favorite_folders f ORDER BY f.id ASC",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| {
                Ok(Folder { id: r.get(0)?, name: r.get(1)?, created_at: r.get(2)?, color_count: r.get(3)? })
            })
            .map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(|e| e.to_string())?);
        }
        Ok(out)
    }

    pub fn create_folder(&self, name: &str) -> Result<Folder, String> {
        let name = validate_folder_name(name)?;
        let dup: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM favorite_folders WHERE name = ?1", params![name], |r| r.get(0))
            .map_err(|e| e.to_string())?;
        if dup > 0 {
            return Err(format!("已存在名为“{name}”的收藏夹"));
        }
        let now = now_millis();
        self.conn
            .execute("INSERT INTO favorite_folders(name, created_at) VALUES(?1, ?2)", params![name, now])
            .map_err(|e| e.to_string())?;
        Ok(Folder { id: self.conn.last_insert_rowid(), name, color_count: 0, created_at: now })
    }

    pub fn rename_folder(&self, id: i64, name: &str) -> Result<Folder, String> {
        let name = validate_folder_name(name)?;
        let current: Option<(String, i64)> = self
            .conn
            .query_row("SELECT name, created_at FROM favorite_folders WHERE id = ?1", params![id], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .optional()
            .map_err(|e| e.to_string())?;
        let Some((_, created_at)) = current else {
            return Err("收藏夹不存在".into());
        };
        let dup: i64 = self
            .conn
            .query_row(
                "SELECT COUNT(*) FROM favorite_folders WHERE name = ?1 AND id <> ?2",
                params![name, id],
                |r| r.get(0),
            )
            .map_err(|e| e.to_string())?;
        if dup > 0 {
            return Err(format!("已存在名为“{name}”的收藏夹"));
        }
        self.conn
            .execute("UPDATE favorite_folders SET name = ?1 WHERE id = ?2", params![name, id])
            .map_err(|e| e.to_string())?;
        let color_count: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM favorite_colors WHERE folder_id = ?1", params![id], |r| r.get(0))
            .map_err(|e| e.to_string())?;
        Ok(Folder { id, name, color_count, created_at })
    }

    pub fn delete_folder(&self, id: i64) -> Result<(), String> {
        if id == self.default_folder_id()? {
            return Err("默认收藏夹不能删除，可以重命名或清空其中的颜色".into());
        }
        self.conn.execute("DELETE FROM favorite_folders WHERE id = ?1", params![id]).map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn list_favorite_colors(&self, folder_id: Option<i64>) -> Result<Vec<FavoriteColor>, String> {
        self.list_favorite_colors_filtered(folder_id, "", "", "")
    }

    /// Lists favorites with optional folder / text / category / tag filters.
    /// `tag` matches comma-separated tags.
    pub fn list_favorite_colors_filtered(
        &self,
        folder_id: Option<i64>,
        query: &str,
        category: &str,
        tag: &str,
    ) -> Result<Vec<FavoriteColor>, String> {
        let q = format!("%{}%", query.trim().to_uppercase());
        let cat = category.trim().to_string();
        let tag_l = format!("%{}%", tag.trim());
        let sql = "SELECT c.id, c.folder_id, f.name, c.hex, c.r, c.g, c.b, c.a, c.created_at, c.name, c.note, c.category, c.tags
                   FROM favorite_colors c JOIN favorite_folders f ON f.id = c.folder_id
                   WHERE (?1 IS NULL OR c.folder_id = ?1)
                     AND (?2 = '%%' OR UPPER(c.hex) LIKE ?2 OR UPPER(c.name) LIKE ?2 OR UPPER(c.note) LIKE ?2 OR UPPER(c.tags) LIKE ?2)
                     AND (?3 = '' OR c.category = ?3)
                     AND (?4 = '%%' OR c.tags LIKE ?4)
                   ORDER BY c.position ASC, c.created_at DESC, c.id DESC";
        let mut stmt = self.conn.prepare(sql).map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params![folder_id, q, cat, tag_l], |r| {
                Ok(FavoriteColor {
                    id: r.get(0)?,
                    folder_id: r.get(1)?,
                    folder_name: r.get(2)?,
                    hex: r.get(3)?,
                    r: r.get(4)?,
                    g: r.get(5)?,
                    b: r.get(6)?,
                    a: r.get(7)?,
                    created_at: r.get(8)?,
                    name: r.get(9)?,
                    note: r.get(10)?,
                    category: r.get(11)?,
                    tags: r.get(12)?,
                })
            })
            .map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(|e| e.to_string())?);
        }
        Ok(out)
    }

    pub fn add_favorite_color(&self, folder_id: i64, r: u8, g: u8, b: u8, a: u8, hex: &str) -> Result<FavoriteColor, String> {
        let folder_name: Option<String> = self
            .conn
            .query_row("SELECT name FROM favorite_folders WHERE id = ?1", params![folder_id], |row| row.get(0))
            .optional()
            .map_err(|e| e.to_string())?;
        let Some(folder_name) = folder_name else {
            return Err("收藏夹不存在".into());
        };
        let now = now_millis();
        let next_pos: i64 = self
            .conn
            .query_row("SELECT COALESCE(MAX(position), 0) + 1 FROM favorite_colors", [], |r| r.get(0))
            .map_err(|e| e.to_string())?;
        self.conn
            .execute(
                "INSERT OR IGNORE INTO favorite_colors(folder_id, r, g, b, a, hex, created_at, position) VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![folder_id, r, g, b, a, hex, now, next_pos],
            )
            .map_err(|e| e.to_string())?;
        let (id, created_at): (i64, i64) = self
            .conn
            .query_row(
                "SELECT id, created_at FROM favorite_colors WHERE folder_id = ?1 AND hex = ?2",
                params![folder_id, hex],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .map_err(|e| e.to_string())?;
        Ok(FavoriteColor {
            id,
            folder_id,
            folder_name,
            hex: hex.to_string(),
            r,
            g,
            b,
            a,
            created_at,
            name: String::new(),
            note: String::new(),
            category: String::new(),
            tags: String::new(),
        })
    }

    pub fn remove_favorite_color(&self, id: i64) -> Result<bool, String> {
        let n = self
            .conn
            .execute("DELETE FROM favorite_colors WHERE id = ?1", params![id])
            .map_err(|e| e.to_string())?;
        Ok(n > 0)
    }

    /// Applies a manual display order to favorites. Ids not listed keep their
    /// relative order after the listed ones.
    pub fn favorites_reorder(&self, ids: &[i64]) -> Result<Vec<FavoriteColor>, String> {
        let all = self.list_favorite_colors(None)?;
        let mut ordered: Vec<i64> = ids.iter().copied().filter(|id| all.iter().any(|c| c.id == *id)).collect();
        ordered.dedup();
        for c in &all {
            if !ordered.contains(&c.id) {
                ordered.push(c.id);
            }
        }
        let tx = self.conn.unchecked_transaction().map_err(|e| e.to_string())?;
        for (pos, id) in ordered.iter().enumerate() {
            tx.execute("UPDATE favorite_colors SET position = ?1 WHERE id = ?2", params![(pos + 1) as i64, id])
                .map_err(|e| e.to_string())?;
        }
        tx.commit().map_err(|e| e.to_string())?;
        self.list_favorite_colors(None)
    }

    // ---------- stats / backup ----------

    pub fn stats(&self) -> Result<Stats, String> {
        let history_count: i64 = self.conn.query_row("SELECT COUNT(*) FROM history", [], |r| r.get(0)).map_err(|e| e.to_string())?;
        let favorite_count: i64 =
            self.conn.query_row("SELECT COUNT(*) FROM favorite_colors", [], |r| r.get(0)).map_err(|e| e.to_string())?;
        let folder_count: i64 =
            self.conn.query_row("SELECT COUNT(*) FROM favorite_folders", [], |r| r.get(0)).map_err(|e| e.to_string())?;
        let latest_hex: Option<String> = self
            .conn
            .query_row("SELECT hex FROM history ORDER BY created_at DESC, id DESC LIMIT 1", [], |r| r.get(0))
            .optional()
            .map_err(|e| e.to_string())?;
        let palette_count: i64 = self.conn.query_row("SELECT COUNT(*) FROM palettes", [], |r| r.get(0)).map_err(|e| e.to_string())?;
        let palette_color_count: i64 =
            self.conn.query_row("SELECT COUNT(*) FROM palette_items", [], |r| r.get(0)).map_err(|e| e.to_string())?;
        Ok(Stats { history_count, favorite_count, folder_count, latest_hex, palette_count, palette_color_count })
    }

    pub fn export_data(&self, scope: &str) -> Result<BackupFile, String> {
        let include_history = scope == "all" || scope == "history";
        let include_fav = scope == "all" || scope == "favorites";
        let mut backup = BackupFile {
            app: BACKUP_APP.into(),
            version: BACKUP_VERSION,
            exported_at: now_millis(),
            history: Vec::new(),
            favorites: None,
        };
        if include_history {
            let mut stmt = self
                .conn
                .prepare("SELECT hex, created_at FROM history ORDER BY created_at ASC, id ASC")
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map([], |r| Ok(BackupHistory { hex: r.get(0)?, created_at: r.get(1)? }))
                .map_err(|e| e.to_string())?;
            for row in rows {
                backup.history.push(row.map_err(|e| e.to_string())?);
            }
        }
        if include_fav {
            let folders = self.list_folders()?;
            let mut fav = BackupFavorites::default();
            for f in folders {
                let colors = self.list_favorite_colors(Some(f.id))?;
                fav.folders.push(BackupFolder {
                    name: f.name,
                    colors: colors.into_iter().map(|c| BackupColor { hex: c.hex, created_at: c.created_at }).collect(),
                });
            }
            backup.favorites = Some(fav);
        }
        Ok(backup)
    }

    /// Imports a backup. `hex_parser` converts `#RRGGBB[AA]` into RGBA bytes.
    /// `replace = true` clears existing history/favorites first.
    pub fn import_data(
        &self,
        backup: &BackupFile,
        replace: bool,
        limit: u32,
        hex_parser: impl Fn(&str) -> Option<(u8, u8, u8, u8)>,
    ) -> Result<ImportResult, String> {
        let mut result = ImportResult::default();
        if replace {
            self.clear_history()?;
            let default_id = self.default_folder_id()?;
            self.conn
                .execute("DELETE FROM favorite_folders WHERE id <> ?1", params![default_id])
                .map_err(|e| e.to_string())?;
            self.conn
                .execute("DELETE FROM favorite_colors WHERE folder_id = ?1", params![default_id])
                .map_err(|e| e.to_string())?;
        }

        // history
        for h in &backup.history {
            let Some((r, g, b, a)) = hex_parser(&h.hex) else { continue };
            let hex = format!("#{:02X}{:02X}{:02X}", r, g, b);
            let created_at = if h.created_at > 0 { h.created_at } else { now_millis() };
            if !replace {
                let dup: i64 = self
                    .conn
                    .query_row(
                        "SELECT COUNT(*) FROM history WHERE hex = ?1 AND created_at = ?2",
                        params![hex, created_at],
                        |row| row.get(0),
                    )
                    .map_err(|e| e.to_string())?;
                if dup > 0 {
                    continue;
                }
            }
            self.conn
                .execute(
                    "INSERT INTO history(r, g, b, a, hex, created_at) VALUES(?1, ?2, ?3, ?4, ?5, ?6)",
                    params![r, g, b, a, hex, created_at],
                )
                .map_err(|e| e.to_string())?;
            result.imported_history += 1;
        }
        self.trim_history(limit)?;

        // favorites
        if let Some(fav) = &backup.favorites {
            for folder in &fav.folders {
                let name = folder.name.trim();
                let name = if name.is_empty() { "导入收藏" } else { name };
                let existing: Option<i64> = self
                    .conn
                    .query_row("SELECT id FROM favorite_folders WHERE name = ?1", params![name], |row| row.get(0))
                    .optional()
                    .map_err(|e| e.to_string())?;
                let fid = match existing {
                    Some(id) => id,
                    None => {
                        let now = now_millis();
                        self.conn
                            .execute("INSERT INTO favorite_folders(name, created_at) VALUES(?1, ?2)", params![name, now])
                            .map_err(|e| e.to_string())?;
                        result.created_folders += 1;
                        self.conn.last_insert_rowid()
                    }
                };
                for c in &folder.colors {
                    let Some((r, g, b, a)) = hex_parser(&c.hex) else { continue };
                    let hex = format!("#{:02X}{:02X}{:02X}", r, g, b);
                    let created_at = if c.created_at > 0 { c.created_at } else { now_millis() };
                    let n = self
                        .conn
                        .execute(
                            "INSERT OR IGNORE INTO favorite_colors(folder_id, r, g, b, a, hex, created_at) VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                            params![fid, r, g, b, a, hex, created_at],
                        )
                        .map_err(|e| e.to_string())?;
                    result.imported_colors += n;
                }
            }
        }

        let stats = self.stats()?;
        result.history_count = stats.history_count;
        result.favorite_count = stats.favorite_count;
        Ok(result)
    }
}

fn validate_folder_name(name: &str) -> Result<String, String> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err("收藏夹名称不能为空".into());
    }
    if trimmed.chars().count() > 24 {
        return Err("收藏夹名称不能超过 24 个字符".into());
    }
    Ok(trimmed.to_string())
}