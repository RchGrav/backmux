use super::*;
use std::io::{Read, Write};

fn request(socket: &Path, key: &str, path: &str, body: Value) -> String {
    let mut stream = std::os::unix::net::UnixStream::connect(socket).unwrap();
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
    let chat = protocol::convert(Dialect::Messages, &request).unwrap();
    assert_eq!(chat["messages"][0]["content"], "Keep IDs");
    assert_eq!(chat["messages"][1]["tool_calls"][1]["id"], "b");
    assert_eq!(chat["messages"][2]["tool_call_id"], "b");
    assert_eq!(chat["messages"][3]["tool_call_id"], "a");
    assert!(
        protocol::convert(Dialect::Responses, &json!({"previous_response_id":"other"})).is_err()
    );
}
