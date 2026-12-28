//! ArtKit Drawing Assistant plugin backend (independent process).
//!
//! Launched by ArtKit's plugin manager as:
//! `artkit-plugin-drawing-assistant.exe --data-dir <plugin-data/com.artkit.drawing-assistant>`
//!
//! Owns floating reference boards, imported reference images (copies stored in
//! its own data directory) and saved layouts. Listens for host-pushed
//! `comm.message` events (`OPEN_REFERENCE_IMAGE`) so other plugins can hand
//! reference images to the board through the ArtKit message bus.

mod plugin;
mod store;

use std::path::PathBuf;

use artkit_plugin_api::guest::run_stdio_plugin_with_events;
use plugin::DrawingPlugin;

fn main() {
    let mut data_dir: Option<PathBuf> = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--data-dir" => data_dir = args.next().map(PathBuf::from),
            "--version" => {
                println!("artkit-plugin-drawing-assistant {}", env!("CARGO_PKG_VERSION"));
                return;
            }
            _ => {}
        }
    }
    let Some(data_dir) = data_dir else {
        eprintln!("[drawing-assistant] 缺少 --data-dir 参数，无法启动");
        std::process::exit(2);
    };
    let plugin = match DrawingPlugin::new(&data_dir) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("[drawing-assistant] 初始化失败：{e}");
            std::process::exit(3);
        }
    };
    eprintln!("[drawing-assistant] 后端已启动 v{}，数据目录 {}", env!("CARGO_PKG_VERSION"), data_dir.display());
    let code = run_stdio_plugin_with_events(
        |method, params, _emit| plugin.handle(method, params),
        |event, data| plugin.on_event(event, data),
    );
    std::process::exit(code);
}