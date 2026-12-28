//! ArtKit Plugin API (v1.0)
//!
//! This crate is the contract between the ArtKit core and every plugin:
//!
//! * [`manifest`]  – `manifest.json` (identity, permissions, dependencies, shortcuts)
//! * [`package`]   – `plugin.json` + package folder layout, version comparison
//! * [`protocol`]  – newline-delimited JSON-RPC 2.0-like messages used between the
//!   core process and a plugin process (process isolation)
//! * [`guest`]     – tiny runtime that lets a plugin binary speak the protocol on stdio
//! * [`integrity`] – deterministic SHA-256 package hashing
//!
//! Breaking changes to any of the above bump [`SUPPORTED_API_VERSION`].

pub mod guest;
pub mod integrity;
pub mod manifest;
pub mod package;
pub mod protocol;

pub use manifest::{
    capability_label, permission_label, PluginCategory, PluginManifest, PluginStage, EVENT_COMM_MESSAGE,
    HOST_VERSION,
};
pub use package::{PluginEntry, PluginPackage, PackageError};
pub use protocol::{RpcError, RpcEvent, RpcRequest, RpcResponse, SUPPORTED_API_VERSION};