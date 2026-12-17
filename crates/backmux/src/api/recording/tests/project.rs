use super::*;
use crate::{acp::probe::CancelPipe, history::Catalog};

fn project() -> (tempfile::TempDir, Host) {
    let (dir, host) = setup();
    let cwd = std::env::current_dir().unwrap();
    fs::write(
        dir.path().join(format!("{ID}.json")),
        json!({"id":ID, "working":cwd,"name":"console","argv":["sh"]}).to_string(),
    )
    .unwrap();
    (dir, host)
}

fn find(host: &mut Host, query: &str, offset: usize, limit: usize) -> Value {
    let response = host
        .call(
            "history.search",
            json!({"source":"recording","session": format!("terminal:{ID}"), "query":query,"offset":offset,"limit":limit}),
            None,
        )
        .unwrap();
    let data = &response.body["data"];
    assert_eq!(response.body["status"], "ok", "{response:?}");
    assert_eq!(data["warnings"], json!([]));
    assert!(!data.to_string().contains(TOKEN));
    data.clone()
}

#[test]
fn project_search_returns_historical_occurrences_across_runs() {
    let (_dir, mut host) = project();
    let first = find(&mut host, "earlier", 0, 1);
    assert_eq!(first["matches"][0]["recording"]["run"], 1);
    assert_eq!(first["matches"][0]["message"], 0);
    let hit = &first["matches"][0];
    assert_eq!(hit["source"], "recording");
    assert_eq!(hit["process"], ID);
    assert_eq!(hit["program"], "sh");
    let read = host
        .call(
            "history.read",
            json!({"session":hit["session"], "offset":hit["message"], "limit":1}),
            None,
        )
        .unwrap();
    assert_eq!(read.body["data"]["messages"][0]["text"], "earlier run");
    let a = find(&mut host, "retry", 0, 1);
    let b = find(&mut host, "retry", 1, 1);
    assert_eq!(a["next"], 1);
    assert_eq!(b["next"], Value::Null);
    let a = &a["matches"][0];
    let b = &b["matches"][0];
    assert_eq!(a["message"], b["message"]);
    assert_eq!(a["recording"]["run"], 2);
    assert_ne!(a["occurrence"], b["occurrence"]);
    assert_eq!(a["snippet"], "retry server 2");
    assert_eq!(b["snippet"], "retry server 1");
    for row in [a, b] {
        let screen = frame(&mut host, &row["occurrence"]);
        assert_eq!(screen["status"], "ok");
        assert_eq!(screen["data"]["recording"], row["recording"]);
    }
    assert_eq!(find(&mut host, TOKEN, 0, 1)["matches"], json!([]));
    assert_eq!(
        find(&mut host, "secret", 0, 1)["matches"][0]["snippet"],
        "[secret:testing]"
    );
}

