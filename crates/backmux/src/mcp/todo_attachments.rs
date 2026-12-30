//! Read ticket attachment metadata and mask decoded asset bytes.
use super::todo_server::TodoMcpServer;
use super::registry::McpError;
use base64::prelude::*;
use serde_json::{json, Value};

fn parse_backmux_asset_url(url: &str) -> Option<(i64, String)> {
    let rest = url.trim().strip_prefix("backmux://todo/")?;
    let (id_part, asset_part) = rest.split_once('/')?;
    let issue_id: i64 = id_part.parse().ok()?;
    let clean = asset_part.split(['?', '#']).next()?.trim();
    let asset = clean.strip_prefix("assets/").unwrap_or(clean).trim();
    (!asset.is_empty()).then(|| (issue_id, asset.to_string()))
}

impl TodoMcpServer {
    pub(super) fn read_attachment_for_ticket(
        &mut self,
        target_root: &std::path::Path,
        proj_meta: &Value,
        id: i64,
        args: &Value,
    ) -> Result<Value, McpError> {
        let show = self.call_host(target_root, "todo.show", json!({ "id": id }))?;
        if show.body["status"] != "ok" {
            return Ok(self.wrap_reply(show, proj_meta));
        }
        let attachments = show.body["data"]["attachments"]
            .as_array()
            .cloned()
            .unwrap_or_default();

        let resolved_asset = if let Some(a) = args["asset"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
            let clean_a = a.strip_prefix("assets/").unwrap_or(a).trim();
            Some((id, clean_a.to_string(), format!("backmux://todo/{id}/assets/{clean_a}")))
        } else if let Some(u) = args["url"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
            if let Some((url_issue, asset)) = parse_backmux_asset_url(u) {
                if url_issue != id {
                    return Err(McpError::InvalidArg(format!(
                        "Attachment URL belongs to ticket #{url_issue}, not #{id}."
                    )));
                }
                Some((id, asset, u.to_string()))
            } else {
                let matched = attachments
                    .iter()
                    .find(|att| att["url"].as_str() == Some(u))
                    .cloned();
                return match matched {
                    Some(att) => Ok(json!({
                        "status": "ok",
                        "data": { "project_id": proj_meta["project_id"],
                        "project": proj_meta,
                        "issue_id": id,
                        "kind": "external_link",
                        "attachment": att,
                        "attachments": attachments,
                        }
                    })),
                    None => Ok(self.error_payload(
                        "not_found",
                        &format!("No attachment '{u}' recorded on ticket #{id}."),
                    )),
                };
            }
        } else {
            let mut found_asset = None;
            for att in &attachments {
                if let Some(u) = att["url"].as_str() {
                    if let Some((iss, asset)) = parse_backmux_asset_url(u) {
                        if iss == id {
                            found_asset = Some((id, asset, u.to_string()));
                            break;
                        }
                    }
                }
            }
            if found_asset.is_none() {
                let mut haystacks = vec![
                    show.body["data"]["description"].as_str().unwrap_or(""),
                    show.body["data"]["latest"]["propose"].as_str().unwrap_or(""),
                    show.body["data"]["latest"]["investigate"].as_str().unwrap_or(""),
                ];
                if let Some(comments) = show.body["data"]["comments"].as_array() {
                    for c in comments {
                        if let Some(b) = c["body"].as_str() {
                            haystacks.push(b);
                        }
                    }
                }
                for text in haystacks {
                    for word in text.split(|c: char| c.is_whitespace() || matches!(c, '(' | ')' | '[' | ']' | '"' | '\'' | '<' | '>')) {
                        if let Some((iss, asset)) = parse_backmux_asset_url(word) {
                            if iss == id {
                                found_asset = Some((id, asset, word.to_string()));
                                break;
                            }
                        }
                    }
                    if found_asset.is_some() {
                        break;
                    }
                }
            }
            if found_asset.is_none() {
                if let Some(first_link) = attachments.first().cloned() {
                    return Ok(json!({
                        "status": "ok",
                        "data": { "project_id": proj_meta["project_id"],
                        "project": proj_meta,
                        "issue_id": id,
                        "kind": "external_link",
                        "attachment": first_link,
                        "attachments": attachments,
                        }
                    }));
                }
            }
            found_asset
        };

        let Some((issue_id, asset_id, url)) = resolved_asset else {
            return Ok(self.error_payload(
                "not_found",
                &format!("Ticket #{id} has no attachments."),
            ));
        };

        let mut asset_args = json!({ "id": issue_id, "asset": asset_id });
        if let Some(offset) = args.get("offset") {
            asset_args["offset"] = offset.clone();
        }
        let reply = self.call_host(target_root, "todo.asset", asset_args)?;
        if reply.body["status"] != "ok" {
            return Ok(self.wrap_reply(reply, proj_meta));
        }
        let mut out = self.wrap_reply(reply, proj_meta);
        out["data"]["issue_id"] = json!(issue_id);
        out["data"]["asset"] = json!(asset_id);
        out["data"]["url"] = json!(url);
        out["data"]["kind"] = json!("journal_asset");
        if let Some(b64) = out["data"]["content"].as_str() {
            if let Ok(raw_bytes) = BASE64_STANDARD.decode(b64) {
                let host = self.host_for(target_root)?;
                let masked = host.masker.mask_bytes(&raw_bytes);
                out["data"]["content"] = json!(BASE64_STANDARD.encode(&masked));
                if let Ok(utf8) = String::from_utf8(masked) {
                    out["data"]["text"] = Value::String(utf8);
                }
            }
        }
        Ok(out)
    }

}
