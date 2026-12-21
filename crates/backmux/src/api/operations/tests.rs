use super::*;
use std::sync::mpsc;

#[test]
fn a_terminal_status_preserves_all_unread_events_and_their_order() {
    let mut ops = Operations::default();
    let op = Arc::new(Operation::default());
    ops.entries.insert(1, op.clone());
    op.update(json!({"stream":"stdout","text":"first"}));
    op.update(json!({"stream":"stderr","text":"second"}));
    op.finish(Reply::ok(json!({"value":42})));
    op.update(json!("late"));
    let read = |cursor: &str| {
        ops.prepare(json!({"id":"O1","cursor":cursor,"limit":1}), false)
            .unwrap()
            .wait()
            .unwrap()
            .body
    };
    assert_eq!(read("0")["data"]["events"][0]["state"], "running");
    let first = read("1");
    assert_eq!(first, read("1"));
    assert_eq!(first["data"]["state"], "completed");
    assert_eq!(first["data"]["result"]["data"]["value"], 42);
    assert_eq!(first["data"]["has_more"], true);
    assert_eq!(first["data"]["events"][0]["text"], "first");
    assert_eq!(first["next"]["action"], "operation.read");
    assert_eq!(first["next"]["arguments"]["limit"], 1);
    let second = ops
        .prepare(first["next"]["arguments"].clone(), false)
        .unwrap()
        .wait()
        .unwrap()
        .body;
    assert_eq!(second["data"]["events"][0]["text"], "second");
    let last = read(second["cursor"].as_str().unwrap());
    assert_eq!(last["data"]["events"], json!([{"state":"completed"}]));
    assert_eq!(last["data"]["has_more"], false);
    assert!(last.get("next").is_none());
    assert_eq!(read("4")["data"]["events"], json!([]));
}

#[test]
fn cancellation_can_publish_a_final_event_and_runs_once() {
    let mut ops = Operations::default();
    let (tx, rx) = mpsc::channel();
    let (ready, registered) = mpsc::channel();
    let launch = ops
        .start(OutputGuard::default(), move |op| {
            let weak = Arc::downgrade(op);
            op.on_cancel(move || {
                let op = weak.upgrade().unwrap();
                op.update(json!({"phase":"stopping"}));
                tx.send(()).unwrap();
            });
            ready.send(()).unwrap();
            rx.recv_timeout(Duration::from_secs(3)).unwrap();
            Reply::fail("stopped", "Stopped.", "test")
        })
        .unwrap();
    assert_eq!(launch.body["cursor"], "1");
    assert_eq!(launch.body["next"]["arguments"]["cursor"], "1");
    let id = &launch.body["data"]["id"];
    registered.recv_timeout(Duration::from_secs(3)).unwrap();
    let pending = ops
        .prepare(
            // The worker may publish its final state before this read starts.
            json!({"id":id,"cursor":launch.body["cursor"],"wait_ms":3000,"limit":1}),
            false,
        )
        .unwrap();
    for _ in 0..2 {
        ops.prepare(json!({"id":id}), true).unwrap().wait().unwrap();
    }
    let update = pending.wait().unwrap().body;
    assert_eq!(update["data"]["events"][0]["phase"], "stopping");
    assert_eq!(update["next"]["arguments"]["wait_ms"], 3000);
    let finish = ops
        .prepare(json!({"id":id,"cursor":"2","wait_ms":3000}), false)
        .unwrap()
        .wait()
        .unwrap()
        .body;
    assert_eq!(finish["data"]["state"], "cancelled");
    assert!(finish.get("next").is_none());
}

#[test]
fn cancellation_before_registration_runs_the_callback_immediately() {
    let op = Operation::default();
    op.cancel();
    let (tx, rx) = mpsc::channel();
    op.on_cancel(move || tx.send(()).unwrap());
    rx.try_recv().unwrap();
}

#[test]
fn dropping_a_host_wakes_an_independent_reader() {
    let mut ops = Operations::default();
    ops.entries.insert(1, Arc::default());
    let wait = ops
        .prepare(json!({"id":"O1","cursor":"1","wait_ms":30000}), false)
        .unwrap();
    let (tx, rx) = mpsc::channel();
    let thread = std::thread::spawn(move || tx.send(wait.wait().unwrap().body).unwrap());
    drop(ops);
    let closed = rx.recv_timeout(Duration::from_secs(2)).unwrap();
    assert_eq!(closed["cursor"], "1");
    assert_eq!(closed["data"]["host_closed"], true);
    assert!(closed.get("next").is_none());
    thread.join().unwrap();
}

