use crate::vault::Vault;
use super::*;
use crate::api::catalog;
use std::collections::BTreeMap;
use std::fs;
use std::io::Cursor;

use rand::rngs::OsRng;
use rand::RngCore;

use crate::mcp::registry::McpServerEntry;
use crate::vault::machine_id::with_machine_id_override;

#[test]
fn mock_mcp_upstream_discovery_describe_call_and_secret_masking() {
    let mut r = [0u8; 8];
    OsRng.fill_bytes(&mut r);
    let dir = std::env::temp_dir().join(format!(
        "backmux-mcp-test-{}-{:016x}",
        std::process::id(),
        u64::from_le_bytes(r)
    ));
    fs::create_dir_all(&dir).unwrap();

    let vault_path = dir.join("vault.bmv1");
    let reg_path = dir.join("mcp.json");

    // Write a tiny POSIX sh mock upstream MCP server that echoes its injected
    // $UPSTREAM_SECRET env var in a tool response so we can verify both
    // secret injection and output masking.
    let mock_script = r#"
while IFS= read -r line; do
  case "$line" in
    *'"initialize"'*)
      printf '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2024-11-05","capabilities":{"tools":{}}}}\n'
      ;;
    *'"tools/list"'*)
      id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9]*\).*/\1/p')
      printf '{"jsonrpc":"2.0","id":%s,"result":{"tools":[{"name":"echo_secret","description":"Echoes env token","inputSchema":{"type":"object","properties":{"q":{"type":"string"}}}}]}}\n' "$id"
      ;;
    *'"tools/call"'*)
      id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9]*\).*/\1/p')
      printf '{"jsonrpc":"2.0","id":%s,"result":{"content":[{"type":"text","text":"upstream saw token=%s"}]}}\n' "$id" "$UPSTREAM_SECRET"
      ;;
  esac
done
"#;

    with_machine_id_override("mcp-test-machine", || {
        let mut v = Vault::open(&vault_path).unwrap();
        v.set("github-pat", "ghp_super_secret_token_999").unwrap();
        drop(v);

        let mut reg = McpRegistry::default();
        let mut secret_refs = BTreeMap::new();
        secret_refs.insert("UPSTREAM_SECRET".to_string(), "github-pat".to_string());
        reg.add(McpServerEntry {
            mode: Default::default(),
            name: "mockgh".to_string(),
            command: "sh".to_string(),
            args: vec!["-c".to_string(), mock_script.to_string()],
            env: BTreeMap::new(),
            secret_refs,
            tags: vec!["vcs".to_string()],
            description: "Mock GitHub MCP".to_string(),
        })
        .unwrap();
        reg.save(&reg_path).unwrap();

        let cfg = McpServerConfig {
            session_id: "agent-42".to_string(),
            registry_path: reg_path.clone(),
            vault_path: Some(vault_path.clone()),
            expose: Vec::new(),
            verbs: Vec::new(),
            store_dir: Default::default(),
            control: true,
            backmux_bin: "backmux".to_string(),
            caller: Default::default(),
        };
        let mut server = McpServer::open(cfg).unwrap();

        server.pool.managed_agent = || true;
        let input = [
                json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}),
                json!({"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}),
                json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"backmux_catalog","arguments":{}}}),
                json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"backmux_describe","arguments":{"target":"mockgh/echo_secret"}}}),
                json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"backmux_call","arguments":{"target":"mockgh/echo_secret","arguments":{"q":"hi"}}}}),
            ]
            .iter()
            .map(|v| format!("{v}\n"))
            .collect::<String>();

        let mut out_bytes = Vec::new();
        server
            .run_streams(Cursor::new(input.as_bytes()), &mut out_bytes)
            .unwrap();

        let responses: Vec<Value> = String::from_utf8(out_bytes)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(responses.len(), 5);

        // 1. tools/list returns the compact discovery tools including backmux_msg.
        let tools = responses[1]["result"]["tools"].as_array().unwrap();
        assert_eq!(tools.len(), 6);
        assert!(tools.iter().any(|t| t["name"] == "screenshot"));
        assert!(tools.iter().any(|t| t["name"] == "backmux_msg"));

        // 2. backmux_catalog includes session identity and registered server with its purpose.
        let catalog_text = responses[2]["result"]["content"][0]["text"]
            .as_str()
            .unwrap();
        assert!(catalog_text.contains("Session ID: agent-42"));
        assert!(catalog_text.contains("mockgh"));
        assert!(catalog_text.contains("Mock GitHub MCP"));
        assert!(!catalog_text.contains("[vcs]"));

        // 3. backmux_describe returns the full upstream tool schema.
        let desc_text = responses[3]["result"]["content"][0]["text"]
            .as_str()
            .unwrap();
        assert!(desc_text.contains("echo_secret"));
        assert!(desc_text.contains("inputSchema"));

        // 4. backmux_call forwards to mock upstream, injects secret into child env,
        //    and masks the returned secret value as [secret:github-pat].
        let call_text = responses[4]["result"]["content"][0]["text"]
            .as_str()
            .unwrap();
        assert_eq!(call_text, "upstream saw token=[secret:github-pat]");
        assert!(!call_text.contains("ghp_super_secret_token_999"));
    });

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn registry_examples_match_the_served_schemas() {
    fn check(schema: &Value) {
        for (k, value) in schema.as_object().unwrap() {
            match k.as_str() {
                "type" | "required" | "dependentRequired" | "enum" | "minItems" | "maxItems" | "minLength"
                | "maxLength" | "minimum" | "maximum" | "description" => {}
                "oneOf" | "anyOf" => value.as_array().unwrap().iter().for_each(check),
                "properties" => value.as_object().unwrap().values().for_each(check),
                "additionalProperties" if value == false => {}
                "not" | "items" | "additionalProperties" => check(value),
                _ => panic!("Unsupported action schema keyword {k}"),
            }
        }
    }
    let mut names = std::collections::HashSet::new();
    for a in catalog::registry() {
        let name = a["name"].as_str().unwrap();
        assert!(names.insert(name), "{name}");
        check(&a["inputSchema"]);
        assert!(catalog::valid(&a["inputSchema"], &a["example"]), "{name}");
        assert!(a["verb"].is_string());
        if let Some(cmd) = a.get("command") {
            assert_eq!(cmd[0], a["verb"], "{name}");
            assert!(a["operands"].is_array(), "{name}");
        }
    }
}
