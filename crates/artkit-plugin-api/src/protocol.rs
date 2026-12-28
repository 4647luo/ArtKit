//! Newline-delimited JSON-RPC style protocol spoken over a plugin's stdio.
//!
//! Host → plugin: `{"id":1,"method":"picker.begin","params":{...}}`
//! Plugin → host: `{"id":1,"result":{...}}` or `{"id":1,"error":{"code":..,"message":".."}}`
//! Plugin → host (push): `{"event":"color.picked","data":{...}}`

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub use crate::manifest::SUPPORTED_API_VERSION;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RpcRequest {
    pub id: u64,
    pub method: String,
    #[serde(default)]
    pub params: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RpcResponse {
    pub id: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<RpcError>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RpcError {
    pub code: i32,
    pub message: String,
}

impl RpcError {
    pub fn new(code: i32, message: impl Into<String>) -> Self {
        Self { code, message: message.into() }
    }
    pub fn method_not_found(method: &str) -> Self {
        Self::new(-32601, format!("功能不支持方法 {method}"))
    }
    pub fn invalid_params(msg: impl Into<String>) -> Self {
        Self::new(-32602, msg)
    }
    pub fn internal(msg: impl Into<String>) -> Self {
        Self::new(-32000, msg)
    }
    pub fn not_ready(msg: impl Into<String>) -> Self {
        Self::new(-32001, msg)
    }
}

/// Server-push notification from a plugin process to the core.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RpcEvent {
    pub event: String,
    #[serde(default)]
    pub data: Value,
}

/// Either direction line on the wire. Used by readers for tolerant parsing.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WireMessage {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub method: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub params: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<RpcError>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

impl WireMessage {
    pub fn to_line(&self) -> String {
        serde_json::to_string(self).unwrap_or_else(|_| "{}".to_string())
    }
}