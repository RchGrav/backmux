//! Keep the query and source with each cursor. A read can continue partway
//! through one message, so a later page may begin at the same offset.
use super::{clean, text, Entry, Request, Value};

pub(super) fn continuation(request: &Request, value: &Value) -> Option<Request> {
    if value["status"] != "ok" {
        return None;
    }
    let next = &value["data"]["next"];
    let mut params = request.params.clone();
    match request.method.as_str() {
        "history.list" | "history.search" => params["offset"] = next.as_u64()?.into(),
        "history.read" => {
            params["offset"] = next["offset"].as_u64()?.into();
            params["character"] = next["character"].as_u64().unwrap_or_default().into();
        }
        _ => return None,
    }
    Some(Request {
        method: request.method.clone(),
        params,
    })
}

pub(super) fn display(out: &mut Vec<Entry>, method: &str, data: &Value) {
    out.push(Entry::Heading(method.into()));
    for warning in data["warnings"].as_array().into_iter().flatten() {
        out.push(Entry::Notice(text(warning)));
    }
    let key = match method {
        "history.search" => "matches",
        "history.list" => "sessions",
        _ => "messages",
    };
    let rows = data[key].as_array().map(Vec::as_slice).unwrap_or_default();
    if rows.is_empty() {
        out.push(Entry::Dim("No results on this page.".into()));
    }
    for row in rows {
        if key == "messages" {
            out.push(Entry::Dim(format!(
                "{} · {}",
                row["message"],
                text(&row["role"])
            )));
            out.push(Entry::Plain(clean(
                row["text"].as_str().unwrap_or_default(),
            )));
            continue;
        }
        let (id, body) = if key == "sessions" {
            ("id", "title")
        } else {
            ("session", "snippet")
        };
        let mut label = format!(
            "{} · {} · {}",
            text(&row[id]),
            text(&row["source"]),
            text(&row["harness"])
        );
        if row["program"].is_string() {
            label.push_str(&format!(" · {}", text(&row["program"])));
        }
        if let Some(n) = row["message"].as_u64() {
            label.push_str(&format!(" · offset {n}"));
        }
        if let Some(ms) = row["elapsed_ms"].as_u64() {
            label.push_str(&format!(" · {} · {ms} ms", text(&row["kind"])));
        }
        out.push(Entry::Dim(label));
        out.push(Entry::Plain(text(&row[body])));
    }
    if key == "matches" && rows.iter().any(|row| row["occurrence"].is_object()) {
        out.push(Entry::Dim(
            "Use backmux bmux history.search for the complete occurrence references.".into(),
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn pages_preserve_filters_and_reset_the_character_on_a_new_line() {
        let mut request = Request {
            method: "history.search".into(),
            params: json!({"source":"recording","query":"test"}),
        };
        let mut reply = json!({"status":"ok","data":{"next":12}});
        let next = continuation(&request, &reply).unwrap();
        assert_eq!(
            next.params,
            json!({"source":"recording","query":"test","offset":12})
        );
        request.method = "history.read".into();
        request.params = json!({"session":"terminal:example","offset":2,"character":32000});
        reply["data"]["next"] = json!({"offset":3});
        assert_eq!(
            continuation(&request, &reply).unwrap().params["character"],
            0
        );
        reply["data"]["next"] = Value::Null;
        assert!(continuation(&request, &reply).is_none());
    }
}
