//! One request per registered machine command. The owner resolves the target,
//! captures the screen and applies its own vault masker before rendering.
use crate::api::{native::Runner, Reply};
use base64::prelude::*;
use serde_json::{json, Value};

impl Runner<'_> {
    pub fn peer_request(&self, machine: &str, tool: &str, args: Value) -> Result<Value, Reply> {
        let failed = |msg: &str| Reply::fail("peer_unavailable", msg, "peer");
        if !self.config.control
            || self.config.caller_sandbox.sandboxed
            || machine.is_empty()
            || machine.starts_with('-')
        {
            return Err(failed("Select a registered machine with --control."));
        }
        let init = json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":super::MCP_PROTOCOL_VERSION,"clientInfo":{"name":"backmux","version":env!("CARGO_PKG_VERSION")},"capabilities":{}}});
        let ready = json!({"jsonrpc":"2.0","method":"notifications/initialized"});
        let call = json!({"jsonrpc":"2.0","method":"tools/call","id":2,"params":{"name":tool,"arguments":args}});
        let input = format!("{init}\n{ready}\n{call}\n");
        let out = self
            .execute(
                &["mcp".into(), "_peer".into(), machine.into()],
                Some(&input),
            )
            .map_err(|e| failed(&e.to_string()))?;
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

    pub fn peer_action(&self, machine: &str, name: &str, mut args: Value) -> Result<Reply, Reply> {
        args.as_object_mut().unwrap().remove("machine");
        let result = self.peer_request(
            machine,
            "backmux_call",
            json!({"target":"backmux","action":name,"arguments":args}),
        )?;
        let blocks = &result["content"];
        let mut body: Value = result
            .get("structuredContent")
            .cloned()
            .or_else(|| {
                blocks[0]["text"]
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
            })?;
        body["data"]["machine"] = json!(machine);
        if let Some(target) = body["data"]["target"].as_str() {
            body["data"]["target"] = json!(format!("{target}@{machine}"))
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
