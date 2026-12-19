//! Exercise receipt persistence through a broker restart with an unavailable history file.
use super::queue::{enqueue_msg, msgs_history_path, queue_path, read_queued_msgs, QueuedMsg};
use super::server_fix_tests::{is_event, join};
use super::server_msg_tests::{empty_masker, ok_end_turn, recv_until, rpc_msg, start_agent};
use super::server_tests::{temp_store, TestClient};
use serde_json::json;
use std::{fs, io::Write};

#[test]
fn failed_history_append_preserves_the_outcome_without_resending() {
    for refused in [false, true] {
        let store = temp_store("receipt-recovery");
        let history = msgs_history_path(&store, "r1").unwrap();
        let queue = queue_path(&store, "r1").unwrap();
        fs::create_dir_all(&history).unwrap();
        let (broker, agent, _) = start_agent(
            &store,
            "r1",
            "s1",
            1,
            json!({}),
            empty_masker(),
            None,
            move |m, w| {
                if m["method"] == "session/prompt" {
                    if refused {
                        writeln!(
                            w,
                            "{}",
                            json!({"jsonrpc":"2.0","id":m["id"],
                            "error":{"code":-32603,"message":"refused"}})
                        )
                        .unwrap();
                    } else {
                        ok_end_turn(w, &m["id"]);
                    }
                }
                true
            },
        );
        let mut ctrl = TestClient::connect(&broker.socket_path);
        join(&mut ctrl, 1, "s1");
        let key = "a".repeat(32);
        let request = json!({"text":"once", "idempotencyKey":key});
        let reply = rpc_msg(&broker.socket_path, request.clone());
        recv_until(&mut ctrl, |m| is_event(m, "turn_ended"));
        assert_eq!(
            rpc_msg(&broker.socket_path, request)["result"],
            reply["result"]
        );
        broker.shutdown_and_join().unwrap();
        agent.join().unwrap();
        assert!(
            queue.exists(),
            "lost the receipt when history could not be written"
        );
        assert!(read_queued_msgs(&store, "r1").unwrap().is_empty());
        fs::remove_dir(&history).unwrap();
        let mut next = QueuedMsg::new("second".into(), None, None, false, true, None);
        let first_id = reply["result"]["id"].as_str().unwrap();
        next.id = first_id.to_string();
        let (next, _) = enqueue_msg(&store, "r1", next).unwrap();
        assert_ne!(next.id, first_id);
        let (broker, agent, seen) = start_agent(
            &store,
            "r1",
            "s1",
            1,
            json!({}),
            empty_masker(),
            None,
            |m, w| {
                if m["method"] == "session/prompt" {
                    ok_end_turn(w, &m["id"]);
                    return false;
                }
                true
            },
        );
        broker.join().unwrap();
        agent.join().unwrap();
        let log = fs::read_to_string(&history).unwrap();
        let outcome = if refused { "failed" } else { "acknowledged" };
        assert_eq!(
            log.matches(&format!("#key - {key} {first_id} {outcome}\n"))
                .count(),
            1,
            "{log}"
        );
        assert_eq!(log.lines().count(), 4);
        let seen = seen.lock().unwrap();
        let prompt = seen
            .iter()
            .find(|m| m["method"] == "session/prompt")
            .unwrap();
        assert_eq!(prompt["params"]["_meta"]["backmux"]["msg"]["id"], next.id);
        assert!(!queue.exists());
        fs::remove_dir_all(store).unwrap();
    }
}

#[test]
fn restart_completes_an_interrupted_receipt_at_row_and_key_boundaries() {
    use super::msgs_log::load_msgs_index;
    use super::queue::MsgState;

    let store = tempfile::tempdir().unwrap();
    let history = msgs_history_path(store.path(), "partial").unwrap();
    let queue = queue_path(store.path(), "partial").unwrap();
    let mut msg = QueuedMsg::new("hello".repeat(50), None, None, false, true, None);
    msg.id = "abc123".to_string();
    msg.idempotency_key = "b".repeat(32);
    msg.state = MsgState::Acknowledged;
    msg.ts_ms = 1000;
    let row = format!(
        "abc123 1 0 - {}\n#key - {} abc123 acknowledged\n",
        "68656c6c6f".repeat(50),
        msg.idempotency_key
    );
    let earlier = "de0123 0 0 - 61\n#key - older de0123 acknowledged\n";
    for cut in [
        0,
        1,
        510,
        513,
        514,
        530,
        row.len() - 2,
        row.len() - 1,
        row.len(),
    ] {
        fs::write(&history, format!("{earlier}{}", &row[..cut])).unwrap();
        fs::write(&queue, serde_json::to_vec(&msg).unwrap()).unwrap();
        let mut index = load_msgs_index(store.path(), "partial", 1);
        super::receipt_recovery::recover(store.path(), "partial", &mut index);
        assert_eq!(
            fs::read_to_string(&history).unwrap(),
            format!("{earlier}{row}"),
            "cut at {cut}"
        );
        assert!(!queue.exists());
    }
}
