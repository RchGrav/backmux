use super::*;
use crate::{
    acp::policy::BrokerPolicy,
    api::{CallerSandboxPolicy, Config},
    vault::mask::SecretMasker,
};
use std::{
    fs,
    os::unix::fs::symlink,
    path::Path,
    sync::{Arc, Mutex},
};
use th::{
    gop::TRANSPORT_PTY,
    io::MemStorage,
    style::Style,
    text::Glyph,
    writer::{Writer, WriterConfig},
    BEAT_NS as B,
};

const ID: &str = "012345abcdef";
const TOKEN: &str = "canaryPassword2391";
const SECOND: u64 = 1_800_000_000_000_000_000;

fn archive(root: &Path, start: u64) {
    let mut w = Writer::open(MemStorage::default(), WriterConfig::default()).unwrap();
    for (n, versions) in [
        vec!["earlier run"],
        vec![
            "retry server 1",
            "retry server 2",
            "last checksum failure",
            TOKEN,
        ],
    ]
    .into_iter()
    .enumerate()
    {
        let at = start + n as u64 * B * 4;
        w.begin_run(at, TRANSPORT_PTY, b"").unwrap();
        w.begin_logical_span(at).unwrap();
        let theme = w.register_theme(&[7; 777]).unwrap();
        let line = w.begin_line(at, 1).unwrap();
        let mut size = 0;
        for text in versions {
            let glyphs: Vec<_> = text
                .bytes()
                .map(|b| Glyph {
                    text: vec![b],
                    width: 1,
                    style: Style::default(),
                })
                .collect();
            let refs: Vec<_> = glyphs.iter().map(Glyph::as_ref).collect();
            w.edit_line(at, line, 0, size, &refs, theme, refs.len() as u64)
                .unwrap();
            size = refs.len() as u64;
            w.keep_line(line).unwrap();
        }
        w.end_line(at, line, 1).unwrap();
        w.end_span(at + B).unwrap();
        w.end_run(at + B, 1, 0).unwrap();
        w.commit().unwrap();
    }
    fs::write(root.join(format!("{ID}.thst")), &w.storage().bytes).unwrap();
}

fn config(root: &Path) -> Config {
    Config {
        store_dir: root.to_owned(),
        backmux_bin: "/missing/backmux".into(),
        ..Config::default()
    }
}

fn setup() -> (tempfile::TempDir, Host) {
    let dir = tempfile::tempdir().unwrap();
    archive(dir.path(), SECOND);
    let mut host = Host::open(config(dir.path())).unwrap();
    host.masker = Arc::new(SecretMasker::from_pairs([("testing", TOKEN)]).unwrap());
    (dir, host)
}

fn search(host: &mut Host, command: &str, args: Value) -> Value {
    host.call(&format!("recording.search.{command}"), args, None)
        .unwrap()
        .body
}
fn page(host: &mut Host, id: &Value) -> Value {
    let data = search(
        host,
        "read",
        json!({"id":id,"wait_ms":3000,"until":"complete"}),
    );
    assert_eq!(data["status"], "ok", "{data}");
    assert_eq!(data["data"]["done"], true, "{data}");
    assert!(!data.to_string().contains(TOKEN));
    data["data"].clone()
}
fn frame(host: &mut Host, token: &Value) -> Value {
    host.call(
        "recording.reconstruct",
        json!({"occurrence":token,"cols":8,"rows":6}),
        None,
    )
    .unwrap()
    .body
}

