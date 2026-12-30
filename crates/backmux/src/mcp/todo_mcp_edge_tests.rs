//! Boundary regressions for scoped Todo MCP requests and tool dispatch.
use super::todo_server::{TodoMcpConfig, TodoMcpRole, TodoMcpServer};
use serde_json::{json, Value};

fn server() -> (tempfile::TempDir, TodoMcpServer) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("project");
    std::fs::create_dir_all(root.join(".git")).unwrap();
    let store = dir.path().join("store");
    std::fs::create_dir_all(&store).unwrap();
    let server = TodoMcpServer::open(TodoMcpConfig::new(store, root, TodoMcpRole::Operator)).unwrap();
    (dir, server)
}

fn call(server: &mut TodoMcpServer, name: &str, arguments: Value) -> Value {
    server.handle_json_rpc_value(json!({"jsonrpc":"2.0","id":1,"method":"tools/call",
        "params":{"name":name,"arguments":arguments}})).unwrap()
}

#[test]
fn todo_mcp_rejects_invalid_envelopes_and_ignores_valid_notifications() {
    let (_dir, mut server) = server();
    for input in [json!(null), json!([]), json!({"id":1,"method":"tools/list"}),
        json!({"jsonrpc":"1.0","id":1,"method":"tools/list"}),
        json!({"jsonrpc":"2.0","id":1,"method":"tools/list","params":false})] {
        assert_eq!(server.handle_json_rpc_value(input).unwrap()["error"]["code"], -32600);
    }
    assert!(server.handle_json_rpc_value(json!({"jsonrpc":"2.0","method":"notifications/initialized"})).is_none());
}

#[test]
fn todo_mcp_negotiates_implemented_protocol_and_structured_output() {
    let (_dir, mut server) = server();
    for (requested, expected, structured) in [
        ("future-version", "2025-06-18", true),
        ("2025-03-26", "2025-03-26", false),
        ("2024-11-05", "2024-11-05", false),
    ] {
        let initialized = server.handle_json_rpc_value(json!({"jsonrpc":"2.0","id":1,
            "method":"initialize","params":{"protocolVersion":requested}})).unwrap();
        assert_eq!(initialized["result"]["protocolVersion"], expected);
        let response = call(&mut server, "todo_project_context", json!({}));
        assert_eq!(response["result"].get("structuredContent").is_some(), structured);
    }
}

#[test]
fn todo_mcp_rejects_unlisted_mutations_and_bad_links_before_creation() {
    let (_dir, mut server) = server();
    let invalid = call(&mut server, "todo_update", json!({"id":1,"action":"remove-comment"}));
    assert_eq!(invalid["error"]["code"], -32602);
    let invalid_kind = call(&mut server, "todo_create", json!({"title":"Bad kind", "kind":"typo"}));
    assert_eq!(invalid_kind["error"]["code"], -32602);
    let bad_link = call(&mut server, "todo_create", json!({"title":"No orphan", "kind":"proposal", "related":999}));
    assert_eq!(bad_link["result"]["isError"], true);
    let list = call(&mut server, "todo_find", json!({"state":"all"}));
    let body: Value = serde_json::from_str(list["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(body["data"]["issues"], json!([]));
}

#[test]
fn todo_mcp_observer_reports_requests_and_responses_without_altering_framing() {
    let (_dir, mut server) = server();
    let input = b"{\"jsonrpc\":\"2.0\",\"id\":7,\"method\":\"ping\"}\n{\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\"}\n";
    let mut output = Vec::new();
    let mut observed = Vec::new();
    server.run_streams_observed(&input[..], &mut output, |request, response, _| {
        observed.push((request["method"].clone(), response.is_some()));
    }).unwrap();
    assert_eq!(observed, vec![(json!("ping"), true), (json!("notifications/initialized"), false)]);
    let reply: Value = serde_json::from_slice(&output).unwrap();
    assert_eq!(reply["id"], 7);
    assert_eq!(reply["result"], json!({}));
}
