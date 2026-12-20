//! Operator-only terminal frames and pointer input. The compositor checks
//! the broker ID on every request, including captures after an action.

use std::process::{Command, Stdio};

use serde_json::{json, Value};

use super::McpError;
use crate::api::Config;
use base64::prelude::*;
use crate::acp::transport::resolve_backmux_bin;

pub(super) fn definition() -> Value {
    json!({
        "name": "backmux_view",
        "description": "Return the shared terminal PNG. Optionally move, click, scroll, press, drag or release first. A press holds through screenshots until release or local input. Use zero-based ruler coordinates. The user enables access with /view on.",
        "inputSchema": {
            "type":"object", "additionalProperties":false,
            "properties":{"mouse":{"type":"string","description":"move|click|scroll-up|scroll-down|press|drag|release,COL,ROW or drag,COL,ROW,END_COL,END_ROW"}}
        }
    })
}

fn run(cfg: &Config, args: &[&str]) -> Result<Vec<u8>, McpError> {
    let bin = resolve_backmux_bin(Some(&cfg.backmux_bin), None)
        .unwrap_or_else(|| cfg.backmux_bin.clone());
    let output = Command::new(bin)
        .args(args)
        .env("BACKMUX_VIEW_SESSION", &cfg.session_id)
        .env("BACKMUX_MCP_PEEK", "1")
        .stdin(Stdio::null())
        .output()
        .map_err(|e| McpError::Io(e.to_string()))?;
    if !output.status.success() {
        return Err(McpError::Io(String::from_utf8_lossy(&output.stderr).trim().into()));
    }
    Ok(output.stdout)
}

pub(super) fn call(cfg: &Config, args: &Value) -> Result<Value, McpError> {
    if cfg.session_id.len() != 12 || !cfg.session_id.bytes().all(|c| c.is_ascii_hexdigit()) {
        return Err(McpError::InvalidArg("Start an operator session with /agent before using backmux_view.".into()));
    }
    if let Some(mouse) = args.get("mouse") {
        let action = mouse.as_str().unwrap_or_default();
        if !matches!(action.split(',').next(), Some("move" | "press" | "release" | "drag" | "click" | "scroll-up" | "scroll-down")) {
            return Err(McpError::InvalidArg("Use move, click, scroll-up, scroll-down, press, drag or release with column and row.".into()));
        }
        run(cfg, &["send", "--mux", "--mouse", action])?;
    }
    let frame = run(cfg, &["screenshot", "--mux"])?;
    let split = frame.iter().position(|&byte| byte == 0)
        .ok_or_else(|| McpError::Io("Missing terminal image.".into()))?;
    let text = String::from_utf8_lossy(&frame[..split]);
    let png = &frame[split + 1..];
    if !png.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Err(McpError::Io("No terminal PNG returned. Check the compositor version.".into()));
    }
    Ok(json!({"content":[{"type":"image","mimeType":"image/png","data":BASE64_STANDARD.encode(png)},{"type":"text","text":text}]}))
}
