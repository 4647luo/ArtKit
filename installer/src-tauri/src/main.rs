// 铜锣烧工具箱安装程序 / 卸载程序
//
// 单文件 Windows 安装向导：负载（主程序 + 功能包）在编译时嵌入 exe；
// 运行时解包到用户选择的安装目录，只安装用户在向导中勾选的功能（及其依赖）。
// 同一可执行文件复制为 `<InstallDir>\uninstall.exe` 后带 `--uninstall` 参数即为卸载程序。

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod ops;
mod payload;

use tauri::AppHandle;

#[tauri::command]
fn installer_init() -> ops::InitInfo {
    ops::init_info()
}

#[tauri::command]
fn installer_check_dir(path: String) -> ops::DirStatus {
    ops::check_dir(&path)
}

#[tauri::command]
fn installer_free_bytes(path: String) -> u64 {
    ops::free_bytes_for(&path)
}

#[tauri::command]
fn installer_required_bytes(plugin_ids: Vec<String>) -> u64 {
    payload::required_bytes(&plugin_ids)
}

#[tauri::command]
async fn installer_run(
    app: AppHandle,
    dir: String,
    plugins: Vec<String>,
    desktop_shortcut: bool,
    create_shortcuts: bool,
    launch_after: bool,
    language: Option<String>,
) -> Result<ops::InstallResult, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let result = ops::perform_install(Some(&app), &dir, &plugins, desktop_shortcut, create_shortcuts, launch_after)?;
        if let Some(lang) = language.as_deref() {
            if let Err(e) = ops::apply_install_language(lang) {
                eprintln!("安装语言写入失败：{e}");
            }
        }
        Ok(result)
    })
    .await
    .map_err(|e| format!("安装线程异常：{e}"))?
}

#[tauri::command]
async fn installer_uninstall(app: AppHandle, dir: Option<String>, remove_user_data: bool) -> Result<ops::UninstallResult, String> {
    tauri::async_runtime::spawn_blocking(move || ops::perform_uninstall(Some(&app), dir, remove_user_data))
        .await
        .map_err(|e| format!("卸载线程异常：{e}"))?
}

#[tauri::command]
fn installer_launch(dir: String) -> Result<(), String> {
    let exe = std::path::Path::new(&dir).join("ArtKit.exe");
    if !exe.is_file() {
        return Err(format!("未找到 {}", exe.display()));
    }
    std::process::Command::new(&exe)
        .current_dir(&dir)
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("启动铜锣烧工具箱失败：{e}"))
}

#[tauri::command]
fn installer_close(app: AppHandle) {
    app.exit(0);
}

#[tauri::command]
fn installer_default_dir() -> String {
    ops::default_install_dir().to_string_lossy().to_string()
}

#[tauri::command]
fn installer_system_locale() -> String {
    artkit_system::system_locale()
}

fn arg_value(args: &[String], key: &str) -> Option<String> {
    let mut i = 0;
    while i < args.len() {
        if args[i] == key {
            return args.get(i + 1).cloned();
        }
        if let Some(v) = args[i].strip_prefix(&format!("{key}=")) {
            return Some(v.to_string());
        }
        i += 1;
    }
    None
}

