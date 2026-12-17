use super::*;
use std::io::{Read, Write};

fn request(socket: &Path, key: &str, path: &str, body: Value) -> String {
    let mut stream = crate::acp::sock::connect_unix_socket_io(socket).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let body = body.to_string();
    write!(stream,"POST {path} HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {key}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).unwrap();
    let mut bytes = Vec::new();
    stream.read_to_end(&mut bytes).unwrap();
    String::from_utf8(bytes).unwrap()
}

#[test]
fn independent_routes_and_fragmented_streams() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let start = |id: &str| {
        Gateway::start(
            root,
            &root.join(id),
            id,
            Route {
                provider: "venice".into(),
                model: id.into(),
                offline: true,
                ..Default::default()
            },
            None,
            true,
        )
        .unwrap()
    };
    let a = start("alpha");
    let b = start("beta");
    let path = "/v1/chat/completions";
    assert!(request(&a.socket, &b.token, path, json!({})).starts_with("HTTP/1.1 401"));
    assert!(request(&b.socket, &b.token, path, json!({})).contains("beta"));
    assert!(
        request(&a.socket, &a.token, path, json!({"messages":["BM_FAIL"]}))
            .starts_with("HTTP/1.1 400")
    );
    for (p, marker) in [
        (path, "[DONE]"),
        ("/v1/messages", "message_stop"),
        ("/v1/responses", "response.completed"),
        ("/v1beta/models/x:streamGenerateContent", "finishReason"),
    ] {
        let reply = request(&a.socket, &a.token, p, json!({"stream":true}));
        assert!(
            reply.starts_with("HTTP/1.1 200") && reply.contains(marker),
            "{p} {reply}"
        );
    }
    assert_eq!(a.stats.lock().unwrap().responses, 4);
    assert_eq!(b.stats.lock().unwrap().responses, 1);
}

#[test]
fn parallel_tool_results_keep_ids() {
    let request = json!({"system":"Keep IDs","messages":[{"role":"assistant","content":[{"type":"tool_use","id":"a","name":"lookup","input":{"q":1}},{"type":"tool_use","id":"b","name":"lookup","input":{"q":2}}]},{"role":"user","content":[{"type":"tool_result","tool_use_id":"b","content":"two"},{"type":"tool_result","tool_use_id":"a","content":"one"}]}]});
    let chat = protocol::convert(Dialect::Messages, &request, &mut ToolMap::default()).unwrap();
    assert_eq!(chat["messages"][0]["content"], "Keep IDs");
    assert_eq!(chat["messages"][1]["tool_calls"][1]["id"], "b");
    assert_eq!(chat["messages"][2]["tool_call_id"], "b");
    assert_eq!(chat["messages"][3]["tool_call_id"], "a");
    assert!(protocol::convert(
        Dialect::Responses,
        &json!({"previous_response_id":"other"}),
        &mut ToolMap::default()
    )
    .is_err());
}

#[test]
fn private_gateway_under_a_long_store_path() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::tempdir().unwrap();
    let deep = tmp.path().join("long-store-".repeat(11));
    std::fs::create_dir(&deep).unwrap();
    let socket = deep.join("broker.model");
    let start = || {
        Gateway::start(
            tmp.path(),
            &socket,
            "broker",
            Route {
                provider: "venice".into(),
                model: "long-path".into(),
                offline: true,
                ..Default::default()
            },
            None,
            false,
        )
    };
    std::fs::write(&socket, b"occupied").unwrap();
    assert!(start().is_err());
    assert_eq!(std::fs::read(&socket).unwrap(), b"occupied");
    std::fs::remove_file(&socket).unwrap();
    let service = start().unwrap();
    assert_eq!(
        socket.metadata().unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert!(request(&socket, &service.token, "/v1/models", json!({})).contains("long-path"));
    let rt = service.runtime.as_ref().unwrap();
    rt.block_on(harness::connect_gateway(socket.display().to_string()))
        .unwrap();
    drop(service);
    assert!(!socket.exists());
}

#[test]
fn response_tools_maintain_identity_across_chat_turns() {
    let f = json!({"type":"function","name":"lookup","parameters":{"type":"object"}});
    let request = json!({
        "tools":[{"type":"namespace","name":"alpha","tools":[f]},
                 {"type":"namespace","name":"beta","tools":[f]},
                 {"type":"web_search"}, f],
        "input":[{"type":"message","role":"user","content":"look up"},
                 {"type":"function_call","name":"lookup","namespace":"alpha","call_id":"a","arguments":"{}"},
                 {"type":"function_call","name":"lookup","namespace":"beta","call_id":"b","arguments":"{}"},
                 {"type":"function_call_output","call_id":"b","output":"two"},
                 {"type":"function_call_output","call_id":"a","output":"one"}]
    });
    let mut names = ToolMap::default();
    let chat = protocol::convert(Dialect::Responses, &request, &mut names).unwrap();
    assert!(names.omitted_web_search);
    let defs = chat["tools"].as_array().unwrap();
    assert_eq!(defs.len(), 3);
    let messages = chat["messages"].as_array().unwrap();
    assert_eq!(messages.len(), 4);
    assert_eq!(messages[1]["role"], "assistant");
    let calls = messages[1]["tool_calls"].as_array().unwrap();
    assert_eq!(calls.len(), 2);
    for i in 0..2 {
        assert_eq!(calls[i]["function"]["name"], defs[i]["function"]["name"]);
    }
    assert_ne!(calls[0]["function"]["name"], calls[1]["function"]["name"]);
    assert_eq!(messages[2]["tool_call_id"], "b");
    assert_eq!(messages[3]["tool_call_id"], "a");
    let reply = protocol::reply(
        Dialect::Responses,
        &json!({"choices":[{"message":messages[1]}]}),
        &names,
    );
    for (i, group) in ["alpha", "beta"].into_iter().enumerate() {
        let output = &reply["output"][i];
        assert_eq!(output["namespace"], group);
        assert_eq!(output["name"], "lookup");
        assert_eq!(output["call_id"], calls[i]["id"]);
    }
    let mut required = request;
    required["tool_choice"] = json!({"type":"web_search"});
    assert!(protocol::convert(Dialect::Responses, &required, &mut ToolMap::default()).is_err());
    required["tool_choice"] = json!("auto");
    required["tools"][3]["name"] = calls[1]["function"]["name"].clone();
    assert!(protocol::convert(Dialect::Responses, &required, &mut ToolMap::default()).is_err());
}
