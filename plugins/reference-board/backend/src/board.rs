//! 参考图浮窗的持久化存储：多画布（boards/<id>/board.json + images/）+ 旧版单画布自动迁移。
//! 所有数据都在插件私有数据目录里；旧版「参考图查找」的数据库文件保持原样不动。

use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use base64::Engine;
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const MAX_IMAGE_BYTES: usize = 64 * 1024 * 1024; // 64 MB / 张

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BoardItem {
    pub id: String,
    pub file: String,
    #[serde(default)]
    pub name: String,
    #[serde(default = "default_mime")]
    pub mime: String,
    #[serde(default)]
    pub width: u32,
    #[serde(default)]
    pub height: u32,
    #[serde(default)]
    pub x: f64,
    #[serde(default)]
    pub y: f64,
    #[serde(default = "default_scale")]
    pub scale: f64,
    #[serde(default)]
    pub z: f64,
    #[serde(default)]
    pub data_url: String,
    /// 以下为在线搜图加入画布时附带的来源信息（本地导入 / 粘贴的图片为空字符串）。
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub author_url: String,
    #[serde(default)]
    pub page_url: String,
    #[serde(default)]
    pub license: String,
}

/// 加入画布时附带的来源信息（作者、来源站、作品页、许可）。
#[derive(Debug, Clone, Default)]
pub struct ItemMeta {
    pub source: String,
    pub author: String,
    pub author_url: String,
    pub page_url: String,
    pub license: String,
}

impl ItemMeta {
    fn clean(mut self) -> Self {
        fn cut(s: String, max: usize) -> String {
            s.trim().chars().take(max).collect()
        }
        self.source = cut(self.source, 24);
        self.author = cut(self.author, 80);
        self.license = cut(self.license, 80);
        self.author_url = if is_http_url(&self.author_url) { cut(self.author_url, 300) } else { String::new() };
        self.page_url = if is_http_url(&self.page_url) { cut(self.page_url, 300) } else { String::new() };
        self
    }
}

fn is_http_url(s: &str) -> bool {
    let t = s.trim();
    t.starts_with("https://") || t.starts_with("http://")
}

fn default_mime() -> String {
    "image/png".into()
}
fn default_scale() -> f64 {
    1.0
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BoardView {
    #[serde(default = "default_one")]
    pub zoom: f64,
    #[serde(default)]
    pub pan_x: f64,
    #[serde(default)]
    pub pan_y: f64,
}
fn default_one() -> f64 {
    1.0
}
impl Default for BoardView {
    fn default() -> Self {
        Self { zoom: 1.0, pan_x: 0.0, pan_y: 0.0 }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowRect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BoardState {
    #[serde(default)]
    pub items: Vec<BoardItem>,
    #[serde(default)]
    pub view: BoardView,
    #[serde(default = "default_opacity")]
    pub opacity: f64,
    #[serde(default = "default_true")]
    pub always_on_top: bool,
    #[serde(default)]
    pub window: Option<WindowRect>,
}
fn default_opacity() -> f64 {
    1.0
}
fn default_true() -> bool {
    true
}
impl Default for BoardState {
    fn default() -> Self {
        Self { items: Vec::new(), view: BoardView::default(), opacity: 1.0, always_on_top: true, window: None }
    }
}

/// 单个画布的元信息（画布列表展示用）。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BoardMeta {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub created_at: u64,
    #[serde(default)]
    pub updated_at: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
struct BoardIndex {
    active_id: String,
    boards: Vec<BoardMeta>,
}

pub struct Board {
    boards_dir: PathBuf,
    index_path: PathBuf,
    index: BoardIndex,
    active_images: PathBuf,
    active_state_path: PathBuf,
    state: BoardState,
    load_warning: Option<String>,
    seq: u64,
    /// 布局修订号：每次布局/图片/画布切换等状态变更递增；多窗口保存时用于检测旧快照覆盖。
    rev: u64,
}

/// `save_layout_versioned` 的结果：成功（含新 rev）或与其它窗口并发修改冲突。
pub enum SaveLayoutResult {
    Saved { count: usize, rev: u64 },
    Conflict { rev: u64 },
}

fn now_millis() -> u128 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0)
}

fn now_ms() -> u64 {
    now_millis() as u64
}

fn safe_board_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

pub fn sniff(bytes: &[u8]) -> Option<(&'static str, &'static str)> {
    // returns (ext, mime)
    if bytes.len() >= 8 && &bytes[..8] == b"\x89PNG\r\n\x1a\n" {
        return Some(("png", "image/png"));
    }
    if bytes.len() >= 3 && bytes[0] == 0xFF && bytes[1] == 0xD8 && bytes[2] == 0xFF {
        return Some(("jpg", "image/jpeg"));
    }
    if bytes.len() >= 6 && (&bytes[..6] == b"GIF87a" || &bytes[..6] == b"GIF89a") {
        return Some(("gif", "image/gif"));
    }
    if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Some(("webp", "image/webp"));
    }
    if bytes.len() >= 2 && &bytes[..2] == b"BM" {
        return Some(("bmp", "image/bmp"));
    }
    let head = String::from_utf8_lossy(&bytes[..bytes.len().min(512)]).to_ascii_lowercase();
    if head.contains("<svg") {
        return Some(("svg", "image/svg+xml"));
    }
    None
}