#[test]
fn a_new_connection_rejects_an_old_operation_id() {
    let mut a = Operations::default();
    let mut b = Operations::default();
    let old = a
        .start(OutputGuard::default(), |_| Reply::ok(Value::Null))
        .unwrap();
    let new = b
        .start(OutputGuard::default(), |_| Reply::ok(Value::Null))
        .unwrap();
    let stale = &old.body["data"]["id"];
    assert_ne!(*stale, new.body["data"]["id"]);
    assert!(b.prepare(json!({"id":stale}), true).is_err());
}

#[test]
fn a_local_handle_waits_for_completion_and_cancels_without_borrowing_the_host() {
    use crate::api::{Config, Host};
    let mut host = Host::open(Config {
        control: true,
        ..Default::default()
    })
    .unwrap();
    let (finished, wait) = mpsc::channel();
    let r = host
        .start_operation(move |op| {
            op.on_cancel(move || {
                finished.send(()).unwrap();
            });
            wait.recv_timeout(Duration::from_secs(2)).unwrap();
            Reply::fail("stopped", "Stopped.", "test")
        })
        .unwrap();
    let id = r.body["data"]["id"].as_str().unwrap();
    let handle = host.operation(id).unwrap();
    let another = handle.clone();
    let waiter = std::thread::spawn(move || another.wait().unwrap());
    handle.cancel();
    assert_eq!(waiter.join().unwrap().body["status"], "cancelled");
    assert_eq!(handle.wait().unwrap().body["status"], "cancelled");
    host.close();
    assert!(host.operation(id).is_err());
}

#[test]
fn pending_completion_unblocks_when_the_owner_closes() {
    let mut ops = Operations::default();
    let op = Arc::new(Operation::default());
    ops.entries.insert(7, op.clone());
    let handle = OperationHandle(op);
    ops.close();
    assert!(handle.wait().is_err());
}

#[test]
fn independent_event_readers_advance_and_release_registration_on_completion() {
    use crate::api::{
        tests::{event_ready, read_event},
        Config, Host,
    };
    let mut host = Host::open(Config::default()).unwrap();
    let op = Arc::new(Operation::default());
    host.operations.entries.insert(15, op.clone());
    let mut fast = host
        .subscribe("operation.read", json!({"id":"O15","wait_ms":30000}))
        .unwrap();
    let mut slow = host
        .subscribe("operation.read", json!({"id":"O15","limit":1}))
        .unwrap();
    assert_eq!(read_event(&mut fast)["cursor"], "1");
    assert!(!event_ready(&fast, 0));
    assert!(fast.try_read().unwrap().is_none());
    op.update(json!({"text":"one"}));
    assert_eq!(
        read_event(&mut fast)["data"]["events"],
        json!([{"text":"one"}])
    );
    assert!(!event_ready(&fast, 0));
    op.update(json!({"text":"two"}));
    op.finish(Reply::ok(json!({"n":2})));
    let end = read_event(&mut fast);
    assert_eq!(end["cursor"], "4");
    assert!(fast.is_finished());
    assert_eq!(
        end["data"]["events"],
        json!([{"text":"two"},{"state":"completed"}])
    );
    for cursor in 0..4 {
        let actual = read_event(&mut slow);
        let expected = host
            .call(
                "operation.read",
                json!({"id":"O15","limit":1,"cursor":cursor.to_string()}),
                Some(false),
            )
            .unwrap();
        assert_eq!(actual, expected.body);
        assert_eq!(slow.is_finished(), cursor == 3);
    }
    assert!(slow.try_read().unwrap().is_none());
    assert!(op
        .state
        .lock()
        .unwrap()
        .listeners
        .iter()
        .all(|w| w.strong_count() == 0));
    let mut late = host
        .subscribe("operation.read", json!({"id":"O15","cursor":"4"}))
        .unwrap();
    assert_eq!(read_event(&mut late)["data"]["result"]["data"]["n"], 2);
    assert!(late.is_finished());
    assert!(host
        .subscribe("operation.read", json!({"id":"O15","cursor":"5"}))
        .is_err());
}

