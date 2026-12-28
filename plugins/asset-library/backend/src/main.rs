//! ArtKit 素材库插件后端入口。
//! 以独立进程运行，通过 stdio 上的 ArtKit 插件 JSON-RPC 协议与宿主通信。

mod library;
mod plugin;

use std::path::PathBuf;

use artkit_plugin_api::guest::run_stdio_plugin_with_events_ex;

fn main() {
    let mut data_dir: Option<PathBuf> = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--data-dir" => data_dir = args.next().map(PathBuf::from),
            "--version" => {
                println!("artkit-plugin-asset-library {}", env!("CARGO_PKG_VERSION"));
                return;
            }
            _ => {}
        }
    }
    let Some(data_dir) = data_dir else {
        eprintln!("[asset-library] 缺少 --data-dir 参数，无法启动");
        std::process::exit(2);
    };
    let plugin = match plugin::Plugin::new(data_dir) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("[asset-library] 初始化失败：{e}");
            std::process::exit(3);
        }
    };
    eprintln!("[asset-library] 素材库后端已启动 v{}", env!("CARGO_PKG_VERSION"));
    let code = run_stdio_plugin_with_events_ex(
        |method, params, emit| plugin.handle(method, params, emit),
        |event, data, emit| plugin.on_event(event, data, emit),
    );
    std::process::exit(code);
}