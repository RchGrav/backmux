//! Adapt the shared action results to the negotiated MCP content format.
use super::{McpError, McpServer};
use crate::api::{native::Output, CommandResult, Config, Error, Reply};
use base64::prelude::*;
use serde_json::{json, Value};

impl From<Error> for McpError {
    fn from(e: Error) -> Self {
        match e {
            Error::InvalidArg(message) => Self::InvalidArg(message),
            Error::Io(message) => Self::Io(message),
        }
    }
}

pub(super) fn invalid(message: impl Into<String>) -> McpError {
    McpError::InvalidArg(message.into())
}

pub(super) fn index(config: &Config) -> String {
    let groups = config.groups();
    format!("Groups: {}\nUse backmux_catalog with group or query to find actions. Use backmux_describe with target backmux and action for an example.",groups.join(", "))
}

impl McpServer {
    pub(super) fn local_call(&mut self, call: &Value) -> Result<Value, McpError> {
        let background = call["background"].as_bool();
        let result = if let Some(name) = call["action"].as_str() {
            if call.get("args").is_some() {
                return Err(invalid("Use either action or args."));
            }
            let mut args = call.get("arguments").cloned().unwrap_or_else(|| json!({}));
            let capture = match name {
                "screenshot" => Some(&mut args),
                "step" => args.get_mut("observe"),
                _ => None,
            };
            if let Some(Value::Object(options)) = capture {
                options.entry("format").or_insert(json!("png"));
            }
            self.host.call(name, args, background)?
        } else {
            if call.get("arguments").is_some() {
                return Err(invalid("Use arguments with a typed action."));
            }
            let argv = serde_json::from_value(call["args"].clone())
                .map_err(|_| invalid("Provide an array of command arguments."))?;
            match self.host.command(argv, background.unwrap_or(false))? {
                CommandResult::Output(out) => return Ok(content(out)),
                CommandResult::Operation(reply) => reply,
            }
        };
        Ok(render(result, self.structured))
    }
}

fn image(bytes: &[u8]) -> Value {
    json!({"type":"image","mimeType":"image/png","data":BASE64_STANDARD.encode(bytes)})
}

pub(super) fn render(reply: Reply, structured: bool) -> Value {
    let error = !matches!(
        reply.body["status"].as_str(),
        Some("ok" | "accepted" | "queued")
    );
    let fallback = if structured {
        reply.body["error"]["message"]
            .as_str()
            .or_else(|| reply.body["status"].as_str())
            .unwrap_or("Backmux")
            .to_owned()
    } else {
        reply.body.to_string()
    };
    let mut blocks = vec![json!({"type":"text","text":fallback})];
    if let Some(i) = reply.image {
        blocks.push(image(&i))
    }
    let mut result = json!({"content":blocks,"isError":error});
    if structured {
        result["structuredContent"] = reply.body;
    }
    result
}
pub(super) fn content(out: Output) -> Value {
    let mut text = out.stdout.clone();
    if !out.stderr.is_empty() {
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n')
        }
        text.push_str(&out.stderr)
    }
    if out.truncated {
        text.push_str("\n[Output truncated.]")
    }
    let mut content = vec![json!({"type":"text","text":text})];
    if let Some(img) = &out.image {
        content.push(image(img))
    }
    json!({"content":content,"isError":out.code!=0 || out.truncated})
}

pub(super) fn write_mcp_marker(store_dir: &std::path::Path, session_id: &str) -> Option<(std::path::PathBuf, u32)> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    if session_id.len() != 12 || !session_id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    if !store_dir.join(format!("{session_id}.json")).is_file() {
        return None;
    }
    let console = store_dir.join("console");
    if !console.is_dir() {
        return None;
    }
    let pid = std::process::id();
    let path = console.join(format!("{session_id}.mcp"));
    let tmp = console.join(format!(".{session_id}.mcp.{pid}.tmp"));
    let written = (|| -> std::io::Result<()> {
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&tmp)?;
        f.write_all(format!("{pid}\n").as_bytes())?;
        std::fs::rename(&tmp, &path)
    })();
    if written.is_ok() {
        Some((path, pid))
    } else {
        let _ = std::fs::remove_file(&tmp);
        None
    }
}
