//! ArtKit 找参考插件后端入口。
//! 以独立进程运行，通过 stdio 上的 ArtKit 插件 JSON-RPC 协议与宿主通信：
//! 提供多来源在线搜图、HTML / JSON 图片解析、缩略图代理与关键词翻译。

mod plugin;
mod search;

use std::path::PathBuf;

use artkit_plugin_api::guest::run_stdio_plugin_with_events_ex;

fn main() {
    let mut data_dir: Option<PathBuf> = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--data-dir" => data_dir = args.next().map(PathBuf::from),
            "--version" => {
                println!("artkit-plugin-reference-finder {}", env!("CARGO_PKG_VERSION"));
                return;
            }
            _ => {}
        }
    }
    let Some(data_dir) = data_dir else {
        eprintln!("[reference-finder] 缺少 --data-dir 参数，无法启动");
        std::process::exit(2);
    };
    let plugin = match plugin::Plugin::new(data_dir) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("[reference-finder] 初始化失败：{e}");
            std::process::exit(3);
        }
    };
    eprintln!("[reference-finder] 找参考后端已启动 v{}", env!("CARGO_PKG_VERSION"));
    let code = run_stdio_plugin_with_events_ex(|method, params, emit| plugin.handle(method, params, emit), |_event, _data, _emit| {});
    std::process::exit(code);
}