fn dimensions(bytes: &[u8], mime: &str) -> (u32, u32) {
    if mime == "image/svg+xml" {
        return (0, 0);
    }
    match image::ImageReader::new(Cursor::new(bytes)).with_guessed_format() {
        Ok(reader) => reader.into_dimensions().unwrap_or((0, 0)),
        Err(_) => (0, 0),
    }
}

fn sanitize_file_stem(name: &str) -> String {
    let lower = name.to_ascii_lowercase();
    for ext in [".png", ".jpg", ".jpeg", ".webp", ".gif", ".bmp", ".svg"] {
        if lower.ends_with(ext) {
            return name[..name.len() - ext.len()].trim().to_string();
        }
    }
    name.trim().to_string()
}

fn rotate_file(path: &Path) {
    let bak = path.with_extension("json.bak");
    let bak1 = path.with_extension("json.bak.1");
    let bak2 = path.with_extension("json.bak.2");
    // 保留最近 2 份旧版本，最旧的丢弃；仅移动已存在的备份，不触碰当前文件。
    let _ = std::fs::remove_file(&bak2);
    if bak1.exists() {
        let _ = std::fs::rename(&bak1, &bak2);
    }
    if bak.exists() {
        let _ = std::fs::rename(&bak, &bak1);
    }
}

fn write_json_atomic(path: &Path, value: &impl Serialize, what: &str) -> Result<(), String> {
    use std::io::Write;
    use std::sync::atomic::{AtomicU64, Ordering};
    static TMP_SEQ: AtomicU64 = AtomicU64::new(0);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("无法创建目录：{e}"))?;
    }
    let text = serde_json::to_string_pretty(value).map_err(|e| e.to_string())?;
    let file_name = path.file_name().and_then(|s| s.to_str()).unwrap_or("data.json");
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = path.with_file_name(format!(".{file_name}.{}.{seq}.tmp", std::process::id()));
    let write_result = (|| -> std::io::Result<()> {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(text.as_bytes())?;
        f.sync_all()?;
        Ok(())
    })();
    if let Err(e) = write_result {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("写入 {what} 失败：{e}"));
    }
    if path.exists() {
        rotate_file(path);
        // 备份的是已经成功落盘的旧文件；拷贝失败不影响新文件替换。
        let _ = std::fs::copy(path, path.with_extension("json.bak"));
    }
    if let Err(e) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("保存 {what} 失败：{e}"));
    }
    Ok(())
}

/// 把损坏的数据文件改名备份，避免下一次保存直接覆盖、彻底丢失恢复机会。
fn backup_corrupt_file(path: &Path, what: &str) -> Option<String> {
    if !path.is_file() {
        return None;
    }
    let dir = path.parent()?;
    let base = path.file_name()?.to_string_lossy().to_string();
    let dst = dir.join(format!("{base}.corrupt-{}.bak", now_ms()));
    match std::fs::rename(path, &dst) {
        Ok(_) => Some(format!("{what} 已损坏，已备份为 {}", dst.display())),
        Err(e) => Some(format!("{what} 已损坏，备份失败：{e}")),
    }
}

/// 把旧版 `board/board.json` + `board/images/` 迁移到 `board/boards/board-1/`。
fn migrate_legacy(board_root: &Path, boards_dir: &Path) -> Result<BoardMeta, String> {
    let id = "board-1".to_string();
    let dir = boards_dir.join(&id);
    let images_dir = dir.join("images");
    std::fs::create_dir_all(&images_dir).map_err(|e| format!("无法创建画布目录：{e}"))?;

    let legacy_state = board_root.join("board.json");
    if legacy_state.is_file() {
        let dst = dir.join("board.json");
        if !dst.exists() {
            if std::fs::rename(&legacy_state, &dst).is_err() {
                std::fs::copy(&legacy_state, &dst).map_err(|e| format!("迁移旧画布失败：{e}"))?;
                let _ = std::fs::remove_file(&legacy_state);
            }
        }
    }

    let legacy_images = board_root.join("images");
    if legacy_images.is_dir() {
        if let Ok(rd) = std::fs::read_dir(&legacy_images) {
            for entry in rd.flatten() {
                let src = entry.path();
                if !src.is_file() {
                    continue;
                }
                if let Some(name) = src.file_name() {
                    let dst = images_dir.join(name);
                    if !dst.exists() {
                        if std::fs::rename(&src, &dst).is_err() {
                            match std::fs::copy(&src, &dst) {
                                Ok(_) => {
                                    let _ = std::fs::remove_file(&src);
                                }
                                Err(e) => {
                                    // 复制失败时保留旧图，并清理可能写了一半的目标文件，避免旧版参考图丢失。
                                    let _ = std::fs::remove_file(&dst);
                                    eprintln!("[reference-board] 迁移旧图片失败 {}：{e}", src.display());
                                }
                            }
                        }
                    }
                }
            }
        }
        let _ = std::fs::remove_dir(&legacy_images);
    }

    let now = now_ms();
    Ok(BoardMeta { id, name: "默认画布".into(), created_at: now, updated_at: now })
}

