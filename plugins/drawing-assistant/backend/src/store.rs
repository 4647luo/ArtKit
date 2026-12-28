//! SQLite storage of the Drawing Assistant plugin:
//! boards + board items (multi-image reference board mode), floating image
//! windows (single-image float mode) and assistant settings (guide overlay).

use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;

pub fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Board {
    pub id: String,
    pub name: String,
    pub grid_mode: String,
    pub grid_size: i64,
    pub guides: bool,
    pub bg_opacity: f64,
    pub canvas_w: i64,
    pub canvas_h: i64,
    pub created_at: i64,
    pub updated_at: i64,
    pub item_count: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BoardItem {
    pub id: String,
    pub board_id: String,
    pub title: String,
    pub author: String,
    pub page_url: String,
    pub asset_path: String,
    pub width: u32,
    pub height: u32,
    pub x: f64,
    pub y: f64,
    pub scale: f64,
    pub rotation: f64,
    pub flip_h: bool,
    pub flip_v: bool,
    pub opacity: f64,
    pub z: i64,
    pub created_at: i64,
    /// Data URL filled by the plugin layer.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data_url: Option<String>,
}

/// A single-image floating reference window (`float` view).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FloatItem {
    pub id: String,
    pub title: String,
    pub author: String,
    pub page_url: String,
    pub asset_path: String,
    pub width: u32,
    pub height: u32,
    pub opacity: f64,
    pub scale: f64,
    pub rotation: f64,
    pub flip_h: bool,
    pub flip_v: bool,
    pub locked: bool,
    pub always_on_top: bool,
    pub click_through: bool,
    /// Saved window bounds (logical px) — restored on reopen.
    pub win_x: Option<f64>,
    pub win_y: Option<f64>,
    pub win_w: Option<f64>,
    pub win_h: Option<f64>,
    pub created_at: i64,
    pub updated_at: i64,
    pub closed_at: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data_url: Option<String>,
}

pub struct Store {
    conn: Connection,
}

const BOARD_COLS: &str = "b.id, b.name, b.grid_mode, b.grid_size, b.guides, b.bg_opacity, b.canvas_w, b.canvas_h, b.created_at, b.updated_at, (SELECT COUNT(*) FROM items i WHERE i.board_id = b.id) AS item_count";
const FLOAT_COLS: &str = "id, title, author, page_url, asset_path, width, height, opacity, scale, rotation, flip_h, flip_v, locked, always_on_top, click_through, win_x, win_y, win_w, win_h, created_at, updated_at, closed_at";

