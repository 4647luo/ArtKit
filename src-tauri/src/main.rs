// Prevents an additional console window on Windows in release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    // `ArtKit.exe --selftest` runs a headless end-to-end verification of the
    // core (screen capture, color engine, plugin manager, picker backend)
    // without touching the user's real data directory.
    if std::env::args().any(|a| a == "--selftest") {
        let code = artkit_app_lib::selftest::run();
        std::process::exit(code);
    }
    artkit_app_lib::run();
}