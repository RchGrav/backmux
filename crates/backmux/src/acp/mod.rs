//! Agent Client Protocol (ACP) client, harness registry, and stdio broker.

pub mod archive_safe;
pub mod agent_writer;
pub(crate) mod activity;
pub(crate) mod auth;
pub mod broker;
pub mod changes;
pub mod client;
pub(crate) mod cline;
mod codex;
pub mod config;
pub mod connection;
pub mod deploy;
pub mod discover;
pub mod error;
pub mod event_log;
pub mod harnesses;
pub mod home;
pub mod identity;
pub mod install;
pub mod launch;
pub(crate) mod lifecycle;
pub(crate) mod masking;
pub(crate) mod messages;
pub mod msg_client;
pub mod msgs_log;
pub mod operator;
pub(crate) mod system_prompt;
pub(crate) mod pid_wait;
pub mod policy;
pub mod policy_builtin;
pub(crate) mod policy_store;
pub mod probe;
pub(crate) mod probe_io;
pub(crate) mod probe_session;
pub(crate) mod probe_proc;
pub mod protocol;
pub mod queue;
pub(crate) mod queue_watch;
pub(crate) mod prepared;
pub(crate) mod provider_keys;
pub(crate) mod provider_setup;
pub mod records;
pub mod registry;
pub mod registry_detect;
pub mod registry_net;
pub mod server;
pub mod server_client;
pub mod server_handshake;
mod server_join;
mod server_msg;
mod receipt_recovery;
pub(crate) mod server_pre_init;
pub mod server_perms;
mod server_policy;
pub mod server_replay;
pub(crate) mod server_signal;
pub mod server_spawn;
pub mod server_state;
pub mod server_streams;
mod server_turns;
pub mod sock;
pub mod transport;

#[cfg(test)]
mod archive_safe_tests;
#[cfg(test)]
mod policy_tests;
#[cfg(test)]
mod probe_tests;
#[cfg(test)]
mod registry_security_tests;
#[cfg(test)]
mod registry_tests;
#[cfg(test)]
mod server_clear_tests;
#[cfg(test)]
mod server_cancel_tests;
#[cfg(test)]
mod server_edge_tests;
#[cfg(test)]
mod server_tests;
#[cfg(test)]
mod server_fix_tests;
#[cfg(test)]
mod server_msg_tests;
#[cfg(test)]
mod server_msg_durability_tests;
#[cfg(test)]
mod server_msg_review_tests;
#[cfg(test)]
mod server_msg_edge_tests;
#[cfg(test)]
mod server_msg_r3_tests;
#[cfg(test)]
mod server_owner_tests;
#[cfg(test)]
mod server_policy_tests;
#[cfg(test)]
mod server_policy_edge_tests;
#[cfg(test)]
mod server_turn_tests;

#[cfg(test)]
mod tests {
    use std::io::{BufRead, BufReader, Read, Write};
    use std::sync::{Arc, Mutex};
    use std::thread;

    use serde_json::{json, Value};

    use crate::acp::client::{AcpClient, PermissionPolicy};

    struct PipeReader {
        buf: Arc<Mutex<(Vec<u8>, bool)>>,
    }

    struct PipeWriter {
        buf: Arc<Mutex<(Vec<u8>, bool)>>,
    }

    fn pipe_pair() -> (PipeReader, PipeWriter) {
        let shared = Arc::new(Mutex::new((Vec::new(), false)));
        (
            PipeReader {
                buf: Arc::clone(&shared),
            },
            PipeWriter { buf: shared },
        )
    }