#[test]
fn cancelling_an_operation_wakes_readers_and_host_shutdown_ends_a_pending_read() {
    use crate::api::{
        tests::{event_ready, read_event},
        Config, Host,
    };
    let mut host = Host::open(Config {
        control: true,
        ..Default::default()
    })
    .unwrap();
    let (tx, rx) = mpsc::channel();
    let reply = host
        .start_operation(move |op| {
            op.on_cancel(move || tx.send(()).unwrap());
            rx.recv_timeout(Duration::from_secs(4)).unwrap();
            op.update(json!({"message":"last"}));
            Reply::new("cancelled", json!({}))
        })
        .unwrap();
    let id = &reply.body["data"]["id"];
    let mut events = host
        .subscribe("operation.read", json!({"id":id,"cursor":"1"}))
        .unwrap();
    host.operation(id.as_str().unwrap()).unwrap().cancel();
    let mut updates = vec![];
    while !events.is_finished() {
        updates.extend_from_slice(
            read_event(&mut events)["data"]["events"]
                .as_array()
                .unwrap(),
        );
    }
    assert_eq!(
        updates,
        [json!({"message":"last"}), json!({"state":"cancelled"})]
    );
    host.operations.entries.insert(15, Arc::default());
    let mut pending = host
        .subscribe("operation.read", json!({"id":"O15","cursor":"1"}))
        .unwrap();
    assert!(!event_ready(&pending, 0));
    host.close();
    assert!(event_ready(&pending, 1000));
    assert!(pending.try_read().is_err());
    assert!(pending.is_finished());
}

#[test]
fn a_vault_change_hides_retained_output_without_blocking_cancellation() {
    use crate::api::{Config, Host};
    let dir = tempfile::tempdir().unwrap();
    let mut host = Host::open(Config {
        control: true,
        verbs: vec!["run".into()],
        store_dir: dir.path().to_owned(),
        ..Default::default()
    })
    .unwrap();
    let (finish, wait) = mpsc::channel();
    let (started, ready) = mpsc::channel();
    let token = "secret-split-across-two-events";
    let launch = host
        .start_operation(move |op| {
            op.on_cancel(move || finish.send(()).unwrap());
            op.update(json!({"stream":"stdout","text":&token[..10]}));
            started.send(()).unwrap();
            wait.recv_timeout(Duration::from_secs(4)).unwrap();
            op.update(json!({"stream":"stdout","text":&token[10..]}));
            let mut reply = Reply::ok(json!({"text":token}));
            reply.image = Some(Arc::from(token.as_bytes()));
            reply
        })
        .unwrap();
    let id = launch.body["data"]["id"].as_str().unwrap();
    let args = json!({"id":id,"cursor":"1"});
    let handle = host.operation(id).unwrap();
    let read = host.prepare_read("operation.read", args.clone()).unwrap();
    let mut events = host.subscribe("operation.read", args.clone()).unwrap();
    ready.recv_timeout(Duration::from_secs(4)).unwrap();
    let path = dir.path().join("vault");
    let mut vault = crate::vault::Vault::open(&path).unwrap();
    vault.set("test", token).unwrap();
    let hidden = |r: Reply| {
        assert_eq!(r.body["error"]["code"], "vault_changed", "{:?}", r.body);
        assert!(!r.body.to_string().contains(&token[..10]));
        assert!(!r.body.to_string().contains(&token[10..]));
        assert!(r.image.is_none());
    };
    hidden(read.wait().unwrap());
    hidden(events.try_read().unwrap().unwrap());
    assert!(events.is_finished());
    let cancelled = host
        .call("operation.cancel", json!({"id":id}), None)
        .unwrap();
    assert_eq!(cancelled.body["status"], "ok");
    let data = &cancelled.body["data"];
    assert_eq!(data["cancel_requested"], true);
    assert_eq!(data["output_error"]["code"], "vault_changed");
    assert!(data.get("result").is_none() && data.get("events").is_none());
    assert!(cancelled.image.is_none());
    hidden(handle.wait().unwrap());
    let done = host.call("operation.read", args, None).unwrap();
    assert_eq!(done.body["data"]["state"], "completed");
    hidden(done);
    // The mask source does not grant access to credential previews.
    let listing = host.call("credentials.list", json!({}), None).unwrap();
    assert_eq!(listing.body["data"]["names"], json!([]));
    let profs = host.call("agent.profiles", json!({}), None).unwrap();
    assert!(
        profs.body["data"]["accounts"]
            .as_array()
            .unwrap()
            .iter()
            .all(|a| a["kind"] != "vault_key"),
        "{:?}",
        profs.body
    );
    assert!(host.vault.is_none());
    assert_ne!(host.masker.mask_str(token), token);
}

#[test]
fn cursor_producers_can_detect_rejected_events() {
    let op = Operation::default();
    assert!(op.publish(json!("first")).unwrap());
    op.cancel();
    assert!(!op.publish(json!("late")).unwrap());
    assert_eq!(op.state.lock().unwrap().updates, [json!("first")]);

    let full = Operation::default();
    full.state.lock().unwrap().update_bytes = 8 * 1024 * 1024;
    assert!(!full.publish(json!("over limit")).unwrap());
    assert!(!full.publish(json!("still full")).unwrap());
    assert_eq!(
        full.state.lock().unwrap().updates,
        [json!({"truncated":true})]
    );
}
