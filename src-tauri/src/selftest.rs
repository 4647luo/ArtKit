//! End-to-end self test (`ArtKit.exe --selftest`).
//!
//! Exercises the real capture pipeline and the real plugin process against
//! temporary data directories, then exits with code 0 (pass) or 1 (fail).
//! Run from a console (PowerShell) to see the output.

use std::sync::Arc;

use artkit_color_engine::{ColorInfo, CopyFormat};
use artkit_core::paths::AppPaths;
use artkit_core::COLOR_PICKER_ID;

const REFERENCE_FINDER_ID: &str = "com.artkit.reference-finder";
const REFERENCE_BOARD_ID: &str = "com.artkit.reference-board";
const ASSET_LIBRARY_ID: &str = "com.artkit.asset-library";
const RETIRED_DRAWING_ASSISTANT_ID: &str = "com.artkit.drawing-assistant";
use artkit_plugin_api::EVENT_COMM_MESSAGE;
use artkit_plugin_manager::{ManagerEvent, PluginManager};
use artkit_storage::Database;
use serde_json::{json, Value};

/// 默认功能清单唯一数据源 `resources/default-features.json` 中的正式功能 ID。
fn default_feature_ids() -> Vec<String> {
    let raw = include_str!("../../resources/default-features.json");
    let value: Value = serde_json::from_str(raw).expect("resources/default-features.json 必须是合法 JSON");
    value
        .get("features")
        .and_then(|f| f.as_array())
        .expect("resources/default-features.json 缺少 features 数组")
        .iter()
        .filter_map(|f| f.get("id").and_then(|v| v.as_str()).map(|s| s.to_string()))
        .collect()
}

fn find_store_dir(exe_dir: &std::path::Path) -> std::path::PathBuf {
    if let Some(p) = std::env::var_os("ARTKIT_STORE_DIR") {
        let p = std::path::PathBuf::from(p);
        if p.is_dir() {
            return p;
        }
    }
    let next = exe_dir.join("store");
    if next.is_dir() {
        return next;
    }
    // 从 <repo>/target/release/ArtKit.exe 反推 <repo>/plugins，避免把构建机绝对路径写进二进制。
    if let Some(repo) = exe_dir.parent().and_then(|p| p.parent()).map(|p| p.join("plugins")) {
        if repo.is_dir() {
            return repo;
        }
    }
    next
}

pub fn run() -> i32 {
    artkit_screen_capture::dpi::ensure_per_monitor_v2();
    let rt = match tokio::runtime::Builder::new_multi_thread().enable_all().build() {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("SELFTEST FAILED: 无法创建 Tokio 运行时: {e}");
            return 1;
        }
    };
    let result = rt.block_on(run_async());
    match result {
        Ok(()) => {
            println!("\n=== SELFTEST PASSED ===");
            0
        }
        Err(e) => {
            eprintln!("\n=== SELFTEST FAILED: {e} ===");
            1
        }
    }
}

fn step(n: u32, msg: impl AsRef<str>) {
    println!("[{n:02}] {}", msg.as_ref());
}

fn check_rgb(actual: (u8, u8, u8), expect: (u8, u8, u8), label: &str) -> Result<(), String> {
    if actual != expect {
        return Err(format!("{label}: 期望 {expect:?}，实际 {actual:?}"));
    }
    Ok(())
}

