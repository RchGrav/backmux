use super::*;
use crate::bmux::journal;
use axum::body::{to_bytes, Bytes};
use futures_util::stream::iter;

fn session(root: &Path) -> Arc<Session> {
    Arc::new(Session {
        route: Route {
            provider: "venice".into(),
            model: "chosen".into(),
            ..Default::default()
        },
        endpoint: Endpoint::get(root, "venice").unwrap(),
        key: None,
        token: "fixture".into(),
        store: root.into(),
        id: "example".into(),
        client: {
            crate::http_client::ensure_ring_provider();
            reqwest::Client::new()
        },
        stats: Default::default(),
        budget: None,
        prices: Some((1., 2.)),
        fixture: false,
        glm_usage: false,
        gate: Default::default(),
    })
}

fn streamed(s: Arc<Session>, dialect: Dialect, upstream: Dialect, wire: &str) -> Result<String> {
    let data = Bytes::from(wire.to_owned());
    let incoming = iter((0..data.len()).map(move |i| Ok(data.slice(i..i + 1)))).boxed();
    let response = stream::forward(s, dialect, upstream, incoming, ToolMap::default());
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let body = to_bytes(response.into_body(), 1024 * 1024)
                .await
                .map_err(|e| e.to_string())?;
            String::from_utf8(body.to_vec()).map_err(|e| e.to_string())
        })
}

#[test]
fn native_completion_keeps_the_final_event_delimiter_across_byte_boundaries() {
    let tmp = tempfile::tempdir().unwrap();
    let s = session(tmp.path());
    let wire=": hello\n\ndata: {\"model\":\"actual\",\"choices\":[{\"delta\":{\"content\":\"✓\"}}]}\n\ndata: [DONE]\n\n";
    for separator in ["\n", "\r\n", "\r"] {
        let data = wire.replace('\n', separator);
        let output = streamed(s.clone(), Dialect::Chat, Dialect::Chat, &data).unwrap();
        assert_eq!(output, data);
    }
    let rows = journal::records(tmp.path(), journal::USAGE);
    assert_eq!(rows.len(), 3);
    assert!(rows
        .iter()
        .all(|r| r["input"].is_null() && r["output"].is_null()));
}

#[test]
fn translated_events_join_data_lines_and_count_trailing_usage_once() {
    let tmp = tempfile::tempdir().unwrap();
    let s = session(tmp.path());
    let data = concat!(
        "event: chat\r\ndata: {\"model\":\"actual\",\r\n",
        "data: \"choices\":[{\"delta\":{\"content\":\"✓\"}}]}\r\n\r\n",
        "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\r\n\r\n",
        "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":10,\"completion_tokens\":2}}\r\n\r\n",
        "data: [DONE]\r\n\r\n"
    );
    let output = streamed(s.clone(), Dialect::Messages, Dialect::Chat, data).unwrap();
    assert!(
        output.contains("✓") && output.contains("message_stop"),
        "{output}"
    );
    let rows = journal::records(tmp.path(), journal::USAGE);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["input"], 10);
    assert_eq!(rows[0]["output"], 2);
    assert_eq!(rows[0]["reported_model"], "actual");
}

#[test]
fn a_failed_or_truncated_chat_stream_cannot_turn_into_a_successful_response() {
    let tmp = tempfile::tempdir().unwrap();
    for wire in [
        "data: {\"error\":{\"message\":\"private upstream detail\"}}\n\ndata: [DONE]\n\n",
        "data: {\"choices\":\n\ndata: [DONE]\n\n",
        "data: {\"choices\":[]}\n\ndata: [DONE]\n",
    ] {
        let s = session(tmp.path());
        let output = streamed(s.clone(), Dialect::Responses, Dialect::Chat, wire);
        assert!(output.is_err(), "{output:?}");
        let stats = s.stats.lock().unwrap();
        assert_eq!(stats.responses, 0);
        assert!(!stats
            .error
            .as_ref()
            .unwrap()
            .contains("private upstream detail"));
    }
}

#[test]
fn cumulative_message_usage_merges_without_counting_intermediate_deltas() {
    let tmp = tempfile::tempdir().unwrap();
    let s = session(tmp.path());
    let wire=concat!(
        "data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":15,\"output_tokens\":1}}}\n\n",
        "data: {\"type\":\"message_delta\",\"usage\":{\"output_tokens\":4}}\n\n",
        "data: {\"type\":\"message_delta\",\"usage\":{\"output_tokens\":7}}\n\n",
        "data: {\"type\":\"message_stop\"}\n\n");
    assert_eq!(
        streamed(s.clone(), Dialect::Messages, Dialect::Messages, wire).unwrap(),
        wire
    );
    let stats = s.stats.lock().unwrap();
    assert_eq!((stats.input, stats.output, stats.responses), (15, 7, 1));
}