/// Headless verification of the installer backend (`ArtKitSetup.exe --selftest --dir <dir> --report <file>`).
///
/// Runs the real install (payload extraction, selected-plugin copy, shortcuts, uninstall
/// registry entry) and the real uninstall against a throwaway directory, then writes a
/// plain-text report. Used by the release pipeline / QA to prove the setup logic works
/// without clicking through the wizard.
fn maybe_run_selftest() {
    let args: Vec<String> = std::env::args().collect();
    if !args.iter().any(|a| a == "--selftest") {
        return;
    }
    // 自检与真实安装完全隔离：它只能写独立测试注册表键，且不得创建/删除快捷方式。
    let real_uninstall_location_before = artkit_system::reg_get_string(ops::UNINSTALL_KEY, "InstallLocation");
    let real_start_menu_before = std::env::var_os("APPDATA")
        .map(std::path::PathBuf::from)
        .unwrap_or_default()
        .join(r"Microsoft\Windows\Start Menu\Programs\ArtKit")
        .exists();
    let real_desktop_lnk_before = std::env::var_os("USERPROFILE")
        .map(std::path::PathBuf::from)
        .unwrap_or_default()
        .join(r"Desktop\ArtKit.lnk")
        .exists();
    ops::set_selftest_mode(true);
    let dir = arg_value(&args, "--dir")
        .unwrap_or_else(|| std::env::temp_dir().join("artkit-setup-selftest").to_string_lossy().to_string());
    let report_path = arg_value(&args, "--report")
        .unwrap_or_else(|| std::env::temp_dir().join("artkit-setup-selftest.txt").to_string_lossy().to_string());
    let mut lines: Vec<String> = Vec::new();
    let mut fail: Option<String> = None;
    let check = |cond: bool, ok: &str, bad: &str, fail: &mut Option<String>, lines: &mut Vec<String>| {
        if cond {
            lines.push(format!("  ✔ {ok}"));
        } else {
            lines.push(format!("  ✘ {bad}"));
            if fail.is_none() {
                *fail = Some(bad.to_string());
            }
        }
    };

    lines.push(format!("铜锣烧工具箱安装程序自检（版本 {}）", ops::APP_VERSION));
    lines.push(format!("payload_ready={} core_bytes={} features={}", payload::is_ready(), payload::core_bytes(), payload::plugins().len()));
    let _ = std::fs::remove_dir_all(&dir);

    let st = ops::check_dir(&dir);
    lines.push(format!("[1] 路径校验 valid={} msg={}", st.valid, st.message));
    if !st.valid {
        fail = Some(format!("路径校验失败：{}", st.message));
    }

    if fail.is_none() {
        match ops::perform_install(
            None,
            &dir,
            &["com.artkit.color-picker".to_string(), "com.artkit.reference-finder".to_string()],
            false,
            false,
            false,
        ) {
            Ok(res) => {
                lines.push(format!(
                    "[2] 安装完成 dir={} bytes={} features={:?} elapsed={}ms",
                    res.dir, res.bytes_written, res.installed_features, res.elapsed_ms
                ));
                let d = std::path::Path::new(&dir);
                check(d.join("ArtKit.exe").is_file(), "ArtKit.exe 已写入", "缺少 ArtKit.exe", &mut fail, &mut lines);
                check(d.join("uninstall.exe").is_file(), "uninstall.exe 已写入", "缺少 uninstall.exe", &mut fail, &mut lines);
                check(d.join("install.json").is_file(), "install.json 已写入", "缺少 install.json", &mut fail, &mut lines);
                let store_copied = d.join("store").join("catalog.json").is_file();
                check(
                    !store_copied,
                    "未随安装复制未选择的功能包（store/catalog.json 不存在）",
                    "安装目录仍包含完整功能仓库存储 store/",
                    &mut fail,
                    &mut lines,
                );
                check(
                    d.join("plugins").join("color-picker").join("bin").join("artkit-plugin-color-picker.exe").is_file(),
                    "所选功能 color-picker 已安装（含后端 exe）",
                    "所选功能 color-picker 未完整安装",
                    &mut fail,
                    &mut lines,
                );
                check(
                    d.join("plugins").join("color-picker").join("manifest.json").is_file(),
                    "所选功能 color-picker manifest.json 已写入",
                    "缺少功能 color-picker manifest.json",
                    &mut fail,
                    &mut lines,
                );
                check(
                    d.join("plugins").join("reference-finder").join("bin").join("artkit-plugin-reference-finder.exe").is_file(),
                    "所选功能 reference-finder 已安装（含后端 exe）",
                    "所选功能 reference-finder 未完整安装",
                    &mut fail,
                    &mut lines,
                );
                let plugin_dirs: Vec<String> = std::fs::read_dir(d.join("plugins"))
                    .map(|rd| rd.flatten().map(|e| e.file_name().to_string_lossy().to_string()).collect())
                    .unwrap_or_default();
                let mut plugin_dirs = plugin_dirs;
                plugin_dirs.sort();
                check(
                    plugin_dirs == vec!["color-picker".to_string(), "reference-finder".to_string()],
                    "仅安装用户勾选的两个功能（plugins 只有 color-picker、reference-finder）",
                    &format!("plugins 目录内容异常：{plugin_dirs:?}"),
                    &mut fail,
                    &mut lines,
                );
                check(
                    !d.join("plugins").join("asset-library").exists(),
                    "未勾选的素材库未安装",
                    "未勾选的素材库被安装了",
                    &mut fail,
                    &mut lines,
                );
                let installed: serde_json::Value = std::fs::read_to_string(d.join("install.json"))
                    .ok()
                    .and_then(|t| serde_json::from_str(&t).ok())
                    .unwrap_or(serde_json::Value::Null);
                let listed = installed.get("features").and_then(|p| p.as_array()).map(|a| a.len()).unwrap_or(0);
                check(listed == 2, "install.json 记录的已装功能数为 2", &format!("install.json 功能数异常：{listed}"), &mut fail, &mut lines);
                let reg_loc = artkit_system::reg_get_string(ops::uninstall_key(), "InstallLocation");
                check(
                    reg_loc.as_deref() == Some(dir.as_str()),
                    "HKCU 卸载注册表项 InstallLocation 正确",
                    &format!("注册表 InstallLocation 异常：{reg_loc:?}"),
                    &mut fail,
                    &mut lines,
                );
                let reg_un = artkit_system::reg_get_string(ops::uninstall_key(), "UninstallString").unwrap_or_default();
                check(reg_un.contains("--uninstall"), "注册表 UninstallString 指向卸载模式", &format!("UninstallString 异常：{reg_un}"), &mut fail, &mut lines);
                check(
                    ops::uninstall_key() != ops::UNINSTALL_KEY,
                    "自检使用独立注册表键，不覆盖真实安装信息",
                    "自检使用了真实卸载注册表键",
                    &mut fail,
                    &mut lines,
                );
            }
            Err(e) => {
                lines.push(format!("  ✘ 安装失败：{e}"));
                fail = Some(format!("安装失败：{e}"));
            }
        }
    }

    // [3] Incremental install: adding another feature must keep existing features.
    let sentinel_path = ops::user_data_dir().join("selftest-user-data-sentinel.txt");
    let _ = std::fs::create_dir_all(ops::user_data_dir());
    let _ = std::fs::write(&sentinel_path, "keep-me");
    if fail.is_none() {
        match ops::perform_install(None, &dir, &["com.artkit.asset-library".to_string()], false, false, false) {
            Ok(res) => {
                let d = std::path::Path::new(&dir);
                lines.push(format!("[3] 增量安装素材库完成 features={:?}", res.installed_features));
                check(
                    d.join("plugins").join("color-picker").exists() && d.join("plugins").join("reference-finder").exists(),
                    "安装其他功能时保留已安装的取色器与查图",
                    "安装其他功能后已安装功能目录丢失",
                    &mut fail,
                    &mut lines,
                );
                check(d.join("plugins").join("asset-library").exists(), "所选素材库已安装", "素材库未安装", &mut fail, &mut lines);
                let installed: serde_json::Value = std::fs::read_to_string(d.join("install.json"))
                    .ok()
                    .and_then(|t| serde_json::from_str(&t).ok())
                    .unwrap_or(serde_json::Value::Null);
                let listed = installed.get("features").and_then(|p| p.as_array()).map(|a| a.len()).unwrap_or(0);
                check(listed == 3, "install.json 更新为 3 个已安装功能", &format!("install.json 功能数异常：{listed}"), &mut fail, &mut lines);
            }
            Err(e) => {
                lines.push(format!("  ✘ 增量安装失败：{e}"));
                if fail.is_none() {
                    fail = Some(format!("增量安装失败：{e}"));
                }
            }
        }
    }

    // [4] Simulate a console uninstall (removes only the picker program folder), then
    // verify installer detection offers it again without preselecting it as installed.
    if fail.is_none() {
        let picker_dir = std::path::Path::new(&dir).join("plugins").join("color-picker");
        let _ = std::fs::remove_dir_all(&picker_dir);
        let info = ops::init_info();
        let picker = info.plugins.iter().find(|p| p.id == "com.artkit.color-picker");
        let reference = info.plugins.iter().find(|p| p.id == "com.artkit.reference-finder");
        lines.push(format!(
            "[4] 卸载后安装程序识别：color-picker installed={:?} reference-finder installed={:?}",
            picker.map(|p| p.installed),
            reference.map(|p| p.installed)
        ));
        check(
            picker.map(|p| !p.installed && !p.default_selected).unwrap_or(false),
            "安装程序检测到取色器未安装，允许重新勾选且不默认勾选",
            "安装程序对取色器已安装状态识别错误",
            &mut fail,
            &mut lines,
        );
        check(
            reference.map(|p| p.installed && p.default_selected).unwrap_or(false),
            "已安装的查图在安装程序中锁定保留",
            "已安装的查图未被识别为已安装",
            &mut fail,
            &mut lines,
        );
    }
    if fail.is_none() {
        match ops::perform_install(None, &dir, &["com.artkit.color-picker".to_string()], false, false, false) {
            Ok(res) => {
                let d = std::path::Path::new(&dir);
                lines.push(format!("[5] 重新安装取色器完成 features={:?}", res.installed_features));
                check(
                    d.join("plugins").join("color-picker").exists(),
                    "重新运行安装程序后取色器已重新安装",
                    "重新安装后缺少取色器",
                    &mut fail,
                    &mut lines,
                );
                check(
                    d.join("plugins").join("reference-finder").exists() && d.join("plugins").join("asset-library").exists(),
                    "重新安装取色器时保留其他已安装功能",
                    "重新安装取色器时其他功能丢失",
                    &mut fail,
                    &mut lines,
                );
                check(
                    sentinel_path.is_file() && std::fs::read_to_string(&sentinel_path).unwrap_or_default() == "keep-me",
                    "重新安装后用户数据文件保持完整",
                    "重新安装后用户数据被修改或删除",
                    &mut fail,
                    &mut lines,
                );
            }
            Err(e) => {
                lines.push(format!("  ✘ 重新安装取色器失败：{e}"));
                if fail.is_none() {
                    fail = Some(format!("重新安装取色器失败：{e}"));
                }
            }
        }
    }

    if fail.is_none() {
        match ops::perform_uninstall(None, Some(dir.clone()), false) {
            Ok(res) => {
                lines.push(format!("[3] 卸载完成 dir={} removed_user_data={}", res.dir, res.removed_user_data));
                let d = std::path::Path::new(&dir);
                check(!d.exists(), "安装目录已删除", "卸载后安装目录仍存在", &mut fail, &mut lines);
                check(
                    artkit_system::reg_get_string(ops::uninstall_key(), "InstallLocation").is_none(),
                    "卸载后测试注册表项已删除",
                    "卸载后测试注册表项仍存在",
                    &mut fail,
                    &mut lines,
                );
                check(
                    ops::user_data_dir().join("selftest-user-data-sentinel.txt").is_file(),
                    "卸载铜锣烧工具箱（未勾选删除数据）时保留用户数据",
                    "卸载铜锣烧工具箱 时误删了用户数据",
                    &mut fail,
                    &mut lines,
                );
            }
            Err(e) => {
                lines.push(format!("  ✘ 卸载失败：{e}"));
                fail = Some(format!("卸载失败：{e}"));
            }
        }
    }

    let _ = std::fs::remove_file(ops::user_data_dir().join("selftest-user-data-sentinel.txt"));
    let real_uninstall_location_after = artkit_system::reg_get_string(ops::UNINSTALL_KEY, "InstallLocation");
    check(
        real_uninstall_location_before == real_uninstall_location_after,
        "自检前后真实卸载注册表项保持不变",
        &format!(
            "自检修改了真实卸载注册表项：{real_uninstall_location_before:?} -> {real_uninstall_location_after:?}"
        ),
        &mut fail,
        &mut lines,
    );
    let _ = artkit_system::reg_delete_tree(ops::uninstall_key());
    ops::set_selftest_mode(false);
    let real_start_menu_after = std::env::var_os("APPDATA")
        .map(std::path::PathBuf::from)
        .unwrap_or_default()
        .join(r"Microsoft\Windows\Start Menu\Programs\ArtKit")
        .exists();
    let real_desktop_lnk_after = std::env::var_os("USERPROFILE")
        .map(std::path::PathBuf::from)
        .unwrap_or_default()
        .join(r"Desktop\ArtKit.lnk")
        .exists();
    check(
        real_start_menu_before == real_start_menu_after && real_desktop_lnk_before == real_desktop_lnk_after,
        "自检不创建或删除真实开始菜单/桌面快捷方式",
        "自检改动了真实开始菜单或桌面快捷方式",
        &mut fail,
        &mut lines,
    );
    match &fail {
        None => {
            lines.push(String::new());
            lines.push("=== INSTALLER SELFTEST PASSED ===".into());
        }
        Some(reason) => {
            lines.push(String::new());
            lines.push(format!("=== INSTALLER SELFTEST FAILED: {reason} ==="));
        }
    }
    let text = lines.join("\n") + "\n";
    let _ = std::fs::write(&report_path, &text);
    std::process::exit(if fail.is_none() { 0 } else { 1 });
}

fn main() {
    maybe_run_selftest();
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .invoke_handler(tauri::generate_handler![
            installer_init,
            installer_check_dir,
            installer_free_bytes,
            installer_required_bytes,
            installer_run,
            installer_uninstall,
            installer_launch,
            installer_close,
            installer_default_dir,
            installer_system_locale,
        ])
        .run(tauri::generate_context!())
        .expect("error while running ArtKit setup");
}