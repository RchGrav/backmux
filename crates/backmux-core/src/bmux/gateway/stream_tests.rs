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
        client: reqwest::Client::new(),
        stats: Default::default(),
        budget: None,
        prices: Some((1., 2.)),
        fixture: false,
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