#[test]
fn glm_receives_usage_without_a_second_choice_after_completion() {
    let tmp = tempfile::tempdir().unwrap();
    let mut s = session(tmp.path());
    Arc::get_mut(&mut s).unwrap().glm_usage = true;
    let text = json!({"model":"actual","choices":[{"index":0,"delta":{"content":"✓"}}]});
    let done = json!({"choices":[{"index":0,"delta":{},"finish_reason":"stop"}]});
    let usage = json!({"prompt_tokens":13,"completion_tokens":5});
    let tail = json!({
        "choices":[{"index":0,"delta":{"content":"","role":"assistant"},"finish_reason":null}],
        "model":"actual","usage":usage
    });
    let mut clean = tail.clone();
    clean["choices"] = json!([]);
    let wire = |v: &Value| {
        format!(
            "{}{}{}data: [DONE]\n\n",
            stream::event(&text),
            stream::event(&done),
            stream::event(v)
        )
    };
    let frames = wire(&tail);
    let output = streamed(
        s.clone(),
        Dialect::Chat,
        Dialect::Chat,
        &frames.replace('\n', "\r\n"),
    )
    .unwrap();
    assert_eq!(output, wire(&clean));
    let stats = s.stats.lock().unwrap();
    assert_eq!(stats.upstream_model.as_deref(), Some("actual"));
    assert_eq!((stats.input, stats.output, stats.responses), (13, 5, 1));
    assert_eq!(journal::records(tmp.path(), journal::USAGE).len(), 1);
    let other = tempfile::tempdir().unwrap();
    assert_eq!(
        streamed(session(other.path()), Dialect::Chat, Dialect::Chat, &frames).unwrap(),
        frames
    );
}

#[test]
fn glm_accepts_openrouter_usage_repeating_the_same_finish_reasons() {
    let tmp = tempfile::tempdir().unwrap();
    let mut s = session(tmp.path());
    Arc::get_mut(&mut s).unwrap().glm_usage = true;
    let usage = json!({"prompt_tokens":3,"completion_tokens":2});
    for reason in ["stop", "tool_calls"] {
        let end = json!({"index":0,"delta":{"content":"","role":"assistant"},
            "finish_reason":reason,"native_finish_reason":reason});
        let first = stream::event(&json!({"choices":[end]}));
        let last = stream::event(&json!({"choices":[end],"usage":usage}));
        let usage_only = stream::event(&json!({"choices":[],"usage":usage}));
        let wire = |tail: &str| format!("{first}{tail}data: [DONE]\n\n");
        let read =
            |tail: &str| streamed(s.clone(), Dialect::Chat, Dialect::Chat, &wire(tail)).unwrap();
        assert_eq!(read(&last), wire(&usage_only));
        assert_eq!(read(&first), wire(&first));
        for field in ["finish_reason", "native_finish_reason"] {
            let mut other = end.clone();
            other[field] = json!("length");
            let changed = stream::event(&json!({"choices":[other],"usage":usage}));
            assert_eq!(read(&changed), wire(&changed));
        }
    }
}

#[test]
fn glm_never_discards_payloads_or_masks_errors_after_completion() {
    let tmp = tempfile::tempdir().unwrap();
    let mut s = session(tmp.path());
    Arc::get_mut(&mut s).unwrap().glm_usage = true;
    let finish =
        stream::event(&json!({"choices":[{"index":0,"delta":{},"finish_reason":"tool_calls"}]}));
    for choice in [
        json!({"index":0,"delta":{"content":"more"}}),
        json!({"index":0,"delta":{"tool_calls":[{"id":"tool"}]}}),
        json!({"index":0,"delta":{"reasoning":"more"}}),
        json!({"index":0,"delta":{"unknown":"value"}}),
        json!({"index":0,"delta":{},"finish_reason":"length"}),
        json!({"index":1,"delta":{}}),
    ] {
        let tail = stream::event(&json!({"choices":[choice],"usage":{"prompt_tokens":7}}));
        let wire = format!("{finish}{tail}data: [DONE]\n\n");
        assert_eq!(
            streamed(s.clone(), Dialect::Chat, Dialect::Chat, &wire).unwrap(),
            wire
        );
    }
    let empty =
        stream::event(&json!({"choices":[{"index":0,"delta":{}}],"usage":{"prompt_tokens":7}}));
    let wire = format!("{empty}{finish}data: [DONE]\n\n");
    assert_eq!(
        streamed(s.clone(), Dialect::Chat, Dialect::Chat, &wire).unwrap(),
        wire
    );
    let error = format!("{finish}data: {{\"error\":{{\"message\":\"failed\"}}}}\n\n");
    assert!(streamed(s.clone(), Dialect::Chat, Dialect::Chat, &error).is_err());
    assert!(streamed(s.clone(), Dialect::Chat, Dialect::Chat, &finish).is_err());
    assert_eq!(s.stats.lock().unwrap().errors, 2);
}
