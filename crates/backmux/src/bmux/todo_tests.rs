use super::*;

#[test]
fn parses_attempt_binding_and_scoped_run_options() {
    let parse_words = |words: &[&str]| {
        parse(&words.iter().map(|s| s.to_string()).collect::<Vec<_>>()).unwrap()
    };
    let bound = parse_words(&[
        "bind-run",
        "--run",
        "42",
        "--proc-id",
        "abc",
        "--start-ns",
        "1234567890123456789",
        "--cache-read-tokens",
        "99",
        "--persistent",
    ]);
    assert_eq!(bound.method, "todo.bind_run");
    assert_eq!(bound.params["run"], 42);
    assert_eq!(bound.params["start_ns"], 1234567890123456789_i64);
    assert_eq!(bound.params["persistent"], true);
    let scoped = parse_words(&[
        "run",
        "--tickets",
        "215,216",
        "--labels",
        "backmux-next,!legacy",
    ]);
    assert_eq!(scoped.params["tickets"], "215,216");
    assert_eq!(scoped.params["labels"], "backmux-next,!legacy");
}

#[test]
fn normalizes_closed_to_done_in_human_status_output() {
    assert_eq!(display_state("closed"), "Done");
    assert_eq!(display_state("Closed"), "Done");
    assert_eq!(display_state("Done"), "Done");
    assert_eq!(display_state("Todo"), "Todo");
    let v = json!({
        "status": "ok",
        "data": {
            "counts": {"closed": 5, "Closed": 2, "Done": 3, "Todo": 1},
            "supervisor": {"active": false},
            "issues": [{"id": 1, "priority": "normal", "state": "closed", "next_action": "review", "title": "Legacy"}],
            "change_count": 0,
            "changes": [],
            "after": 0
        }
    });
    let text = lines(&v).join("\n");
    assert!(text.contains("10 Done"), "{text}");
    assert!(text.contains("1 Todo"), "{text}");
    assert!(!text.contains("closed"), "{text}");
}

#[test]
fn todo_status_omits_recent_activity_on_later_pages() {
    let base = json!({
        "status": "ok",
        "data": {
            "counts": {"Todo": 2},
            "supervisor": {"active": false},
            "issues": [{"id": 1, "priority": "normal", "state": "Todo", "next_action": "ready", "title": "One"}],
            "change_count": 3,
            "changes": [{"time_utc": "2026-12-20 00:00:00", "id": 1, "action": "create", "note": "First"}],
            "after": 0
        }
    });
    let page1 = lines(&base).join("\n");
    assert!(page1.contains("Recent activity"), "{page1}");
    let mut page2_json = base;
    page2_json["data"]["after"] = json!(25);
    page2_json["data"]["changes"] = json!([]);
    let page2 = lines(&page2_json).join("\n");
    assert!(!page2.contains("Recent activity"), "{page2}");
}