fn load_state(images_dir: &Path, state_path: &Path) -> (BoardState, Option<String>) {
    let raw = match std::fs::read_to_string(state_path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return (BoardState::default(), None),
        Err(e) => {
            return (
                BoardState::default(),
                Some(format!("读取画布数据失败：{e}")),
            )
        }
    };
    let mut state = match serde_json::from_str::<BoardState>(&raw) {
        Ok(s) => s,
        Err(e) => {
            let warning = backup_corrupt_file(state_path, "画布数据 board.json")
                .unwrap_or_else(|| format!("画布数据损坏，已使用空画布（{e}）"));
            return (BoardState::default(), Some(warning));
        }
    };
    // 清理文件已丢失的条目（例如用户手动删除了插件数据目录里的图片）
    state.items.retain(|it| images_dir.join(&it.file).is_file());
    (state, None)
}

impl Board {
    pub fn open(data_dir: &Path) -> Result<Self, String> {
        let board_root = data_dir.join("board");
        let boards_dir = board_root.join("boards");
        std::fs::create_dir_all(&boards_dir).map_err(|e| format!("无法创建参考图画布目录：{e}"))?;
        let index_path = board_root.join("index.json");

        let mut index: BoardIndex = match std::fs::read_to_string(&index_path) {
            Ok(t) => match serde_json::from_str::<BoardIndex>(&t) {
                Ok(v) => v,
                Err(_) => {
                    let _ = backup_corrupt_file(&index_path, "画布列表 index.json");
                    BoardIndex::default()
                }
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => BoardIndex::default(),
            Err(_) => BoardIndex::default(),
        };
        index.boards.retain(|b| safe_board_id(&b.id) && boards_dir.join(&b.id).is_dir());

        if index.boards.is_empty() {
            // 首次运行或从旧版单画布升级：迁移旧数据；没有旧数据则创建一个空画布。
            let meta = migrate_legacy(&board_root, &boards_dir)?;
            index.boards.push(meta);
        }
        if !index.boards.iter().any(|b| b.id == index.active_id) {
            index.active_id = index.boards[0].id.clone();
        }

        let active_id = index.active_id.clone();
        let active_dir = boards_dir.join(&active_id);
        let active_images = active_dir.join("images");
        let active_state_path = active_dir.join("board.json");
        std::fs::create_dir_all(&active_images).map_err(|e| format!("无法创建画布图片目录：{e}"))?;
        let (state, load_warning) = load_state(&active_images, &active_state_path);
        let seq = (now_millis() as u64) & 0xFFFF_FFFF_0000_0000;
        let board = Self {
            boards_dir,
            index_path,
            index,
            active_images,
            active_state_path,
            state,
            load_warning,
            seq: seq + 1,
            rev: 1,
        };
        board.persist_index()?;
        Ok(board)
    }

    fn active_name(&self) -> String {
        self.index
            .boards
            .iter()
            .find(|b| b.id == self.index.active_id)
            .map(|b| b.name.clone())
            .unwrap_or_else(|| "默认画布".into())
    }

    fn persist_index(&self) -> Result<(), String> {
        write_json_atomic(&self.index_path, &self.index, "画布列表")
    }

    fn persist(&mut self) -> Result<(), String> {
        let now = now_ms();
        if let Some(meta) = self.index.boards.iter_mut().find(|b| b.id == self.index.active_id) {
            meta.updated_at = now;
        }
        write_json_atomic(&self.active_state_path, &self.state, "board.json")?;
        self.persist_index()
    }

    fn next_id(&mut self) -> String {
        self.seq += 1;
        let n = self.seq;
        let tail = (now_millis() % 100_000) as u32;
        format!("img-{:08x}-{:04x}", (n & 0xFFFF_FFFF) as u32, tail & 0xFFFF)
    }

    pub fn rev(&self) -> u64 {
        self.rev
    }

    fn bump_rev(&mut self) {
        self.rev = self.rev.wrapping_add(1);
    }

    fn with_data_url(&self, mut item: BoardItem) -> BoardItem {
        if let Ok(bytes) = std::fs::read(self.active_images.join(&item.file)) {
            let b64 = base64::engine::general_purpose::STANDARD.encode(bytes);
            item.data_url = format!("data:{};base64,{}", item.mime, b64);
        }
        item
    }

    pub fn snapshot(&self) -> Value {
        let items: Vec<BoardItem> = self.state.items.iter().cloned().map(|it| self.with_data_url(it)).collect();
        serde_json::json!({
            "items": items,
            "view": self.state.view,
            "opacity": self.state.opacity,
            "alwaysOnTop": self.state.always_on_top,
            "window": self.state.window,
            "boardId": self.index.active_id,
            "boardName": self.active_name(),
            "warning": self.load_warning,
            "rev": self.rev,
        })
    }

    /// 轻量快照：只返回布局与图片元数据，不读取 / base64 编码任何图片文件。
    /// 窗口重新获得焦点或单图浮窗定位图片时使用，避免每次都把整板原图重新物化到 JSON 里。
    pub fn snapshot_meta(&self) -> Value {
        let items: Vec<Value> = self
            .state
            .items
            .iter()
            .map(|it| {
                let mut v = serde_json::to_value(it).unwrap_or(Value::Null);
                if let Some(obj) = v.as_object_mut() {
                    obj.remove("dataUrl");
                }
                v
            })
            .collect();
        serde_json::json!({
            "items": items,
            "view": self.state.view,
            "opacity": self.state.opacity,
            "alwaysOnTop": self.state.always_on_top,
            "window": self.state.window,
            "boardId": self.index.active_id,
            "boardName": self.active_name(),
            "warning": self.load_warning,
            "rev": self.rev,
        })
    }

    /// 按图片 id 读取单张原图并返回 data URL；图片不存在或文件丢失时返回 None。
    pub fn image_data_url(&self, id: &str) -> Option<String> {
        let item = self.state.items.iter().find(|it| it.id == id)?;
        let bytes = std::fs::read(self.active_images.join(&item.file)).ok()?;
        let b64 = base64::engine::general_purpose::STANDARD.encode(bytes);
        Some(format!("data:{};base64,{}", item.mime, b64))
    }

    /// 画布列表：包含每个画布的图片数量、更新时间与当前激活状态。
    pub fn list_boards(&self) -> Value {
        let boards: Vec<Value> = self
            .index
            .boards
            .iter()
            .map(|b| {
                let count = if b.id == self.index.active_id {
                    self.state.items.len()
                } else {
                    let dir = self.boards_dir.join(&b.id);
                    load_state(&dir.join("images"), &dir.join("board.json")).0.items.len()
                };
                serde_json::json!({
                    "id": b.id,
                    "name": b.name,
                    "itemCount": count,
                    "createdAt": b.created_at,
                    "updatedAt": b.updated_at,
                    "active": b.id == self.index.active_id,
                })
            })
            .collect();
        serde_json::json!({ "activeId": self.index.active_id, "boards": boards })
    }

    fn switch_live(&mut self, id: &str) -> Result<(), String> {
        if !self.index.boards.iter().any(|b| b.id == id) {
            return Err("画布不存在或已被删除".into());
        }
        let dir = self.boards_dir.join(id);
        let images = dir.join("images");
        std::fs::create_dir_all(&images).map_err(|e| format!("无法创建画布图片目录：{e}"))?;
        let state_path = dir.join("board.json");
        self.index.active_id = id.to_string();
        self.active_images = images;
        self.active_state_path = state_path.clone();
        let (state, warning) = load_state(&self.active_images, &self.active_state_path);
        self.state = state;
        self.load_warning = warning;
        let seq = (now_millis() as u64) & 0xFFFF_FFFF_0000_0000;
        self.seq = seq + 1;
        self.persist_index()
    }

    /// 新建一个空画布并切换过去；当前画布先落盘。
    pub fn create_board(&mut self, name: &str) -> Result<Value, String> {
        let name: String = name.trim().chars().take(40).collect();
        if name.is_empty() {
            return Err("请输入画布名称".into());
        }
        self.persist()?;
        let mut n = 1u32;
        let mut id = format!("b-{:x}", now_ms());
        while self.index.boards.iter().any(|b| b.id == id) || self.boards_dir.join(&id).exists() {
            n += 1;
            id = format!("b-{:x}-{n}", now_ms());
        }
        let dir = self.boards_dir.join(&id);
        std::fs::create_dir_all(dir.join("images")).map_err(|e| format!("无法创建画布目录：{e}"))?;
        let now = now_ms();
        self.index.boards.push(BoardMeta { id: id.clone(), name, created_at: now, updated_at: now });
        self.switch_live(&id)?;
        self.bump_rev();
        Ok(self.snapshot())
    }

    /// 打开指定画布；当前画布先落盘。
    pub fn open_board(&mut self, id: &str) -> Result<Value, String> {
        if !safe_board_id(id) {
            return Err("画布 ID 无效".into());
        }
        if id == self.index.active_id {
            return Ok(self.snapshot());
        }
        self.persist()?;
        self.switch_live(id)?;
        self.bump_rev();
        Ok(self.snapshot())
    }

    /// 重命名当前画布（或指定 id 的画布）。
    pub fn rename_board(&mut self, id: Option<&str>, name: &str) -> Result<Value, String> {
        let target = id.map(|s| s.to_string()).unwrap_or_else(|| self.index.active_id.clone());
        let name: String = name.trim().chars().take(40).collect();
        if name.is_empty() {
            return Err("请输入画布名称".into());
        }
        let Some(meta) = self.index.boards.iter_mut().find(|b| b.id == target) else {
            return Err("画布不存在或已被删除".into());
        };
        meta.name = name;
        meta.updated_at = now_ms();
        self.persist_index()?;
        self.bump_rev();
        Ok(self.snapshot())
    }

    /// 删除画布（至少保留一个）；删除当前画布时自动切到剩余画布。
    pub fn delete_board(&mut self, id: &str) -> Result<Value, String> {
        if self.index.boards.len() <= 1 {
            return Err("至少需要保留一个画布".into());
        }
        if !self.index.boards.iter().any(|b| b.id == id) {
            return Err("画布不存在或已被删除".into());
        }
        let deleting_active = id == self.index.active_id;
        let old_index = self.index.clone();
        let old_images = self.active_images.clone();
        let old_state_path = self.active_state_path.clone();
        let old_state = self.state.clone();
        let old_warning = self.load_warning.clone();
        let old_rev = self.rev;
        if deleting_active {
            let next = self.index.boards.iter().find(|b| b.id != id).map(|b| b.id.clone()).unwrap_or_default();
            if next.is_empty() {
                return Err("至少需要保留一个画布".into());
            }
            // 直接切到保留的画布，不再写回即将删除的画布。
            let dir = self.boards_dir.join(&next);
            let images = dir.join("images");
            std::fs::create_dir_all(&images).map_err(|e| format!("无法创建画布图片目录：{e}"))?;
            self.index.boards.retain(|b| b.id != id);
            self.index.active_id = next;
            self.active_images = images;
            self.active_state_path = dir.join("board.json");
            let (state, warning) = load_state(&self.active_images, &self.active_state_path);
            self.state = state;
            self.load_warning = warning;
        } else {
            self.index.boards.retain(|b| b.id != id);
        }
        // 先落盘索引，成功后才删除目录；索引写失败则完整回滚内存状态。
        if let Err(e) = self.persist_index() {
            self.index = old_index;
            self.active_images = old_images;
            self.active_state_path = old_state_path;
            self.state = old_state;
            self.load_warning = old_warning;
            self.rev = old_rev;
            return Err(e);
        }
        let _ = std::fs::remove_dir_all(self.boards_dir.join(id));
        self.bump_rev();
        Ok(self.snapshot())
    }

    fn store_bytes(&mut self, bytes: Vec<u8>, name: &str, meta: ItemMeta) -> Result<BoardItem, String> {
        if bytes.is_empty() {
            return Err("图片内容为空".into());
        }
        if bytes.len() > MAX_IMAGE_BYTES {
            return Err(format!("图片过大（{} MB），上限 64 MB", bytes.len() / 1048576));
        }
        let Some((ext, mime)) = sniff(&bytes) else {
            return Err("不支持的图片格式（支持 PNG / JPG / WebP / GIF / BMP / SVG）".into());
        };
        let (width, height) = dimensions(&bytes, mime);
        let id = self.next_id();
        let file = format!("{id}.{ext}");
        std::fs::write(self.active_images.join(&file), &bytes).map_err(|e| format!("保存图片失败：{e}"))?;
        let z = self.state.items.iter().map(|i| i.z).fold(0.0_f64, f64::max) + 1.0;
        let meta = meta.clean();
        let name: String = if name.trim().is_empty() { "图片".into() } else { name.trim().chars().take(80).collect() };
        let item = BoardItem {
            id,
            file,
            name,
            mime: mime.to_string(),
            width,
            height,
            x: 0.0,
            y: 0.0,
            scale: 1.0,
            z,
            data_url: String::new(),
            source: meta.source,
            author: meta.author,
            author_url: meta.author_url,
            page_url: meta.page_url,
            license: meta.license,
        };
        self.state.items.push(item.clone());
        if let Err(e) = self.persist() {
            // 落盘失败：回滚内存与图片文件，避免界面显示成功但重启后消失。
            self.state.items.pop();
            let _ = std::fs::remove_file(self.active_images.join(&item.file));
            return Err(e);
        }
        self.bump_rev();
        Ok(self.with_data_url(item))
    }

    /// 把已经下载好的图片字节（例如在线搜图的原图）存入画布，并记录作者 / 来源 / 作品页。
    pub fn add_remote_bytes(&mut self, bytes: Vec<u8>, name: &str, meta: ItemMeta) -> Result<BoardItem, String> {
        self.store_bytes(bytes, name, meta)
    }

    pub fn add_path(&mut self, path: &str) -> Result<BoardItem, String> {
        let p = Path::new(path);
        let meta = std::fs::metadata(p).map_err(|e| format!("无法读取图片文件：{e}"))?;
        if !meta.is_file() {
            return Err("所选路径不是文件".into());
        }
        if meta.len() as usize > MAX_IMAGE_BYTES {
            return Err(format!("图片过大（{} MB），上限 64 MB", meta.len() / 1048576));
        }
        let bytes = std::fs::read(p).map_err(|e| format!("读取图片失败：{e}"))?;
        let name = p.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| "图片".into());
        self.store_bytes(bytes, &sanitize_file_stem(&name), ItemMeta::default())
    }

