//! Minimal stdio runtime for plugin binaries.
//!
//! A plugin binary creates a handler closure and calls [`run_stdio_plugin`] (or
//! [`run_stdio_plugin_with_events`] when it also wants to receive host-pushed
//! events such as `comm.message`). Every request line read from stdin is
//! dispatched to the handler; the returned value (or error) is written back to
//! stdout as one JSON line. Anything written to stderr is captured by the core
//! as plugin logs.

use std::io::{BufRead, Write};

use serde_json::Value;

use crate::protocol::{RpcError, RpcResponse, WireMessage};

/// Callback plugins use to push events to the core (`color.picked`, …).
pub type Emit<'a> = dyn Fn(&str, Value) + 'a;

/// 供后台工作线程向宿主推送事件（线程安全；写入与主循环共用 stdout 锁）。
pub fn emit_event(event: &str, data: Value) {
    let msg = WireMessage {
        id: None,
        method: None,
        params: None,
        result: None,
        error: None,
        event: Some(event.to_string()),
        data: Some(data),
    };
    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    let _ = writeln!(out, "{}", msg.to_line());
    let _ = out.flush();
}

/// Runs the request loop until stdin closes. Returns the process exit code.
pub fn run_stdio_plugin<F>(handler: F) -> i32
where
    F: Fn(&str, Value, &Emit<'_>) -> Result<Value, RpcError>,
{
    run_stdio_plugin_with_events(handler, |_, _| {})
}

/// Like [`run_stdio_plugin`], but host-pushed event lines
/// (`{"event":"comm.message","data":{…}}`) are forwarded to `on_event` so the
/// plugin can react to messages from other plugins (relayed by the host).
pub fn run_stdio_plugin_with_events<F, E>(handler: F, on_event: E) -> i32
where
    F: Fn(&str, Value, &Emit<'_>) -> Result<Value, RpcError>,
    E: Fn(&str, Value),
{
    run_stdio_plugin_with_events_ex(handler, move |event, data, _emit| on_event(event, data))
}

/// Like [`run_stdio_plugin_with_events`], but `on_event` also receives the
/// [`Emit`] callback so a plugin reacting to a host-pushed event can push its
/// own events back to the host (e.g. receiving `comm.message` → emitting a
/// `comm.request` or a UI notification).
pub fn run_stdio_plugin_with_events_ex<F, E>(handler: F, on_event: E) -> i32
where
    F: Fn(&str, Value, &Emit<'_>) -> Result<Value, RpcError>,
    E: Fn(&str, Value, &Emit<'_>),
{
    let stdin = std::io::stdin();
    let stdout = std::io::stdout();

    let emit = |event: &str, data: Value| {
        let msg = WireMessage {
            id: None,
            method: None,
            params: None,
            result: None,
            error: None,
            event: Some(event.to_string()),
            data: Some(data),
        };
        let mut out = stdout.lock();
        let _ = writeln!(out, "{}", msg.to_line());
        let _ = out.flush();
    };

    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let msg: WireMessage = match serde_json::from_str(line) {
            Ok(m) => m,
            Err(e) => {
                eprintln!("[plugin] 无法解析消息: {e}");
                continue;
            }
        };
        // Host-pushed event (no method, no id).
        if msg.method.is_none() {
            if let Some(event) = msg.event {
                on_event(&event, msg.data.unwrap_or(Value::Null), &emit);
            }
            continue;
        }
        let method = msg.method.unwrap_or_default();
        let params = msg.params.unwrap_or(Value::Null);
        let response = match handler(&method, params, &emit) {
            Ok(value) => RpcResponse { id: msg.id.unwrap_or(0), result: Some(value), error: None },
            Err(err) => RpcResponse { id: msg.id.unwrap_or(0), result: None, error: Some(err) },
        };
        let mut out = stdout.lock();
        let _ = serde_json::to_writer(&mut out, &response);
        let _ = out.write_all(b"\n");
        let _ = out.flush();
    }
    0
}

/// Convenience: parse `params` into a typed struct, mapping errors to RPC errors.
pub fn parse_params<T: serde::de::DeserializeOwned>(params: Value) -> Result<T, RpcError> {
    serde_json::from_value(params).map_err(|e| RpcError::invalid_params(format!("参数无效: {e}")))
}

/// Convenience: serialize any serializable value into a `Value`.
pub fn ok_json<T: serde::Serialize>(value: &T) -> Result<Value, RpcError> {
    serde_json::to_value(value).map_err(|e| RpcError::internal(format!("序列化失败: {e}")))
}