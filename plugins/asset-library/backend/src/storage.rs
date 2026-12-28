// 素材库存储层：原图/缩略图目录、镜像同步、存储目录切换与默认分类初始化。

use super::*;

impl Library {
    pub(super) fn originals_dir(&self) -> PathBuf {
        self.root_dir.lock().unwrap_or_else(|e| e.into_inner()).join("originals")
    }

    pub(super) fn thumbs_dir(&self) -> PathBuf {
        self.root_dir.lock().unwrap_or_else(|e| e.into_inner()).join("thumbs")
    }

    /* ------------------------- 磁盘分类文件夹（真实可见） ------------------------- */
    // 原图仍以 `originals/<id>.<ext>` 为权威副本；同时在总文件夹下按分类层级建立同名文件（优先硬链接，失败则复制），
    // 这样用户直接打开素材总文件夹就能按分类浏览、拖拽和使用图片，又不会破坏原有素材 ID 与去重逻辑。

    pub(super) fn safe_path_segment(raw: &str) -> String {
        let mut out = String::new();
        for ch in raw.chars() {
            if matches!(ch, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') || ch.is_control() {
                out.push('_');
            } else {
                out.push(ch);
            }
        }
        let trimmed = out.trim().trim_end_matches(['.', ' ']).to_string();
        let mut name: String = if trimmed.is_empty() { "未命名".to_string() } else { trimmed };
        let upper = name.to_ascii_uppercase();
        let reserved = ["CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8", "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9"];
        if reserved.contains(&upper.as_str()) {
            name = format!("_{name}");
        }
        if name.chars().count() > 60 {
            name = name.chars().take(60).collect::<String>().trim_end().to_string();
        }
        if name.is_empty() { "未命名".to_string() } else { name }
    }

    /// 分类的磁盘相对目录（多级分类用 / 连接）；未分类归入「未分类」。
    pub(super) fn folder_rel_path(conn: &Connection, folder_id: Option<i64>) -> String {
        let Some(mut cur) = folder_id else { return "未分类".to_string() };
        let mut parts: Vec<String> = Vec::new();
        let mut guard = 0;
        while cur > 0 && guard < 32 {
            guard += 1;
            let row: Option<(String, Option<i64>)> = conn
                .query_row("SELECT name, parent_id FROM folders WHERE id = ?1", params![cur], |r| Ok((r.get(0)?, r.get(1)?)))
                .optional()
                .unwrap_or(None);
            let Some((name, parent)) = row else { break };
            parts.push(Self::safe_path_segment(&name));
            cur = parent.unwrap_or(0);
        }
        if parts.is_empty() {
            "未分类".to_string()
        } else {
            parts.reverse();
            parts.join("/")
        }
    }