impl Store {
    pub fn open(path: &Path) -> Result<Self, String> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("无法创建数据目录：{e}"))?;
        }
        let conn = Connection::open(path).map_err(|e| format!("无法打开数据库：{e}"))?;
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             CREATE TABLE IF NOT EXISTS boards (
               id TEXT PRIMARY KEY, name TEXT NOT NULL, grid_mode TEXT NOT NULL DEFAULT 'none', grid_size INTEGER NOT NULL DEFAULT 8,
               guides INTEGER NOT NULL DEFAULT 1, bg_opacity REAL NOT NULL DEFAULT 0.55, canvas_w INTEGER NOT NULL DEFAULT 0, canvas_h INTEGER NOT NULL DEFAULT 0,
               created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL
             );
             CREATE TABLE IF NOT EXISTS items (
               id TEXT PRIMARY KEY, board_id TEXT NOT NULL, title TEXT NOT NULL DEFAULT '', author TEXT NOT NULL DEFAULT '', page_url TEXT NOT NULL DEFAULT '',
               asset_path TEXT NOT NULL, width INTEGER NOT NULL DEFAULT 0, height INTEGER NOT NULL DEFAULT 0,
               x REAL NOT NULL DEFAULT 0, y REAL NOT NULL DEFAULT 0, scale REAL NOT NULL DEFAULT 1, rotation REAL NOT NULL DEFAULT 0,
               flip_h INTEGER NOT NULL DEFAULT 0, flip_v INTEGER NOT NULL DEFAULT 0, opacity REAL NOT NULL DEFAULT 1, z INTEGER NOT NULL DEFAULT 0,
               created_at INTEGER NOT NULL
             );
             CREATE INDEX IF NOT EXISTS idx_items_board ON items(board_id);
             CREATE TABLE IF NOT EXISTS floats (
               id TEXT PRIMARY KEY, title TEXT NOT NULL DEFAULT '', author TEXT NOT NULL DEFAULT '', page_url TEXT NOT NULL DEFAULT '',
               asset_path TEXT NOT NULL, width INTEGER NOT NULL DEFAULT 0, height INTEGER NOT NULL DEFAULT 0,
               opacity REAL NOT NULL DEFAULT 1, scale REAL NOT NULL DEFAULT 1, rotation REAL NOT NULL DEFAULT 0,
               flip_h INTEGER NOT NULL DEFAULT 0, flip_v INTEGER NOT NULL DEFAULT 0,
               locked INTEGER NOT NULL DEFAULT 0, always_on_top INTEGER NOT NULL DEFAULT 1, click_through INTEGER NOT NULL DEFAULT 0,
               win_x REAL, win_y REAL, win_w REAL, win_h REAL,
               created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL, closed_at INTEGER
             );
             CREATE INDEX IF NOT EXISTS idx_floats_asset ON floats(asset_path);
             CREATE TABLE IF NOT EXISTS assistant_settings (
               key TEXT PRIMARY KEY, value TEXT NOT NULL, updated_at INTEGER NOT NULL
             );",
        )
        .map_err(|e| format!("初始化数据库失败：{e}"))?;
        Ok(Self { conn })
    }

    fn map_board(row: &rusqlite::Row<'_>) -> rusqlite::Result<Board> {
        Ok(Board {
            id: row.get(0)?,
            name: row.get(1)?,
            grid_mode: row.get(2)?,
            grid_size: row.get(3)?,
            guides: row.get::<_, i64>(4)? != 0,
            bg_opacity: row.get(5)?,
            canvas_w: row.get(6)?,
            canvas_h: row.get(7)?,
            created_at: row.get(8)?,
            updated_at: row.get(9)?,
            item_count: row.get(10)?,
        })
    }

    fn map_item(row: &rusqlite::Row<'_>) -> rusqlite::Result<BoardItem> {
        Ok(BoardItem {
            id: row.get(0)?,
            board_id: row.get(1)?,
            title: row.get(2)?,
            author: row.get(3)?,
            page_url: row.get(4)?,
            asset_path: row.get(5)?,
            width: row.get::<_, i64>(6)? as u32,
            height: row.get::<_, i64>(7)? as u32,
            x: row.get(8)?,
            y: row.get(9)?,
            scale: row.get(10)?,
            rotation: row.get(11)?,
            flip_h: row.get::<_, i64>(12)? != 0,
            flip_v: row.get::<_, i64>(13)? != 0,
            opacity: row.get(14)?,
            z: row.get(15)?,
            created_at: row.get(16)?,
            data_url: None,
        })
    }

    fn map_float(row: &rusqlite::Row<'_>) -> rusqlite::Result<FloatItem> {
        Ok(FloatItem {
            id: row.get(0)?,
            title: row.get(1)?,
            author: row.get(2)?,
            page_url: row.get(3)?,
            asset_path: row.get(4)?,
            width: row.get::<_, i64>(5)? as u32,
            height: row.get::<_, i64>(6)? as u32,
            opacity: row.get(7)?,
            scale: row.get(8)?,
            rotation: row.get(9)?,
            flip_h: row.get::<_, i64>(10)? != 0,
            flip_v: row.get::<_, i64>(11)? != 0,
            locked: row.get::<_, i64>(12)? != 0,
            always_on_top: row.get::<_, i64>(13)? != 0,
            click_through: row.get::<_, i64>(14)? != 0,
            win_x: row.get(15)?,
            win_y: row.get(16)?,
            win_w: row.get(17)?,
            win_h: row.get(18)?,
            created_at: row.get(19)?,
            updated_at: row.get(20)?,
            closed_at: row.get(21)?,
            data_url: None,
        })
    }

    // ---- boards ----

    pub fn list_boards(&self) -> Result<Vec<Board>, String> {
        let sql = format!("SELECT {BOARD_COLS} FROM boards b ORDER BY b.updated_at DESC");
        let mut stmt = self.conn.prepare(&sql).map_err(|e| e.to_string())?;
        let rows = stmt.query_map([], Self::map_board).map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(|e| e.to_string())?);
        }
        Ok(out)
    }

    pub fn get_board(&self, id: &str) -> Result<Option<Board>, String> {
        let sql = format!("SELECT {BOARD_COLS} FROM boards b WHERE b.id = ?1");
        let mut stmt = self.conn.prepare(&sql).map_err(|e| e.to_string())?;
        let mut rows = stmt.query_map(params![id], Self::map_board).map_err(|e| e.to_string())?;
        match rows.next() {
            Some(Ok(b)) => Ok(Some(b)),
            Some(Err(e)) => Err(e.to_string()),
            None => Ok(None),
        }
    }

    pub fn create_board(&self, id: &str, name: &str) -> Result<Board, String> {
        let now = now_ms();
        self.conn
            .execute(
                "INSERT INTO boards (id, name, grid_mode, grid_size, guides, bg_opacity, canvas_w, canvas_h, created_at, updated_at)
                 VALUES (?1, ?2, 'thirds', 8, 1, 0.55, 0, 0, ?3, ?3)",
                params![id, name, now],
            )
            .map_err(|e| format!("创建画板失败：{e}"))?;
        self.get_board(id).map_err(|e| e.to_string())?.ok_or_else(|| "创建画板后读取失败".into())
    }

    pub fn touch_board(&self, id: &str) -> Result<(), String> {
        self.conn.execute("UPDATE boards SET updated_at = ?2 WHERE id = ?1", params![id, now_ms()]).map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn update_board(&self, id: &str, name: Option<&str>, grid_mode: Option<&str>, grid_size: Option<i64>, guides: Option<bool>, bg_opacity: Option<f64>, canvas_w: Option<i64>, canvas_h: Option<i64>) -> Result<Board, String> {
        let Some(cur) = self.get_board(id)? else { return Err("画板不存在".into()) };
        let next_name = name.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).unwrap_or(cur.name);
        self.conn
            .execute(
                "UPDATE boards SET name=?2, grid_mode=?3, grid_size=?4, guides=?5, bg_opacity=?6, canvas_w=?7, canvas_h=?8, updated_at=?9 WHERE id=?1",
                params![
                    id,
                    next_name,
                    grid_mode.unwrap_or(&cur.grid_mode),
                    grid_size.unwrap_or(cur.grid_size).clamp(2, 32),
                    if guides.unwrap_or(cur.guides) { 1 } else { 0 },
                    bg_opacity.unwrap_or(cur.bg_opacity).clamp(0.0, 1.0),
                    canvas_w.unwrap_or(cur.canvas_w),
                    canvas_h.unwrap_or(cur.canvas_h),
                    now_ms()
                ],
            )
            .map_err(|e| format!("保存画板设置失败：{e}"))?;
        self.get_board(id)?.ok_or_else(|| "画板不存在".into())
    }

    pub fn delete_board(&self, id: &str) -> Result<Vec<BoardItem>, String> {
        let items = self.list_items(id)?;
        self.conn.execute("DELETE FROM items WHERE board_id = ?1", params![id]).map_err(|e| e.to_string())?;
        self.conn.execute("DELETE FROM boards WHERE id = ?1", params![id]).map_err(|e| e.to_string())?;
        Ok(items)
    }

    // ---- board items ----

    pub fn list_items(&self, board_id: &str) -> Result<Vec<BoardItem>, String> {
        let mut stmt = self
            .conn
            .prepare("SELECT id, board_id, title, author, page_url, asset_path, width, height, x, y, scale, rotation, flip_h, flip_v, opacity, z, created_at FROM items WHERE board_id = ?1 ORDER BY z ASC, created_at ASC")
            .map_err(|e| e.to_string())?;
        let rows = stmt.query_map(params![board_id], Self::map_item).map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(|e| e.to_string())?);
        }
        Ok(out)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn insert_item(&self, item: &BoardItem) -> Result<(), String> {
        self.conn
            .execute(
                "INSERT INTO items (id, board_id, title, author, page_url, asset_path, width, height, x, y, scale, rotation, flip_h, flip_v, opacity, z, created_at)
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17)",
                params![
                    item.id, item.board_id, item.title, item.author, item.page_url, item.asset_path, item.width as i64, item.height as i64,
                    item.x, item.y, item.scale, item.rotation, item.flip_h as i64, item.flip_v as i64, item.opacity, item.z, item.created_at
                ],
            )
            .map_err(|e| format!("添加参考图失败：{e}"))?;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn update_item(&self, board_id: &str, item_id: &str, x: Option<f64>, y: Option<f64>, scale: Option<f64>, rotation: Option<f64>, flip_h: Option<bool>, flip_v: Option<bool>, opacity: Option<f64>, z: Option<i64>) -> Result<Option<BoardItem>, String> {
        let Some(cur) = self.list_items(board_id)?.into_iter().find(|i| i.id == item_id) else { return Ok(None) };
        self.conn
            .execute(
                "UPDATE items SET x=?3, y=?4, scale=?5, rotation=?6, flip_h=?7, flip_v=?8, opacity=?9, z=?10 WHERE id=?1 AND board_id=?2",
                params![
                    item_id, board_id,
                    x.unwrap_or(cur.x), y.unwrap_or(cur.y),
                    scale.unwrap_or(cur.scale).clamp(0.1, 8.0),
                    rotation.unwrap_or(cur.rotation),
                    if flip_h.unwrap_or(cur.flip_h) { 1 } else { 0 },
                    if flip_v.unwrap_or(cur.flip_v) { 1 } else { 0 },
                    opacity.unwrap_or(cur.opacity).clamp(0.1, 1.0),
                    z.unwrap_or(cur.z)
                ],
            )
            .map_err(|e| format!("保存布局失败：{e}"))?;
        self.touch_board(board_id)?;
        Ok(self.list_items(board_id)?.into_iter().find(|i| i.id == item_id))
    }

    pub fn remove_item(&self, board_id: &str, item_id: &str) -> Result<Option<BoardItem>, String> {
        let cur = self.list_items(board_id)?.into_iter().find(|i| i.id == item_id);
        self.conn.execute("DELETE FROM items WHERE id = ?1 AND board_id = ?2", params![item_id, board_id]).map_err(|e| e.to_string())?;
        self.touch_board(board_id)?;
        Ok(cur)
    }

    // ---- floating images ----

    pub fn list_floats(&self, include_closed: bool, limit: u32) -> Result<Vec<FloatItem>, String> {
        let sql = if include_closed {
            format!("SELECT {FLOAT_COLS} FROM floats ORDER BY COALESCE(closed_at, updated_at) DESC LIMIT ?1")
        } else {
            format!("SELECT {FLOAT_COLS} FROM floats WHERE closed_at IS NULL ORDER BY created_at ASC LIMIT ?1")
        };
        let mut stmt = self.conn.prepare(&sql).map_err(|e| e.to_string())?;
        let rows = stmt.query_map(params![limit.clamp(1, 500) as i64], Self::map_float).map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(|e| e.to_string())?);
        }
        Ok(out)
    }

    pub fn get_float(&self, id: &str) -> Result<Option<FloatItem>, String> {
        let sql = format!("SELECT {FLOAT_COLS} FROM floats WHERE id = ?1");
        let mut stmt = self.conn.prepare(&sql).map_err(|e| e.to_string())?;
        let mut rows = stmt.query_map(params![id], Self::map_float).map_err(|e| e.to_string())?;
        match rows.next() {
            Some(Ok(f)) => Ok(Some(f)),
            Some(Err(e)) => Err(e.to_string()),
            None => Ok(None),
        }
    }

    /// Finds an existing (open) float that already shows the same stored asset.
    pub fn find_open_float_by_asset(&self, asset_path: &str) -> Result<Option<FloatItem>, String> {
        let sql = format!("SELECT {FLOAT_COLS} FROM floats WHERE asset_path = ?1 AND closed_at IS NULL ORDER BY created_at DESC LIMIT 1");
        let mut stmt = self.conn.prepare(&sql).map_err(|e| e.to_string())?;
        let mut rows = stmt.query_map(params![asset_path], Self::map_float).map_err(|e| e.to_string())?;
        match rows.next() {
            Some(Ok(f)) => Ok(Some(f)),
            Some(Err(e)) => Err(e.to_string()),
            None => Ok(None),
        }
    }

    pub fn insert_float(&self, f: &FloatItem) -> Result<(), String> {
        let now = now_ms();
        self.conn
            .execute(
                "INSERT INTO floats (id, title, author, page_url, asset_path, width, height, opacity, scale, rotation, flip_h, flip_v, locked, always_on_top, click_through, win_x, win_y, win_w, win_h, created_at, updated_at, closed_at)
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,?20,NULL)",
                params![
                    f.id, f.title, f.author, f.page_url, f.asset_path, f.width as i64, f.height as i64,
                    f.opacity, f.scale, f.rotation, f.flip_h as i64, f.flip_v as i64,
                    f.locked as i64, f.always_on_top as i64, f.click_through as i64,
                    f.win_x, f.win_y, f.win_w, f.win_h, now
                ],
            )
            .map_err(|e| format!("保存悬浮记录失败：{e}"))?;
        Ok(())
    }

    pub fn touch_float(&self, id: &str) -> Result<(), String> {
        self.conn.execute("UPDATE floats SET updated_at = ?2 WHERE id = ?1", params![id, now_ms()]).map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Applies a partial update to a float; returns the updated row.
    pub fn update_float(&self, id: &str, patch: &FloatPatch) -> Result<Option<FloatItem>, String> {
        let Some(cur) = self.get_float(id)? else { return Ok(None) };
        let win_x = patch.win_x.or(cur.win_x);
        let win_y = patch.win_y.or(cur.win_y);
        let win_w = patch.win_w.or(cur.win_w).map(|v| v.clamp(120.0, 8000.0));
        let win_h = patch.win_h.or(cur.win_h).map(|v| v.clamp(90.0, 8000.0));
        self.conn
            .execute(
                "UPDATE floats SET title=?2, opacity=?3, scale=?4, rotation=?5, flip_h=?6, flip_v=?7, locked=?8, always_on_top=?9, click_through=?10,
                 win_x=?11, win_y=?12, win_w=?13, win_h=?14, updated_at=?15 WHERE id=?1",
                params![
                    id,
                    patch.title.clone().unwrap_or(cur.title),
                    patch.opacity.unwrap_or(cur.opacity).clamp(0.05, 1.0),
                    patch.scale.unwrap_or(cur.scale).clamp(0.1, 8.0),
                    patch.rotation.unwrap_or(cur.rotation),
                    if patch.flip_h.unwrap_or(cur.flip_h) { 1 } else { 0 },
                    if patch.flip_v.unwrap_or(cur.flip_v) { 1 } else { 0 },
                    if patch.locked.unwrap_or(cur.locked) { 1 } else { 0 },
                    if patch.always_on_top.unwrap_or(cur.always_on_top) { 1 } else { 0 },
                    if patch.click_through.unwrap_or(cur.click_through) { 1 } else { 0 },
                    win_x, win_y, win_w, win_h,
                    now_ms()
                ],
            )
            .map_err(|e| format!("保存悬浮状态失败：{e}"))?;
        self.get_float(id)
    }

    pub fn close_float(&self, id: &str) -> Result<Option<FloatItem>, String> {
        let now = now_ms();
        self.conn
            .execute("UPDATE floats SET closed_at = ?2, updated_at = ?2, click_through = 0 WHERE id = ?1 AND closed_at IS NULL", params![id, now])
            .map_err(|e| e.to_string())?;
        self.get_float(id)
    }

    pub fn reopen_float(&self, id: &str) -> Result<Option<FloatItem>, String> {
        self.conn
            .execute("UPDATE floats SET closed_at = NULL, updated_at = ?2 WHERE id = ?1", params![id, now_ms()])
            .map_err(|e| e.to_string())?;
        self.get_float(id)
    }

    pub fn delete_float(&self, id: &str) -> Result<Option<FloatItem>, String> {
        let cur = self.get_float(id)?;
        self.conn.execute("DELETE FROM floats WHERE id = ?1", params![id]).map_err(|e| e.to_string())?;
        Ok(cur)
    }

    /// Whether any board item or float still references the given asset path.
    pub fn asset_in_use(&self, asset_path: &str) -> bool {
        let n: i64 = self
            .conn
            .query_row(
                "SELECT (SELECT COUNT(*) FROM items WHERE asset_path = ?1) + (SELECT COUNT(*) FROM floats WHERE asset_path = ?1)",
                params![asset_path],
                |r| r.get(0),
            )
            .unwrap_or(0);
        n > 0
    }

    // ---- assistant settings (kv) ----

    pub fn get_setting(&self, key: &str) -> Result<Option<String>, String> {
        self.conn
            .query_row("SELECT value FROM assistant_settings WHERE key = ?1", params![key], |r| r.get(0))
            .optional()
            .map_err(|e| e.to_string())
    }

    pub fn set_setting(&self, key: &str, value: &str) -> Result<(), String> {
        self.conn
            .execute(
                "INSERT INTO assistant_settings (key, value, updated_at) VALUES (?1, ?2, ?3)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at",
                params![key, value, now_ms()],
            )
            .map_err(|e| format!("保存设置失败：{e}"))?;
        Ok(())
    }

    pub fn count(&self, sql: &str) -> i64 {
        self.conn.query_row(sql, [], |r| r.get(0)).unwrap_or(0)
    }

    pub fn last_board_id(&self) -> Option<String> {
        self.conn.query_row("SELECT id FROM boards ORDER BY updated_at DESC LIMIT 1", [], |r| r.get(0)).ok()
    }
}

/// Partial patch for a float item (all fields optional).
#[derive(Debug, Default, Clone)]
pub struct FloatPatch {
    pub title: Option<String>,
    pub opacity: Option<f64>,
    pub scale: Option<f64>,
    pub rotation: Option<f64>,
    pub flip_h: Option<bool>,
    pub flip_v: Option<bool>,
    pub locked: Option<bool>,
    pub always_on_top: Option<bool>,
    pub click_through: Option<bool>,
    pub win_x: Option<f64>,
    pub win_y: Option<f64>,
    pub win_w: Option<f64>,
    pub win_h: Option<f64>,
}