use super::*;
use crate::api::{ProcessRef, RecordedRuns};
use th::cell::Cell;
use th::state::State;
use th::style::FLAG_CONCEAL;

fn owner() -> (tempfile::TempDir, Host, RunRef) {
    let (dir, mut host) = setup();
    host.config.control = true;
    host.config.verbs = vec!["manager".into()];
    let run = RunRef {
        process: ProcessRef::try_from(ID.to_owned()).unwrap(),
        run: 2,
        start_ns: SECOND + B * 4,
    };
    (dir, host, run)
}

#[test]
fn incompatible_archive_reports_its_format_without_mutation() {
    let (dir, mut host, _) = owner();
    let path = dir.path().join(format!("{ID}.runs"));
    let mut bytes = fs::read(&path).unwrap();
    bytes[..8].copy_from_slice(b"THRUN004");
    fs::write(&path, &bytes).unwrap();
    for (operation, args) in [
        ("record.runs", json!({"target":ID})),
        ("recording.screenshot", json!({"target":ID,"run":1,"at_ms":0})),
    ] {
        let result = host.call(operation, args, None).unwrap();
        assert_eq!(result.body["error"]["code"], "unsupported_recording");
    }
    assert_eq!(fs::read(path).unwrap(), bytes);
}

#[test]
fn list_and_play_without_starting_a_command() {
    let (_dir, mut host, selected) = owner();
    let mut runs = RecordedRuns::open(&host.config, selected.process.clone()).unwrap();
    assert_eq!(runs.count(), 2);
    assert_eq!(runs.get(2).unwrap().reference, selected);
    let first = host
        .call("record.runs", json!({"target":ID,"limit":1}), None)
        .unwrap()
        .body;
    assert_eq!(first["data"]["next"], 1);
    let second = host
        .call("record.runs", json!({"target":ID,"offset":1}), None)
        .unwrap()
        .body;
    let row = &second["data"]["runs"][0];
    assert_eq!(row["recording"], json!(selected));
    assert_eq!(row["open"], false);
    assert_eq!(row["exit_code"], 0);
    assert_eq!(row["duration_ns"], B.to_string());
    assert!(second["data"]["next"].is_null());
    let mut screenshot = |run, at_ms, format| {
        host.call(
            "recording.screenshot",
            json!({"target":ID,"run":run,"at_ms":at_ms,"format":format}),
            None,
        )
        .unwrap()
        .body
    };
    let older = screenshot(1, 0u64, "text");
    assert!(older["data"]["text"]
        .as_str()
        .unwrap()
        .starts_with("earlier run\n"));
    let current = screenshot(2, 0, "json");
    assert_eq!(
        current["data"]["lines"][0],
        "*".repeat(TOKEN.len()),
        "{current}"
    );
    assert!(!current.to_string().contains("earlier"));
    assert_eq!(
        screenshot(2, u64::MAX, "text")["error"]["code"],
        "invalid_operand"
    );
    assert_eq!(screenshot(3, 0, "text")["error"]["code"], "not_found");
    assert_eq!(screenshot(2, 0, "png")["error"]["code"], "renderer_unavailable");
}

fn request(cursor: Option<&Value>) -> ViewRequest {
    ViewRequest {
        elapsed_ns: 0,
        cursor: cursor.map(|c| c.as_str().unwrap().to_string()),
    }
}

#[test]
fn view_is_bound_to_one_snapshot_and_drops_out_of_date_acknowledgements() {
    let (dir, mut owner, selected) = owner();
    let (lease, mut view) = owner.open_recording_view(&selected, 8, 5).unwrap();
    let start = view.frame(request(None)).body;
    assert_eq!(start["data"]["full"], true, "{start}");
    assert_eq!(start["data"]["lines"][0]["text"], "********");
    assert!(!start.to_string().contains("earlier"));
    assert!(!start.to_string().contains(ID));
    assert!(!start.to_string().contains(TOKEN));
    assert!(view
        .frame(ViewRequest {
            elapsed_ns: B + 1,
            cursor: None
        })
        .body["error"]
        .is_object());
    let path = dir.path().join(format!("{ID}.runs"));
    fs::rename(&path, dir.path().join("old")).unwrap();
    fs::write(&path, "unrelated file").unwrap();
    let same = view.frame(request(Some(&start["cursor"]))).body;
    assert_eq!(same["data"]["full"], false);
    assert_eq!(same["data"]["lines"], json!([]));
    let recover = view.frame(request(Some(&start["cursor"]))).body;
    assert_eq!(recover["data"]["full"], true);
    assert_eq!(recover["data"]["lines"], start["data"]["lines"]);
    drop(lease);
    assert_eq!(
        view.frame(request(None)).body["error"]["code"],
        "view_closed"
    );
}

