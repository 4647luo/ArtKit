//! Shared ArtKit core primitives.

pub mod error;
pub mod logging;
pub mod paths;

pub use error::AppError;
pub use paths::AppPaths;

pub const APP_NAME: &str = "铜锣烧工具箱";
pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const APP_TAGLINE: &str = "专业绘画辅助工具箱";
pub const APP_IDENTIFIER: &str = "com.artkit.desktop";

/// Plugin id of the first-party color picker.
pub const COLOR_PICKER_ID: &str = "com.artkit.color-picker";