    pub(super) fn link_mirror_file(src: &Path, dst: &Path) -> Result<(), String> {
        if let Some(parent) = dst.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("无法创建分类文件夹 {}：{e}", parent.display()))?;
        }
        // 镜像文件绝不覆盖已存在的文件：同名冲突由调用方追加唯一后缀解决，
        // 避免误删用户在素材总文件夹中手动放置的同名文件。
        if dst.exists() {
            return Err(format!("目标位置已存在同名文件，已跳过：{}", dst.display()));
        }
        match fs::hard_link(src, dst) {
            Ok(_) => Ok(()),
            Err(_) => {
                if dst.exists() {
                    return Err(format!("目标位置已存在同名文件，已跳过：{}", dst.display()));
                }
                fs::copy(src, dst).map(|_| ()).map_err(|e| format!("写入分类文件夹失败 {}：{e}", dst.display()))
            }
        }
    }

    pub(super) fn cleanup_empty_parents(root: &Path, start: &Path, keep: &HashSet<String>) {
        let root_key = root.to_string_lossy().to_lowercase();
        let mut cur = start.to_path_buf();
        for _ in 0..32 {
            let key = cur.to_string_lossy().to_lowercase();
            if key == root_key || !key.starts_with(&root_key) || keep.contains(&key) {
                break;
            }
            if fs::remove_dir(&cur).is_err() {
                break;
            }
            let Some(parent) = cur.parent() else { break };
            cur = parent.to_path_buf();
        }
    }

    /// 重新对齐「总文件夹 / 分类 / 素材名.ext」镜像：分类新增/改名/删除、素材改名/移动后都会调用。
    /// 镜像失败不会破坏原图与数据库；下次打开或变更时会重试。
    pub(super) fn reconcile_mirrors(&self, conn: &Connection) -> Result<(), String> {
        let root = self.root_dir.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let _ = fs::create_dir_all(&root);
        // 先确保数据库里的每个分类都有可见文件夹（包括空分类）。
        let mut active_dirs: HashSet<String> = HashSet::new();
        let mut folder_rows: Vec<(i64, Option<i64>)> = Vec::new();
        if let Ok(mut st) = conn.prepare("SELECT id, parent_id FROM folders ORDER BY id") {
            if let Ok(rows) = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?))) {
                folder_rows = rows.flatten().collect();
            }
        }
        let mut rel_cache: HashMap<i64, String> = HashMap::new();
        for (fid, _) in &folder_rows {
            let rel = Self::folder_rel_path(conn, Some(*fid));
            rel_cache.insert(*fid, rel.clone());
            let dir = root.join(rel.replace('/', std::path::MAIN_SEPARATOR_STR));
            let _ = fs::create_dir_all(&dir);
            active_dirs.insert(dir.to_string_lossy().to_lowercase());
        }
        let uncategorized = root.join("未分类");
        active_dirs.insert(uncategorized.to_string_lossy().to_lowercase());

        let rows: Vec<(String, String, String, String, Option<i64>, String)> = conn
            .prepare("SELECT id, name, file, ext, folder_id, mirror FROM assets ORDER BY created_at, id")
            .map_err(db_err)?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)))
            .map_err(db_err)?
            .flatten()
            .collect();
        let mut used: HashSet<String> = HashSet::new();
        for (id, name, file, ext, folder_id, old_mirror) in rows {
            let src = self.originals_dir().join(Path::new(&file).file_name().unwrap_or_default());
            if !src.is_file() {
                continue;
            }
            let rel_dir = folder_id
                .and_then(|f| rel_cache.get(&f).cloned())
                .unwrap_or_else(|| Self::folder_rel_path(conn, folder_id));
            let safe_name = Self::safe_path_segment(&name);
            let ext_clean = if ext.trim().is_empty() {
                Path::new(&file).extension().and_then(|e| e.to_str()).unwrap_or("png")
            } else {
                ext.trim()
            };
            let mut file_name = format!("{safe_name}.{ext_clean}");
            let mut rel = format!("{rel_dir}/{file_name}");
            let mut dst = root.join(rel_dir.replace('/', std::path::MAIN_SEPARATOR_STR)).join(&file_name);
            let old_path = if old_mirror.trim().is_empty() {
                None
            } else {
                Some(root.join(old_mirror.replace('/', std::path::MAIN_SEPARATOR_STR)))
            };
            let same_old = old_mirror == rel && dst.is_file();
            if same_old {
                used.insert(rel.to_lowercase());
                continue;
            }
            // 目标位置被别的文件/素材占用时，追加短 ID 避免覆盖用户文件或互相覆盖。
            if dst.exists() && old_path.as_ref().map(|p| p != &dst).unwrap_or(true) {
                file_name = format!("{safe_name} - {}.{ext_clean}", &id[..id.len().min(8)]);
                rel = format!("{rel_dir}/{file_name}");
                dst = root.join(rel_dir.replace('/', std::path::MAIN_SEPARATOR_STR)).join(&file_name);
            }
            let mut bump = 2u32;
            while used.contains(&rel.to_lowercase()) || (dst.exists() && old_path.as_ref().map(|p| p != &dst).unwrap_or(true)) {
                file_name = format!("{safe_name} - {}-{bump}.{ext_clean}", &id[..id.len().min(8)]);
                rel = format!("{rel_dir}/{file_name}");
                dst = root.join(rel_dir.replace('/', std::path::MAIN_SEPARATOR_STR)).join(&file_name);
                bump = bump.saturating_add(1);
                if bump == u32::MAX {
                    return Err(format!("分类文件夹中同名素材过多，无法为素材 {id} 生成唯一文件名"));
                }
            }
            if Self::link_mirror_file(&src, &dst).is_err() {
                continue;
            }
            used.insert(rel.to_lowercase());
            let _ = conn.execute("UPDATE assets SET mirror = ?1 WHERE id = ?2", params![rel, id]);
            if let Some(old) = old_path {
                if old != dst && old.is_file() {
                    let _ = fs::remove_file(&old);
                    if let Some(parent) = old.parent() {
                        Self::cleanup_empty_parents(&root, parent, &active_dirs);
                    }
                }
            }
        }
        Ok(())
    }

    /// 当前素材保存位置与是否已完成首次配置。
    pub fn storage_info(&self) -> Value {
        let root = self.root_dir.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let saved: Option<String> = self
            .lock_db()
            .query_row("SELECT value FROM meta WHERE key = 'storage_root'", [], |r| r.get(0))
            .optional()
            .unwrap_or(None);
        let total: i64 = self.lock_db().query_row("SELECT COUNT(*) FROM assets", [], |r| r.get(0)).unwrap_or(0);
        // 老版本已有素材且没有配置记录时沿用数据目录，不强制迁移；全新空库才要求选择位置。
        let configured = saved.as_deref().map(str::trim).map(|s| !s.is_empty()).unwrap_or(false) || total > 0;
        json!({
            "root": root.to_string_lossy(),
            "configured": configured,
            "legacyDir": self.data_dir.to_string_lossy(),
            "assetCount": total,
        })
    }

    /// 首次配置或更换素材保存位置：把已有 originals / thumbs 文件迁移到新目录后切换。
    pub fn set_storage_root(&self, raw_path: &str) -> Result<Value, String> {
        let trimmed = raw_path.trim().trim_matches('"');
        if trimmed.is_empty() {
            return Err("请选择素材保存文件夹".into());
        }
        let target = PathBuf::from(trimmed);
        if !target.is_absolute() {
            return Err("请选择完整的绝对路径文件夹".into());
        }
        fs::create_dir_all(target.join("originals")).map_err(|e| format!("无法创建素材目录：{e}"))?;
        fs::create_dir_all(target.join("thumbs")).map_err(|e| format!("无法创建缩略图目录：{e}"))?;
        let current = self.root_dir.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let current_canon = fs::canonicalize(&current).unwrap_or_else(|_| current.clone());
        let target_canon = fs::canonicalize(&target).unwrap_or_else(|_| target.clone());
        let mut copied: Vec<PathBuf> = Vec::new();
        let mut sources: Vec<PathBuf> = Vec::new();
        let old_mirrors: Vec<String> = {
            let conn = self.lock_db();
            let mut list = Vec::new();
            if let Ok(mut st) = conn.prepare("SELECT mirror FROM assets WHERE mirror <> ''") {
                if let Ok(rows) = st.query_map([], |r| r.get::<_, String>(0)) {
                    list = rows.flatten().collect();
                }
            }
            list
        };
        let migrated = current_canon != target_canon;
        if migrated {
            // 两阶段迁移：先完整复制到新目录，全部成功后才切换保存位置并删除旧文件。
            // 任一文件复制失败或目标存在同名不同内容的文件时直接中止，原目录与数据库保持不变。
            let mut failures: Vec<String> = Vec::new();
            for sub in ["originals", "thumbs"] {
                let from = current.join(sub);
                let to = target.join(sub);
                if let Ok(entries) = fs::read_dir(&from) {
                    for entry in entries.flatten() {
                        let src = entry.path();
                        if !src.is_file() {
                            continue;
                        }
                        let Some(name) = src.file_name() else { continue };
                        let dst = to.join(name);
                        if dst.exists() {
                            let same = match (fs::metadata(&src), fs::metadata(&dst)) {
                                (Ok(a), Ok(b)) if a.len() == b.len() => match (fs::read(&src), fs::read(&dst)) {
                                    (Ok(x), Ok(y)) => x == y,
                                    _ => false,
                                },
                                _ => false,
                            };
                            if same {
                                sources.push(src);
                            } else {
                                failures.push(dst.display().to_string());
                            }
                            continue;
                        }
                        match fs::copy(&src, &dst) {
                            Ok(_) => {
                                copied.push(dst);
                                sources.push(src);
                            }
                            Err(e) => failures.push(format!("{}（{e}）", src.display())),
                        }
                    }
                }
            }
            if !failures.is_empty() {
                for f in &copied {
                    let _ = fs::remove_file(f);
                }
                return Err(format!(
                    "迁移素材文件失败，原保存位置未改动。以下目标文件已存在且内容不同或复制失败：{}",
                    failures.join("；")
                ));
            }
        }
        {
            let mut guard = self.root_dir.lock().unwrap_or_else(|e| e.into_inner());
            *guard = target.clone();
        }
        if let Err(e) = self.lock_db().execute(
            "INSERT INTO meta(key, value) VALUES ('storage_root', ?1) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![target.to_string_lossy().to_string()],
        ) {
            // 数据库写入失败：恢复原保存位置并清理刚复制出的新文件，避免索引与原图分离。
            *self.root_dir.lock().unwrap_or_else(|e| e.into_inner()) = current;
            for f in &copied {
                let _ = fs::remove_file(f);
            }
            return Err(db_err(e));
        }
        {
            let conn = self.lock_db();
            let _ = self.reconcile_mirrors(&conn);
        }
        if migrated {
            // 切换成功后再清理旧目录中的已迁移文件；失败也不影响新位置的数据完整性。
            for rel in old_mirrors {
                let _ = fs::remove_file(current.join(rel.replace('/', std::path::MAIN_SEPARATOR_STR)));
            }
            for src in sources {
                if src != target.join(src.file_name().unwrap_or_default()) {
                    let _ = fs::remove_file(src);
                }
            }
        }
        Ok(self.storage_info())
    }

    pub(super) fn seed_defaults(conn: &Connection) -> rusqlite::Result<()> {
        let seeded: Option<String> = conn
            .query_row("SELECT value FROM meta WHERE key = 'default_folders_seeded'", [], |r| r.get(0))
            .optional()?;
        if seeded.is_some() {
            return Ok(());
        }
        let now = now_millis();
        for name in DEFAULT_SEED_FOLDERS {
            conn.execute("INSERT INTO folders(name, parent_id, created_at) VALUES (?1, NULL, ?2)", params![name, now])?;
        }
        conn.execute(
            "INSERT INTO meta(key, value) VALUES ('default_folders_seeded', ?1) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![now.to_string()],
        )?;
        Ok(())
    }

    pub(super) fn lock_db(&self) -> std::sync::MutexGuard<'_, Connection> {
        self.db.lock().unwrap_or_else(|e| e.into_inner())
    }

    /* ----------------------------- 元数据辅助 ----------------------------- */

}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn link_mirror_file_refuses_to_overwrite_existing_file() {
        let tag = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!("artkit-storage-test-{}-{tag}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let src = dir.join("new.png");
        let dst = dir.join("existing.png");
        fs::write(&src, b"new-image").unwrap();
        fs::write(&dst, b"user-file").unwrap();

        let err = Library::link_mirror_file(&src, &dst).unwrap_err();
        assert!(err.contains("已存在同名文件"), "unexpected error: {err}");
        assert_eq!(fs::read(&dst).unwrap(), b"user-file");

        let _ = fs::remove_dir_all(&dir);
    }
}
