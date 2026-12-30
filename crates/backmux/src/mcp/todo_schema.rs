//! MCP `tools/list` schema definitions and annotations for `TodoMcpServer` (#201).
//!
//! Pure schema and annotation declarations (`readOnlyHint`, `destructiveHint`,
//! `idempotentHint`, `openWorldHint`) kept separate from execution handlers.
use super::todo_server::TodoMcpRole;
use serde_json::{json, Value};

fn read_annotations(title: &str) -> Value {
    json!({
        "title": title,
        "readOnlyHint": true,
        "destructiveHint": false,
        "idempotentHint": true,
        "openWorldHint": false,
    })
}

fn write_annotations(title: &str, idempotent: bool) -> Value {
    json!({
        "title": title,
        "readOnlyHint": false,
        "destructiveHint": false,
        "idempotentHint": idempotent,
        "openWorldHint": false,
    })
}

/// Return the MCP `tools/list` definitions for the given `TodoMcpRole`.
pub fn tool_definitions(role: TodoMcpRole) -> Vec<Value> {
    let proj_prop = json!({
        "type": "string",
        "description": "Optional registered project_id, scope, unique project name, or registered root path."
    });
    let mut tools = vec![
        json!({
            "name": "todo_project_context",
            "description": "Inspect the active Backmux Todo project, registered local projects, and this MCP session's role and actor identity.",
            "annotations": read_annotations("Todo Project Context"),
            "inputSchema": {
                "type": "object",
                "properties": { "project": proj_prop },
                "additionalProperties": false
            }
        }),
        json!({
            "name": "todo_status",
            "description": "Read project Todo summary counts, proposals awaiting review, active runs, supervisor state, and recent change events.",
            "annotations": read_annotations("Todo Status"),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "project": proj_prop,
                    "since_ms": { "type": "integer", "minimum": 0 },
                    "after": { "type": "integer", "minimum": 0 },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 50 }
                },
                "additionalProperties": false
            }
        }),
        json!({
            "name": "todo_find",
            "description": "Find or search project tickets and proposals by state (e.g. 'open', 'proposed', 'Todo', 'Human Review', 'all'), priority, assignee, label, or keyword query.",
            "annotations": read_annotations("Find Todo Work & Proposals"),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "project": proj_prop,
                    "state": { "type": "string" },
                    "priority": { "type": "string", "enum": ["critical", "high", "normal", "low"] },
                    "assignee": { "type": "string" },
                    "label": { "type": "string" },
                    "query": { "type": "string" },
                    "after": { "type": "integer", "minimum": 0 },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 50 }
                },
                "additionalProperties": false
            }
        }),
        json!({
            "name": "todo_show",
            "description": "Read a ticket or proposal in full: title, state, revision, proposal/investigation text, comments, workpad, attachments, related/blocked_by/blocks links, events, and run attempts.",
            "annotations": read_annotations("Read Ticket or Proposal"),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": { "type": "integer", "minimum": 1, "description": "Ticket or proposal numeric ID." },
                    "project": proj_prop,
                    "include_runs": { "type": "boolean", "description": "Include run attempt evidence (defaults to true)." },
                    "after": { "type": "integer", "minimum": 0 },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 50 }
                },
                "required": ["id"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "todo_read_attachment",
            "description": "Read an attachment or embedded backmux://todo/<issue>/<asset> media/text artifact on a proposal or ticket.",
            "annotations": read_annotations("Read Ticket Attachment"),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": { "type": "integer", "minimum": 1, "description": "Ticket or proposal numeric ID." },
                    "asset": { "type": "string", "description": "32-hex asset identifier from a backmux://todo/<id>/assets/<asset> URL." },
                    "url": { "type": "string", "description": "Attachment URL from todo_show (backmux://todo/<id>/assets/<asset> or https://...)." },
                    "offset": { "type": "integer", "minimum": 0 },
                    "project": proj_prop
                },
                "required": ["id"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "todo_runs",
            "description": "Read supervised execution attempts, worker hosts, workspaces, steps, and agent reports for a ticket or the whole project.",
            "annotations": read_annotations("Read Supervised Runs"),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": { "type": "integer", "minimum": 1 },
                    "after": { "type": "integer", "minimum": 0 },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 50 },
                    "project": proj_prop
                },
                "additionalProperties": false
            }
        }),
        json!({
            "name": "todo_supervisor_usage",
            "description": "Read supervisor activity, aggregate token usage, rate limits, and top agent persona accomplishments/coin balances.",
            "annotations": read_annotations("Read Supervisor & Token Usage"),
            "inputSchema": {
                "type": "object",
                "properties": { "project": proj_prop },
                "additionalProperties": false
            }
        }),
    ];

    if role.can_write() {
        if role.can_decide() {
            tools.push(json!({
                "name": "todo_decide",
                "description": "Post an operator decision on a proposal ('approve', 'needs-info', 'revise', 'reject' with exact revision) or review-lane ticket ('merging', 'rework', 'human-review').",
                "annotations": write_annotations("Post Proposal or Review Decision", false),
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "id": { "type": "integer", "minimum": 1 },
                        "decision": {
                            "type": "string",
                            "enum": ["approve", "needs-info", "revise", "reject", "merging", "rework", "human-review"]
                        },
                        "revision": { "type": "integer", "minimum": 1, "description": "Required when deciding on a proposal (approve, needs-info, revise, reject)." },
                        "note": { "type": "string", "maxLength": 4096 },
                        "project": proj_prop
                    },
                    "required": ["id", "decision"],
                    "additionalProperties": false
                }
            }));
        }
        tools.extend([
            json!({
                "name": "todo_answer",
                "description": "Post an answer or comment on an originating proposal or ticket, or edit/resolve an existing comment.",
                "annotations": write_annotations("Answer or Comment on Ticket", false),
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "id": { "type": "integer", "minimum": 1 },
                        "body": { "type": "string", "maxLength": 16384 },
                        "comment_id": { "type": "integer", "minimum": 1 },
                        "resolve": { "type": "boolean" },
                        "project": proj_prop
                    },
                    "required": ["id"],
                    "additionalProperties": false
                }
            }),
            json!({
                "name": "todo_create",
                "description": "Create a Todo ticket (or manual proposal) and optionally link it to originating work via related, blockedBy, or parent.",
                "annotations": write_annotations("Create & Link Ticket", false),
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "title": { "type": "string", "minLength": 1, "maxLength": 200 },
                        "note": { "type": "string", "maxLength": 16384 },
                        "state": { "type": "string", "description": "Initial ticket state (defaults to 'Todo'; use 'Backlog' to defer dispatch)." },
                        "priority": { "type": "string", "enum": ["critical", "high", "normal", "low"] },
                        "labels": { "type": "array", "items": { "type": "string" } },
                        "related": { "type": "integer", "minimum": 1, "description": "Related originating issue/ticket ID." },
                        "blockedBy": { "type": "integer", "minimum": 1, "description": "Prerequisite ticket ID that blocks dispatch until completed." },
                        "parent": { "type": "integer", "minimum": 1, "description": "Parent epic ticket ID." },
                        "supervisor": { "type": "string" },
                        "kind": { "type": "string", "enum": ["ticket", "proposal"] },
                        "project": proj_prop
                    },
                    "required": ["title"],
                    "additionalProperties": false
                }
            }),
            json!({
                "name":"todo_review",
                "description":"Record an independent formal review and verified accomplishment for a ticket.",
                "annotations":write_annotations("Review Ticket",false),
                "inputSchema":{"type":"object","properties":{
                    "id":{"type":"integer","minimum":1},
                    "review_score":{"type":"integer","minimum":0,"maximum":5},
                    "note":{"type":"string","minLength":1,"maxLength":16384},
                    "submission_rev":{"type":"string","minLength":1,"maxLength":256},
                    "invalidates_review_uid":{"type":"string","minLength":1,"maxLength":256},
                    "project":proj_prop
                },"required":["id","review_score","note"],"additionalProperties":false}
            }),
            json!({
                "name": "todo_update",
                "description": "Update an existing ticket's state, priority, assignee, labels, HTTP(S) attachment link, related link, or blocker dependency.",
                "annotations": write_annotations("Update Ticket", false),
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "id": { "type": "integer", "minimum": 1 },
                        "action": {
                            "type": "string",
                            "enum": ["state", "priority", "assign", "labels", "attach", "related", "block", "unblock", "supervisor", "review", "reopen", "review-assign"]
                        },
                        "state": { "type": "string" },
                        "priority": { "type": "string", "enum": ["critical", "high", "normal", "low"] },
                        "assignee": { "type": "string" },
                        "labels": { "type": "array", "items": { "type": "string" } },
                        "url": { "type": "string" },
                        "related": { "type": "integer", "minimum": 1 },
                        "supervisor": { "type": "string" },
                        "note": { "type": "string", "maxLength": 16384 },
                        "accomplishment": { "type": "string", "maxLength": 280 },
                        "review_score": { "type": "integer", "minimum": 0, "maximum": 5 },
                        "invalidates_review_uid": { "type": "string", "minLength":1, "maxLength":256 },
                        "submission_rev": { "type": "string", "minLength": 1, "maxLength": 256 },
                        "unscored": { "type": "boolean" },
                        "reviewer": { "type": "string" },
                        "project": proj_prop
                    },
                    "required": ["id", "action"],
                    "additionalProperties": false
                }
            }),
        ]);
    }
    tools
}
