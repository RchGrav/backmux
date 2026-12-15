use super::{clean, text, Entry, Value};

fn link_state(data: &Value) -> String {
    if data["link_enabled"] != true {
        "disabled".into()
    } else if data["link_status"].is_string() {
        text(&data["link_status"])
    } else {
        "enabled · connection status unknown".into()
    }
}

pub(super) fn display(method: &str, value: &Value) -> Vec<Entry> {
    let data = &value["data"];
    let mut out = vec![Entry::Heading(format!(
        "{method} · {}",
        text(&value["status"])
    ))];
    if value["status"] != "ok" {
        if let Some(message) = value["error"]["message"].as_str() {
            out.push(Entry::Notice(clean(message)));
        }
        if let Some(code) = value["error"]["code"].as_str() {
            out.push(Entry::Dim(clean(code)));
        }
        return out;
    }
    if method == "remote.list" {
        let rows = data["machines"].as_array().map_or(&[][..], Vec::as_slice);
        if rows.is_empty() {
            out.push(Entry::Plain("No saved machines.".into()));
            out.push(Entry::Dim(
                r#"/bmux bmux.help '{"method":"remote.add"}'"#.into(),
            ));
        }
        for row in rows {
            let probe = &row["cached_probe"];
            let system = if probe.is_object() {
                format!(
                    "{} {} (cached)",
                    text(&probe["system"]),
                    text(&probe["arch"])
                )
            } else {
                "no cached system information".into()
            };
            out.push(Entry::Plain(format!(
                "{} · {} · {}",
                text(&row["machine"]),
                text(&row["color"]),
                system
            )));
            out.push(Entry::Dim(format!(
                "Link · {} · {}",
                link_state(row),
                text(&row["command"])
            )));
        }
        return out;
    }
    out.push(Entry::Plain(format!(
        "{} · {} {} · {}",
        text(&data["machine"]),
        text(&data["system"]),
        text(&data["arch"]),
        text(&data["transport"])
    )));
    let compatibility = if data["installed"] == true {
        "compatible"
    } else {
        "no compatible installation reported"
    };
    out.push(Entry::Plain(format!("Backmux · {compatibility}")));
    if data["sign_in"] == "passwordless" {
        out.push(Entry::Plain(
            "SSH sign-in succeeded without a password.".into(),
        ));
    }
    let state = link_state(data);
    out.push(Entry::Plain(format!("Link · {state}")));
    out
}