#[test]
fn exact_refs_outlive_the_host_and_preserve_same_time_overwrites() {
    let (dir, mut h) = setup();
    let opened = search(&mut h, "open", json!({"target":ID}));
    let id = &opened["data"]["id"];
    let data = page(&mut h, id);
    assert_eq!(data["recording"]["run"], 2);
    assert_eq!(data["recording"]["start_ns"], (SECOND + 4 * B).to_string());
    assert_eq!(data["matches"], 4);
    let rows = &data["rows"];
    assert_eq!(rows[0]["at_ns"], rows[1]["at_ns"]);
    assert_ne!(rows[0]["occurrence"], rows[1]["occurrence"]);
    let reference: OccurrenceRef = serde_json::from_value(rows[1]["occurrence"].clone()).unwrap();
    assert_eq!(json!(reference), rows[1]["occurrence"]);
    assert_eq!(rows[3]["text"], "[secret:testing]");
    let hidden = frame(&mut h, &rows[3]["occurrence"]);
    assert_eq!(hidden["status"], "ok", "{hidden}");
    assert!(hidden["data"]["lines"]
        .as_array()
        .unwrap()
        .iter()
        .all(|s| !s.as_str().unwrap().contains("canary")));
    search(&mut h, "close", json!({"id":id}));
    assert_eq!(
        search(&mut h, "read", json!({"id":id}))["error"]["code"],
        "search_closed"
    );
    drop(h);
    let mut restored = Host::open(config(dir.path())).unwrap();
    for (i, expected) in ["retry server 1", "retry server 2", "last checksum failure"]
        .iter()
        .enumerate()
    {
        let f = frame(&mut restored, &rows[i]["occurrence"]);
        assert_eq!(f["status"], "ok", "{f}");
        assert_eq!(f["data"]["cols"], 8);
        let text: String = f["data"]["lines"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(Value::as_str)
            .collect();
        assert!(text.contains(expected), "{text}");
        assert!(!text.contains("earlier"), "{text}");
    }
    archive(dir.path(), SECOND + 1);
    assert_eq!(
        frame(&mut restored, &rows[0]["occurrence"])["error"]["code"],
        "stale_reference"
    );
}

#[test]
fn filters_and_independent_readers_use_the_current_generation() {
    let (_dir, mut h) = setup();
    let id = search(&mut h, "open", json!({"target":ID,"query":"retry"}))["data"]["id"].clone();
    let args = json!({"id":id,"until":"complete","wait_ms":3000});
    let a = h
        .prepare_read("recording.search.read", args.clone())
        .unwrap();
    let b = h.prepare_read("recording.search.read", args).unwrap();
    let result = a.wait().unwrap().body;
    assert_eq!(b.wait().unwrap().body, result);
    assert_eq!(result["data"]["matches"], 2);
    let example = &result["data"]["rows"][0]["occurrence"];
    search(
        &mut h,
        "edit",
        json!({"id":id,"command":"exclude","occurrence":example}),
    );
    let empty = page(&mut h, &id);
    assert_eq!(empty["matches"], 0);
    assert_eq!(empty["exclusions"], 1);
    search(&mut h, "edit", json!({"id":id,"query":""}));
    let broad = page(&mut h, &id);
    assert_eq!(broad["matches"], 2);
    assert!(broad["cache"]["scans"].as_u64().unwrap() > 1);
    search(&mut h, "edit", json!({"id":id,"command":"undo"}));
    assert_eq!(page(&mut h, &id)["matches"], 4);
    search(&mut h, "edit", json!({"id":id,"query":"Password2391"}));
    assert_eq!(page(&mut h, &id)["matches"], 0);
    let other = search(&mut h, "open", json!({"target":ID,"run":1}));
    let other = &other["data"]["id"];
    assert_eq!(page(&mut h, other)["matches"], 1);
    assert_eq!(
        search(
            &mut h,
            "edit",
            json!({"id":other,"command":"select","occurrence":example})
        )["error"]["code"],
        "stale_reference"
    );
}

#[test]
fn permissions_are_live_and_paths_are_never_request_arguments() {
    let (dir, _) = setup();
    let policy = Arc::new(Mutex::new(BrokerPolicy::AllowAll));
    let mut h = Host::open(Config {
        session_id: ID.into(),
        caller_sandbox: CallerSandboxPolicy {
            sandboxed: true,
            live_policy: Some(policy.clone()),
            ..Default::default()
        },
        ..config(dir.path())
    })
    .unwrap();
    assert_eq!(
        search(&mut h, "open", json!({"target":"abcdefabcdef"}))["error"]["code"],
        "access_denied"
    );
    let id = search(&mut h, "open", json!({"target":ID}))["data"]["id"].clone();
    let pending = h
        .prepare_read(
            "recording.search.read",
            json!({"id":id,"until":"complete","wait_ms":3000}),
        )
        .unwrap();
    *policy.lock().unwrap() = BrokerPolicy::Ask;
    assert_eq!(
        pending.wait().unwrap().body["error"]["code"],
        "access_denied"
    );
    assert_eq!(
        search(&mut h, "edit", json!({"id":id,"query":"a"}))["error"]["code"],
        "access_denied"
    );
    assert_eq!(search(&mut h, "close", json!({"id":id}))["status"], "ok");
    *policy.lock().unwrap() = BrokerPolicy::AllowAll;
    assert!(h
        .call(
            "recording.search.open",
            json!({"target":ID,"path":"other.thst"}),
            None
        )
        .is_err());
    assert!(h
        .call(
            "recording.search.open",
            json!({"target":ID,"query":"x".repeat(1025)}),
            None
        )
        .is_err());
    let p = dir.path().join(format!("{ID}.thst"));
    let other = dir.path().join("other.thst");
    fs::rename(&p, &other).unwrap();
    symlink(&other, p).unwrap();
    assert_eq!(
        search(&mut h, "open", json!({"target":ID}))["error"]["code"],
        "recording_unavailable"
    );
}

#[test]
fn saved_filters_and_selection_reopen_in_a_new_host_with_no_old_handles() {
    let (dir, mut h) = setup();
    let id = search(&mut h, "open", json!({"target":ID,"height":3}))["data"]["id"].clone();
    let first = page(&mut h, &id);
    let retry = &first["rows"][0]["occurrence"];
    let checksum = &first["rows"][2]["occurrence"];
    search(
        &mut h,
        "edit",
        json!({"id":id,"command":"exclude","occurrence":retry}),
    );
    let filtered = page(&mut h, &id);
    assert_eq!(filtered["examples"], json!([retry]));
    assert_eq!(filtered["matches"], 2);
    assert_eq!(filtered["rows"][0]["occurrence"], *checksum);
    search(
        &mut h,
        "edit",
        json!({"id":id,"command":"select","occurrence":checksum}),
    );
    let data = page(&mut h, &id);
    assert!(data.get("edit_error").is_none());
    let saved = search(&mut h, "save", json!({"id":id}));
    let bookmark = &saved["data"]["bookmark"];
    assert!(!saved.to_string().contains("retry server"));
    assert!(!saved.to_string().contains(TOKEN));
    let b: SearchBookmark = serde_json::from_value(bookmark.clone()).unwrap();
    drop(h);
    let mut fresh = Host::open(config(dir.path())).unwrap();
    fresh.masker = Arc::new(SecretMasker::from_pairs([("restored", TOKEN)]).unwrap());
    let restored = search(&mut fresh, "restore", json!({"bookmark":b}));
    assert_eq!(restored["status"], "ok", "{restored}");
    let id = &restored["data"]["id"];
    let same = page(&mut fresh, id);
    assert_eq!(same["examples"], json!([retry]));
    assert_eq!(same["matches"], 2);
    assert_eq!(same["rows"][1]["text"], "[secret:restored]");
    assert_eq!(
        same["rows"][same["selected"].as_u64().unwrap() as usize]["occurrence"],
        *checksum
    );
    search(&mut fresh, "edit", json!({"id":id,"command":"undo"}));
    assert_eq!(page(&mut fresh, id)["matches"], 4);
    for bad in [
        json!({"height":0}),
        json!({"height":101}),
        json!({"region":[0,-2]}),
        json!({"query":"a".repeat(1025)}),
        json!({"path":"other.thst"}),
    ] {
        let mut v = bookmark.clone();
        v["settings"]
            .as_object_mut()
            .unwrap()
            .extend(bad.as_object().unwrap().clone());
        assert_eq!(
            search(&mut fresh, "restore", json!({"bookmark":v}))["status"],
            "error"
        );
    }
    let mut tampered = bookmark.clone();
    tampered["examples"][0]["terms"] = json!([1, 1]);
    assert_eq!(
        search(&mut fresh, "restore", json!({"bookmark":tampered}))["status"],
        "error"
    );
    archive(dir.path(), SECOND + 1);
    assert_eq!(
        search(&mut fresh, "restore", json!({"bookmark":bookmark}))["error"]["code"],
        "stale_reference"
    );
}

#[test]
fn rejected_edits_keep_the_previous_selection_and_secret_queries_cannot_be_saved() {
    let (_dir, mut h) = setup();
    let id = search(&mut h, "open", json!({"target":ID}))["data"]["id"].clone();
    let page1 = page(&mut h, &id);
    let mut absent: OccurrenceRef =
        serde_json::from_value(page1["rows"][2]["occurrence"].clone()).unwrap();
    absent.hit.op += 1000;
    for (mut args, code) in [
        (json!({"command":"line","line":900}), "not_visible"),
        (
            json!({"command":"select","occurrence":absent}),
            "not_visible",
        ),
        (
            json!({"command":"exclude","occurrence":absent}),
            "not_visible",
        ),
        (json!({"command":"undo"}), "no_examples"),
    ] {
        args["id"] = id.clone();
        search(&mut h, "edit", args);
        let current = page(&mut h, &id);
        assert_eq!(current["edit_error"]["code"], code);
        assert_eq!(current["selected"], page1["selected"]);
        assert_eq!(current["rows"], page1["rows"]);
    }
    search(&mut h, "edit", json!({"id":id,"query":TOKEN}));
    assert_eq!(page(&mut h, &id)["query"], "[secret:testing]");
    let result = search(&mut h, "save", json!({"id":id}));
    assert_eq!(result["error"]["code"], "sensitive_query");
    assert!(!result.to_string().contains(TOKEN));
}

mod playback;

#[test]
fn search_handles_do_not_refer_to_another_connections_first_search() {
    let (directory, mut first) = setup();
    let mut next = Host::open(config(directory.path())).unwrap();
    let stale = search(&mut first, "open", json!({"target":ID,"run":1}))["data"]["id"].clone();
    let current = search(&mut next, "open", json!({"target":ID,"run":2}))["data"]["id"].clone();
    assert_ne!(stale, current);
    let reply = search(&mut next, "close", json!({"id":stale}));
    assert_eq!(reply["error"]["code"], "search_closed");
    assert_eq!(
        search(&mut next, "close", json!({"id":current}))["status"],
        "ok"
    );
}

#[test]
fn subscriptions_follow_a_search_generation_and_report_replacement_and_close() {
    use crate::api::tests::read_event;
    let (_dir, mut h) = setup();
    let id = search(&mut h, "open", json!({"target":ID,"query":"retry"}))["data"]["id"].clone();
    let request = json!({"id":id,"until":"complete","wait_ms":3000});
    let mut first = h
        .subscribe("recording.search.read", request.clone())
        .unwrap();
    let mut slow = h
        .subscribe("recording.search.read", request.clone())
        .unwrap();
    let ready = read_event(&mut first);
    assert!(first.is_finished());
    assert_eq!(ready["data"]["matches"], 2);
    assert_eq!(ready, search(&mut h, "read", request.clone()));
    assert!(!ready.to_string().contains(TOKEN));
    search(&mut h, "edit", json!({"id":id,"query":"again"}));
    let mut next = h
        .subscribe("recording.search.read", request.clone())
        .unwrap();
    let updated = read_event(&mut next);
    assert_eq!(updated["data"]["query"], "again");
    assert_eq!(read_event(&mut slow)["error"]["code"], "search_changed");
    assert!(slow.is_finished());
    let mut closing = h.subscribe("recording.search.read", request).unwrap();
    search(&mut h, "close", json!({"id":id}));
    assert_eq!(read_event(&mut closing)["error"]["code"], "search_closed");
    assert!(closing.is_finished());
}