    impl Read for PipeReader {
        fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
            loop {
                let mut guard = self.buf.lock().unwrap();
                if !guard.0.is_empty() {
                    let n = out.len().min(guard.0.len());
                    out[..n].copy_from_slice(&guard.0[..n]);
                    guard.0.drain(..n);
                    return Ok(n);
                }
                if guard.1 {
                    return Ok(0);
                }
                drop(guard);
                thread::sleep(std::time::Duration::from_millis(2));
            }
        }
    }

    impl Write for PipeWriter {
        fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
            self.buf.lock().unwrap().0.extend_from_slice(data);
            Ok(data.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl Drop for PipeWriter {
        fn drop(&mut self) {
            self.buf.lock().unwrap().1 = true;
        }
    }

    #[test]
    fn mock_acp_harness_initialize_session_prompt_and_permissions() {
        let (c2a_r, c2a_w) = pipe_pair();
        let (a2c_r, mut a2c_w) = pipe_pair();

        let captured_mcp = Arc::new(Mutex::new(Value::Null));
        let captured_perm_outcomes = Arc::new(Mutex::new(Vec::<Value>::new()));
        let mcp_clone = Arc::clone(&captured_mcp);
        let perm_clone = Arc::clone(&captured_perm_outcomes);

        let agent = thread::spawn(move || {
            let mut reader = BufReader::new(c2a_r);
            let mut line = String::new();
            let mut perm_req_id = 100i64;

            loop {
                line.clear();
                if reader.read_line(&mut line).unwrap() == 0 {
                    break;
                }
                let msg: Value = serde_json::from_str(line.trim()).unwrap();
                let method = msg["method"].as_str().unwrap_or("");
                let id = msg["id"].clone();

                match method {
                    "initialize" => {
                        let resp = json!({
                            "jsonrpc": "2.0",
                            "id": id,
                            "result": { "protocolVersion": 1, "agentCapabilities": {} }
                        });
                        writeln!(a2c_w, "{resp}").unwrap();
                    }
                    "session/new" => {
                        *mcp_clone.lock().unwrap() = msg["params"]["mcpServers"].clone();
                        let resp = json!({
                            "jsonrpc": "2.0",
                            "id": id,
                            "result": { "sessionId": "sess-42" }
                        });
                        writeln!(a2c_w, "{resp}").unwrap();
                    }
                    "session/prompt" => {
                        let upd = json!({
                            "jsonrpc": "2.0",
                            "method": "session/update",
                            "params": {
                                "sessionId": "sess-42",
                                "update": { "type": "agent_message_chunk", "text": "Working..." }
                            }
                        });
                        writeln!(a2c_w, "{upd}").unwrap();

                        let pid = perm_req_id;
                        perm_req_id += 1;
                        let preq = json!({
                            "jsonrpc": "2.0",
                            "id": pid,
                            "method": "session/request_permission",
                            "params": {
                                "sessionId": "sess-42",
                                "toolCall": { "title": "run_tests" },
                                "options": [
                                    { "optionId": "allow-once", "name": "Allow", "kind": "allow_once" },
                                    { "optionId": "reject-once", "name": "Deny", "kind": "reject_once" }
                                ]
                            }
                        });
                        writeln!(a2c_w, "{preq}").unwrap();

                        line.clear();
                        reader.read_line(&mut line).unwrap();
                        let presp: Value = serde_json::from_str(line.trim()).unwrap();
                        perm_clone
                            .lock()
                            .unwrap()
                            .push(presp["result"]["outcome"].clone());

                        let resp = json!({
                            "jsonrpc": "2.0",
                            "id": id,
                            "result": { "stopReason": "end_turn" }
                        });
                        writeln!(a2c_w, "{resp}").unwrap();
                    }
                    _ => {}
                }
            }
        });

        let mut client = AcpClient::new(BufReader::new(a2c_r), c2a_w);
        let init = client.initialize("backmux", "0.1.0").unwrap();
        assert_eq!(init.protocol_version, 1);

        let sess = client.session_new("/tmp", "bm-pane-7", Vec::new()).unwrap();
        assert_eq!(sess.session_id, "sess-42");

        let mcp = captured_mcp.lock().unwrap().clone();
        assert_eq!(mcp[0]["name"], "backmux");
        assert_eq!(mcp[0]["command"], "backmux");
        assert_eq!(mcp[0]["args"], json!(["mcp", "--session", "bm-pane-7", "--control"]));

        client.set_permission_policy(PermissionPolicy::Auto);
        let mut updates = Vec::new();
        let res1 = client
            .session_prompt("sess-42", "run checks", |u| updates.push(u.update.clone()))
            .unwrap();
        assert_eq!(res1.stop_reason, "end_turn");
        assert_eq!(updates.len(), 1);
        assert_eq!(updates[0]["text"], "Working...");

        client.set_permission_policy(PermissionPolicy::Deny);
        let res2 = client
            .session_prompt("sess-42", "delete files", |_| {})
            .unwrap();
        assert_eq!(res2.stop_reason, "end_turn");

        drop(client);
        agent.join().unwrap();

        let outcomes = captured_perm_outcomes.lock().unwrap();
        assert_eq!(outcomes.len(), 2);
        assert_eq!(
            outcomes[0],
            json!({ "outcome": "selected", "optionId": "allow-once" })
        );
        assert_eq!(outcomes[1], json!({ "outcome": "cancelled" }));
    }

    #[test]
    fn acp_v2_resume_close_steering_and_compaction_updates() {
        use crate::acp::protocol::{ParsedSessionUpdate, SessionUpdateParams};

        let (c2a_r, c2a_w) = pipe_pair();
        let (a2c_r, mut a2c_w) = pipe_pair();
        let seen_methods = Arc::new(Mutex::new(Vec::<String>::new()));
        let methods_clone = Arc::clone(&seen_methods);

        let agent = thread::spawn(move || {
            let mut reader = BufReader::new(c2a_r);
            let mut line = String::new();
            loop {
                line.clear();
                if reader.read_line(&mut line).unwrap() == 0 {
                    break;
                }
                let msg: Value = serde_json::from_str(line.trim()).unwrap();
                let method = msg["method"].as_str().unwrap_or("").to_string();
                let id = msg["id"].clone();
                methods_clone.lock().unwrap().push(method.clone());
                let resp = match method.as_str() {
                    "initialize" => json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {
                            "protocolVersion": 2,
                            "agentCapabilities": {},
                            "_meta": {
                                "steering_supported": true,
                                "auth_status_supported": true
                            }
                        }
                    }),
                    "session/resume" => json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": { "resumed": true, "sessionId": msg["params"]["sessionId"] }
                    }),
                    "session/prompt" => json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": { "accepted": true }
                    }),
                    "session/close" => json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": { "closed": true }
                    }),
                    _ => continue,
                };
                writeln!(a2c_w, "{resp}").unwrap();
            }
        });

        let mut client = AcpClient::new(BufReader::new(a2c_r), c2a_w);
        let init = client.initialize("backmux", "0.1.0").unwrap();
        assert!(init.steering_supported());
        assert!(init.auth_status_supported());
        assert!(client.steering_supported());
        assert!(client.auth_status_supported());

        let resumed = client
            .session_resume("sess-99", "/work", "bm-pane-9", Vec::new())
            .unwrap();
        assert_eq!(resumed["resumed"], true);

        let steered = client.session_steering("sess-99", "focus on tests").unwrap();
        assert_eq!(steered["accepted"], true);

        let closed = client.session_close("sess-99").unwrap();
        assert_eq!(closed["closed"], true);

        drop(client);
        agent.join().unwrap();

        assert_eq!(
            *seen_methods.lock().unwrap(),
            vec!["initialize", "session/resume", "session/prompt", "session/close"]
        );

        let comp = SessionUpdateParams {
            session_id: "sess-99".to_string(),
            update: json!({ "sessionUpdate": "compaction_update", "status": "completed" }),
        };
        assert!(matches!(
            comp.parse_update(),
            ParsedSessionUpdate::CompactionUpdate { status: Some(ref s), .. } if s == "completed"
        ));

        let chunk = SessionUpdateParams {
            session_id: "sess-99".to_string(),
            update: json!({ "sessionUpdate": "compaction_summary_chunk", "text": "summary..." }),
        };
        assert_eq!(
            chunk.parse_update(),
            ParsedSessionUpdate::CompactionSummaryChunk {
                text: "summary...".to_string()
            }
        );

        let usage = SessionUpdateParams {
            session_id: "sess-99".to_string(),
            update: json!({ "sessionUpdate": "usage", "used": 12000, "size": 200000, "cost": { "usd": 0.12 } }),
        };
        match usage.parse_update() {
            ParsedSessionUpdate::Usage(u) => {
                assert_eq!(u.used, Some(12000));
                assert_eq!(u.size, Some(200000));
                assert_eq!(u.cost, Some(json!({ "usd": 0.12 })));
            }
            other => panic!("expected Usage, got {other:?}"),
        }
    }
}

#[cfg(test)]
mod receipt_recovery_tests;
