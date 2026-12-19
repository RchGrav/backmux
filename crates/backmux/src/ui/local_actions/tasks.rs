//! Preserve the project event sequence when following a task or delegation.
use super::{clean, text, Entry, Request, Value};

pub(super) fn continuation(request: &Request, value: &Value) -> Option<Request> {
    if value["status"] != "ok"
        || !matches!(
            request.method.as_str(),
            "task.list" | "task.inbox" | "task.activity" | "issue.list" | "issue.show"
            | "todo.list" | "todo.show" | "todo.status" | "todo.runs"
        )
    {
        return None;
    }
    let mut next = request.clone();
    next.params["after"] = value["data"]["next"].as_u64()?.into();
    Some(next)
}

pub(super) fn display(out: &mut Vec<Entry>, method: &str, data: &Value) {
    let title = match method {
        "task.list" => "Project tasks".to_owned(),
        "task.activity" => format!("Task activity · {}", text(&data["task"]["title"])),
        _ => "Delegations to this process".into(),
    };
    out.push(Entry::Heading(title));
    let rows = if method == "task.list" {
        &data["tasks"]
    } else {
        &data["events"]
    };
    if let Some(rows) = rows.as_array() {
        if rows.is_empty() {
            out.push(Entry::Dim("No matching entries.".into()));
        }
        for row in rows {
            let seq = &row["seq"];
            match method {
                "task.list" => out.push(Entry::Plain(format!(
                    "{seq} · {} · {}",
                    text(&row["title"]),
                    text(&row["id"])
                ))),
                "task.inbox" => {
                    let status = row["response"]["detail"]["status"]
                        .as_str()
                        .unwrap_or("No response");
                    out.push(Entry::Plain(format!(
                        "{} · {}",
                        text(&row["task"]["title"]),
                        text(&row["task"]["id"])
                    )));
                    out.push(Entry::Dim(format!(
                        "Handoff {seq} · Revision {} · Message {} · {}",
                        row["revision"],
                        text(&row["detail"]["delivery"]["id"]),
                        clean(status)
                    )));
                    out.push(Entry::Dim(format!("From {}", text(&row["participant"]))));
                }
                _ => {
                    out.push(Entry::Plain(format!(
                        "{seq} · {} · {}",
                        text(&row["action"]),
                        text(&row["participant"])
                    )));
                    out.push(Entry::Dim(clean(&row["detail"].to_string())));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn next_keeps_the_handoff_and_cursor() {
        let request = Request {
            method: "task.activity".into(),
            params: json!({"task":"test","handoff":3,"after":4}),
        };
        let mut reply = json!({"status":"ok","data":{"next":7}});
        assert_eq!(
            continuation(&request, &reply).unwrap().params,
            json!({"task":"test","handoff":3,"after":7})
        );
        reply["data"]["next"] = Value::Null;
        assert!(continuation(&request, &reply).is_none());
    }

    #[test]
    fn inbox_includes_every_revision_on_a_full_page() {
        let events = (1..=100)
            .map(|n| {
                json!({"seq":n,"task":{"title":"Check","id":"task"},
            "revision":n+100,"participant":"actor","response":{"detail":{"status":"blocked"}},
            "detail":{"delivery":{"id":"ff512a"}}})
            })
            .collect::<Vec<_>>();
        let mut out = Vec::new();
        display(&mut out, "task.inbox", &json!({"events":events}));
        assert!(out.contains(&Entry::Dim(
            "Handoff 100 · Revision 200 · Message ff512a · blocked".into()
        )));
    }
}
