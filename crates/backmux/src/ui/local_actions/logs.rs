//! Keep the selected log range and filters with the masked byte cursor.
use super::{clean, text, Entry, Request, Value};
use crate::api::ProcessRef;

pub(super) fn continuation(request: &Request, value: &Value) -> Option<Request> {
    let data = &value["data"];
    if request.method != "logs.search" || value["status"] != "ok" || data["eof"] != false {
        return None;
    }
    let cursor = value["cursor"].as_str()?;
    if request.params["cursor"].as_str().unwrap_or("0") == cursor {
        return None;
    }
    let mut params = request.params.clone();
    params["cursor"] = cursor.into();
    // Keep a string selector on the full log, even when this page also
    // reports an execution. Retain the caller's machine and store selectors.
    if let Some(name) = params["target"].as_str() {
        let process = ProcessRef::try_from(data["process"].as_str()?.to_owned()).ok()?;
        let prefix = ["system:", "user:"]
            .into_iter()
            .find(|p| name.starts_with(p))
            .unwrap_or_default();
        let owner = name.find('@').map_or("", |at| &name[at..]);
        params["target"] = format!("{prefix}{}{owner}", process.id()).into();
    }
    Some(Request {
        method: request.method.clone(),
        params,
    })
}

pub(super) fn display(out: &mut Vec<Entry>, data: &Value) {
    out.push(Entry::Heading(format!(
        "Process output · {}",
        text(&data["target"])
    )));
    let rows = data["lines"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    if rows.is_empty() {
        out.push(Entry::Dim("No matching lines on this page.".into()));
    }
    for row in rows {
        let content = row["text"].as_str().unwrap_or_default();
        out.push(Entry::Plain(format!(
            "{} · {}",
            text(&row["id"]),
            clean(content.trim_end_matches('\n'))
        )));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn log_pages_keep_the_selected_range_and_remove_terminal_controls() {
        let job = json!({"store":"a".repeat(16),"id":"1".repeat(32),"process":"abababababab"});
        let mut request = Request {
            method: "logs.search".into(),
            params: json!({"target":job,"query":"error","limit":1,"exclude":["line-0"]}),
        };
        let mut reply = json!({"status":"ok","cursor":"24","data":{
            "execution":job,"process":"abababababab","target":"abababababab","eof":false,
            "lines":[{"id":"line-4","text":"\u{1b}[31merror\u{1b}[0m\n"}]
        }});
        let next = continuation(&request, &reply).unwrap();
        request.params["cursor"] = json!("24");
        assert_eq!(next.params, request.params);
        assert!(continuation(&request, &reply).is_none());
        request.params["target"] = json!("user:build@box");
        reply["cursor"] = json!("48");
        let next = continuation(&request, &reply).unwrap();
        assert_eq!(next.params["target"], "user:abababababab@box");
        reply["data"]["eof"] = json!(true);
        assert!(continuation(&request, &reply).is_none());
        let mut out = vec![];
        display(&mut out, &reply["data"]);
        assert_eq!(out[1], Entry::Plain("line-4 · error".into()));
        let hint = super::super::type_hint(&json!({"oneOf":[{"type":"string"},
            {"type":"object","properties":{"process":{},"store":{},"id":{}}}]}));
        assert!(hint.starts_with("string or object (") && hint.contains("store"));
    }
}