#[test]
fn only_local_owners_can_lend_a_view_and_closing_the_host_revokes_it() {
    let (_dir, mut owner, selected) = owner();
    let mut stale = selected.clone();
    stale.start_ns += 1;
    assert!(owner.open_recording_view(&stale, 80, 24).is_err());
    owner.config.control = false;
    assert!(owner.open_recording_view(&selected, 80, 24).is_err());
    owner.config.control = true;
    let (_lease, mut v) = owner.open_recording_view(&selected, 80, 24).unwrap();
    owner.close();
    assert_eq!(v.frame(request(None)).body["error"]["code"], "view_closed");
    for input in [
        json!({"target":ID}),
        json!({"run":1}),
        json!({"machine":"other"}),
        json!({"cols":150}),
        json!({"rows":20}),
        json!({"action":"process.list"}),
        json!({"events":[{"text":"input"}]}),
        json!({"command":"resize"}),
    ] {
        let mut value = input;
        value["elapsed_ns"] = json!("0");
        assert!(serde_json::from_value::<ViewRequest>(value).is_err());
    }
}

#[test]
fn late_vault_creation_replaces_the_mask_and_invalidates_saved_pages() {
    let (dir, mut h, selected) = owner();
    h.masker = Arc::new(SecretMasker::from_pairs(std::iter::empty::<(&str, &str)>()).unwrap());
    let (_lease, mut v) = h.open_recording_view(&selected, 80, 24).unwrap();
    let open = search(&mut h, "open", json!({"target":ID,"query":"canary"}));
    let id = &open["data"]["id"];
    let read = h
        .prepare_read(
            "recording.search.read",
            json!({"id":id,"until":"complete","wait_ms":3000}),
        )
        .unwrap();
    let vault = dir.path().join("vault");
    let mut keys = crate::vault::Vault::open(&vault).unwrap();
    keys.set("example", TOKEN).unwrap();
    assert_eq!(read.wait().unwrap().body["error"]["code"], "vault_changed");
    assert_eq!(
        v.frame(request(None)).body["error"]["code"],
        "vault_changed"
    );
    let args = json!({"target":ID,"run":2,"at_ms":0});
    let current = h.call("recording.screenshot", args.clone(), None).unwrap().body;
    assert_eq!(current["data"]["lines"][0], "*".repeat(TOKEN.len()));
    assert!(h.vault.is_none());
    assert_eq!(
        search(&mut h, "read", json!({"id":id}))["error"]["code"],
        "vault_changed"
    );
    fs::write(vault, b"unreadable").unwrap();
    assert_eq!(
        h.call("recording.screenshot", args, None).unwrap().body["error"]["code"],
        "mask_unavailable"
    );
    assert_eq!(search(&mut h, "close", json!({"id":id}))["status"], "ok");
}

#[test]
fn mask_wide_credentials_across_rows_and_hide_concealed_content() {
    let masker = SecretMasker::from_pairs([("testing", "abc界def")]).unwrap();
    let mut state = State::new(5, 2).unwrap();
    for (row, line) in ["abc界", "defxz"].iter().enumerate() {
        for (col, ch) in line.chars().enumerate() {
            let style = Style {
                flags: if ch == 'x' { FLAG_CONCEAL } else { 0 },
                ..Default::default()
            };
            let width = if ch == '界' { 2 } else { 1 };
            state
                .set_cell(
                    0,
                    row as u32,
                    col as u32,
                    &Cell::glyph(&ch.to_string(), width, style),
                )
                .unwrap();
        }
    }
    state
        .set_cell(0, 0, 4, &Cell::continuation(Style::default()))
        .unwrap();
    let frame = display::Frame::project(state, Some(&masker)).unwrap();
    assert_eq!(frame.lines, ["*****", "*** z"]);
    assert_eq!(frame.state.cell(0, 0, 4).unwrap().text, b"*");
    assert_eq!(frame.state.cell(0, 1, 3).unwrap().text, b" ");
}

#[test]
fn search_and_view_join_soft_wrapped_rows_before_masking() {
    use th::pinot::{chunks::ChunkWriter, recorder::PinotRecorder, vt::PinotVt, Codec};
    let (dir, mut host, _) = owner();
    let mut runs = new_runs(dir.path());
    runs.begin_run(SECOND, TRANSPORT_PTY, b"").unwrap();
    let run_dir = dir.path().join(format!("{ID}.pinot")).join(format!("{SECOND:016x}"));
    let _ = fs::remove_dir_all(dir.path().join(format!("{ID}.pinot")));
    fs::create_dir_all(&run_dir).unwrap();
    let mut cw = ChunkWriter::new(&run_dir, SECOND).unwrap();
    let mut rec = PinotRecorder::new(4, 8, Codec::Stored);
    let mut vt = PinotVt::new(4, 8);
    vt.feed(&mut rec, format!("{TOKEN}\r\n").as_bytes());
    let f = rec.commit_beat(0).unwrap();
    cw.append(&rec, &f).unwrap();
    cw.seal().unwrap();
    runs.end_run(SECOND + B, 1, 0).unwrap();
    runs.commit().unwrap();
    let open = search(&mut host, "open", json!({"target":ID}));
    let result = page(&mut host, &open["data"]["id"]);
    assert_eq!(result["matches"], 1, "{result}");
    assert_eq!(result["rows"][0]["text"], "[secret:testing]");
    let request = json!({"target":ID,"run":1,"at_ms":0});
    let shot = host.call("recording.screenshot", request, None).unwrap().body;
    assert_eq!(shot["data"]["lines"][0], "*".repeat(TOKEN.len()), "{shot}");
    assert!(!shot.to_string().contains("canary"));
}