    pub fn add_data_url(&mut self, data_url: &str, name: &str) -> Result<BoardItem, String> {
        self.add_data_url_with_meta(data_url, name, ItemMeta::default())
    }

    /// 与 `add_data_url` 相同，但保留来源信息（素材库 → 参考图画布联动使用）。
    pub fn add_data_url_with_meta(&mut self, data_url: &str, name: &str, meta: ItemMeta) -> Result<BoardItem, String> {
        let Some((_, b64)) = data_url.split_once(",") else {
            return Err("无效的图片数据".into());
        };
        let bytes = if let Some(stripped) = b64.strip_prefix("base64,") { stripped } else { b64 };
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(bytes.trim())
            .map_err(|e| format!("无法解码图片数据：{e}"))?;
        self.store_bytes(bytes, if name.is_empty() { "参考图片" } else { name }, meta)
    }

    pub fn remove(&mut self, id: &str) -> Result<usize, String> {
        let before = self.state.items.len();
        if let Some(pos) = self.state.items.iter().position(|i| i.id == id) {
            let item = self.state.items.remove(pos);
            if let Err(e) = self.persist() {
                self.state.items.insert(pos, item);
                return Err(e);
            }
            self.bump_rev();
            let _ = std::fs::remove_file(self.active_images.join(&item.file));
        }
        Ok(before - self.state.items.len())
    }

