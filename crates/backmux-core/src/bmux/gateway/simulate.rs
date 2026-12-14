use super::*;
use axum::body::Bytes;

use super::fixture::{Input, Step};

fn tool_call(request: &Value, input: &Input, names: &mut ToolMap) -> Option<(String, Value)> {
    let step = input.step;
    if step == Step::Catalog && input.catalog_available {
        return Some((
            "mcp__backmux__backmux_catalog".into(),
            json!({"group":"access"}),
        ));
    }
    let mut discover = None;
    let mut shell = None;
    for tool in request["tools"].as_array().into_iter().flatten() {
        let f = tool.get("function").unwrap_or(tool);
        let Some(name) = f["name"].as_str() else {
            continue;
        };
        let key = name.to_ascii_lowercase();
        let schema = f.get("parameters").unwrap_or(&f["input_schema"]);
        let props = &schema["properties"];
        if step == Step::Catalog {
            if key.ends_with("backmux_catalog") {
                return Some((name.to_owned(), json!({"group":"access"})));
            }
            if name == "ToolSearch" && props.get("query").is_some() {
                discover = Some((
                    name.to_owned(),
                    json!({"query":"select:mcp__backmux__backmux_catalog"}),
                ));
            }
            if f["type"] == "namespace"
                && name == "mcp__backmux"
                && f["tools"]
                    .as_array()?
                    .iter()
                    .any(|t| t["name"] == "backmux_catalog")
            {
                let alias = names
                    .call_name(&json!({"namespace":name,"name":"backmux_catalog"}))
                    .ok()?;
                return Some((alias, json!({"group":"access"})));
            }
            continue;
        }
        let read = step == Step::Read;
        let path = if read {
            "/project/fixture.txt"
        } else {
            "/project/check.txt"
        };
        if matches!(
            key.as_str(),
            "bash"
                | "shell"
                | "run_shell_command"
                | "exec_command"
                | "execute_command"
                | "terminal"
        ) {
            // Only these fixed commands run in the disposable test project.
            let cmd = if read {
                "cat /project/fixture.txt"
            } else {
                "printf verified > /project/check.txt"
            };
            let field = if props.get("cmd").is_some() {
                "cmd"
            } else {
                "command"
            };
            let value = if props[field]["type"] == "array" {
                json!(["sh", "-c", cmd])
            } else {
                json!(cmd)
            };
            shell = Some((name.to_owned(), json!({field:value})));
        }
        if key == "unified_file" && props.get("action").is_some() && props.get("path").is_some() {
            let args = if read {
                json!({"action":"read","path":path})
            } else {
                json!({"action":"write","path":path,"content":"verified"})
            };
            return Some((name.to_owned(), args));
        }
        let supported = if read {
            matches!(
                key.as_str(),
                "read" | "read_file" | "readfile" | "readfiletool" | "read_text_file"
            )
        } else {
            matches!(
                key.as_str(),
                "write"
                    | "write_file"
                    | "writefile"
                    | "writefiletool"
                    | "write_text_file"
                    | "create_file"
            )
        };
        if !supported {
            continue;
        }
        let field = [
            "file_path",
            "filePath",
            "path",
            "file",
            "filename",
            "absolute_path",
        ]
        .into_iter()
        .find(|k| props.get(k).is_some())
        .unwrap_or("path");
        let mut args = json!({field:path});
        if !read {
            let content = ["content", "text", "contents", "data"]
                .into_iter()
                .find(|k| props.get(k).is_some())
                .unwrap_or("content");
            args[content] = json!("verified");
        }
        return Some((name.to_owned(), args));
    }
    shell.or(discover)
}

pub(super) fn response(
    s: Arc<Session>,
    d: Dialect,
    v: &Value,
    streaming: bool,
    input: Input,
    mut names: ToolMap,
) -> Response {
    let model = s.route.model.clone();
    let mut message = json!({"role":"assistant","content":"Backmux offline reply."});
    let mut reason = "stop";
    let id = format!("resp_backmux_{}", s.stats.lock().unwrap().requests);
    if s.fixture {
        match input.step {
            Step::Fail => {
                s.stats.lock().unwrap().fixture_errors += 1;
                return (StatusCode::BAD_REQUEST,Json(json!({"error":{"message":"Offline fixture error.","type":"invalid_request_error"}}))).into_response();
            }
            Step::Read | Step::Edit | Step::Catalog if !input.result || input.catalog_available => {
                if let Some((name, args)) = tool_call(v, &input, &mut names) {
                    let mut stats = s.stats.lock().unwrap();
                    let selected = match input.step {
                        Step::Read => &mut stats.read_tool,
                        Step::Edit => &mut stats.edit_tool,
                        _ => &mut stats.catalog_tool,
                    };
                    // Prefixes assigned to MCP servers can include private names.
                    *selected = Some(
                        if input.step == Step::Catalog && name != "ToolSearch" {
                            "backmux_catalog"
                        } else {
                            name.as_str()
                        }
                        .into(),
                    );
                    message = json!({"role":"assistant","content":null,"tool_calls":[{"index":0,"id":format!("call_{}",stats.requests),"type":"function","function":{"name":name,"arguments":args.to_string()}}]});
                    reason = "tool_calls";
                } else {
                    message["content"] = json!("No compatible tool.");
                }
            }
            Step::Read if input.file => message["content"] = json!("fixture_value_742"),
            Step::Catalog if input.catalog => message["content"] = json!("access.self"),
            Step::Read | Step::Catalog => message["content"] = json!("Unexpected tool result."),
            _ => message["content"] = json!("BM_OK"),
        }
    }
    let usage = json!({"prompt_tokens":0,"completion_tokens":0,"total_tokens":0});
    let result = json!({"id":id,"object":"chat.completion","model":model,"created":providers::now(),"choices":[{"message":message,"index":0,"finish_reason":reason}],"usage":usage});
    if !streaming {
        s.record(&usage, Some(&model), false);
        return Json(protocol::reply(d, &result, &names)).into_response();
    }
    let mut deltas = vec![json!({"role":"assistant"})];
    if let Some(t) = message["content"].as_str() {
        for w in t.as_bytes().chunks(3) {
            deltas.push(json!({"content":String::from_utf8_lossy(w)}))
        }
    } else {
        deltas.push(message)
    }
    deltas.push(json!({}));
    let mut events = String::new();
    for delta in deltas {
        let finish = if delta == json!({}) {
            json!(reason)
        } else {
            Value::Null
        };
        events += &stream::event(
            &json!({"id":id,"model":model,"created":providers::now(),"object":"chat.completion.chunk","choices":[{"index":0,"delta":delta,"finish_reason":finish}],"usage":usage}),
        )
    }
    events += "data: [DONE]\n\n";
    let bytes = Bytes::from(events);
    let pieces = (0..bytes.len())
        .step_by(37)
        .map(move |i| Ok(bytes.slice(i..(i + 37).min(bytes.len()))));
    stream::forward(
        s,
        d,
        Dialect::Chat,
        futures_util::stream::iter(pieces).boxed(),
        names,
    )
}
