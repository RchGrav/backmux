//! MCP encoding for owner actions. The connection keeps remote operation
//! handles on the same server for the lifetime of a stream.
use crate::api::{native::Runner, Reply};
use crate::vault::mask::mask_json_value;
use base64::prelude::*;
use serde_json::{json, Value};

impl Runner<'_> {
    pub fn peer_request(&self, machine: &str, tool: &str, args: Value) -> Result<Value, Reply> {
        let failed = |msg: &str| Reply::fail("peer_unavailable", msg, "peer");
        let command = self
            .peer_command(machine)?
            .ok_or_else(|| failed("A registered machine command is required for remote MCP."))?;
        let mut result = self.exchange(command, tool, args)?;
        if let Some(masker) = self.masker {
            mask_json_value(&mut result, masker);
        }
        Ok(result)
    }

    fn exchange(
        &self,
        command: std::process::Command,
        tool: &str,
        args: Value,
    ) -> Result<Value, Reply> {
        let failed = |msg: &str| {
            let detail = self
                .masker
                .map_or_else(|| msg.to_owned(), |m| m.mask_str(msg));
            Reply::fail("peer_unavailable", &detail, "peer")
        };
        let init = json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":super::MCP_PROTOCOL_VERSION,"clientInfo":{"name":"backmux","version":env!("CARGO_PKG_VERSION")},"capabilities":{}}});
        let ready = json!({"jsonrpc":"2.0","method":"notifications/initialized"});
        let call = json!({"jsonrpc":"2.0","method":"tools/call","id":2,"params":{"name":tool,"arguments":args}});
        let input = format!("{init}\n{ready}\n{call}\n");
        let out = self.peer_exchange(command, &input)?;
        if out.truncated || out.code != 0 {
            return Err(failed(if out.stderr.is_empty() {
                "No complete response from the owner. Check the target before retrying."
            } else {
                &out.stderr
            }));
        }
        let reply = out
            .stdout
            .lines()
            .filter_map(|l| serde_json::from_str::<Value>(l).ok())
            .find(|v| v["id"] == 2)
            .ok_or_else(|| {
                failed(
                    "The owner did not return an MCP response. Check the target before retrying.",
                )
            })?;
        if let Some(error) = reply["error"]["message"].as_str() {
            return Err(failed(error));
        }
        Ok(reply["result"].clone())
    }

    pub(crate) fn owner_action(
        &self,
        command: std::process::Command,
        name: &str,
        args: Value,
    ) -> Result<Reply, Reply> {
        let mut result = self.exchange(
            command,
            "backmux_call",
            json!({"target":"backmux","action":name,"arguments":args}),
        )?;
        let mut body = action_body(&mut result)?;
        let blocks = &result["content"];
        // Match decoded values so escaping cannot hide a secret from the caller's mask.
        if let Some(mask) = self.masker {
            mask_json_value(&mut body, mask);
        }
        let image = blocks
            .get(1)
            .filter(|v| {
                v["type"] == "image" && v["mimeType"] == "image/png" && v["data"].is_string()
            })
            .map(|v| {
                BASE64_STANDARD
                    .decode(v["data"].as_str().unwrap())
                    .ok()
                    .filter(|png| png.starts_with(b"\x89PNG\r\n\x1a\n"))
                    .map(std::sync::Arc::from)
                    .ok_or_else(|| {
                        Reply::fail("invalid_image", "Invalid PNG from the owner.", "peer")
                    })
            })
            .transpose()?;
        Ok(Reply { body, image })
    }
}

fn action_body(result: &mut Value) -> Result<Value, Reply> {
    result
        .get_mut("structuredContent")
        .map(Value::take)
        .or_else(|| {
            result["content"][0]["text"]
                .as_str()
                .and_then(|s| serde_json::from_str(s).ok())
        })
        .filter(|v: &Value| v["data"].is_object() && v["status"].is_string())
        .ok_or_else(|| {
            Reply::fail(
                "invalid_output",
                "Invalid action response from the owner.",
                "peer",
            )
        })
}

pub(crate) struct Connection(super::stdio::StdioClient);

impl Connection {
    pub(crate) fn open(
        child: &mut std::process::Child,
        wake: crate::events::Notification,
    ) -> Result<Self, super::McpError> {
        super::stdio::StdioClient::open(child, Some(wake)).map(Self)
    }

    pub(crate) fn initialize(&mut self) -> Result<(), super::McpError> {
        self.0.initialize().map(|_| ())
    }

    pub(crate) fn initialize_log_reader(
        &mut self,
        text_limit: usize,
    ) -> Result<(), super::McpError> {
        // Allow six JSON bytes per input byte plus the response envelope.
        self.0.initialize_structured(6 * text_limit + 65536)
    }

    pub(crate) fn call(
        &mut self,
        runner: &Runner<'_>,
        action: &str,
        args: Value,
        background: bool,
        timeout: std::time::Duration,
    ) -> Result<Value, Reply> {
        let request = json!({
            "target":"backmux", "action":action, "arguments":args, "background":background
        });
        let mut result = self
            .0
            .call_tool("backmux_call", request, timeout)
            .map_err(|e| runner.connection_error(e))?;
        action_body(&mut result)
    }
}
