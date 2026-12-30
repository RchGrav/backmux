//! MCP tool dispatch, separate from JSON-RPC framing and stream lifetime.
use super::*;

impl McpServer {
    pub(super) fn dispatch_tool_call(
        &mut self,
        name: &str,
        arguments: Value,
    ) -> Result<Value, McpError> {
        let local_target = arguments["target"] == "backmux"
            || (arguments.get("target").is_none()
                && (arguments.get("action").is_some() || arguments.get("args").is_some()));
        if self.expose.is_empty() && name == "backmux_call" && local_target {
            return self.tool_call(name, arguments);
        }
        self.host.refresh_output()?;
        let result = self.tool_call(name, arguments);
        self.host.check_output()?;
        result
    }

    fn tool_call(&mut self, name: &str, mut arguments: Value) -> Result<Value, McpError> {
        if !self.expose.is_empty() {
            return handle_exposed_call(
                name,
                arguments,
                &self.expose,
                &mut self.pool,
                self.host.vault.as_ref(),
                &self.host.masker,
            );
        }

        if !arguments.is_object() {
            return Err(invalid("Tool arguments must be an object."));
        }
        match name {
            "screenshot" => {
                arguments
                    .as_object_mut()
                    .unwrap()
                    .entry("format")
                    .or_insert(json!("png"));
                let reply = self.host.call("screenshot", arguments, Some(false))?;
                let text = reply.body["data"]["text"].as_str().map(str::to_owned);
                let mut result = local::render(reply, self.structured);
                if let Some(text) = text {
                    result["content"][0]["text"] = Value::String(text);
                }
                Ok(result)
            }
            "backmux_view" if self.host.config.caller.operator => {
                view::call(&self.host.config, &arguments)
            }
            "backmux_catalog" => {
                if let Some(machine) = arguments.get("machine").filter(|v| *v != "local") {
                    let machine = machine
                        .as_str()
                        .ok_or_else(|| invalid("Expected a machine name."))?
                        .to_owned();
                    arguments.as_object_mut().unwrap().remove("machine");
                    return native::Runner::new(&self.host.config, Some(&self.host.masker))
                        .peer_request(&machine, "backmux_catalog", arguments)
                        .map_err(|r| {
                            invalid(
                                r.body["error"]["message"]
                                    .as_str()
                                    .unwrap_or("Remote catalog unavailable."),
                            )
                        });
                }
                if arguments.get("query").is_some() {
                    return Ok(text_result(&self.host.config.search_actions(&arguments)?));
                }
                if let Some(group) = arguments.get("group") {
                    return Ok(text_result(
                        &self.host.config.group(
                            group
                                .as_str()
                                .ok_or_else(|| invalid("Expected a group name."))?,
                        )?,
                    ));
                }
                let tag = arguments.get("tag").and_then(Value::as_str);
                let mut text = render_catalog(&self.host.config.session_id, &self.pool, tag);
                text.push_str(&format!("\n{}", local::index(&self.host.config)));
                if self.host.config.caller.operator {
                    text.push_str("\nTerminal PNG and pointer: backmux_view. The user enables access with /view on.");
                }
                Ok(text_result(&self.host.masker.mask_str(&text)))
            }
            "backmux_describe" => {
                let target = match arguments.get("target").and_then(Value::as_str) {
                    Some(t) => t,
                    None if arguments.get("action").is_some() => "backmux",
                    None => return Err(McpError::InvalidArg("missing 'target'".to_string())),
                };
                if let Some(action) = arguments.get("action") {
                    if target != "backmux" {
                        return Err(invalid("Use action with target backmux."));
                    }
                    return Ok(text_result(
                        &self
                            .host
                            .config
                            .describe_action(
                                action
                                    .as_str()
                                    .ok_or_else(|| invalid("Expected an action name."))?,
                            )?
                            .to_string(),
                    ));
                }
                if target == "backmux_view" && self.host.config.caller.operator {
                    return Ok(text_result(&view::definition().to_string()));
                }
                if target.starts_with("backmux_") {
                    if let Some(schema) = tools_for(&self.host.config)
                        .into_iter()
                        .find(|tool| tool["name"] == target)
                    {
                        return Ok(text_result(&schema.to_string()));
                    }
                }
                handle_describe(
                    target,
                    &mut self.pool,
                    self.host.vault.as_ref(),
                    &self.host.masker,
                )
            }
            "backmux_call" => {
                let target = match arguments.get("target") {
                    Some(v) => v
                        .as_str()
                        .ok_or_else(|| McpError::InvalidArg("invalid 'target'".to_string()))?,
                    None if arguments.get("action").is_some()
                        || arguments.get("args").is_some() =>
                    {
                        "backmux"
                    }
                    None => return Err(McpError::InvalidArg("missing 'target'".to_string())),
                };
                if arguments.get("action").is_some_and(|v| !v.is_string())
                    || arguments.get("background").is_some_and(|v| !v.is_boolean())
                    || arguments.get("arguments").is_some_and(|v| !v.is_object())
                {
                    return Err(invalid("Invalid action, arguments or background value."));
                }
                if arguments.as_object().unwrap().keys().any(|k| {
                    !matches!(
                        k.as_str(),
                        "target" | "action" | "args" | "arguments" | "background"
                    )
                }) {
                    return Err(invalid("Unknown backmux_call field."));
                }
                if target == "backmux" {
                    return self.local_call(&arguments);
                }
                if ["action", "args", "background"]
                    .iter()
                    .any(|k| arguments.get(k).is_some())
                {
                    return Err(invalid("Use arguments for upstream tools."));
                }
                let (server, tool) = target
                    .split_once('/')
                    .ok_or_else(|| invalid("Use backmux or server/tool."))?;
                self.pool.call_tool(
                    server,
                    tool,
                    arguments
                        .get("arguments")
                        .cloned()
                        .unwrap_or_else(|| json!({})),
                    self.host.vault.as_ref(),
                    &self.host.masker,
                )
            }
            "backmux_msg" | "backmux_delegate" => {
                let action = if name == "backmux_msg" {
                    "message.send"
                } else {
                    "agent.delegate"
                };
                msg_tool::content(self.host.call(action, arguments, Some(false))?)
            }
            other => Err(McpError::NotFound(format!(
                "Unknown tool {other}. Use tools/list to see available tools."
            ))),
        }
    }
}
