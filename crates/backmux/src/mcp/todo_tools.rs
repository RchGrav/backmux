//! Typed Todo MCP tool execution and attachment handlers (#201).
//!
//! Exposes a dedicated, scoped Todo & Project MCP toolset (`todo_*`) completely
//! separate from the full terminal/process broker (`backmux_call`, `screenshot`,
//! `process.launch`). Reuses `api::Host` (`todo.*`, `issue.*`, `project.*`,
//! `persona.leaderboard`) so roles, revision checks, dynamic restrictions,
//! supervisor gates, and Vault secret masking apply identically across stdio,
//! Streamable HTTP (`/mcp/todo`), and outbound tunnel clients.
pub use super::todo_schema::tool_definitions;
use super::todo_server::TodoMcpServer;
use crate::api::Reply;
use crate::mcp::registry::McpError;
use serde_json::{json, Value};

fn copy_opt(src: &Value, dst: &mut Value, keys: &[&str]) {
    for &k in keys {
        if let Some(v) = src.get(k).filter(|v| !v.is_null()) {
            dst[k] = v.clone();
        }
    }
}

fn require_id(args: &Value) -> Result<i64, McpError> {
    args["id"]
        .as_i64()
        .filter(|&n| n >= 1)
        .ok_or_else(|| McpError::InvalidArg("Provide a positive integer 'id'.".into()))
}

