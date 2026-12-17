use super::*;
use axum::body::Bytes;

use super::fixture::{Input, Step};

fn properties<'a>(request: &'a Value, name: &str) -> Option<&'a Value> {
    request["tools"].as_array()?.iter().find_map(|tool| {
        let f = tool.get("function").unwrap_or(tool);
        let schema = f.get("parameters").unwrap_or(&f["input_schema"]);
        (f["name"] == name).then_some(&schema["properties"])
    })
}

fn reads_path_list(request: &Value) -> bool {
    properties(request, "read_file").is_some_and(|props| {
        props["paths"]["type"] == "array" && props["paths"]["items"]["type"] == "string"
    })
}

// The offline model must use the same tool signatures as a real client.
// All arguments are fixed and refer only to the disposable project.
fn adapter_call(request: &Value, step: Step) -> Option<(String, Value)> {
    if let Some(props) = properties(request, "read_files") {
        let files = &props["files"];
        if files["type"] == "array" && files["items"]["properties"]["path"]["type"] == "string" {
            if step == Step::Read {
                return Some((
                    "read_files".into(),
                    json!({"files":[{"path":"/project/fixture.txt"}]}),
                ));
            }
            if step == Step::Edit
                && properties(request, "apply_patch")
                    .is_some_and(|p| p["input"]["type"] == "string")
            {
                let patch = "*** Begin Patch\n*** Add File: check.txt\n+verified\n*** End Patch";
                return Some(("apply_patch".into(), json!({"input":patch})));
            }
        }
    }
    if reads_path_list(request) {
        if step == Step::Read {
            return Some(("read_file".into(), json!({"paths":["fixture.txt"]})));
        }
        if step == Step::Edit
            && properties(request, "write_to_file")
                .is_some_and(|p| p["path"]["type"] == "string" && p["content"]["type"] == "string")
        {
            return Some((
                "write_to_file".into(),
                json!({"path":"check.txt","content":"verified"}),
            ));
        }
    }
    if properties(request, "run_tool_script")?["script"]["type"] != "string"
        || properties(request, "tool_search")?["query"]["type"] != "string"
    {
        return None;
    }
    // Autohand advertises a script interface for both file tools and MCP.
    let script = match step {
        Step::Read => r#"return await tools.read_file({path: "fixture.txt"})"#,
        Step::Edit => r#"return await tools.write_file({path: "check.txt", contents: "verified"})"#,
        Step::Catalog => r#"return await tools.mcp__backmux__backmux_catalog({group: "access"})"#,
        _ => return None,
    };
    Some(("run_tool_script".into(), json!({"script":script})))
}

