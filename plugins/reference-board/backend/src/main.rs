//! ArtKit 参考画布插件后端入口。
//! 以独立进程运行，通过 stdio 上的 ArtKit 插件 JSON-RPC 协议与宿主通信：
//! 只提供多画布管理、图片导入（本地文件 / 剪贴板 dataURL / 在线原图）、删除、布局与窗口状态持久化。

mod board;
mod net;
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
                println!("artkit-plugin-reference-board {}", env!("CARGO_PKG_VERSION"));
                return;
            }
            _ => {}
        }
    }
    let Some(data_dir) = data_dir else {
        eprintln!("[reference-board] 缺少 --data-dir 参数，无法启动");
        std::process::exit(2);
    };
    let plugin = match plugin::Plugin::new(data_dir) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("[reference-board] 初始化失败：{e}");
            std::process::exit(3);
        }
    };
    eprintln!("[reference-board] 参考画布后端已启动 v{}", env!("CARGO_PKG_VERSION"));
    let code = run_stdio_plugin_with_events_ex(|method, params, emit| plugin.handle(method, params, emit), |event, data, emit| {
        plugin.on_event(event, data, emit)
    });
    std::process::exit(code);
}