    /// 兼容旧调用：忽略 rev 强制保存（单元测试 / 旧前端）。
    pub fn save_layout(&mut self, params: &Value) -> Result<usize, String> {
        let mut p = params.clone();
        if let Some(obj) = p.as_object_mut() {
            obj.remove("rev");
        }
        match self.save_layout_versioned(&p)? {
            SaveLayoutResult::Saved { count, .. } => Ok(count),
            SaveLayoutResult::Conflict { .. } => Err("画布已被其他窗口修改，请刷新后重试".into()),
        }
    }

    /// 带修订号的布局保存：若客户端携带的 rev 落后于服务端（其它窗口已保存），拒绝本次整板写入并返回最新 rev。
    /// 不带 rev 的调用保持旧行为以兼容旧版本前端。
    pub fn save_layout_versioned(&mut self, params: &Value) -> Result<SaveLayoutResult, String> {
        if let Some(client_rev) = params.get("rev").and_then(|v| v.as_u64()) {
            if client_rev != self.rev {
                return Ok(SaveLayoutResult::Conflict { rev: self.rev });
            }
        }
        if let Some(arr) = params.get("items").and_then(|v| v.as_array()) {
            for lv in arr {
                let Some(id) = lv.get("id").and_then(|v| v.as_str()) else { continue };
                let Some(existing) = self.state.items.iter_mut().find(|i| i.id == id) else { continue };
                let x = lv.get("x").and_then(|v| v.as_f64()).unwrap_or(existing.x);
                let y = lv.get("y").and_then(|v| v.as_f64()).unwrap_or(existing.y);
                let scale = lv.get("scale").and_then(|v| v.as_f64()).unwrap_or(existing.scale).clamp(0.05, 20.0);
                let z = lv.get("z").and_then(|v| v.as_f64()).unwrap_or(existing.z);
                existing.x = if x.is_finite() { x } else { 0.0 };
                existing.y = if y.is_finite() { y } else { 0.0 };
                existing.scale = scale;
                existing.z = if z.is_finite() { z } else { 0.0 };
            }
        }
        if let Some(v) = params.get("view") {
            let zoom = v.get("zoom").and_then(|x| x.as_f64()).unwrap_or(1.0).clamp(0.1, 16.0);
            let pan_x = v.get("panX").and_then(|x| x.as_f64()).unwrap_or(0.0);
            let pan_y = v.get("panY").and_then(|x| x.as_f64()).unwrap_or(0.0);
            self.state.view = BoardView {
                zoom: if zoom.is_finite() { zoom } else { 1.0 },
                pan_x: if pan_x.is_finite() { pan_x } else { 0.0 },
                pan_y: if pan_y.is_finite() { pan_y } else { 0.0 },
            };
        }
        if let Some(o) = params.get("opacity").and_then(|x| x.as_f64()) {
            self.state.opacity = o.clamp(0.2, 1.0);
        }
        if let Some(t) = params.get("alwaysOnTop").and_then(|x| x.as_bool()) {
            self.state.always_on_top = t;
        }
        if let Some(w) = params.get("window").and_then(|x| x.as_object()) {
            let x = w.get("x").and_then(|v| v.as_i64()).unwrap_or(0) as i32;
            let y = w.get("y").and_then(|v| v.as_i64()).unwrap_or(0) as i32;
            let width = w.get("width").and_then(|v| v.as_u64()).unwrap_or(640).clamp(260, 7680) as u32;
            let height = w.get("height").and_then(|v| v.as_u64()).unwrap_or(460).clamp(200, 4320) as u32;
            self.state.window = Some(WindowRect { x, y, width, height });
        } else if params.get("window").map(|v| v.is_null()).unwrap_or(false) {
            self.state.window = None;
        }
        self.persist()?;
        self.bump_rev();
        Ok(SaveLayoutResult::Saved { count: self.state.items.len(), rev: self.rev })
    }

