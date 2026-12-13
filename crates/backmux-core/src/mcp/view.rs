//! Operator-only terminal frames and pointer input. The compositor checks
//! the broker ID on every request, including captures after an action.

use std::process::{Command, Stdio};

use serde_json::{json, Value};

use super::{McpError, McpServerConfig};
use crate::acp::transport::resolve_backmux_bin;

pub(super) fn definition() -> Value {
    json!({
        "name": "backmux_view",
        "description": "Return the shared terminal PNG. Optionally move, click, scroll or drag first. Use zero-based ruler coordinates. The user enables access with /view on.",
        "inputSchema": {
            "type":"object", "additionalProperties":false,
            "properties":{"mouse":{"type":"string","description":"move|click|scroll-up|scroll-down,COL,ROW or drag,COL,ROW,END_COL,END_ROW"}}
        }
    })
}

fn run(cfg: &McpServerConfig, args: &[&str]) -> Result<Vec<u8>, McpError> {
    let bin = resolve_backmux_bin(Some(&cfg.backmux_bin), None)
        .unwrap_or_else(|| cfg.backmux_bin.clone());
    let output = Command::new(bin)
        .args(args)
        .env("BACKMUX_VIEW_SESSION", &cfg.session_id)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| McpError::Io(e.to_string()))?;
    if !output.status.success() {
        return Err(McpError::Io(String::from_utf8_lossy(&output.stderr).trim().into()));
    }
    Ok(output.stdout)
}

pub(super) fn call(cfg: &McpServerConfig, args: &Value) -> Result<Value, McpError> {
    if cfg.session_id.len() != 12 || !cfg.session_id.bytes().all(|c| c.is_ascii_hexdigit()) {
        return Err(McpError::InvalidArg("Start an operator session with /agent before using backmux_view.".into()));
    }
    if let Some(mouse) = args.get("mouse") {
        let action = mouse.as_str().unwrap_or_default();
        if !matches!(action.split(',').next(), Some("move" | "drag" | "click" | "scroll-up" | "scroll-down")) {
            return Err(McpError::InvalidArg("Use move,COL,ROW or drag,COL,ROW,END_COL,END_ROW.".into()));
        }
        run(cfg, &["send", "--mux", "--mouse", action])?;
    }
    let png = run(cfg, &["peek", "--mux", "--image", "-"])?;
    if !png.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Err(McpError::Io("No terminal PNG returned. Check the compositor version.".into()));
    }
    Ok(json!({"content":[{"type":"image","mimeType":"image/png","data":base64(&png)}]}))
}

pub(super) fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut encoded = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let mut bits = [0; 4];
        bits[1..1 + chunk.len()].copy_from_slice(chunk);
        let word = u32::from_be_bytes(bits);
        for (i, shift) in [18, 12, 6, 0].into_iter().enumerate() {
            encoded.push(if i > chunk.len() { '=' } else { ALPHABET[((word >> shift) & 63) as usize] as char });
        }
    }
    encoded
}