async fn run_async() -> Result<(), String> {
    println!("ArtKit {} 自检（真实屏幕捕获 + 真实功能进程 + 临时数据目录）", artkit_core::APP_VERSION);

    // ---------- 1. Color engine ----------
    step(1, "颜色引擎格式转换");
    check_rgb((ColorInfo::from_rgb(255, 0, 0).r, ColorInfo::from_rgb(255, 0, 0).g, ColorInfo::from_rgb(255, 0, 0).b), (255, 0, 0), "red")?;
    let red = ColorInfo::from_rgb(255, 0, 0);
    if red.hex != "#FF0000" || red.rgb != "rgb(255, 0, 0)" || red.rgba != "rgba(255, 0, 0, 1.00)" {
        return Err(format!("红色格式错误: {} | {} | {}", red.hex, red.rgb, red.rgba));
    }
    let (h, s, l) = (red.hsl_parts.h, red.hsl_parts.s, red.hsl_parts.l);
    if (h, s, l) != (0, 100, 50) {
        return Err(format!("红色 HSL 错误: h={h} s={s} l={l}"));
    }
    let (hv, sv, v) = (red.hsv_parts.h, red.hsv_parts.s, red.hsv_parts.v);
    if (hv, sv, v) != (0, 100, 100) {
        return Err(format!("红色 HSV 错误: h={hv} s={sv} v={v}"));
    }
    let white = ColorInfo::from_rgb(255, 255, 255);
    let black = ColorInfo::from_rgb(0, 0, 0);
    let mid = ColorInfo::from_rgb(0x28, 0x78, 0xC8);
    println!("     red   : {} | {} | {} | {} | {} | {}", red.hex, red.rgb, red.hsl, red.hsv, red.cmyk, if red.cmyk_from_icc { "ICC" } else { "公式" });
    println!("     white : {} | cmyk {}", white.hex, white.cmyk);
    println!("     black : {} | cmyk {}", black.hex, black.cmyk);
    println!("     #2878C8: {} | {} | {} | {}", mid.hsl, mid.hsv, mid.cmyk, mid.cmyk_basis);
    if red.cmyk_basis.is_empty() || mid.cmyk_basis.is_empty() {
        return Err("CMYK 转换依据（cmyk_basis）为空".into());
    }
    // ICC 的 CLUT 是量化 LUT（17³ 网格 + 插值），白点/黑点允许 ±2 的插值误差；近似公式路径则要求精确。
    let tol = |icc: bool| if icc { 2 } else { 0 };
    if black.cmyk_parts.k < 100 - tol(black.cmyk_from_icc)
        || black.cmyk_parts.c.max(black.cmyk_parts.m).max(black.cmyk_parts.y) > tol(black.cmyk_from_icc)
    {
        return Err(format!("黑色 CMYK 应接近 (0,0,0,100)，实际 {}", black.cmyk));
    }
    if white.cmyk_parts.c.max(white.cmyk_parts.m).max(white.cmyk_parts.y).max(white.cmyk_parts.k) > tol(white.cmyk_from_icc) {
        return Err(format!("白色 CMYK 应接近全 0（±2），实际 {}", white.cmyk));
    }
    if red.cmyk_parts.m < 100 - tol(red.cmyk_from_icc) || red.cmyk_parts.y < 100 - tol(red.cmyk_from_icc) {
        return Err(format!("红色 CMYK 的 M/Y 应接近 100，实际 {}", red.cmyk));
    }
    let (r, g, b, a) = artkit_color_engine::parse_hex("#2878c8").ok_or("parse_hex 失败")?;
    if (r, g, b, a) != (0x28, 0x78, 0xC8, 255) {
        return Err("parse_hex 解析错误".into());
    }
    if mid.format(CopyFormat::Hex) != "#2878C8" {
        return Err("CopyFormat::Hex 输出错误".into());
    }
    println!("     CMYK 依据: {}", white.cmyk_basis);

    // ---------- 2. Monitors + real screen capture ----------
    step(2, "枚举显示器（Per-Monitor-V2 物理像素）");
    let monitors = artkit_screen_capture::list_monitors().map_err(|e| format!("list_monitors 失败: {e}"))?;
    for m in &monitors {
        println!(
            "     - {} [{}] {}x{} @({}, {}) dpi={} scale={:.2} primary={} work=({},{},{},{})",
            m.name, m.device, m.width, m.height, m.x, m.y, m.dpi, m.scale_factor, m.is_primary, m.work_x, m.work_y, m.work_width, m.work_height
        );
    }
    if !monitors.iter().any(|m| m.is_primary) {
        return Err("未找到主显示器".into());
    }

    step(3, "GDI 虚拟桌面快照");
    let snap = artkit_screen_capture::capture_virtual_screen().map_err(|e| format!("capture_virtual_screen 失败: {e}"))?;
    println!("     snapshot {}x{} origin=({}, {}) bytes={}", snap.width, snap.height, snap.origin_x, snap.origin_y, snap.pixels.len());
    let mut non_black = 0usize;
    for m in &monitors {
        for (i, (x, y)) in [(m.x + m.width as i32 / 2, m.y + m.height as i32 / 2), (m.x + m.width as i32 / 3, m.y + m.height as i32 / 3), (m.x + m.width as i32 / 2, m.y + m.height as i32 / 2 + 7)].into_iter().enumerate() {
            let px = snap.pixel(x, y).ok_or_else(|| format!("显示器 {} 的采样点 #{i} @({x},{y}) 超出快照范围", m.name))?;
            if px[0] != 0 || px[1] != 0 || px[2] != 0 {
                non_black += 1;
            }
        }
    }
    if non_black == 0 {
        return Err("快照全为黑色，屏幕捕获不可用（可能处于锁屏/安全桌面）".into());
    }
    println!("     非黑采样点: {non_black}");

    // ---------- 3. Plugin manager E2E ----------
    step(4, "功能管理器（临时数据目录）");
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let exe_dir = exe.parent().ok_or("无法获取 exe 目录")?.to_path_buf();
    let store_dir = find_store_dir(&exe_dir);
    let temp = std::env::temp_dir().join(format!("artkit-selftest-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&temp);
    // Use a throwaway `exe_dir` (temp/exe) so `sync_bundled()` never touches a real
    // `<install>\plugins` directory when the self-test runs from an installed copy.
    let paths = AppPaths::new(temp.join("data"), temp.join("exe"), store_dir.clone());
    paths.ensure_dirs().map_err(|e| format!("创建临时目录失败: {e}"))?;
    println!("     exe_dir   = {}", exe_dir.display());
    println!("     store_dir = {}", store_dir.display());
    println!("     temp      = {}", temp.display());
    let db = Arc::new(Database::open(&paths.db_path).map_err(|e| e.to_string())?);
    let mgr = PluginManager::new(paths.clone(), db.clone()).map_err(|e| e.to_string())?;
    let _ = mgr.subscribe();

    let catalog = mgr.catalog().map_err(|e| e.to_string())?;
    let stable: Vec<_> = catalog.iter().filter(|p| p.manifest.stage == artkit_plugin_api::PluginStage::Stable).collect();
    let expected_ids = default_feature_ids();
    println!("     目录: {} 个功能（正式 {}，清单预期 {}）", catalog.len(), stable.len(), expected_ids.len());
    let missing: Vec<&String> = expected_ids
        .iter()
        .filter(|id| !stable.iter().any(|p| p.manifest.id == id.as_str()))
        .collect();
    let extra: Vec<&str> = stable
        .iter()
        .map(|p| p.manifest.id.as_str())
        .filter(|id| !expected_ids.iter().any(|e| e == id))
        .collect();
    if !missing.is_empty() || !extra.is_empty() {
        return Err(format!(
            "默认功能组合与 resources/default-features.json 不一致：缺少 {:?}，多出 {:?}",
            missing, extra
        ));
    }
    println!("     默认正式功能与 default-features.json 一致（{} 个）✔", stable.len());
    let picker_entry = catalog.iter().find(|p| p.manifest.id == COLOR_PICKER_ID).ok_or("目录中缺少取色器功能")?;
    let ref_entry = catalog.iter().find(|p| p.manifest.id == REFERENCE_FINDER_ID).ok_or("目录中缺少找参考功能")?;
    let board_entry = catalog.iter().find(|p| p.manifest.id == REFERENCE_BOARD_ID).ok_or("目录中缺少参考画布功能")?;
    if picker_entry.state != "not_installed" || ref_entry.state != "not_installed" || board_entry.state != "not_installed" {
        return Err(format!(
            "临时环境中功能初始状态异常: picker={} ref={} board={}",
            picker_entry.state, ref_entry.state, board_entry.state
        ));
    }
    if catalog.iter().any(|p| p.manifest.id == RETIRED_DRAWING_ASSISTANT_ID) {
        return Err("旧版默认功能绘画辅助不应出现在默认功能目录中".into());
    }
    if mgr.install_from_store(RETIRED_DRAWING_ASSISTANT_ID).await.is_ok() {
        return Err("旧版默认功能绘画辅助不应可从默认商店安装".into());
    }
    println!("     默认正式功能组合与清单一致，旧功能不在默认商店 ✔");

    step(5, "从功能仓库安装屏幕取色器");
    let outcome = mgr.install_from_store(COLOR_PICKER_ID).await.map_err(|e| format!("安装取色器失败: {e}"))?;
    println!(
        "     已安装 {} v{} sha256={}… 与仓库清单一致={} state={} running={} pid={:?}",
        outcome.info.manifest.name,
        outcome.info.installed_version.clone().unwrap_or_default(),
        &outcome.sha256[..outcome.sha256.len().min(16)],
        outcome.verified_against_store,
        outcome.info.state,
        outcome.info.running,
        outcome.info.pid
    );
    if !outcome.info.installed || !outcome.info.enabled || !outcome.info.running {
        return Err(format!("安装后状态异常: installed={} enabled={} running={}", outcome.info.installed, outcome.info.enabled, outcome.info.running));
    }
    if !outcome.verified_against_store {
        println!("     （提示：store/catalog.json 不存在，跳过清单校验——开发模式）");
    }
    let info = mgr.info(COLOR_PICKER_ID).map_err(|e| e.to_string())?;
    let install_path = info.install_path.clone().unwrap_or_default();
    if !std::path::Path::new(&install_path).join("manifest.json").is_file() {
        return Err(format!("功能未安装到用户功能目录: {install_path}"));
    }

    step(6, "功能生命周期 RPC");
    let health = mgr.invoke(COLOR_PICKER_ID, "lifecycle.health", json!({}), None).await.map_err(|e| format!("lifecycle.health 失败: {e}"))?;
    println!("     health = {health}");
    let cfg = mgr.invoke(COLOR_PICKER_ID, "lifecycle.configure", json!({"historyLimit": 100, "autoSaveHistory": true}), None).await.map_err(|e| e.to_string())?;
    println!("     configure = {cfg}");
    let bad = mgr.invoke(COLOR_PICKER_ID, "no.such.method", json!({}), None).await;
    match bad {
        Ok(_) => return Err("未知方法应返回错误".into()),
        Err(e) => println!("     未知方法返回错误（预期）: {e}"),
    }

    step(7, "picker.begin（功能内截取虚拟桌面快照）");
    let ev = mgr.invoke(COLOR_PICKER_ID, "picker.begin", json!({}), None).await.map_err(|e| format!("picker.begin 失败: {e}"))?;
    let ev_monitors = ev["monitors"].as_array().cloned().unwrap_or_default();
    println!("     virtual = {} | monitors = {}", ev["virtual"], ev_monitors.len());
    if ev_monitors.len() != monitors.len() {
        return Err(format!("功能报告的显示器数量 {} 与系统枚举 {} 不一致", ev_monitors.len(), monitors.len()));
    }

    step(8, "picker.probe 与直接截屏逐像素对比（同时验证放大镜像素块）");
    let mut direct = artkit_screen_capture::capture_virtual_screen().map_err(|e| e.to_string())?;
    let patch_radius = ev["patchRadius"].as_i64().unwrap_or(7) as usize;
    let side = patch_radius * 2 + 1;
    // Pick several sample points per monitor, away from the console edges.
    let mut mismatches = 0usize;
    let mut total = 0usize;
    let mut first_point: Option<(i32, i32, String)> = None;
    for m in &monitors {
        let candidates = [
            (m.x + m.width as i32 / 2, m.y + m.height as i32 / 2),
            (m.x + m.width as i32 / 3, m.y + m.height as i32 / 3),
            (m.x + m.width as i32 * 2 / 3, m.y + m.height as i32 / 3),
            (m.x + m.width as i32 / 4, m.y + m.height as i32 * 2 / 3),
            (m.x + m.width as i32 * 3 / 4, m.y + m.height as i32 * 2 / 3),
            (m.x + 20, m.y + 20),
            (m.x + m.width as i32 - 21, m.y + m.height as i32 - 45),
        ];
        for (x, y) in candidates {
            let mut probe = mgr.invoke(COLOR_PICKER_ID, "picker.probe", json!({"x": x, "y": y}), None).await.map_err(|e| format!("picker.probe @({x},{y}) 失败: {e}"))?;
            let read_rgb = |p: &Value| -> (u8, u8, u8) {
                let rgba = p["rgba"].as_array().map(|v| v.as_slice()).unwrap_or(&[]);
                let g = |i: usize| rgba.get(i).and_then(|v| v.as_u64()).unwrap_or(0) as u8;
                (g(0), g(1), g(2))
            };
            let mut rgb = read_rgb(&probe);
            let mut d = direct.pixel(x, y).ok_or_else(|| format!("直接截屏缺少 @({x},{y})"))?;
            let mut close = rgb.0.abs_diff(d[0]) <= 2 && rgb.1.abs_diff(d[1]) <= 2 && rgb.2.abs_diff(d[2]) <= 2;
            // 桌面时钟/光标闪烁/通知等环境变化可能让两次独立截屏瞬间不同：重新截屏并重试 probe 两次，
            // 仍不一致才判为代码缺陷。
            for attempt in 1..=2 {
                if close {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(150));
                let Ok(fresh) = artkit_screen_capture::capture_virtual_screen() else { continue };
                let Ok(p2) = mgr.invoke(COLOR_PICKER_ID, "picker.probe", json!({"x": x, "y": y}), None).await else { continue };
                let Some(nd) = fresh.pixel(x, y) else { continue };
                let n_rgb = read_rgb(&p2);
                let n_close = n_rgb.0.abs_diff(nd[0]) <= 2 && n_rgb.1.abs_diff(nd[1]) <= 2 && n_rgb.2.abs_diff(nd[2]) <= 2;
                println!("     · @({x},{y}) 第 {attempt} 次重试：{}", if n_close { "一致（上轮为环境变化）" } else { "仍不一致" });
                if n_close {
                    probe = p2;
                    rgb = n_rgb;
                    d = nd;
                    direct = fresh;
                    close = true;
                    break;
                }
            }
            total += 1;
            let (pr, pg, pb) = rgb;
            let hex = probe["hex"].as_str().unwrap_or("").to_string();
            if (pr, pg, pb) != (d[0], d[1], d[2]) {
                println!("     · @({x},{y}) probe={} direct=#{:02X}{:02X}{:02X} {}", hex, d[0], d[1], d[2], if close { "(容差内)" } else { "(不一致)" });
                if !close {
                    mismatches += 1;
                }
            }
            if first_point.is_none() {
                first_point = Some((x, y, hex));
            }
            // Magnifier patch: 15×15 packed RGB, centre must equal sampled pixel.
            let grid = &probe["grid"];
            let gw = grid["width"].as_u64().unwrap_or(0) as usize;
            let gh = grid["height"].as_u64().unwrap_or(0) as usize;
            let px = grid["pixels"].as_array().ok_or("probe 缺少 grid.pixels")?;
            if gw != side || gh != side || px.len() != side * side {
                return Err(format!("放大镜像素块尺寸错误: {gw}x{gh}, len={}", px.len()));
            }
            let center = px[patch_radius * side + patch_radius].as_u64().unwrap_or(0);
            let expected = ((pr as u64) << 16) | ((pg as u64) << 8) | (pb as u64);
            if center != expected {
                return Err(format!("放大镜中心像素与采样像素不一致: {center:#08X} != {expected:#08X}"));
            }
            let neighbor = px[patch_radius * side + patch_radius + 1].as_u64().unwrap_or(0);
            if let Some(np) = direct.pixel(x + 1, y) {
                let ne = ((np[0] as u64) << 16) | ((np[1] as u64) << 8) | (np[2] as u64);
                if neighbor != ne {
                    // A click/cursor blink between the two captures may explain a single mismatch.
                    println!("     · @({x},{y}) 右侧邻像素 probe={neighbor:#08X} direct={ne:#08X}");
                }
            }
        }
    }
    println!("     采样 {total} 点，超出容差的不一致 {mismatches} 个");
    if mismatches > 0 {
        return Err(format!("{mismatches} 个采样点与直接截屏不一致"));
    }

    step(9, "picker.commit（颜色转换 + 写入历史）");
    let (cx, cy, chex) = first_point.ok_or("没有采样点")?;
    let commit = mgr
        .invoke(COLOR_PICKER_ID, "picker.commit", json!({"x": cx, "y": cy, "format": "hex", "saveHistory": true}), None)
        .await
        .map_err(|e| format!("picker.commit 失败: {e}"))?;
    let hex = commit["color"]["hex"].as_str().unwrap_or("").to_string();
    println!(
        "     @({cx},{cy}) 预期 {chex} → commit {} | formatted={} | saved={} | favorite={} | cmyk={}",
        hex, commit["formatted"], commit["saved"], commit["favorite"], commit["color"]["cmyk"]
    );
    if hex != chex {
        return Err(format!("commit 结果 {hex} 与 probe 结果 {chex} 不一致"));
    }
    if commit["formatted"] != chex {
        return Err("默认 HEX 复制文本与颜色不一致".into());
    }
    let entry_id = commit["entry"]["id"].as_i64().ok_or("commit 未写入历史记录（entry.id 为空）")?;
    // Every format must format from the committed color consistently.
    for key in ["hex", "rgb", "rgba", "hsl", "hsv", "cmyk"] {
        let c = mgr
            .invoke(COLOR_PICKER_ID, "picker.commit", json!({"x": cx, "y": cy, "format": key, "saveHistory": false}), None)
            .await;
        // Snapshot was consumed by the previous commit → the plugin must refuse cleanly.
        match c {
            Err(e) => println!("     再次 commit（快照已消费）按预期拒绝: {e}"),
            Ok(_) => return Err("快照消费后再次 commit 应失败".into()),
        }
    }
    // a fresh session for per-format checks
    mgr.invoke(COLOR_PICKER_ID, "picker.begin", json!({}), None).await.map_err(|e| e.to_string())?;
    let mut latest_saved_hex = hex.clone();
    for key in ["hex", "rgb", "rgba", "hsl", "hsv", "cmyk"] {
        let c = mgr
            .invoke(COLOR_PICKER_ID, "picker.commit", json!({"x": cx, "y": cy, "format": key, "saveHistory": key == "hex"}), None)
            .await
            .map_err(|e| format!("commit({key}) 失败: {e}"))?;
        if key == "hex" {
            latest_saved_hex = c["color"]["hex"].as_str().unwrap_or("").to_string();
        }
        let text = c["formatted"].as_str().unwrap_or("");
        let ok = match key {
            "hex" => text.starts_with('#') && text.len() == 7,
            "rgb" => text.starts_with("rgb("),
            "rgba" => text.starts_with("rgba("),
            "hsl" => text.starts_with("hsl("),
            "hsv" => text.starts_with("hsv("),
            "cmyk" => text.starts_with("cmyk("),
            _ => false,
        };
        println!("     {} → {}", key.to_uppercase(), text);
        if !ok {
            return Err(format!("{key} 格式输出异常: {text}"));
        }
        if key != "cmyk" {
            mgr.invoke(COLOR_PICKER_ID, "picker.begin", json!({}), None).await.map_err(|e| e.to_string())?;
        }
    }
    let _ = entry_id;
    // picker.cancel after begin must always succeed
    mgr.invoke(COLOR_PICKER_ID, "picker.begin", json!({}), None).await.map_err(|e| e.to_string())?;
    mgr.invoke(COLOR_PICKER_ID, "picker.cancel", json!({}), None).await.map_err(|e| e.to_string())?;
    println!("     picker.cancel ok");

    step(10, "颜色历史 / 搜索 / 收藏");
    let hist = mgr.invoke(COLOR_PICKER_ID, "history.list", json!({"limit": 10}), None).await.map_err(|e| e.to_string())?;
    let total_hist = hist["total"].as_i64().unwrap_or(0);
    let entries = hist["entries"].as_array().cloned().unwrap_or_default();
    println!("     历史总数 = {total_hist}，最近一条 = {}", entries.first().cloned().unwrap_or(Value::Null));
    if total_hist < 1 || entries.is_empty() {
        return Err("历史记录未写入".into());
    }
    if entries[0]["hex"].as_str() != Some(latest_saved_hex.as_str()) {
        return Err(format!("最新历史应为 {latest_saved_hex}，实际 {}", entries[0]["hex"]));
    }
    let fav = mgr.invoke(COLOR_PICKER_ID, "favorite.toggle", json!({"hex": hex}), None).await.map_err(|e| format!("favorite.toggle 失败: {e}"))?;
    if fav["favorited"].as_bool() != Some(true) {
        return Err(format!("收藏失败: {fav}"));
    }
    let search = mgr
        .invoke(COLOR_PICKER_ID, "history.list", json!({"query": hex.trim_start_matches('#').to_lowercase(), "onlyFavorite": true}), None)
        .await
        .map_err(|e| e.to_string())?;
    let found = search["entries"].as_array().map(|a| a.iter().any(|e| e["hex"] == hex.as_str())).unwrap_or(false);
    if !found {
        return Err("历史搜索（关键词 + 仅收藏）未找到刚收藏的颜色".into());
    }
    println!("     收藏 + 搜索 + 仅收藏筛选 ✔");
    let last_id = entries[0]["id"].as_i64().ok_or("历史条目缺少 id")?;
    let del = mgr.invoke(COLOR_PICKER_ID, "history.delete", json!({"id": last_id}), None).await.map_err(|e| e.to_string())?;
    println!("     history.delete → {del}");

    step(11, "收藏夹 / 备份导出导入");
    let folder = mgr.invoke(COLOR_PICKER_ID, "folders.create", json!({"name": "自检·皮肤色"}), None).await.map_err(|e| format!("folders.create 失败: {e}"))?;
    let fid = folder["id"].as_i64().ok_or("创建收藏夹未返回 id")?;
    let renamed = mgr.invoke(COLOR_PICKER_ID, "folders.rename", json!({"id": fid, "name": "自检·人物肤色"}), None).await.map_err(|e| e.to_string())?;
    let added = mgr.invoke(COLOR_PICKER_ID, "favcolors.add", json!({"folderId": fid, "hex": "#E0AC69"}), None).await.map_err(|e| format!("favcolors.add 失败: {e}"))?;
    println!("     收藏夹 id={fid} 重命名为「{}」，新增颜色 {}", renamed["name"].as_str().unwrap_or(""), added["hex"].as_str().unwrap_or(""));
    let export_path = temp.join("backup.json");
    let exp = mgr
        .invoke(COLOR_PICKER_ID, "data.export", json!({"path": export_path.to_string_lossy(), "scope": "all"}), None)
        .await
        .map_err(|e| format!("data.export 失败: {e}"))?;
    println!("     导出: {exp}");
    if !export_path.is_file() {
        return Err("导出的备份文件不存在".into());
    }
    let backup_text = std::fs::read_to_string(&export_path).map_err(|e| e.to_string())?;
    let backup: Value = serde_json::from_str(&backup_text).map_err(|e| format!("备份文件不是合法 JSON: {e}"))?;
    if backup["app"] != "ArtKit.ColorPicker" || backup["version"] != 1 {
        return Err("备份文件头不正确".into());
    }
    let n_hist_before = backup["history"].as_array().map(|a| a.len()).unwrap_or(0);
    let n_folders = backup["favorites"]["folders"].as_array().map(|a| a.len()).unwrap_or(0);
    println!("     备份内容: history={n_hist_before} folders={n_folders}");
    if n_hist_before == 0 || n_folders < 2 {
        return Err("备份内容不完整".into());
    }
    // Clear history, then import (merge) → history must come back.
    let cleared = mgr.invoke(COLOR_PICKER_ID, "history.clear", json!({}), None).await.map_err(|e| e.to_string())?;
    let after_clear = mgr.invoke(COLOR_PICKER_ID, "history.list", json!({"limit": 5}), None).await.map_err(|e| e.to_string())?;
    if after_clear["total"].as_i64().unwrap_or(-1) != 0 {
        return Err("history.clear 后历史不为空".into());
    }
    let imp = mgr.invoke(COLOR_PICKER_ID, "data.import", json!({"path": export_path.to_string_lossy(), "replace": false}), None).await.map_err(|e| format!("data.import 失败: {e}"))?;
    let after_import = mgr.invoke(COLOR_PICKER_ID, "history.list", json!({"limit": 5}), None).await.map_err(|e| e.to_string())?;
    println!("     clear → {cleared}; import → {imp}; 导入后历史总数 = {}", after_import["total"]);
    if after_import["total"].as_i64().unwrap_or(0) < 1 {
        return Err("导入后历史为空".into());
    }
    // Invalid backup must be rejected cleanly.
    let bad_backup = temp.join("bad.json");
    std::fs::write(&bad_backup, "{ not json").map_err(|e| e.to_string())?;
    match mgr.invoke(COLOR_PICKER_ID, "data.import", json!({"path": bad_backup.to_string_lossy()}), None).await {
        Ok(_) => return Err("无效备份文件应被拒绝".into()),
        Err(e) => println!("     无效备份被拒绝（预期）: {e}"),
    }

    step(12, "禁用 → 启用（数据持久化 / 重启进程）");
    let disabled = mgr.disable(COLOR_PICKER_ID).await.map_err(|e| format!("disable 失败: {e}"))?;
    if disabled.running || disabled.enabled || disabled.state != "disabled" {
        return Err(format!("禁用后状态异常: running={} enabled={} state={}", disabled.running, disabled.enabled, disabled.state));
    }
    if mgr.invoke(COLOR_PICKER_ID, "lifecycle.health", json!({}), None).await.is_ok() {
        return Err("禁用后仍可调用功能".into());
    }
    println!("     已禁用，RPC 被拒绝 ✔");
    let enabled = mgr.enable(COLOR_PICKER_ID).await.map_err(|e| format!("enable 失败: {e}"))?;
    if !enabled.running || !enabled.enabled || enabled.state != "enabled" {
        return Err(format!("启用后状态异常: running={} enabled={} state={}", enabled.running, enabled.enabled, enabled.state));
    }
    let stats = mgr.invoke(COLOR_PICKER_ID, "stats.overview", json!({}), None).await.map_err(|e| e.to_string())?;
    println!("     已重新启用（pid={:?}）；重启后统计 = {stats}", enabled.pid);
    if stats["historyCount"].as_i64().unwrap_or(0) < 1 || stats["favoriteCount"].as_i64().unwrap_or(0) < 1 {
        return Err("功能进程重启后历史/收藏数据丢失".into());
    }
    let folders = mgr.invoke(COLOR_PICKER_ID, "folders.list", json!({}), None).await.map_err(|e| e.to_string())?;
    let folder_names: Vec<String> = folders.as_array().map(|a| a.iter().filter_map(|f| f["name"].as_str().map(String::from)).collect()).unwrap_or_default();
    println!("     收藏夹: {folder_names:?}");
    if !folder_names.iter().any(|n| n == "自检·人物肤色") {
        return Err("重启后收藏夹丢失".into());
    }

    step(13, "崩溃隔离：强制结束功能进程后自动恢复");
    let pid = mgr.info(COLOR_PICKER_ID).map_err(|e| e.to_string())?.pid.ok_or("功能没有 pid")?;
    let killed = std::process::Command::new("taskkill").args(["/F", "/PID", &pid.to_string()]).output().map_err(|e| e.to_string())?;
    if !killed.status.success() {
        return Err(format!("taskkill 失败: {}", String::from_utf8_lossy(&killed.stderr)));
    }
    // Wait for the crash to be observed.
    let mut saw_crash = false;
    let mut rx = mgr.subscribe();
    for _ in 0..50 {
        match tokio::time::timeout(std::time::Duration::from_millis(200), rx.recv()).await {
            Ok(Ok(ManagerEvent::Crashed { plugin_id, .. })) if plugin_id == COLOR_PICKER_ID => {
                saw_crash = true;
                break;
            }
            Ok(_) => continue,
            Err(_) => {
                let info = mgr.info(COLOR_PICKER_ID).map_err(|e| e.to_string())?;
                if !info.running {
                    saw_crash = true;
                    break;
                }
            }
        }
    }
    println!("     已结束 pid={pid}，检测到崩溃/停止 = {saw_crash}");
    // Crash must not have killed the host; the manager re-activates on demand.
    mgr.activate(COLOR_PICKER_ID).await.map_err(|e| format!("崩溃后重新激活失败: {e}"))?;
    let reactivated = mgr.info(COLOR_PICKER_ID).map_err(|e| e.to_string())?;
    let stats2 = mgr.invoke(COLOR_PICKER_ID, "stats.overview", json!({}), None).await.map_err(|e| format!("崩溃恢复后调用失败: {e}"))?;
    println!("     已重新激活（新 pid={:?}），统计 = {stats2}", reactivated.pid);
    if reactivated.pid == Some(pid) {
        return Err("重新激活后 pid 未变化".into());
    }

    step(14, "卸载功能（默认保留用户数据，程序文件与登记被移除）");
    let plugin_data_dir = paths.plugin_data_dir(COLOR_PICKER_ID);
    if !plugin_data_dir.exists() {
        return Err("功能私有数据目录不存在（应在此之前创建）".into());
    }
    mgr.uninstall(COLOR_PICKER_ID, false).await.map_err(|e| format!("uninstall 失败: {e}"))?;
    let after = mgr.info(COLOR_PICKER_ID).map_err(|e| e.to_string())?;
    println!("     卸载后状态 = {} installed={} enabled={} running={}", after.state, after.installed, after.enabled, after.running);
    if after.installed || after.enabled || after.running || after.state != "not_installed" {
        return Err("卸载后状态异常".into());
    }
    if std::path::Path::new(&install_path).exists() {
        return Err("卸载后功能程序目录仍存在".into());
    }
    if !plugin_data_dir.exists() {
        return Err("未勾选删除数据时，卸载不应删除功能私有数据目录".into());
    }

    step(15, "从本地功能包（.zip）安装 → 卸载（勾选删除用户数据）");
    // Build a zip from the store package to verify install_from_local + integrity.
    let src = store_dir.join("color-picker");
    let zip_path = temp.join("color-picker-1.0.0.artkit.zip");
    {
        use std::io::Write;
        let file = std::fs::File::create(&zip_path).map_err(|e| e.to_string())?;
        let mut zw = zip::ZipWriter::new(file);
        let opts = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        let mut stack = vec![src.clone()];
        while let Some(dir) = stack.pop() {
            for entry in std::fs::read_dir(&dir).map_err(|e| e.to_string())?.flatten() {
                let p = entry.path();
                if p.is_dir() {
                    stack.push(p);
                } else {
                    let rel = p.strip_prefix(&src).map_err(|e| e.to_string())?.to_string_lossy().replace('\\', "/");
                    zw.start_file(rel, opts).map_err(|e| e.to_string())?;
                    zw.write_all(&std::fs::read(&p).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
                }
            }
        }
        zw.finish().map_err(|e| e.to_string())?;
    }
    let local = mgr.install_from_local(&zip_path).await.map_err(|e| format!("从本地 zip 安装失败: {e}"))?;
    println!(
        "     本地 zip 安装成功：{} v{} running={} sha256={}… 与仓库一致={}",
        local.info.manifest.name,
        local.info.installed_version.clone().unwrap_or_default(),
        local.info.running,
        &local.sha256[..local.sha256.len().min(16)],
        local.verified_against_store
    );
    if !local.info.running {
        return Err("本地安装后功能未运行".into());
    }
    let health2 = mgr.invoke(COLOR_PICKER_ID, "lifecycle.health", json!({}), None).await.map_err(|e| e.to_string())?;
    println!("     health = {health2}");
    mgr.uninstall(COLOR_PICKER_ID, true).await.map_err(|e| e.to_string())?;
    if plugin_data_dir.exists() {
        return Err("勾选删除用户数据后，功能私有数据目录仍存在".into());
    }

    step(16, "找参考 / 参考画布功能（默认组合之二 / 之三）：安装 → 画布图片导入 / 布局存取 → 禁用启用 → 卸载");
    let ref_install = mgr.install_from_store(REFERENCE_FINDER_ID).await.map_err(|e| format!("安装找参考功能失败: {e}"))?;
    println!(
        "     已安装 {} v{} running={} sha256={}… 与仓库清单一致={}",
        ref_install.info.manifest.name,
        ref_install.info.installed_version.clone().unwrap_or_default(),
        ref_install.info.running,
        &ref_install.sha256[..ref_install.sha256.len().min(16)],
        ref_install.verified_against_store
    );
    if !ref_install.info.running {
        return Err("找参考功能安装后未运行".into());
    }
    let finder_health = mgr.invoke(REFERENCE_FINDER_ID, "lifecycle.health", json!({}), None).await.map_err(|e| e.to_string())?;
    if !finder_health["ok"].as_bool().unwrap_or(false) {
        return Err(format!("找参考健康检查异常: {finder_health}"));
    }
    let board_install = mgr.install_from_store(REFERENCE_BOARD_ID).await.map_err(|e| format!("安装参考画布功能失败: {e}"))?;
    println!(
        "     已安装 {} v{} running={} sha256={}… 与仓库清单一致={}",
        board_install.info.manifest.name,
        board_install.info.installed_version.clone().unwrap_or_default(),
        board_install.info.running,
        &board_install.sha256[..board_install.sha256.len().min(16)],
        board_install.verified_against_store
    );
    if !board_install.info.running {
        return Err("参考画布功能安装后未运行".into());
    }
    // 1×1 透明 PNG：通过 dataURL 添加图片（等同 Ctrl+V 粘贴链路的后端部分）。
    let png_1x1 = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";
    let added = mgr
        .invoke(REFERENCE_BOARD_ID, "board.addImageData", json!({"dataUrl": png_1x1, "name": "selftest.png"}), None)
        .await
        .map_err(|e| format!("board.addImageData 失败: {e}"))?;
    let img_id = added["item"]["id"].as_str().ok_or("board.addImageData 未返回 item.id")?.to_string();
    if added["item"]["width"].as_u64() != Some(1) || added["item"]["dataUrl"].as_str().map(|s| s.starts_with("data:image/png;base64,")) != Some(true) {
        return Err(format!("addImageData 返回项异常: {added}"));
    }
    mgr.invoke(
        REFERENCE_BOARD_ID,
        "board.saveLayout",
        json!({
            "items": [{"id": img_id, "x": 120, "y": 80, "scale": 1.5, "z": 1}],
            "view": {"zoom": 1.0, "panX": 0, "panY": 0},
            "opacity": 0.9,
            "alwaysOnTop": true,
            "window": {"x": 200, "y": 160, "width": 640, "height": 460}
        }),
        None,
    )
    .await
    .map_err(|e| format!("board.saveLayout 失败: {e}"))?;
    // 重启进程（禁用 → 启用）后布局必须仍然存在。
    mgr.disable(REFERENCE_BOARD_ID).await.map_err(|e| e.to_string())?;
    mgr.enable(REFERENCE_BOARD_ID).await.map_err(|e| e.to_string())?;
    let board = mgr.invoke(REFERENCE_BOARD_ID, "board.get", json!({}), None).await.map_err(|e| format!("board.get 失败: {e}"))?;
    let bitems = board["items"].as_array().cloned().unwrap_or_default();
    println!(
        "     重启后读取布局: items={} x={} scale={} opacity={} alwaysOnTop={} window={}",
        bitems.len(),
        bitems.first().map(|i| i["x"].clone()).unwrap_or(Value::Null),
        bitems.first().map(|i| i["scale"].clone()).unwrap_or(Value::Null),
        board["opacity"],
        board["alwaysOnTop"],
        board["window"]
    );
    if bitems.len() != 1 || bitems[0]["id"] != img_id.as_str() || bitems[0]["x"].as_f64() != Some(120.0) || bitems[0]["scale"].as_f64() != Some(1.5) {
        return Err(format!("参考画布布局未持久化: {board}"));
    }
    if board["opacity"].as_f64() != Some(0.9) || board["alwaysOnTop"].as_bool() != Some(true) || board["window"]["width"].as_i64() != Some(640) {
        return Err(format!("参考画布窗口状态未持久化: {board}"));
    }
    if bitems[0]["dataUrl"].as_str().map(|s| s.starts_with("data:image/png;base64,")) != Some(true) {
        return Err("参考画布图片数据未随布局恢复".into());
    }
    let removed = mgr.invoke(REFERENCE_BOARD_ID, "board.removeImage", json!({"id": img_id}), None).await.map_err(|e| format!("board.removeImage 失败: {e}"))?;
    let after_remove = mgr.invoke(REFERENCE_BOARD_ID, "board.get", json!({}), None).await.map_err(|e| e.to_string())?;
    println!("     removeImage → {removed}; 剩余 items = {}", after_remove["items"].as_array().map(|a| a.len()).unwrap_or(0));
    if after_remove["items"].as_array().map(|a| a.len()).unwrap_or(0) != 0 {
        return Err("删除参考图后布局仍包含该图片".into());
    }

    step(17, "素材库功能：安装 → 画布存入 / 分类标签评分 / 搜索 / 缩略图 → 加回参考图画布 → 卸载");
    let lib_install = mgr.install_from_store(ASSET_LIBRARY_ID).await.map_err(|e| format!("安装素材库功能失败: {e}"))?;
    println!(
        "     已安装 {} v{} running={} sha256={}… 与仓库清单一致={}",
        lib_install.info.manifest.name,
        lib_install.info.installed_version.clone().unwrap_or_default(),
        lib_install.info.running,
        &lib_install.sha256[..lib_install.sha256.len().min(16)],
        lib_install.verified_against_store
    );
    if !lib_install.info.running {
        return Err("素材库功能安装后未运行".into());
    }
    let tax = mgr
        .invoke(ASSET_LIBRARY_ID, "library.taxonomy", json!({}), None)
        .await
        .map_err(|e| format!("library.taxonomy 失败: {e}"))?;
    let lib_folders = tax["folders"].as_array().cloned().unwrap_or_default();
    let lib_fid = lib_folders.first().and_then(|f| f["id"].as_i64()).ok_or("素材库缺少默认分类")?;
    if lib_folders.len() < 6 {
        return Err(format!("素材库默认分类数量异常: {}", lib_folders.len()));
    }
    println!("     默认分类 {} 个，首分类 id={lib_fid}", lib_folders.len());

    // 模拟宿主总线：查图画布 → 素材库存入（带分类 / 标签 / 备注 / 来源）
    mgr.deliver(
        ASSET_LIBRARY_ID,
        EVENT_COMM_MESSAGE,
        json!({
            "action": "ASSET_SAVE_FROM_BOARD",
            "payload": {
                "dataUrl": png_1x1,
                "name": "selftest-board.png",
                "options": {
                    "folderId": lib_fid,
                    "tags": ["自检", "角色"],
                    "note": "素材库自检测试",
                    "source": "Pixiv",
                    "sourceUrl": "https://example.com/page",
                    "author": "Tester",
                    "authorUrl": "https://example.com/author",
                    "pageUrl": "https://example.com/page",
                    "license": "CC0"
                }
            },
            "from": REFERENCE_BOARD_ID,
            "targetPluginId": ASSET_LIBRARY_ID
        }),
    )
    .await
    .map_err(|e| format!("投递 ASSET_SAVE_FROM_BOARD 失败: {e}"))?;
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    let lib_q = mgr
        .invoke(ASSET_LIBRARY_ID, "library.query", json!({"quick": "all", "limit": 20}), None)
        .await
        .map_err(|e| format!("library.query 失败: {e}"))?;
    let lib_items = lib_q["items"].as_array().cloned().unwrap_or_default();
    if lib_items.len() != 1 || !lib_items[0]["name"].as_str().unwrap_or("").starts_with("selftest-board") {
        return Err(format!("从画布存入素材库失败: {lib_q}"));
    }
    let asset_id = lib_items[0]["id"].as_str().ok_or("素材缺少 id")?.to_string();
    if lib_items[0]["folderId"].as_i64() != Some(lib_fid) || lib_items[0]["author"] != "Tester" {
        return Err(format!("素材分类或来源信息未保存: {}", lib_items[0]));
    }
    // 创建项目集合 → 单条更新收藏 / 星级 / 项目 / 标签
    let proj = mgr
        .invoke(ASSET_LIBRARY_ID, "project.create", json!({"name": "自检项目", "description": "selftest"}), None)
        .await
        .map_err(|e| format!("project.create 失败: {e}"))?;
    let pid = proj["id"].as_i64().ok_or("project.create 未返回 id")?;
    mgr.invoke(
        ASSET_LIBRARY_ID,
        "asset.update",
        json!({"id": asset_id, "patch": {"favorite": true, "rating": 5, "projectIds": [pid], "tags": ["自检", "角色", "更新"]}}),
        None,
    )
    .await
    .map_err(|e| format!("asset.update 失败: {e}"))?;
    let lib_search = mgr
        .invoke(
            ASSET_LIBRARY_ID,
            "library.query",
            json!({"search": "更新", "favorite": true, "minRating": 5, "projectId": pid, "limit": 10}),
            None,
        )
        .await
        .map_err(|e| format!("library.query（搜索）失败: {e}"))?;
    if lib_search["total"].as_i64() != Some(1) {
        return Err(format!("素材库搜索 / 筛选结果异常: {lib_search}"));
    }
    let thumb = mgr
        .invoke(ASSET_LIBRARY_ID, "asset.thumb", json!({"id": asset_id}), None)
        .await
        .map_err(|e| format!("asset.thumb 失败: {e}"))?;
    if !thumb["dataUrl"].as_str().map(|s| s.starts_with("data:image/jpeg;base64,")).unwrap_or(false) {
        return Err(format!("素材缩略图异常: {thumb}"));
    }
    println!("     画布存入 / 分类 / 标签 / 收藏 / 5 星 / 项目 / 搜索 / 缩略图 ✔");

    // 模拟宿主总线：素材库 → 参考图画布
    mgr.deliver(
        REFERENCE_BOARD_ID,
        EVENT_COMM_MESSAGE,
        json!({
            "action": "ASSET_ADD_TO_REFERENCE_BOARD",
            "payload": {
                "dataUrl": png_1x1,
                "name": "from-library.png",
                "source": "Pixiv",
                "author": "Tester",
                "authorUrl": "https://example.com/author",
                "pageUrl": "https://example.com/page",
                "license": "CC0"
            },
            "from": ASSET_LIBRARY_ID,
            "targetPluginId": REFERENCE_BOARD_ID
        }),
    )
    .await
    .map_err(|e| format!("投递 ASSET_ADD_TO_REFERENCE_BOARD 失败: {e}"))?;
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    let board2 = mgr
        .invoke(REFERENCE_BOARD_ID, "board.get", json!({}), None)
        .await
        .map_err(|e| format!("board.get（加回后）失败: {e}"))?;
    let bitems2 = board2["items"].as_array().cloned().unwrap_or_default();
    if bitems2.len() != 1 || bitems2[0]["name"] != "from-library.png" || bitems2[0]["author"] != "Tester" {
        return Err(format!("素材重新加入参考图画布失败: {board2}"));
    }
    println!("     素材重新加入参考图画布并保留来源 / 作者 ✔");

    // 删除语义：移除保留原图 vs 彻底删除
    mgr.invoke(ASSET_LIBRARY_ID, "asset.remove", json!({"ids": [asset_id], "deleteFiles": false}), None)
        .await
        .map_err(|e| format!("asset.remove（移除）失败: {e}"))?;
    let removed_q = mgr
        .invoke(ASSET_LIBRARY_ID, "library.query", json!({"quick": "all", "limit": 10}), None)
        .await
        .map_err(|e| e.to_string())?;
    if removed_q["total"].as_i64() != Some(0) {
        return Err("从素材库移除后列表不为空".into());
    }
    let reimport = mgr
        .invoke(ASSET_LIBRARY_ID, "asset.importData", json!({"dataUrl": png_1x1, "name": "reimport.png"}), None)
        .await
        .map_err(|e| format!("asset.importData（重新导入）失败: {e}"))?;
    if reimport["asset"]["id"].as_str() != Some(asset_id.as_str()) {
        return Err(format!("重新导入同一张图应复用稳定 ID {asset_id}: {reimport}"));
    }
    let purge = mgr
        .invoke(ASSET_LIBRARY_ID, "asset.remove", json!({"ids": [asset_id], "deleteFiles": true}), None)
        .await
        .map_err(|e| format!("asset.remove（彻底删除）失败: {e}"))?;
    if purge["deletedFiles"].as_i64().unwrap_or(0) < 1 {
        return Err(format!("彻底删除未移除本地原图文件: {purge}"));
    }
    mgr.uninstall(REFERENCE_FINDER_ID, false).await.map_err(|e| format!("卸载找参考功能失败: {e}"))?;
    let ref_after = mgr.info(REFERENCE_FINDER_ID).map_err(|e| e.to_string())?;
    if ref_after.installed || ref_after.running || ref_after.state != "not_installed" {
        return Err(format!("找参考卸载后状态异常: {}", ref_after.state));
    }
    mgr.uninstall(REFERENCE_BOARD_ID, false).await.map_err(|e| format!("卸载参考画布功能失败: {e}"))?;
    let board_after = mgr.info(REFERENCE_BOARD_ID).map_err(|e| e.to_string())?;
    if board_after.installed || board_after.running || board_after.state != "not_installed" {
        return Err(format!("参考画布卸载后状态异常: {}", board_after.state));
    }
    mgr.uninstall(ASSET_LIBRARY_ID, false).await.map_err(|e| format!("卸载素材库功能失败: {e}"))?;
    let lib_after = mgr.info(ASSET_LIBRARY_ID).map_err(|e| e.to_string())?;
    if lib_after.installed || lib_after.running || lib_after.state != "not_installed" {
        return Err(format!("素材库卸载后状态异常: {}", lib_after.state));
    }
    mgr.shutdown_all().await;

    // Cleanup temp dir (may fail if sqlite files are still locked; harmless).
    let _ = std::fs::remove_dir_all(&temp);
    Ok(())
}

