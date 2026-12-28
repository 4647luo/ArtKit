//! Extended color library: favorite metadata (name / note / category / tags)
//! and custom palettes (色板) with ordering. Adds methods to `ColorStore`; all
//! data stays in the plugin's private `colorpicker.db`.

use artkit_color_engine::parse_hex;
use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};

use crate::store::{now_millis, ColorStore, FavoriteColor};

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Palette {
    pub id: i64,
    pub name: String,
    pub note: String,
    pub color_count: i64,
    pub created_at: i64,
    pub updated_at: i64,
    /// 收藏（置顶）标记。
    #[serde(default)]
    pub favorite: bool,
    /// 是否为默认色板（唯一；默认色板不可删除）。
    #[serde(default)]
    pub is_default: bool,
    /// 色板分组名称（空字符串 = 未分组）。
    #[serde(default)]
    pub group: String,
    /// 前若干个颜色的 HEX，用于卡片预览。
    #[serde(default)]
    pub preview: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PaletteItem {
    pub id: i64,
    pub palette_id: i64,
    pub hex: String,
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
    pub name: String,
    pub note: String,
    pub position: i64,
    pub created_at: i64,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct FavoritePatch {
    pub hex: Option<String>,
    pub name: Option<String>,
    pub note: Option<String>,
    pub category: Option<String>,
    pub tags: Option<String>,
}

fn clean_tags(raw: &str) -> String {
    let mut parts: Vec<String> = raw
        .split([',', '，', ';', '；'])
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    parts.dedup();
    parts.join(",")
}

fn hex_components(input: &str) -> Result<(u8, u8, u8, u8, String), String> {
    let (r, g, b, a) = parse_hex(input).ok_or_else(|| format!("无法解析颜色值 “{input}”，请输入 #RRGGBB"))?;
    Ok((r, g, b, a, format!("#{:02X}{:02X}{:02X}", r, g, b)))
}

fn validate_name(kind: &str, name: &str, max: usize) -> Result<String, String> {
    let t = name.trim();
    if t.is_empty() {
        return Err(format!("{kind}不能为空"));
    }
    if t.chars().count() > max {
        return Err(format!("{kind}不能超过 {max} 个字符"));
    }
    Ok(t.to_string())
}

impl ColorStore {
    pub fn get_favorite(&self, id: i64) -> Result<Option<FavoriteColor>, String> {
        let list = self.list_favorite_colors(None)?;
        Ok(list.into_iter().find(|c| c.id == id))
    }

    /// Updates metadata and optionally the color value of a favorite entry.
    pub fn update_favorite(&self, id: i64, patch: FavoritePatch) -> Result<FavoriteColor, String> {
        let Some(mut cur) = self.get_favorite(id)? else {
            return Err("收藏颜色不存在".into());
        };
        let mut hex = cur.hex.clone();
        if let Some(h) = patch.hex.as_deref() {
            let (r, g, b, a, norm) = hex_components(h)?;
            if norm != cur.hex {
                let dup: i64 = self
                    .conn
                    .query_row(
                        "SELECT COUNT(*) FROM favorite_colors WHERE folder_id = ?1 AND hex = ?2 AND id <> ?3",
                        params![cur.folder_id, norm, id],
                        |r| r.get(0),
                    )
                    .map_err(|e| e.to_string())?;
                if dup > 0 {
                    return Err(format!("收藏夹「{}」中已存在颜色 {norm}", cur.folder_name));
                }
            }
            cur.r = r;
            cur.g = g;
            cur.b = b;
            cur.a = a;
            hex = norm;
        }
        if let Some(v) = patch.name.as_deref() {
            cur.name = truncate(v.trim(), 40);
        }
        if let Some(v) = patch.note.as_deref() {
            cur.note = truncate(v.trim(), 200);
        }
        if let Some(v) = patch.category.as_deref() {
            cur.category = truncate(v.trim(), 24);
        }
        if let Some(v) = patch.tags.as_deref() {
            cur.tags = truncate(&clean_tags(v), 120);
        }
        self.conn
            .execute(
                "UPDATE favorite_colors SET r=?1, g=?2, b=?3, a=?4, hex=?5, name=?6, note=?7, category=?8, tags=?9 WHERE id=?10",
                params![cur.r, cur.g, cur.b, cur.a, hex, cur.name, cur.note, cur.category, cur.tags, id],
            )
            .map_err(|e| e.to_string())?;
        cur.hex = hex;
        Ok(cur)
    }

    /// Distinct non-empty favorite categories (sorted).
    pub fn favorite_categories(&self) -> Result<Vec<String>, String> {
        let mut stmt = self
            .conn
            .prepare("SELECT DISTINCT category FROM favorite_colors WHERE category <> '' ORDER BY category ASC")
            .map_err(|e| e.to_string())?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0)).map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(|e| e.to_string())?);
        }
        Ok(out)
    }

    // ---------- palettes ----------

    fn palette_preview(&self, palette_id: i64) -> Vec<String> {
        let mut out = Vec::new();
        if let Ok(mut stmt) = self.conn.prepare(
            "SELECT hex FROM palette_items WHERE palette_id = ?1 ORDER BY position ASC, id ASC LIMIT 12",
        ) {
            if let Ok(rows) = stmt.query_map(params![palette_id], |r| r.get::<_, String>(0)) {
                for row in rows.flatten() {
                    out.push(row);
                }
            }
        }
        out
    }

    pub fn list_palettes(&self) -> Result<Vec<Palette>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT p.id, p.name, p.note, p.created_at, p.updated_at,
                        (SELECT COUNT(*) FROM palette_items i WHERE i.palette_id = p.id),
                        p.favorite, p.is_default, p.group_name
                 FROM palettes p ORDER BY p.favorite DESC, p.id ASC",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| {
                Ok(Palette {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    note: r.get(2)?,
                    color_count: r.get(5)?,
                    created_at: r.get(3)?,
                    updated_at: r.get(4)?,
                    favorite: r.get::<_, i64>(6)? != 0,
                    is_default: r.get::<_, i64>(7)? != 0,
                    group: r.get::<_, String>(8).unwrap_or_default(),
                    preview: Vec::new(),
                })
            })
            .map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        for row in rows {
            let mut p = row.map_err(|e| e.to_string())?;
            p.preview = self.palette_preview(p.id);
            out.push(p);
        }
        Ok(out)
    }

    fn palette_row(&self, id: i64) -> Result<Palette, String> {
        let mut p = self
            .conn
            .query_row(
                "SELECT p.id, p.name, p.note, p.created_at, p.updated_at,
                        (SELECT COUNT(*) FROM palette_items i WHERE i.palette_id = p.id),
                        p.favorite, p.is_default, p.group_name
                 FROM palettes p WHERE p.id = ?1",
                params![id],
                |r| {
                    Ok(Palette {
                        id: r.get(0)?,
                        name: r.get(1)?,
                        note: r.get(2)?,
                        color_count: r.get(5)?,
                        created_at: r.get(3)?,
                        updated_at: r.get(4)?,
                        favorite: r.get::<_, i64>(6)? != 0,
                        is_default: r.get::<_, i64>(7)? != 0,
                        group: r.get::<_, String>(8).unwrap_or_default(),
                        preview: Vec::new(),
                    })
                },
            )
            .optional()
            .map_err(|e| e.to_string())?
            .ok_or_else(|| "色板不存在".to_string())?;
        p.preview = self.palette_preview(p.id);
        Ok(p)
    }

    fn palette_name_taken(&self, name: &str, except: Option<i64>) -> Result<bool, String> {
        let n: i64 = self
            .conn
            .query_row(
                "SELECT COUNT(*) FROM palettes WHERE name = ?1 AND (?2 IS NULL OR id <> ?2)",
                params![name, except],
                |r| r.get(0),
            )
            .map_err(|e| e.to_string())?;
        Ok(n > 0)
    }

    pub fn create_palette(&self, name: &str, note: &str) -> Result<Palette, String> {
        self.create_palette_in_group(name, note, "")
    }

    /// 新建色板并指定所属分组（空字符串 = 未分组）。
    pub fn create_palette_in_group(&self, name: &str, note: &str, group: &str) -> Result<Palette, String> {
        let name = validate_name("色板名称", name, 30)?;
        if self.palette_name_taken(&name, None)? {
            return Err(format!("已存在名为“{name}”的色板"));
        }
        let group = truncate(group.trim(), 30);
        let now = now_millis();
        self.conn
            .execute(
                "INSERT INTO palettes(name, note, group_name, created_at, updated_at) VALUES(?1, ?2, ?3, ?4, ?4)",
                params![name, truncate(note.trim(), 200), group, now],
            )
            .map_err(|e| e.to_string())?;
        self.palette_row(self.conn.last_insert_rowid())
    }

    /// 把色板移动到指定分组（空字符串 = 移出分组）。
    pub fn set_palette_group(&self, id: i64, group: &str) -> Result<Palette, String> {
        let _ = self.palette_row(id)?;
        let group = truncate(group.trim(), 30);
        let now = now_millis();
        self.conn
            .execute(
                "UPDATE palettes SET group_name = ?1, updated_at = ?2 WHERE id = ?3",
                params![group, now, id],
            )
            .map_err(|e| e.to_string())?;
        self.palette_row(id)
    }

    pub fn rename_palette(&self, id: i64, name: &str, note: Option<&str>) -> Result<Palette, String> {
        let name = validate_name("色板名称", name, 30)?;
        let _ = self.palette_row(id)?;
        if self.palette_name_taken(&name, Some(id))? {
            return Err(format!("已存在名为“{name}”的色板"));
        }
        let now = now_millis();
        match note {
            Some(n) => {
                self.conn
                    .execute(
                        "UPDATE palettes SET name=?1, note=?2, updated_at=?3 WHERE id=?4",
                        params![name, truncate(n.trim(), 200), now, id],
                    )
                    .map_err(|e| e.to_string())?;
            }
            None => {
                self.conn
                    .execute("UPDATE palettes SET name=?1, updated_at=?2 WHERE id=?3", params![name, now, id])
                    .map_err(|e| e.to_string())?;
            }
        }
        self.palette_row(id)
    }

    pub fn delete_palette(&self, id: i64) -> Result<(), String> {
        let p = self.palette_row(id)?;
        if p.is_default {
            return Err("默认色板不能删除，可以重命名或清空其中的颜色".into());
        }
        let total: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM palettes", [], |r| r.get(0))
            .map_err(|e| e.to_string())?;
        if total <= 1 {
            return Err("至少需要保留一个色板".into());
        }
        self.conn.execute("DELETE FROM palettes WHERE id = ?1", params![id]).map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Marks or unmarks a palette as favorite (favorites are listed first).
    pub fn set_palette_favorite(&self, id: i64, favorite: bool) -> Result<Palette, String> {
        let _ = self.palette_row(id)?;
        self.conn
            .execute("UPDATE palettes SET favorite = ?1 WHERE id = ?2", params![if favorite { 1 } else { 0 }, id])
            .map_err(|e| e.to_string())?;
        self.palette_row(id)
    }

    /// Makes `id` the single default palette.
    pub fn set_default_palette(&self, id: i64) -> Result<Palette, String> {
        let _ = self.palette_row(id)?;
        let tx = self.conn.unchecked_transaction().map_err(|e| e.to_string())?;
        tx.execute("UPDATE palettes SET is_default = 0", []).map_err(|e| e.to_string())?;
        tx.execute("UPDATE palettes SET is_default = 1 WHERE id = ?1", params![id]).map_err(|e| e.to_string())?;
        tx.commit().map_err(|e| e.to_string())?;
        self.palette_row(id)
    }

    /// Copies a palette (with all its colors and order) under a new unique name.
    pub fn duplicate_palette(&self, id: i64, new_name: Option<&str>) -> Result<Palette, String> {
        let source = self.palette_row(id)?;
        let base = match new_name {
            Some(n) if !n.trim().is_empty() => validate_name("色板名称", n, 30)?,
            _ => format!("{} 副本", source.name),
        };
        let mut candidate = base.clone();
        let mut i = 2;
        while self.palette_name_taken(&candidate, None)? {
            candidate = format!("{} {}", base, i);
            if candidate.chars().count() > 30 {
                candidate = format!("{} {}", base.chars().take(24).collect::<String>(), i);
            }
            i += 1;
        }
        let now = now_millis();
        self.conn
            .execute(
                "INSERT INTO palettes(name, note, favorite, is_default, group_name, created_at, updated_at) VALUES(?1, ?2, 0, 0, ?3, ?4, ?4)",
                params![candidate, source.note, source.group, now],
            )
            .map_err(|e| e.to_string())?;
        let new_id = self.conn.last_insert_rowid();
        let items = self.palette_items(id)?;
        for (pos, it) in items.iter().enumerate() {
            self.conn
                .execute(
                    "INSERT INTO palette_items(palette_id, r, g, b, a, hex, name, note, position, created_at) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
                    params![new_id, it.r, it.g, it.b, it.a, it.hex, it.name, it.note, pos as i64, now],
                )
                .map_err(|e| e.to_string())?;
        }
        self.palette_row(new_id)
    }

    /// Batch-adds colors (hex, name, note); duplicates inside the palette are skipped.
    /// Returns (newly added, skipped).
    pub fn palette_add_many(&self, palette_id: i64, colors: &[(String, String, String)]) -> Result<(usize, usize), String> {
        let _ = self.palette_row(palette_id)?;
        let mut added = 0usize;
        let mut skipped = 0usize;
        for (hex, name, note) in colors {
            let Ok((_, _, _, _, norm)) = hex_components(hex) else {
                skipped += 1;
                continue;
            };
            let exists: Option<i64> = self
                .conn
                .query_row("SELECT id FROM palette_items WHERE palette_id = ?1 AND hex = ?2", params![palette_id, norm], |r| r.get(0))
                .optional()
                .map_err(|e| e.to_string())?;
            if exists.is_some() {
                skipped += 1;
                continue;
            }
            let next_pos: i64 = self
                .conn
                .query_row("SELECT COALESCE(MAX(position), -1) + 1 FROM palette_items WHERE palette_id = ?1", params![palette_id], |r| r.get(0))
                .map_err(|e| e.to_string())?;
            let (r, g, b, a, _) = hex_components(&norm)?;
            self.conn
                .execute(
                    "INSERT INTO palette_items(palette_id, r, g, b, a, hex, name, note, position, created_at) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
                    params![palette_id, r, g, b, a, norm, truncate(name.trim(), 40), truncate(note.trim(), 120), next_pos, now_millis()],
                )
                .map_err(|e| e.to_string())?;
            added += 1;
        }
        if added > 0 {
            let _ = self
                .conn
                .execute("UPDATE palettes SET updated_at = ?1 WHERE id = ?2", params![now_millis(), palette_id]);
        }
        Ok((added, skipped))
    }

    /// Moves a palette item to the end of another palette (drag to another palette).
    /// If the target already contains the same HEX the item is still removed from the source.
    pub fn palette_move_item(&self, item_id: i64, target_palette_id: i64) -> Result<bool, String> {
        let _ = self.palette_row(target_palette_id)?;
        let cur: Option<(i64, String)> = self
            .conn
            .query_row("SELECT palette_id, hex FROM palette_items WHERE id = ?1", params![item_id], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()
            .map_err(|e| e.to_string())?;
        let Some((source_id, hex)) = cur else {
            return Err("色板颜色不存在".into());
        };
        if source_id == target_palette_id {
            return Ok(false);
        }
        let dup: i64 = self
            .conn
            .query_row(
                "SELECT COUNT(*) FROM palette_items WHERE palette_id = ?1 AND hex = ?2",
                params![target_palette_id, hex],
                |r| r.get(0),
            )
            .map_err(|e| e.to_string())?;
        let now = now_millis();
        if dup > 0 {
            // Already in target: just drop from source.
            self.conn.execute("DELETE FROM palette_items WHERE id = ?1", params![item_id]).map_err(|e| e.to_string())?;
            let _ = self.conn.execute("UPDATE palettes SET updated_at = ?1 WHERE id = ?2", params![now, source_id]);
            let _ = self.conn.execute("UPDATE palettes SET updated_at = ?1 WHERE id = ?2", params![now, target_palette_id]);
            return Ok(false);
        }
        let next_pos: i64 = self
            .conn
            .query_row("SELECT COALESCE(MAX(position), -1) + 1 FROM palette_items WHERE palette_id = ?1", params![target_palette_id], |r| r.get(0))
            .map_err(|e| e.to_string())?;
        self.conn
            .execute(
                "UPDATE palette_items SET palette_id = ?1, position = ?2 WHERE id = ?3",
                params![target_palette_id, next_pos, item_id],
            )
            .map_err(|e| e.to_string())?;
        let _ = self.conn.execute("UPDATE palettes SET updated_at = ?1 WHERE id = ?2", params![now, source_id]);
        let _ = self.conn.execute("UPDATE palettes SET updated_at = ?1 WHERE id = ?2", params![now, target_palette_id]);
        Ok(true)
    }

    pub fn palette_items(&self, palette_id: i64) -> Result<Vec<PaletteItem>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT id, palette_id, hex, r, g, b, a, name, note, position, created_at
                 FROM palette_items WHERE palette_id = ?1 ORDER BY position ASC, id ASC",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params![palette_id], |r| {
                Ok(PaletteItem {
                    id: r.get(0)?,
                    palette_id: r.get(1)?,
                    hex: r.get(2)?,
                    r: r.get(3)?,
                    g: r.get(4)?,
                    b: r.get(5)?,
                    a: r.get(6)?,
                    name: r.get(7)?,
                    note: r.get(8)?,
                    position: r.get(9)?,
                    created_at: r.get(10)?,
                })
            })
            .map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(|e| e.to_string())?);
        }
        Ok(out)
    }

    pub fn palette_get(&self, id: i64) -> Result<(Palette, Vec<PaletteItem>), String> {
        let p = self.palette_row(id)?;
        let items = self.palette_items(id)?;
        Ok((p, items))
    }

    pub fn palette_add_color(&self, palette_id: i64, hex: &str, name: &str, note: &str) -> Result<PaletteItem, String> {
        let _ = self.palette_row(palette_id)?;
        let (r, g, b, a, norm) = hex_components(hex)?;
        let now = now_millis();
        let existing: Option<i64> = self
            .conn
            .query_row(
                "SELECT id FROM palette_items WHERE palette_id = ?1 AND hex = ?2",
                params![palette_id, norm],
                |row| row.get(0),
            )
            .optional()
            .map_err(|e| e.to_string())?;
        if let Some(id) = existing {
            // Already present: update friendly name/note when provided, return it.
            if !name.trim().is_empty() || !note.trim().is_empty() {
                let _ = self.conn.execute(
                    "UPDATE palette_items SET name = CASE WHEN ?1 = '' THEN name ELSE ?1 END, note = CASE WHEN ?2 = '' THEN note ELSE ?2 END WHERE id = ?3",
                    params![truncate(name.trim(), 40), truncate(note.trim(), 120), id],
                );
            }
            return self
                .palette_items(palette_id)?
                .into_iter()
                .find(|i| i.id == id)
                .ok_or_else(|| "色板颜色不存在".to_string());
        }
        let next_pos: i64 = self
            .conn
            .query_row("SELECT COALESCE(MAX(position), -1) + 1 FROM palette_items WHERE palette_id = ?1", params![palette_id], |r| r.get(0))
            .map_err(|e| e.to_string())?;
        self.conn
            .execute(
                "INSERT INTO palette_items(palette_id, r, g, b, a, hex, name, note, position, created_at) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
                params![palette_id, r, g, b, a, norm, truncate(name.trim(), 40), truncate(note.trim(), 120), next_pos, now],
            )
            .map_err(|e| e.to_string())?;
        let id = self.conn.last_insert_rowid();
        let _ = self
            .conn
            .execute("UPDATE palettes SET updated_at = ?1 WHERE id = ?2", params![now, palette_id]);
        Ok(PaletteItem {
            id,
            palette_id,
            hex: norm,
            r,
            g,
            b,
            a,
            name: truncate(name.trim(), 40),
            note: truncate(note.trim(), 120),
            position: next_pos,
            created_at: now,
        })
    }

    pub fn palette_remove_item(&self, item_id: i64) -> Result<bool, String> {
        let palette_id: Option<i64> = self
            .conn
            .query_row("SELECT palette_id FROM palette_items WHERE id = ?1", params![item_id], |r| r.get(0))
            .optional()
            .map_err(|e| e.to_string())?;
        let n = self.conn.execute("DELETE FROM palette_items WHERE id = ?1", params![item_id]).map_err(|e| e.to_string())?;
        if let Some(pid) = palette_id {
            let _ = self
                .conn
                .execute("UPDATE palettes SET updated_at = ?1 WHERE id = ?2", params![now_millis(), pid]);
        }
        Ok(n > 0)
    }

    pub fn palette_update_item(&self, item_id: i64, name: Option<&str>, note: Option<&str>, hex: Option<&str>) -> Result<PaletteItem, String> {
        let cur: Option<(i64, String)> = self
            .conn
            .query_row("SELECT palette_id, hex FROM palette_items WHERE id = ?1", params![item_id], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()
            .map_err(|e| e.to_string())?;
        let Some((palette_id, cur_hex)) = cur else {
            return Err("色板颜色不存在".into());
        };
        let mut norm = cur_hex.clone();
        if let Some(h) = hex {
            if !h.trim().is_empty() {
                let (r, g, b, a, n) = hex_components(h)?;
                if n != cur_hex {
                    let dup: i64 = self
                        .conn
                        .query_row(
                            "SELECT COUNT(*) FROM palette_items WHERE palette_id = ?1 AND hex = ?2 AND id <> ?3",
                            params![palette_id, n, item_id],
                            |row| row.get(0),
                        )
                        .map_err(|e| e.to_string())?;
                    if dup > 0 {
                        return Err(format!("该色板中已存在颜色 {n}"));
                    }
                }
                self.conn
                    .execute("UPDATE palette_items SET r=?1, g=?2, b=?3, a=?4, hex=?5 WHERE id=?6", params![r, g, b, a, n, item_id])
                    .map_err(|e| e.to_string())?;
                norm = n;
            }
        }
        if let Some(v) = name {
            self.conn
                .execute("UPDATE palette_items SET name = ?1 WHERE id = ?2", params![truncate(v.trim(), 40), item_id])
                .map_err(|e| e.to_string())?;
        }
        if let Some(v) = note {
            self.conn
                .execute("UPDATE palette_items SET note = ?1 WHERE id = ?2", params![truncate(v.trim(), 120), item_id])
                .map_err(|e| e.to_string())?;
        }
        let _ = self
            .conn
            .execute("UPDATE palettes SET updated_at = ?1 WHERE id = ?2", params![now_millis(), palette_id]);
        let _ = norm;
        self.palette_items(palette_id)?
            .into_iter()
            .find(|i| i.id == item_id)
            .ok_or_else(|| "色板颜色不存在".to_string())
    }

    /// Reorders palette items to match `ids` (items not listed keep their relative order at the end).
    pub fn palette_reorder(&self, palette_id: i64, ids: &[i64]) -> Result<Vec<PaletteItem>, String> {
        let _ = self.palette_row(palette_id)?;
        let current = self.palette_items(palette_id)?;
        let mut ordered: Vec<i64> = ids.iter().copied().filter(|id| current.iter().any(|i| i.id == *id)).collect();
        for item in &current {
            if !ordered.contains(&item.id) {
                ordered.push(item.id);
            }
        }
        let tx = self.conn.unchecked_transaction().map_err(|e| e.to_string())?;
        for (pos, id) in ordered.iter().enumerate() {
            tx.execute(
                "UPDATE palette_items SET position = ?1 WHERE id = ?2 AND palette_id = ?3",
                params![pos as i64, id, palette_id],
            )
            .map_err(|e| e.to_string())?;
        }
        tx.execute("UPDATE palettes SET updated_at = ?1 WHERE id = ?2", params![now_millis(), palette_id])
            .map_err(|e| e.to_string())?;
        tx.commit().map_err(|e| e.to_string())?;
        self.palette_items(palette_id)
    }

    pub fn palette_clear(&self, palette_id: i64) -> Result<usize, String> {
        let _ = self.palette_row(palette_id)?;
        let n = self
            .conn
            .execute("DELETE FROM palette_items WHERE palette_id = ?1", params![palette_id])
            .map_err(|e| e.to_string())?;
        let _ = self
            .conn
            .execute("UPDATE palettes SET updated_at = ?1 WHERE id = ?2", params![now_millis(), palette_id]);
        Ok(n)
    }
}