    pub fn set_window(&mut self, params: &Value) -> Result<(), String> {
        let x = params.get("x").and_then(|v| v.as_i64()).unwrap_or(0) as i32;
        let y = params.get("y").and_then(|v| v.as_i64()).unwrap_or(0) as i32;
        let width = params.get("width").and_then(|v| v.as_u64()).unwrap_or(640).clamp(260, 7680) as u32;
        let height = params.get("height").and_then(|v| v.as_u64()).unwrap_or(460).clamp(200, 4320) as u32;
        self.state.window = Some(WindowRect { x, y, width, height });
        self.persist()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("artkit-rb-test-{tag}-{}-{}", std::process::id(), now_millis()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    const PNG_1X1: &str = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";

    #[test]
    fn add_layout_persist_and_remove() {
        let dir = temp("crud");
        let mut b = Board::open(&dir).unwrap();
        let item = b.add_data_url(PNG_1X1, "红点").unwrap();
        assert_eq!((item.width, item.height), (1, 1));
        assert!(item.data_url.starts_with("data:image/png;base64,"));
        b.save_layout(&serde_json::json!({
            "items": [{"id": item.id, "x": 30, "y": 40, "scale": 2.5, "z": 3}],
            "view": {"zoom": 1.25, "panX": -10, "panY": 6},
            "opacity": 0.75,
            "alwaysOnTop": false,
            "window": {"x": 100, "y": 120, "width": 700, "height": 500}
        }))
        .unwrap();
        // 重新打开模拟重启
        let b2 = Board::open(&dir).unwrap();
        let snap = b2.snapshot();
        assert_eq!(snap["items"][0]["x"], 30.0);
        assert_eq!(snap["items"][0]["scale"], 2.5);
        assert_eq!(snap["view"]["zoom"], 1.25);
        assert_eq!(snap["opacity"], 0.75);
        assert_eq!(snap["alwaysOnTop"], false);
        assert_eq!(snap["window"]["width"], 700);
        assert!(snap["items"][0]["dataUrl"].as_str().unwrap().starts_with("data:image/png;base64,"));
        let mut b3 = b2;
        assert_eq!(b3.remove(&item.id).unwrap(), 1);
        assert_eq!(Board::open(&dir).unwrap().snapshot()["items"].as_array().unwrap().len(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_layout_preserves_items_added_by_other_windows() {
        let dir = temp("merge-layout");
        let mut b = Board::open(&dir).unwrap();
        let a = b.add_data_url(PNG_1X1, "a").unwrap();
        let b_item = b.add_data_url(PNG_1X1, "b").unwrap();
        // 旧窗口只认识 a；b 是搜索浮窗刚加的，保存 a 的布局时不能删掉 b。
        b.save_layout(&serde_json::json!({
            "items": [{"id": a.id, "x": 12, "y": 34, "scale": 1.0, "z": 1}]
        }))
        .unwrap();
        let state = b.snapshot();
        let items = state["items"].as_array().unwrap();
        assert_eq!(items.len(), 2);
        let sa = items.iter().find(|i| i["id"] == a.id.as_str()).unwrap();
        let sb = items.iter().find(|i| i["id"] == b_item.id.as_str()).unwrap();
        assert_eq!(sa["x"], 12.0);
        assert_eq!(sb["x"], b_item.x);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn snapshot_meta_omits_data_url_and_get_image_reads_one() {
        let dir = temp("meta-lite");
        let mut b = Board::open(&dir).unwrap();
        let item = b.add_data_url(PNG_1X1, "红点").unwrap();
        let meta = b.snapshot_meta();
        assert_eq!(meta["items"].as_array().unwrap().len(), 1);
        assert!(meta["items"][0].get("dataUrl").is_none());
        assert_eq!(meta["items"][0]["id"], item.id.as_str());
        assert!(meta["rev"].as_u64().is_some());
        assert!(b.snapshot()["items"][0]["dataUrl"].as_str().unwrap().starts_with("data:image/png;base64,"));
        assert!(b.image_data_url(&item.id).unwrap().starts_with("data:image/png;base64,"));
        assert!(b.image_data_url("not-exist").is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn layout_save_rejects_stale_rev() {
        let dir = temp("rev-conflict");
        let mut b = Board::open(&dir).unwrap();
        let item = b.add_data_url(PNG_1X1, "红点").unwrap();
        let id = item.id.clone();
        let rev1 = b.rev();
        let first = b
            .save_layout_versioned(&serde_json::json!({
                "items": [{"id": id, "x": 10, "y": 20, "scale": 1, "z": 1}],
                "rev": rev1,
            }))
            .unwrap();
        let rev2 = match first {
            SaveLayoutResult::Saved { rev, .. } => rev,
            SaveLayoutResult::Conflict { .. } => panic!("首次保存不应冲突"),
        };
        assert_ne!(rev2, rev1);
        // 另一个窗口仍带着旧 rev 保存：必须被拒绝，不能覆盖最新坐标。
        let stale = b
            .save_layout_versioned(&serde_json::json!({
                "items": [{"id": id, "x": 99, "y": 99, "scale": 1, "z": 1}],
                "rev": rev1,
            }))
            .unwrap();
        assert!(matches!(stale, SaveLayoutResult::Conflict { rev } if rev == rev2));
        let snap = b.snapshot();
        assert_eq!(snap["items"][0]["x"], 10.0);
        // 旧调用不带 rev 仍保持兼容并推进修订号。
        b.save_layout(&serde_json::json!({
            "items": [{"id": id, "x": 30, "y": 40}],
        }))
        .unwrap();
        assert_eq!(b.snapshot()["items"][0]["x"], 30.0);
        assert_ne!(b.rev(), rev2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn remote_image_keeps_source_meta() {
        let dir = temp("meta");
        let mut b = Board::open(&dir).unwrap();
        let png = base64::engine::general_purpose::STANDARD.decode(PNG_1X1.split_once(',').unwrap().1).unwrap();
        let item = b
            .add_remote_bytes(
                png.clone(),
                "龙",
                ItemMeta {
                    source: "pixiv".into(),
                    author: "画师甲".into(),
                    author_url: "https://www.pixiv.net/users/7".into(),
                    page_url: "https://www.pixiv.net/artworks/100".into(),
                    license: "版权归作者所有（以作品页为准）".into(),
                },
            )
            .unwrap();
        assert_eq!(item.author, "画师甲");
        assert_eq!(item.source, "pixiv");
        assert_eq!((item.width, item.height), (1, 1));
        let snap = Board::open(&dir).unwrap().snapshot();
        assert_eq!(snap["items"][0]["source"], "pixiv");
        assert_eq!(snap["items"][0]["author"], "画师甲");
        assert_eq!(snap["items"][0]["authorUrl"], "https://www.pixiv.net/users/7");
        assert_eq!(snap["items"][0]["pageUrl"], "https://www.pixiv.net/artworks/100");
        // 非 http(s) 链接被清空，不会写进 board.json
        let it2 = b.add_remote_bytes(png, "x", ItemMeta { page_url: "javascript:alert(1)".into(), author_url: "file:///c:/x".into(), ..Default::default() }).unwrap();
        assert_eq!(it2.page_url, "");
        assert_eq!(it2.author_url, "");
        // 本地导入 / 粘贴的条目没有来源信息
        assert_eq!(it2.source, "");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rejects_non_image_bytes() {
        let dir = temp("bad");
        let mut b = Board::open(&dir).unwrap();
        assert!(b.add_data_url("data:text/plain;base64,aGVsbG8=", "x.txt").is_err());
        assert!(b.add_path("Z:/no/such/file.png").is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn migrates_legacy_single_board() {
        let dir = temp("legacy");
        let board_root = dir.join("board");
        let images = board_root.join("images");
        std::fs::create_dir_all(&images).unwrap();
        let file = "img-legacy.png";
        let png = base64::engine::general_purpose::STANDARD.decode(PNG_1X1.split_once(',').unwrap().1).unwrap();
        std::fs::write(images.join(file), &png).unwrap();
        let legacy = serde_json::json!({
            "items": [{ "id": "img-legacy", "file": file, "name": "旧图", "mime": "image/png", "width": 1, "height": 1, "scale": 1.0, "z": 1.0 }],
            "view": { "zoom": 1.3, "panX": 12.0, "panY": -4.0 },
            "opacity": 0.8,
            "alwaysOnTop": true
        });
        std::fs::write(board_root.join("board.json"), serde_json::to_string_pretty(&legacy).unwrap()).unwrap();

        let b = Board::open(&dir).unwrap();
        let snap = b.snapshot();
        assert_eq!(snap["boardId"], "board-1");
        assert_eq!(snap["boardName"], "默认画布");
        assert_eq!(snap["items"].as_array().unwrap().len(), 1);
        assert_eq!(snap["items"][0]["name"], "旧图");
        assert_eq!(snap["view"]["zoom"], 1.3);
        assert!(snap["items"][0]["dataUrl"].as_str().unwrap().starts_with("data:image/png;base64,"));
        assert!(dir.join("board/boards/board-1/images/img-legacy.png").is_file());
        assert!(!board_root.join("images").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn multi_board_create_open_rename_delete_keeps_data_isolated() {
        let dir = temp("multi");
        let mut b = Board::open(&dir).unwrap();
        let first = b.add_data_url(PNG_1X1, "第一张").unwrap();
        assert_eq!(b.snapshot()["boardId"], "board-1");

        let mut snap = b.create_board("场景参考").unwrap();
        assert_eq!(snap["boardName"], "场景参考");
        let second_id = snap["boardId"].as_str().unwrap().to_string();
        assert_ne!(second_id, "board-1");
        assert_eq!(snap["items"].as_array().unwrap().len(), 0);
        let second = b.add_data_url(PNG_1X1, "第二张").unwrap();
        assert_ne!(first.id, second.id);

        let list = b.list_boards();
        let boards = list["boards"].as_array().unwrap();
        assert_eq!(boards.len(), 2);
        let row1 = boards.iter().find(|x| x["id"] == "board-1").unwrap();
        let row2 = boards.iter().find(|x| x["id"] == second_id).unwrap();
        assert_eq!(row1["itemCount"], 1);
        assert_eq!(row2["itemCount"], 1);
        assert_eq!(row2["active"], true);

        // 打开旧画布，数据互不影响
        let snap1 = b.open_board("board-1").unwrap();
        assert_eq!(snap1["items"][0]["name"], "第一张");
        assert_eq!(snap1["items"].as_array().unwrap().len(), 1);

        let renamed = b.rename_board(None, "人物参考").unwrap();
        assert_eq!(renamed["boardName"], "人物参考");

        // 删除当前画布后自动切到剩余画布并保留其数据
        let after = b.delete_board("board-1").unwrap();
        assert_eq!(after["boardId"], second_id);
        assert_eq!(after["items"][0]["name"], "第二张");
        assert_eq!(b.list_boards()["boards"].as_array().unwrap().len(), 1);
        assert!(b.delete_board(&second_id).is_err());
        assert!(b.open_board("../board-1").is_err());
        assert!(b.create_board("  ").is_err());

        // 重启后仍保留激活画布与内容
        let reopened = Board::open(&dir).unwrap();
        assert_eq!(reopened.snapshot()["boardId"], second_id);
        assert_eq!(reopened.snapshot()["items"][0]["name"], "第二张");
        let _ = std::fs::remove_dir_all(&dir);
    }
}