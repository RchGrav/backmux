use super::*;
use axum::body::Bytes;

pub(super) fn response(s: Arc<Session>, d: Dialect, v: &Value, streaming: bool) -> Response {
    let model = s.route.model.clone();
    let input = v.to_string();
    let mut message = json!({"role":"assistant","content":"Backmux offline reply."});
    let mut reason = "stop";
    if s.fixture {
        message["content"] = json!("BM_OK");
        if input.contains("BM_RECOVER") {
            message["content"] = json!("BM_OK");
        } else if input.contains("BM_FAIL") {
            s.stats.lock().unwrap().fixture_errors += 1;
            return (StatusCode::BAD_REQUEST,Json(json!({"error":{"message":"Offline fixture error.","type":"invalid_request_error"}}))).into_response();
        } else if input.contains("BM_READ") && !input.contains("fixture_value_742") {
            for tool in v["tools"].as_array().into_iter().flatten() {
                let f = tool.get("function").unwrap_or(tool);
                let Some(name) = f["name"].as_str() else {
                    continue;
                };
                let field = match name.to_lowercase().as_str() {
                    "read" => "filePath",
                    "read_file" | "readfile" => "file_path",
                    "readfiletool" => "path",
                    _ => continue,
                };
                let props = &f["parameters"]["properties"];
                let field = ["file_path", "filePath", "path", "file"]
                    .into_iter()
                    .find(|k| props.get(k).is_some())
                    .unwrap_or(field);
                let args = json!({field:"/project/fixture.txt"}).to_string();
                message = json!({"role":"assistant","content":null,"tool_calls":[{"index":0,"id":"call_1","type":"function","function":{"name":name,"arguments":args}}]});
                reason = "tool_calls";
                break;
            }
        } else if input.contains("fixture_value_742") {
            message["content"] = json!("fixture_value_742")
        }
    }
    let usage = json!({"prompt_tokens":0,"completion_tokens":0,"total_tokens":0});
    let result = json!({"id":"resp_backmux","object":"chat.completion","model":model,"created":providers::now(),"choices":[{"message":message,"index":0,"finish_reason":reason}],"usage":usage});
    if !streaming {
        s.record(&usage, Some(&model), false);
        return Json(protocol::reply(d, &result)).into_response();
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
            &json!({"id":"resp_backmux","model":model,"created":providers::now(),"object":"chat.completion.chunk","choices":[{"index":0,"delta":delta,"finish_reason":finish}],"usage":usage}),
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
    )
}