impl TodoMcpServer {
    pub(super) fn execute_todo_tool(
        &mut self,
        name: &str,
        args: &Value,
    ) -> Result<Value, McpError> {
        if !args.is_object() {
            return Err(McpError::InvalidArg(
                "Tool arguments must be a JSON object.".into(),
            ));
        }
        let is_write = matches!(
            name,
            "todo_decide" | "todo_answer" | "todo_create" | "todo_update" | "todo_review"
        );
        if is_write && !self.role().can_write() {
            return Ok(self.format_mcp_tool_result(self.error_payload(
                "forbidden",
                "Read-only Todo MCP session (todo:read): write operations require operator or worker scope.",
            )));
        }
        if name == "todo_decide" && !self.role().can_decide() {
            return Ok(self.format_mcp_tool_result(self.error_payload(
                "review_required",
                "Posting proposal or review decisions requires operator decision scope (todo:decide).",
            )));
        }

        if !self.role().can_decide()
            && matches!(name, "todo_create" | "todo_update")
            && args["state"].as_str().is_some_and(|state| {
                state
                    .chars()
                    .filter(char::is_ascii_alphanumeric)
                    .collect::<String>()
                    .eq_ignore_ascii_case("merging")
            })
        {
            return Ok(self.format_mcp_tool_result(self.error_payload(
                "review_required",
                "Moving work to Merging requires operator decision scope (todo:decide).",
            )));
        }
        let proj_sel = args["project"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let target_root = self.resolve_project_root(proj_sel)?;
        let proj_meta = self.project_metadata(&target_root)?;

        let payload = match name {
            "todo_project_context" => {
                let list_reply = self.call_host(&target_root, "project.list", json!({}))?;
                let projects = list_reply.body["data"]["projects"].clone();
                Ok(json!({
                    "status": "ok",
                    "project_id": proj_meta["project_id"],
                    "project": proj_meta,
                    "registered_projects": projects,
                    "actor": self.actor_summary(),
                }))
            }
            "todo_status" => {
                let mut call_args = json!({});
                copy_opt(args, &mut call_args, &["since_ms", "after", "limit"]);
                let reply = self.call_host(&target_root, "todo.status", call_args)?;
                Ok(self.wrap_reply(reply, &proj_meta))
            }
            "todo_find" => {
                let mut call_args = json!({});
                copy_opt(
                    args,
                    &mut call_args,
                    &["state", "priority", "assignee", "query", "after", "limit"],
                );
                let req_state = args["state"].as_str().unwrap_or("open");
                let action = if matches!(
                    req_state,
                    "proposed"
                        | "recorded"
                        | "investigated"
                        | "needs-info"
                        | "revision-requested"
                        | "rejected"
                ) {
                    "issue.list"
                } else {
                    "todo.list"
                };
                let mut reply = self.call_host(&target_root, action, call_args)?;
                if let Some(lbl) = args["label"]
                    .as_str()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    if let Some(arr) = reply.body["data"]["issues"].as_array_mut() {
                        let needle = lbl.to_ascii_lowercase();
                        arr.retain(|it| {
                            it["labels"].as_array().is_some_and(|ls| {
                                ls.iter().any(|l| {
                                    l.as_str().is_some_and(|s| s.eq_ignore_ascii_case(&needle))
                                })
                            })
                        });
                    }
                }
                Ok(self.wrap_reply(reply, &proj_meta))
            }
            "todo_show" => {
                let id = require_id(args)?;
                let mut show_args = json!({ "id": id });
                copy_opt(args, &mut show_args, &["after", "limit"]);
                let mut reply = self.call_host(&target_root, "todo.show", show_args)?;
                if reply.body["status"] == "ok" && args["include_runs"].as_bool().unwrap_or(true) {
                    if let Ok(runs_rep) =
                        self.call_host(&target_root, "todo.runs", json!({ "id": id }))
                    {
                        if runs_rep.body["status"] == "ok" {
                            reply.body["data"]["runs"] = runs_rep.body["data"]["runs"].clone();
                        }
                    }
                }
                Ok(self.wrap_reply(reply, &proj_meta))
            }
            "todo_read_attachment" => {
                let id = require_id(args)?;
                self.read_attachment_for_ticket(&target_root, &proj_meta, id, args)
            }
            "todo_runs" => {
                let mut call_args = json!({});
                copy_opt(args, &mut call_args, &["id", "after", "limit"]);
                let reply = self.call_host(&target_root, "todo.runs", call_args)?;
                Ok(self.wrap_reply(reply, &proj_meta))
            }
            "todo_supervisor_usage" => {
                let st = self.call_host(&target_root, "todo.status", json!({ "limit": 1 }))?;
                if st.body["status"] != "ok" {
                    return Ok(self.format_mcp_tool_result(self.wrap_reply(st, &proj_meta)));
                }
                let lb = self
                    .call_host(
                        &target_root,
                        "persona.leaderboard",
                        json!({ "all": true, "limit": 10 }),
                    )
                    .ok();
                Ok(json!({
                    "status": "ok",
                    "project_id": proj_meta["project_id"],
                    "project": proj_meta,
                    "supervisor": st.body["data"]["supervisor"],
                    "running_count": st.body["data"]["supervisor"]["running"],
                    "counts": st.body["data"]["counts"],
                    "agent_totals": st.body["data"]["agent_totals"],
                    "rate_limits": st.body["data"]["rate_limits"],
                    "leaderboard": lb.map(|r| r.body["data"]["leaderboard"].clone()).unwrap_or_else(|| json!([])),
                }))
            }
            "todo_decide" => {
                let id = require_id(args)?;
                let decision = args["decision"]
                    .as_str()
                    .ok_or_else(|| McpError::InvalidArg("Provide 'decision'.".into()))?;
                let reply = match decision {
                    "approve" | "needs-info" | "revise" | "reject" => {
                        let rev = args["revision"].as_i64().ok_or_else(|| {
                            McpError::InvalidArg(
                                "Provide 'revision' from todo_show when deciding on a proposal."
                                    .into(),
                            )
                        })?;
                        let mut u = json!({
                            "id": id,
                            "action": decision,
                            "revision": rev,
                        });
                        if let Some(n) = args["note"].as_str().filter(|s| !s.trim().is_empty()) {
                            u["note"] = json!(n);
                        }
                        self.call_host(&target_root, "issue.update", u)?
                    }
                    "merging" | "rework" | "human-review" => {
                        let target_state = match decision {
                            "merging" => "Merging",
                            "rework" => "Rework",
                            _ => "Human Review",
                        };
                        let mut u = json!({
                            "id": id,
                            "action": "state",
                            "state": target_state,
                        });
                        if let Some(n) = args["note"].as_str().filter(|s| !s.trim().is_empty()) {
                            u["note"] = json!(n);
                        }
                        self.call_host(&target_root, "todo.update", u)?
                    }
                    other => {
                        return Err(McpError::InvalidArg(format!("Unknown decision '{other}'.")));
                    }
                };
                Ok(self.wrap_reply(reply, &proj_meta))
            }
            "todo_answer" => {
                let id = require_id(args)?;
                let u = if args["resolve"].as_bool() == Some(true) {
                    let cid = args["comment_id"].as_i64().ok_or_else(|| {
                        McpError::InvalidArg("Provide 'comment_id' when resolve is true.".into())
                    })?;
                    json!({ "id": id, "action": "resolve-comment", "comment_id": cid })
                } else if let Some(cid) = args["comment_id"].as_i64() {
                    let body = args["body"]
                        .as_str()
                        .filter(|s| !s.trim().is_empty())
                        .ok_or_else(|| {
                            McpError::InvalidArg("Provide non-empty 'body' to edit comment.".into())
                        })?;
                    json!({ "id": id, "action": "edit-comment", "comment_id": cid, "note": body })
                } else {
                    let body = args["body"]
                        .as_str()
                        .filter(|s| !s.trim().is_empty())
                        .ok_or_else(|| {
                            McpError::InvalidArg("Provide non-empty 'body' for comment.".into())
                        })?;
                    json!({ "id": id, "action": "comment", "note": body })
                };
                let reply = self.call_host(&target_root, "todo.update", u)?;
                Ok(self.wrap_reply(reply, &proj_meta))
            }
            "todo_create" => {
                let kind = args["kind"].as_str().unwrap_or("ticket");
                if !matches!(kind, "ticket" | "proposal") {
                    return Err(McpError::InvalidArg(
                        "kind must be ticket or proposal".into(),
                    ));
                }
                if kind == "proposal" {
                    if ["state", "parent", "supervisor"]
                        .iter()
                        .any(|k| args.get(k).is_some())
                    {
                        return Err(McpError::InvalidArg(
                            "state, parent and supervisor require kind=ticket".into(),
                        ));
                    }
                    // Validate links before creating work so bad references leave no orphan.
                    for key in ["related", "blockedBy"] {
                        if let Some(link) = args.get(key) {
                            let checked =
                                self.call_host(&target_root, "todo.show", json!({"id": link}))?;
                            if checked.body["status"] != "ok" {
                                return Ok(self
                                    .format_mcp_tool_result(self.wrap_reply(checked, &proj_meta)));
                            }
                        }
                    }
                    let mut c = json!({ "title": args["title"] });
                    copy_opt(args, &mut c, &["priority", "note", "labels"]);
                    let mut reply = self.call_host(&target_root, "issue.create", c)?;
                    if reply.body["status"] == "ok" {
                        if let Some(new_id) = reply.body["data"]["issue"]["id"].as_i64() {
                            let mut link_events = Vec::new();
                            for (key, action, api) in [
                                ("related", "related", "todo.update"),
                                ("blockedBy", "block", "issue.update"),
                            ] {
                                if let Some(link) = args[key].as_i64() {
                                    let linked = self.call_host(
                                        &target_root,
                                        api,
                                        json!({"id": new_id, "action": action, "related": link}),
                                    )?;
                                    if linked.body["status"] != "ok" {
                                        reply.body["status"] = json!("error");
                                        reply.body["error"] = linked.body["error"].clone();
                                        reply.body["data"]["partial"] = json!(true);
                                        break;
                                    }
                                    link_events.push(linked.body["data"]["event"].clone());
                                }
                            }
                            reply.body["data"]["link_events"] = json!(link_events);
                        }
                    }
                    Ok(self.wrap_reply(reply, &proj_meta))
                } else {
                    let mut c = json!({ "title": args["title"] });
                    copy_opt(
                        args,
                        &mut c,
                        &[
                            "note",
                            "state",
                            "priority",
                            "labels",
                            "related",
                            "blockedBy",
                            "parent",
                            "supervisor",
                        ],
                    );
                    let reply = self.call_host(&target_root, "todo.create", c)?;
                    Ok(self.wrap_reply(reply, &proj_meta))
                }
            }
            "todo_review" => {
                let id = require_id(args)?;
                let mut review = json!({"id":id});
                copy_opt(
                    args,
                    &mut review,
                    &[
                        "review_score",
                        "submission_rev",
                        "note",
                        "invalidates_review_uid",
                    ],
                );
                let reply = self.call_host(&target_root, "todo.review", review)?;
                Ok(self.wrap_reply(reply, &proj_meta))
            }
            "todo_update" => {
                let id = require_id(args)?;
                let act = args["action"]
                    .as_str()
                    .ok_or_else(|| McpError::InvalidArg("Provide 'action'.".into()))?;
                if !matches!(
                    act,
                    "state"
                        | "priority"
                        | "assign"
                        | "labels"
                        | "attach"
                        | "related"
                        | "block"
                        | "unblock"
                        | "supervisor"
                        | "review"
                        | "reopen"
                        | "review-assign"
                ) {
                    return Err(McpError::InvalidArg(format!(
                        "Unsupported Todo update action '{act}'."
                    )));
                }
                let mut u = json!({ "id": id, "action": act });
                copy_opt(
                    args,
                    &mut u,
                    &[
                        "state",
                        "priority",
                        "labels",
                        "url",
                        "related",
                        "supervisor",
                        "note",
                        "accomplishment",
                        "review_score",
                        "invalidates_review_uid",
                        "submission_rev",
                        "unscored",
                        "reviewer",
                    ],
                );
                if act == "assign" && u.get("note").is_none() {
                    if let Some(who) = args["assignee"].as_str() {
                        u["note"] = json!(who);
                    }
                }
                let reply = self.call_host(&target_root, "todo.update", u)?;
                Ok(self.wrap_reply(reply, &proj_meta))
            }
            other => Err(McpError::NotFound(format!(
                "Unknown Todo MCP tool '{other}'. Call tools/list to inspect available Todo tools."
            ))),
        }?;

        Ok(self.format_mcp_tool_result(payload))
    }

    pub(super) fn wrap_reply(&self, mut reply: Reply, proj_meta: &Value) -> Value {
        if reply.body["status"] == "ok" {
            if let Some(obj) = reply.body["data"].as_object_mut() {
                obj.entry("project_id")
                    .or_insert_with(|| proj_meta["project_id"].clone());
                obj.entry("project").or_insert_with(|| proj_meta.clone());
                obj.entry("actor").or_insert_with(|| self.actor_summary());
            }
        }
        reply.body
    }
}
