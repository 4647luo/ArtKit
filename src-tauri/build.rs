use std::path::{Path, PathBuf};

fn main() {
    tauri_build::build();
    sync_store();
}

/// 默认功能清单唯一数据源：`resources/default-features.json`（与打包脚本、安装器共用）。
fn default_features() -> Vec<(String, String)> {
    let raw = include_str!("../resources/default-features.json");
    let value: serde_json::Value = serde_json::from_str(raw).expect("resources/default-features.json 必须是合法 JSON");
    value
        .get("features")
        .and_then(|f| f.as_array())
        .expect("resources/default-features.json 缺少 features 数组")
        .iter()
        .map(|f| {
            (
                f.get("folder").and_then(|v| v.as_str()).unwrap_or("").to_string(),
                f.get("exe").and_then(|v| v.as_str()).unwrap_or("").to_string(),
            )
        })
        .filter(|(folder, _)| !folder.is_empty())
        .collect()
}

fn copy_file_if_exists(src: &Path, dst: &Path) {
    if src.is_file() {
        if let Some(parent) = dst.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::copy(src, dst);
    }
}

fn copy_dir(src: &Path, dst: &Path) {
    let Ok(rd) = std::fs::read_dir(src) else { return };
    let _ = std::fs::create_dir_all(dst);
    for entry in rd.flatten() {
        let from = entry.path();
        let to = dst.join(entry.file_name());
        if from.is_dir() {
            copy_dir(&from, &to);
        } else {
            let _ = std::fs::copy(&from, &to);
        }
    }
}

/// Mirrors `plugins/*` from the repository into `<target>/<profile>/store/` so
/// `ArtKit.exe` running straight out of `target/<profile>` (development and
/// `--selftest`) finds its plugin packages next to the executable, exactly
/// like an installed copy that carries a `store/` folder.
fn sync_store() {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let Some(repo_root) = manifest_dir.parent() else { return };
    let repo_plugins = repo_root.join("plugins");
    if !repo_plugins.is_dir() {
        return;
    }
    let Ok(out_dir) = std::env::var("OUT_DIR") else { return };
    let out = PathBuf::from(out_dir);
    // OUT_DIR = <target>/<profile>/build/<pkg>/<hash>/out → profile dir is 4 levels up.
    let Some(profile_dir) = out.ancestors().nth(4).map(|p| p.to_path_buf()) else { return };
    let store = profile_dir.join("store");
    println!("cargo:rerun-if-changed={}", repo_plugins.display());
    println!("cargo:rerun-if-changed={}", repo_root.join("resources").join("default-features.json").display());
    let features = default_features();
    let default_set: Vec<&str> = features.iter().map(|(folder, _)| folder.as_str()).collect();

    // 清理不在默认组合里的旧包（例如上一版随包分发的绘画辅助 / 规划中占位清单）。
    if let Ok(rd) = std::fs::read_dir(&store) {
        for entry in rd.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if entry.path().is_dir() && !default_set.contains(&name.as_str()) {
                let _ = std::fs::remove_dir_all(entry.path());
            }
        }
    }

    let Ok(rd) = std::fs::read_dir(&repo_plugins) else { return };
    for entry in rd.flatten() {
        let pkg = entry.path();
        if !pkg.is_dir() || !pkg.join("manifest.json").is_file() {
            continue;
        }
        let Some(name) = pkg.file_name() else { continue };
        if !default_set.contains(&name.to_string_lossy().as_ref()) {
            continue;
        }
        let dst = store.join(name);
        copy_file_if_exists(&pkg.join("manifest.json"), &dst.join("manifest.json"));
        copy_file_if_exists(&pkg.join("plugin.json"), &dst.join("plugin.json"));
        if pkg.join("bin").is_dir() {
            copy_dir(&pkg.join("bin"), &dst.join("bin"));
        }
    }

    // Plugin backends built into the same target directory are placed into the
    // store package's `bin/` folder so the installed package is self-contained.
    for (pkg_name, exe_name) in features.iter().filter(|(_, exe)| !exe.is_empty()) {
        let built = profile_dir.join(exe_name);
        // Track the path even if it does not exist yet, so the next build re-runs this
        // script once the plugin executable has been produced.
        println!("cargo:rerun-if-changed={}", built.display());
        if built.is_file() {
            let dst = store.join(pkg_name).join("bin").join(exe_name);
            if let Some(parent) = dst.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            // Only copy when missing or stale (modified time / size differ).
            let need_copy = match (std::fs::metadata(&built), std::fs::metadata(&dst)) {
                (Ok(a), Ok(b)) => a.len() != b.len() || a.modified().ok() != b.modified().ok(),
                (Ok(_), Err(_)) => true,
                _ => false,
            };
            if need_copy {
                let _ = std::fs::copy(&built, &dst);
            }
        }
    }
}