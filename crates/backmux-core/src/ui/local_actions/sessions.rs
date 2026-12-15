//! Paging stays with the native client that issued the request. Accept only
//! the next page of the same list, never another operation from a reply.
use super::{clean, text, Entry, Request, Value};
use crate::api::session_method;

pub(super) fn continuation(method: &str, value: &Value) -> Option<Request> {
    let next = &value["next"];
    let action = next["action"].as_str()?;
    if value["status"] != "ok"
        || !matches!(action, "agent.events" | "agent.history" | "agent.discover")
        || session_method(action) != Some(method)
        || !next["arguments"].is_object()
    {
        return None;
    }
    Some(Request {
        method: method.to_owned(),
        params: next["arguments"].clone(),
    })
}

fn preview(s: &str) -> String {
    let mut line = clean(s).replace(['\n', '\r', '\t'], " ");
    if line.len() > 160 {
        line.truncate(crate::agent_text::byte_limit(&line, 157));
        line.push('…');
    }
    line
}

fn event_line(event: &Value) -> String {
    let sender = match event["dir"].as_str() {
        Some("c2a") => "Client",
        Some("a2c") => "Agent",
        _ => "Broker",
    };
    let msg = &event["msg"];
    let update = &msg["params"]["update"];
    let kind = update["sessionUpdate"]
        .as_str()
        .or_else(|| msg["method"].as_str())
        .or_else(|| msg["type"].as_str())
        .unwrap_or_else(|| {
            if msg.get("error").is_some() {
                "Error"
            } else {
                "Response"
            }
        });
    let detail = [
        &msg["error"]["message"],
        &update["content"]["text"],
        &update["title"],
        &update["status"],
        &msg["result"]["stopReason"],
        &msg["params"]["prompt"][0]["text"],
    ]
    .into_iter()
    .filter_map(Value::as_str)
    .find(|s| !s.trim().is_empty());
    let mut line = format!("{} · {sender} · {}", event["seq"], preview(kind));
    if let Some(s) = detail {
        line.push_str(" · ");
        line.push_str(&preview(s.trim()));
    }
    line
}

pub(super) fn events(out: &mut Vec<Entry>, value: &Value) {
    let data = &value["data"];
    let rows = data["events"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    out.push(Entry::Heading(format!(
        "Session events · {}",
        text(&data["broker"])
    )));
    for event in rows {
        out.push(Entry::Plain(event_line(event)));
    }
    if rows.is_empty() {
        out.push(Entry::Dim("No events on this page.".into()));
    }
    out.push(Entry::Dim(format!(
        "Events shown {} · Cursor {} · Full JSON in backmux bmux agent.events",
        rows.len(),
        text(&value["cursor"])
    )));
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn next_only_reads_the_current_list_and_keeps_the_session_reference() {
        let args = json!({"broker":"0123456789ab","cursor":"3:4",
            "reference":{"broker":"0123456789ab","segment":3,"sessionId":"editor's session"}});
        let mut reply = json!({"status":"ok","next":{"action":"agent.events","arguments":args}});
        let method = "bmux.sessions.events";
        assert_eq!(continuation(method, &reply).unwrap().params, args);
        assert!(continuation("bmux.sessions.history", &reply).is_none());
        reply["next"]["action"] = json!("agent.close");
        assert!(continuation("bmux.sessions.close", &reply).is_none());
    }

    #[test]
    fn summaries_show_all_sequences_and_bound_each_preview() {
        let rows = (1..=201)
            .map(|seq| {
                json!({"seq":seq,"dir":"a2c","msg":{
            "method":"session/update","params":{"update":{"sessionUpdate":"agent_message_chunk",
            "content":{"text":format!("\u{1b}[32mline\n{}", "🌐".repeat(100))}}}}})
            })
            .collect::<Vec<_>>();
        let mut out = vec![];
        events(
            &mut out,
            &json!({"data":{"broker":"example","events":rows},"cursor":"1:201"}),
        );
        assert_eq!(out.len(), 203);
        let Entry::Plain(last) = &out[201] else {
            panic!()
        };
        assert!(last.starts_with("201 · Agent · agent_message_chunk · line "));
        assert!(last.ends_with('…') && last.len() < 230);
    }
}