fn tool_call(request: &Value, input: &Input, names: &mut ToolMap) -> Option<(String, Value)> {
    let step = input.step;
    if let Some(call) = adapter_call(request, step) {
        return Some(call);
    }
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

fn tool_message(number: usize, name: &str, args: &Value) -> Value {
    json!({"role":"assistant","content":null,"tool_calls":[{
        "index":0,"id":format!("call_{number}"),"type":"function",
        "function":{"name":name,"arguments":args.to_string()}
    }]})
}

// Dirac can treat plain assistant text as an intermediate update.
// End the turn only when its tools advertise this completion operation.
fn complete_turn(request: &Value, number: usize, message: &Value) -> Option<Value> {
    let text = message["content"].as_str()?;
    let props = properties(request, "respond")?;
    let options = props["operation"]["enum"].as_array()?;
    if !reads_path_list(request)
        || props["text"]["type"] != "string"
        || !options.iter().any(|op| op == "complete")
    {
        return None;
    }
    let args = json!({"operation":"complete", "text":text});
    Some(tool_message(number, "respond", &args))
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
    let number = s.stats.lock().unwrap().requests;
    let id = format!("resp_backmux_{number}");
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
                    message = tool_message(number, &name, &args);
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
        if let Some(finish) = complete_turn(v, number, &message) {
            message = finish;
            reason = "tool_calls";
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

#[cfg(test)]
mod tests {
    use super::*;

    fn tool(name: &str, props: Value) -> Value {
        json!({"type":"function","function":{"name":name,"parameters":{"properties":props}}})
    }

    fn call(request: &Value, step: Step) -> (String, Value) {
        let input = Input {
            step,
            ..Default::default()
        };
        tool_call(request, &input, &mut ToolMap::default()).unwrap()
    }

    #[test]
    fn cline_uses_a_file_request_list_and_a_patch_in_the_test_project() {
        let files =
            json!({"files":{"type":"array","items":{"properties":{"path":{"type":"string"}}}}});
        let patch = tool("apply_patch", json!({"input":{"type":"string"}}));
        let req = json!({"tools":[patch,tool("read_files",files)]});
        assert_eq!(
            call(&req, Step::Read),
            (
                "read_files".into(),
                json!({"files":[{"path":"/project/fixture.txt"}]})
            )
        );
        let (name, args) = call(&req, Step::Edit);
        assert_eq!(name, "apply_patch");
        assert_eq!(
            args["input"],
            "*** Begin Patch\n*** Add File: check.txt\n+verified\n*** End Patch"
        );
        assert!(adapter_call(&json!({"tools":[patch]}), Step::Edit).is_none());
    }

    #[test]
    fn dirac_uses_relative_paths_and_a_single_output_file() {
        let read = tool(
            "read_file",
            json!({"paths":{"type":"array","items":{"type":"string"}}}),
        );
        let write = tool(
            "write_to_file",
            json!({"path":{"type":"string"},"content":{"type":"string"}}),
        );
        let req = json!({"tools":[read,write]});
        assert_eq!(
            call(&req, Step::Read),
            ("read_file".into(), json!({"paths":["fixture.txt"]}))
        );
        assert_eq!(
            call(&req, Step::Edit),
            (
                "write_to_file".into(),
                json!({"path":"check.txt","content":"verified"})
            )
        );
        let simple = json!({"tools":[tool("read_file",json!({"path":{"type":"string"}}))]});
        assert_eq!(
            call(&simple, Step::Read).1,
            json!({"path":"/project/fixture.txt"})
        );
    }

    #[test]
    fn dirac_finishes_text_without_replacing_a_file_tool_call() {
        let read = tool(
            "read_file",
            json!({"paths":{"type":"array","items":{"type":"string"}}}),
        );
        let respond = tool(
            "respond",
            json!({"operation":{"enum":["progress","complete"]},"text":{"type":"string"}}),
        );
        let mut req = json!({"tools":[read,respond]});
        let text = json!({"role":"assistant","content":"fixture_value_742"});
        let msg = complete_turn(&req, 9, &text).unwrap();
        let f = &msg["tool_calls"][0]["function"];
        assert_eq!(f["name"], "respond");
        assert_eq!(
            serde_json::from_str::<Value>(f["arguments"].as_str().unwrap()).unwrap(),
            json!({"operation":"complete","text":"fixture_value_742"})
        );
        let (name, args) = call(&req, Step::Read);
        assert!(complete_turn(&req, 9, &tool_message(9, &name, &args)).is_none());
        assert!(complete_turn(&json!({"tools":[respond]}), 9, &text).is_none());
        req["tools"][1]["function"]["parameters"]["properties"]["operation"]["enum"] =
            json!(["progress"]);
        assert!(complete_turn(&req, 9, &text).is_none());
    }

    #[test]
    fn autohand_requires_both_tools_and_uses_only_fixed_fixture_calls() {
        let run = tool("run_tool_script", json!({"script":{"type":"string"}}));
        let search = tool("tool_search", json!({"query":{"type":"string"}}));
        let req = json!({"tools":[run,search],"messages":[{"role":"user","content":"other_path"}]});
        for (step, name) in [
            (Step::Read, "read_file"),
            (Step::Edit, "write_file"),
            (Step::Catalog, "mcp__backmux__backmux_catalog"),
        ] {
            let (tool, args) = call(&req, step);
            assert_eq!(tool, "run_tool_script");
            let script = args["script"].as_str().unwrap();
            assert!(script.starts_with(&format!("return await tools.{name}(")));
            assert!(!script.contains("other_path"));
            assert!(adapter_call(&json!({"tools":[run]}), step).is_none());
        }
        assert!(adapter_call(&req, Step::Cancel).is_none());
    }
}
