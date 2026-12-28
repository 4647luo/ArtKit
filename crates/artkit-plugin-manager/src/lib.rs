//! ArtKit plugin manager.
//!
//! Responsibilities:
//! * discover plugin packages in the plugin store (`store/`) and in the
//!   installer-bundled directory (`<exe>/plugins/`)
//! * install / update / uninstall / enable / disable plugins (state persisted
//!   in SQLite, program files separated from user data)
//! * run every plugin backend as an **isolated child process** speaking the
//!   ArtKit JSON-RPC protocol over stdio, so a crashing or hanging plugin can
//!   never take the main application down.

pub mod error;
pub mod manager;
pub mod process;

pub use error::ManagerError;
pub use manager::{InstallOutcome, ManagerEvent, PluginInfo, PluginManager, ACTIVATE_TIMEOUT, RPC_TIMEOUT};