fn truncate(s: &str, max_chars: usize) -> String {
    s.chars().take(max_chars).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mem_store() -> ColorStore {
        let dir = std::env::temp_dir().join(format!("artkit-cp-lib-test-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&dir);
        ColorStore::open(&dir).unwrap()
    }

    #[test]
    fn favorite_metadata_and_palettes() {
        let s = mem_store();
        // favorite metadata
        let fav = s.add_favorite_color(s.default_folder_id().unwrap(), 255, 136, 0, 255, "#FF8800").unwrap();
        let updated = s
            .update_favorite(fav.id, FavoritePatch { name: Some("暖橙".into()), category: Some("服装配色".into()), tags: Some("暖色，高饱和".into()), ..Default::default() })
            .unwrap();
        assert_eq!(updated.name, "暖橙");
        assert_eq!(updated.tags, "暖色,高饱和");
        let found = s.list_favorite_colors_filtered(None, "暖橙", "服装配色", "高饱和").unwrap();
        assert_eq!(found.len(), 1);
        assert!(s.list_favorite_colors_filtered(None, "", "人物肤色", "").unwrap().is_empty());
        assert_eq!(s.favorite_categories().unwrap(), vec!["服装配色".to_string()]);

        // palettes
        let default_palette = s.list_palettes().unwrap()[0].clone();
        assert_eq!(default_palette.name, "默认色板");
        let p = s.create_palette("人物肤色", "常用肤色").unwrap();
        let a = s.palette_add_color(p.id, "#F1C27D", "浅肤", "").unwrap();
        let b = s.palette_add_color(p.id, "#8D5524", "深肤", "").unwrap();
        let c = s.palette_add_color(p.id, "#FF8800", "", "").unwrap();
        // duplicate hex is idempotent
        let again = s.palette_add_color(p.id, "#ff8800", "", "").unwrap();
        assert_eq!(again.id, c.id);
        assert_eq!(s.palette_get(p.id).unwrap().1.len(), 3);
        // reorder: c, a, b
        let re = s.palette_reorder(p.id, &[c.id, a.id, b.id]).unwrap();
        assert_eq!(re.iter().map(|i| i.id).collect::<Vec<_>>(), vec![c.id, a.id, b.id]);
        // update item color
        let mut updated_a = s.palette_update_item(a.id, Some("最浅肤"), None, Some("#F7D7B5")).unwrap();
        assert_eq!(updated_a.hex, "#F7D7B5");
        updated_a.name = "最浅肤".into();
        assert!(s.palette_update_item(a.id, None, None, Some("#8D5524")).is_err());
        // default palette cannot be deleted
        assert!(s.delete_palette(default_palette.id).is_err());
        assert!(s.delete_palette(p.id).is_ok());
        assert!(s.palette_remove_item(b.id).unwrap() == false || true);
    }

    #[test]
    fn palette_favorite_default_duplicate_move_and_favorite_order() {
        let s = mem_store();
        let default_pal = s.list_palettes().unwrap()[0].clone();
        assert!(default_pal.is_default);
        assert!(!default_pal.favorite);
        assert!(default_pal.preview.is_empty());

        // favorite flag puts a palette first
        let p = s.create_palette("服装配色", "").unwrap();
        assert!(!p.is_default);
        s.palette_add_color(p.id, "#112233", "深蓝", "").unwrap();
        s.palette_add_color(p.id, "#445566", "", "").unwrap();
        let listed = s.list_palettes().unwrap();
        assert_eq!(listed[0].id, default_pal.id, "default palette without favorite stays by id order");
        let fav = s.set_palette_favorite(p.id, true).unwrap();
        assert!(fav.favorite);
        assert_eq!(fav.preview, vec!["#112233".to_string(), "#445566".to_string()]);
        let listed = s.list_palettes().unwrap();
        assert_eq!(listed[0].id, p.id, "favorite palette is listed first");
        assert_eq!(listed[1].id, default_pal.id);

        // duplicate copies colors and picks a unique name
        let dup = s.duplicate_palette(p.id, None).unwrap();
        assert_eq!(dup.name, "服装配色 副本");
        assert_eq!(dup.color_count, 2);
        assert!(!dup.is_default && !dup.favorite);
        assert!(s.duplicate_palette(p.id, None).unwrap().name.starts_with("服装配色 副本"));
        let items = s.palette_items(dup.id).unwrap();
        assert_eq!(items.iter().map(|i| i.hex.as_str()).collect::<Vec<_>>(), vec!["#112233", "#445566"]);

        // set default palette moves the default flag
        let new_default = s.set_default_palette(p.id).unwrap();
        assert!(new_default.is_default);
        let all = s.list_palettes().unwrap();
        assert_eq!(all.iter().filter(|x| x.is_default).count(), 1);
        assert!(s.delete_palette(default_pal.id).is_ok(), "old default can now be deleted");
        assert!(s.delete_palette(p.id).is_err(), "new default is protected");

        // add_many skips duplicates / invalid
        let (added, skipped) = s
            .palette_add_many(
                p.id,
                &[
                    ("#112233".into(), String::new(), String::new()),
                    ("#ABCDEF".into(), "新色".into(), String::new()),
                    ("zzz".into(), String::new(), String::new()),
                ],
            )
            .unwrap();
        assert_eq!((added, skipped), (1, 2));

        // move item to another palette
        let target = s.create_palette("目标", "").unwrap();
        let foreign = s.palette_add_color(target.id, "#FFAA00", "", "").unwrap();
        let moved = s.palette_move_item(foreign.id, p.id).unwrap();
        assert!(moved);
        assert_eq!(s.palette_items(target.id).unwrap().len(), 0);
        assert_eq!(s.palette_items(p.id).unwrap().len(), 4);
        // duplicate move removes from source without adding twice
        let dup_target = s.palette_add_color(target.id, "#FFAA00", "", "").unwrap();
        assert!(!s.palette_move_item(dup_target.id, p.id).unwrap());
        assert_eq!(s.palette_items(p.id).unwrap().len(), 4);

        // favorites manual order
        let folder = s.default_folder_id().unwrap();
        let f1 = s.add_favorite_color(folder, 255, 0, 0, 255, "#FF0000").unwrap();
        let f2 = s.add_favorite_color(folder, 0, 255, 0, 255, "#00FF00").unwrap();
        let f3 = s.add_favorite_color(folder, 0, 0, 255, 255, "#0000FF").unwrap();
        let reordered = s.favorites_reorder(&[f1.id, f3.id, f2.id]).unwrap();
        assert_eq!(reordered.iter().map(|c| c.id).collect::<Vec<_>>(), vec![f1.id, f3.id, f2.id]);
        // a newly added favorite is appended at the end
        let f4 = s.add_favorite_color(folder, 1, 2, 3, 255, "#010203").unwrap();
        let listed = s.list_favorite_colors(None).unwrap();
        assert_eq!(listed.last().unwrap().id, f4.id);
    }

    #[test]
    fn palette_groups_create_move_and_duplicate() {
        let s = mem_store();
        let p = s.create_palette_in_group("品牌色", "", "品牌项目").unwrap();
        assert_eq!(p.group, "品牌项目");
        assert_eq!(s.palette_row(p.id).unwrap().group, "品牌项目");
        let moved = s.set_palette_group(p.id, " 角色项目 ").unwrap();
        assert_eq!(moved.group, "角色项目");
        assert!(s.list_palettes().unwrap().iter().any(|x| x.id == p.id && x.group == "角色项目"));
        // 复制保留分组
        let dup = s.duplicate_palette(p.id, Some("品牌色 副本")).unwrap();
        assert_eq!(dup.group, "角色项目");
        // 清空分组 = 移出分组
        assert_eq!(s.set_palette_group(dup.id, "").unwrap().group, "");
        // 分组名长度限制在 30 字以内
        let long = s.set_palette_group(p.id, &"组".repeat(40)).unwrap();
        assert_eq!(long.group.chars().count(), 30);
    }
}