#[test]
fn history_offsets_cross_worker_page_boundaries() {
    let (dir, mut host) = project();
    let mut w = Writer::open(MemStorage::default(), WriterConfig::default()).unwrap();
    w.begin_run(SECOND, TRANSPORT_PTY, b"").unwrap();
    w.begin_logical_span(SECOND).unwrap();
    let theme = w.register_theme(&[7; 777]).unwrap();
    let count = 4211;
    for i in 0..count {
        let line = w.begin_line(SECOND, 1).unwrap();
        let glyphs: Vec<_> = format!("case {i:04}")
            .bytes()
            .map(|b| Glyph {
                text: vec![b],
                width: 1,
                style: Style::default(),
            })
            .collect();
        let refs: Vec<_> = glyphs.iter().map(Glyph::as_ref).collect();
        w.edit_line(SECOND, line, 0, 0, &refs, theme, refs.len() as u64)
            .unwrap();
        w.keep_line(line).unwrap();
        w.end_line(SECOND, line, 1).unwrap();
    }
    w.end_span(SECOND + B).unwrap();
    w.end_run(SECOND + B, 1, 0).unwrap();
    w.commit().unwrap();
    fs::write(dir.path().join(format!("{ID}.thst")), &w.storage().bytes).unwrap();

    assert_eq!(
        find(&mut host, "case 0000", 0, 1)["matches"][0]["message"],
        0
    );
    let cancel = CancelPipe::new().unwrap();
    let mut history =
        Catalog::open(dir.path(), &std::env::current_dir().unwrap(), &cancel).unwrap();
    history.scan(dir.path(), None, Some(&format!("terminal:{ID}")));
    let session = &history.sessions[0];
    assert_eq!(
        history
            .first_match(dir.path(), session, "case 0000")
            .unwrap()
            .as_deref(),
        Some("case 0000")
    );
    let recent = history.recent(session, 8).unwrap();
    assert_eq!(recent.len(), 8);
    assert_eq!(recent[0].text, "case 4203");
    for offset in [125, 189, 3000, count - 30] {
        let data = find(&mut host, "case", offset, 30);
        let hits = data["matches"].as_array().unwrap();
        assert_eq!(hits.len(), 30);
        for (i, hit) in hits.iter().enumerate() {
            assert_eq!(hit["message"], count - offset - i - 1);
        }
        assert_eq!(data["next"].is_null(), offset + 30 == count);
    }
}

#[test]
fn a_cancelled_or_expired_recording_search_does_not_return_an_empty_page() {
    let (_dir, host) = project();
    let mut runner = Runner::new(&host.config, Some(&host.masker));
    runner.stream_masker = Some(&host.masker);
    runner.timeout = std::time::Duration::ZERO;
    let request = json!({"session":format!("terminal:{ID}"), "query":"retry"});
    let err = runner.history("history.search", &request).unwrap_err();
    assert_eq!(err.body["status"], "timeout");
    let cancel = CancelPipe::new().unwrap();
    cancel.cancel();
    let err = runner
        .search_recording(ID, "retry", &cancel, None, |_, _, _| unreachable!())
        .unwrap_err();
    assert_eq!(err.body["error"]["code"], "cancelled");
    let cancel = CancelPipe::new().unwrap();
    let mut delivered = 0;
    let err = runner
        .search_recording(ID, "retry", &cancel, None, |_, _, _| {
            delivered += 1;
            cancel.cancel();
            true
        })
        .unwrap_err();
    assert_eq!(err.body["error"]["code"], "cancelled");
    assert_eq!(delivered, 1);
}

#[test]
fn history_screen_hit_restores_a_row_replaced_in_the_same_beat() {
    use th::rec::{recorder::CellIn, save::FileRecorder};
    use th::state::State;
    let (dir, mut host) = project();
    let path = dir.path().join(format!("{ID}.thst"));
    let end = SECOND + 3 * B;
    let mut w = Writer::open(MemStorage::default(), WriterConfig::default()).unwrap();
    w.begin_run(SECOND, TRANSPORT_PTY, b"").unwrap();
    w.begin_spatial_span(SECOND, State::new(20, 4).unwrap())
        .unwrap();
    w.advance_time(end).unwrap();
    w.end_span(end).unwrap();
    w.end_run(end, 1, 0).unwrap();
    w.commit().unwrap();
    fs::write(&path, &w.storage().bytes).unwrap();
    let mut screens = FileRecorder::create(&path.with_extension("th5"), 4, 20, SECOND, 12).unwrap();
    for text in ["earlier", "current"] {
        let cells: Vec<_> = text
            .as_bytes()
            .chunks(1)
            .map(|text| CellIn {
                text,
                ..Default::default()
            })
            .collect();
        screens.recorder().write(SECOND + B, 1, 0, &cells).unwrap();
    }
    screens.finish(end).unwrap();
    let data = find(&mut host, "earlier", 0, 1);
    let hit = &data["matches"][0];
    assert_eq!(hit["kind"], "screen", "{data}");
    assert!(hit.get("message").is_none());
    let old = frame(&mut host, &hit["occurrence"]);
    assert_eq!(old["data"]["lines"][1], "earlier", "{old}");
}
