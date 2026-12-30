//! Delta snapshot export (`pull_delta`) and idempotent replay (`apply_delta`)
//! for cross-machine `todo.sync` replication (`BM-65`).
use super::replicate::{local_store_id, MAX_LIMIT};
use super::{failure, invalid, now, Journal, Result};
use rusqlite::{params, OptionalExtension};
use serde_json::{json, Value};

fn sanitize_actor(raw: &str) -> String {
    let Ok(mut val) = serde_json::from_str::<Value>(raw) else {
        return raw.to_owned();
    };
    if let Some(obj) = val.as_object_mut() {
        obj.remove("execution");
        obj.remove("store");
    }
    val.to_string()
}

type IssueRow = (
    String,
    String,
    String,
    Option<String>,
    i64,
    Option<i64>,
    i64,
);

type TicketExtrasRow = (
    Option<String>,
    Option<String>,
    Option<i64>,
    Option<i64>,
    Option<i64>,
);

fn issue_snapshot(j: &Journal, id: i64) -> Result<Option<Value>> {
    let row: Option<IssueRow> = j
        .db
        .query_row(
            "SELECT title,state,priority,assignee,revision,duplicate_of,updated_ms FROM issues WHERE id=?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?)),
        )
        .optional()
        .map_err(failure)?;
    let Some((title, state, priority, assignee, revision, duplicate_of, updated_ms)) = row else {
        return Ok(None);
    };
    let ticket_meta: Option<TicketExtrasRow> =
        j.db.query_row(
            "SELECT description, supervisor_id, coin_bounty, bounty_pool_remaining, parent_issue
             FROM todo_tickets WHERE issue=?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .optional()
        .map_err(failure)?;
    let labels =
        j.db.prepare("SELECT label FROM issue_labels WHERE issue=?1 ORDER BY label")
            .map_err(failure)?
            .query_map([id], |r| r.get::<_, String>(0))
            .map_err(failure)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(failure)?;
    let deps =
        j.db.prepare("SELECT requires FROM issue_dependencies WHERE issue=?1 ORDER BY requires")
            .map_err(failure)?
            .query_map([id], |r| r.get::<_, i64>(0))
            .map_err(failure)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(failure)?;
    let attachments =
        j.db.prepare("SELECT url,title FROM todo_attachments WHERE issue=?1 ORDER BY url")
            .map_err(failure)?
            .query_map([id], |r| {
                Ok(json!({"url": r.get::<_, String>(0)?, "title": r.get::<_, Option<String>>(1)?}))
            })
            .map_err(failure)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(failure)?;
    let relations =
        j.db.prepare("SELECT rhs FROM todo_relations WHERE lhs=?1 ORDER BY rhs")
            .map_err(failure)?
            .query_map([id], |r| r.get::<_, i64>(0))
            .map_err(failure)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(failure)?;
    Ok(Some(json!({
        "id": id,
        "origin_ticket_id": super::honor_store::origin(j,id)?,
        "title": title,
        "state": state,
        "priority": priority,
        "assignee": assignee,
        "revision": revision,
        "duplicate_of": duplicate_of,
        "updated_ms": updated_ms,
        "is_ticket": ticket_meta.is_some(),
        "description": ticket_meta.as_ref().and_then(|t| t.0.clone()),
        "supervisor_id": ticket_meta.as_ref().and_then(|t| t.1.clone()),
        "coin_bounty": ticket_meta.as_ref().and_then(|t| t.2),
        "bounty_pool_remaining": ticket_meta.as_ref().and_then(|t| t.3),
        "parent_issue": ticket_meta.as_ref().and_then(|t| t.4),
        "labels": labels,
        "dependencies": deps,
        "attachments": attachments,
        "relations": relations,
    })))
}

fn load_quota_rows(j: &Journal) -> Result<Vec<Value>> {
    let mut q =
        j.db.prepare(
            "SELECT harness,remaining,quota_limit,context_headroom,reset_at_ms,exhausted,updated_ms
             FROM todo_quota ORDER BY harness",
        )
        .map_err(failure)?;
    let rows = q
        .query_map([], |r| {
            Ok(json!({
                "harness": r.get::<_, String>(0)?,
                "remaining": r.get::<_, Option<i64>>(1)?,
                "quota_limit": r.get::<_, Option<i64>>(2)?,
                "context_headroom": r.get::<_, Option<i64>>(3)?,
                "reset_at_ms": r.get::<_, Option<i64>>(4)?,
                "exhausted": r.get::<_, i64>(5)? != 0,
                "updated_ms": r.get::<_, i64>(6)?,
            }))
        })
        .map_err(failure)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(failure);
    rows
}

/// Export a cursor-bounded delta of `issue_events` (and snapshots) since `since_seq`.
pub(super) fn pull_delta(
    j: &Journal,
    since_seq: i64,
    limit: u16,
    exclude_origin: Option<&str>,
) -> Result<Value> {
    let store_id = local_store_id(j)?;
    let lim = i64::from(limit.clamp(1, MAX_LIMIT));
    let mut q =
        j.db.prepare(
            "SELECT seq,issue,time_ms,actor,action,state,revision,note,related,
                    COALESCE(origin_store_id, ?1), COALESCE(origin_seq, seq)
             FROM issue_events
             WHERE seq > ?2 AND (?3 IS NULL OR COALESCE(origin_store_id, ?1) != ?3)
             ORDER BY seq ASC LIMIT ?4",
        )
        .map_err(failure)?;
    let mut raw_rows = q
        .query_map(params![store_id, since_seq, exclude_origin, lim + 1], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, String>(5)?,
                r.get::<_, i64>(6)?,
                r.get::<_, Option<String>>(7)?,
                r.get::<_, Option<i64>>(8)?,
                r.get::<_, String>(9)?,
                r.get::<_, i64>(10)?,
            ))
        })
        .map_err(failure)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(failure)?;
    let has_more = raw_rows.len() as i64 > lim;
    if has_more {
        raw_rows.truncate(lim as usize);
    }
    let next_seq = raw_rows.last().map_or(since_seq, |r| r.0);
    let mut events = Vec::with_capacity(raw_rows.len());
    for (seq, issue, time_ms, actor, action, state, revision, note, related, orig_sid, orig_seq) in
        raw_rows
    {
        let comment: Option<Value> =
            j.db.query_row(
                "SELECT body,resolved,workpad,updated_ms FROM todo_comments WHERE id=?1",
                [seq],
                |r| {
                    Ok(json!({
                        "body": r.get::<_, String>(0)?,
                        "resolved": r.get::<_, i64>(1)? != 0,
                        "workpad": r.get::<_, i64>(2)? != 0,
                        "updated_ms": r.get::<_, i64>(3)?,
                    }))
                },
            )
            .optional()
            .map_err(failure)?;
        let mut ev = json!({
            "seq": seq,
            "origin_store_id": orig_sid,
            "origin_seq": orig_seq,
            "issue": issue,
            "time_ms": time_ms,
            "actor": sanitize_actor(&actor),
            "action": action,
            "state": state,
            "revision": revision,
            "note": note,
            "related": related,
        });
        if let Some(snap) = issue_snapshot(j, issue)? {
            ev["issue_snapshot"] = snap;
        }
        if let Some(c) = comment {
            ev["comment_snapshot"] = c;
        }
        events.push(ev);
    }
    Ok(json!({
        "mode": "pull",
        "store_id": store_id,
        "since_seq": since_seq,
        "next_seq": next_seq,
        "has_more": has_more,
        "events": events,
        "quota": load_quota_rows(j)?,
    }))
}

fn map_issue_id(j: &Journal, origin_store_id: &str, origin_issue: i64) -> Result<Option<i64>> {
    j.db.query_row(
        "SELECT local_issue FROM todo_sync_issue_map WHERE origin_store_id=?1 AND origin_issue=?2",
        params![origin_store_id, origin_issue],
        |r| r.get(0),
    )
    .optional()
    .map_err(failure)
}

fn resolve_or_create_issue(
    j: &Journal,
    origin_store_id: &str,
    origin_seq: i64,
    origin_issue: i64,
    action: &str,
    snap: Option<&Value>,
) -> Result<i64> {
    if let Some(mapped) = map_issue_id(j, origin_store_id, origin_issue)? {
        if let Some(s) = snap {
            upsert_issue_fields(j, mapped, origin_store_id, s)?;
        }
        return Ok(mapped);
    }
    let existing: Option<i64> =
        j.db.query_row("SELECT id FROM issues WHERE id=?1", [origin_issue], |r| {
            r.get(0)
        })
        .optional()
        .map_err(failure)?;
    let same_origin = if existing.is_some() && action == "create" {
        j.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM issue_events WHERE issue=?1 AND action='create' AND origin_store_id=?2 AND origin_seq=?3)",
            params![origin_issue, origin_store_id, origin_seq],
            |r| r.get::<_, bool>(0),
        )
        .map_err(failure)?
    } else {
        existing.is_some()
    };
    let local_id = if existing.is_none() {
        let s = snap.ok_or_else(|| invalid("Missing issue snapshot for new replicated event."))?;
        insert_issue(j, Some(origin_issue), origin_store_id, s)?;
        origin_issue
    } else if action == "create" && !same_origin {
        let s =
            snap.ok_or_else(|| invalid("Missing issue snapshot for colliding create event."))?;
        insert_issue(j, None, origin_store_id, s)?
    } else {
        if let Some(s) = snap {
            upsert_issue_fields(j, origin_issue, origin_store_id, s)?;
        }
        origin_issue
    };
    j.db.execute(
        "INSERT OR REPLACE INTO todo_sync_issue_map(origin_store_id,origin_issue,local_issue) VALUES(?1,?2,?3)",
        params![origin_store_id, origin_issue, local_id],
    )
    .map_err(failure)?;
    Ok(local_id)
}

fn insert_issue(
    j: &Journal,
    explicit_id: Option<i64>,
    origin_store_id: &str,
    s: &Value,
) -> Result<i64> {
    let title = s["title"].as_str().unwrap_or("Untitled");
    let state = s["state"].as_str().unwrap_or("Todo");
    let priority = s["priority"].as_str().unwrap_or("normal");
    let assignee = s["assignee"].as_str();
    let revision = s["revision"].as_i64().unwrap_or(0);
    let updated_ms = s["updated_ms"].as_i64().unwrap_or_else(now);
    let id = if let Some(id) = explicit_id {
        j.db.execute(
            "INSERT INTO issues(id,title,state,priority,assignee,revision,duplicate_of,updated_ms)
             VALUES(?1,?2,?3,?4,?5,?6,NULL,?7)",
            params![id, title, state, priority, assignee, revision, updated_ms],
        )
        .map_err(failure)?;
        id
    } else {
        j.db.execute(
            "INSERT INTO issues(title,state,priority,assignee,revision,duplicate_of,updated_ms)
             VALUES(?1,?2,?3,?4,?5,NULL,?6)",
            params![title, state, priority, assignee, revision, updated_ms],
        )
        .map_err(failure)?;
        j.db.last_insert_rowid()
    };
    if let Some(origin) = s["origin_ticket_id"].as_str() {
        j.db.execute(
            "INSERT OR IGNORE INTO todo_honor_origins VALUES(?1,?2)",
            params![id, origin],
        )
        .map_err(failure)?;
    }
    sync_issue_extras(j, id, origin_store_id, s)?;
    Ok(id)
}

fn upsert_issue_fields(j: &Journal, local_id: i64, origin_store_id: &str, s: &Value) -> Result<()> {
    let cur: Option<(i64, i64)> =
        j.db.query_row(
            "SELECT revision, updated_ms FROM issues WHERE id=?1",
            [local_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(failure)?;
    let Some((cur_rev, cur_ms)) = cur else {
        return Ok(());
    };
    let inc_rev = s["revision"].as_i64().unwrap_or(cur_rev);
    let inc_ms = s["updated_ms"].as_i64().unwrap_or(cur_ms);
    if inc_rev > cur_rev || (inc_rev == cur_rev && inc_ms >= cur_ms) {
        j.db.execute(
            "UPDATE issues SET title=?2,state=?3,priority=?4,assignee=?5,revision=?6,updated_ms=?7 WHERE id=?1",
            params![
                local_id,
                s["title"].as_str().unwrap_or("Untitled"),
                s["state"].as_str().unwrap_or("Todo"),
                s["priority"].as_str().unwrap_or("normal"),
                s["assignee"].as_str(),
                inc_rev,
                inc_ms,
            ],
        )
        .map_err(failure)?;
        sync_issue_extras(j, local_id, origin_store_id, s)?;
    }
    Ok(())
}

fn sync_issue_extras(j: &Journal, local_id: i64, origin_store_id: &str, s: &Value) -> Result<()> {
    if s["is_ticket"] == true {
        let has_sup = s.get("supervisor_id").is_some();
        let sup_id = s["supervisor_id"]
            .as_str()
            .map(str::trim)
            .filter(|v| !v.is_empty());
        let coin_bounty = s["coin_bounty"].as_i64();
        let pool_rem = s["bounty_pool_remaining"].as_i64();
        let parent_issue = match s["parent_issue"].as_i64() {
            Some(orig_parent) => {
                Some(map_issue_id(j, origin_store_id, orig_parent)?.unwrap_or(orig_parent))
            }
            None => None,
        };
        j.db.execute(
            "INSERT INTO todo_tickets(issue,description,supervisor_id,coin_bounty,bounty_pool_remaining,parent_issue)
             VALUES(?1,?2,?3,?4,?5,?6)
             ON CONFLICT(issue) DO UPDATE SET
               description=COALESCE(excluded.description,todo_tickets.description),
               supervisor_id=CASE WHEN ?7 THEN excluded.supervisor_id ELSE todo_tickets.supervisor_id END,
               coin_bounty=COALESCE(excluded.coin_bounty,todo_tickets.coin_bounty),
               bounty_pool_remaining=COALESCE(excluded.bounty_pool_remaining,todo_tickets.bounty_pool_remaining),
               parent_issue=COALESCE(excluded.parent_issue,todo_tickets.parent_issue)",
            params![
                local_id,
                s["description"].as_str(),
                sup_id,
                coin_bounty,
                pool_rem,
                parent_issue,
                i64::from(has_sup),
            ],
        )
        .map_err(failure)?;
    }
    if let Some(labels) = s["labels"].as_array() {
        j.db.execute("DELETE FROM issue_labels WHERE issue=?1", [local_id])
            .map_err(failure)?;
        for l in labels.iter().filter_map(Value::as_str) {
            j.db.execute(
                "INSERT OR IGNORE INTO issue_labels(issue,label) VALUES(?1,?2)",
                params![local_id, l],
            )
            .map_err(failure)?;
        }
    }
    if let Some(atts) = s["attachments"].as_array() {
        for a in atts {
            if let Some(url) = a["url"].as_str() {
                j.db.execute(
                    "INSERT OR REPLACE INTO todo_attachments(issue,url,title) VALUES(?1,?2,?3)",
                    params![local_id, url, a["title"].as_str()],
                )
                .map_err(failure)?;
            }
        }
    }
    Ok(())
}

/// Idempotently apply a replicated event batch and advance `todo_sync_cursors`.
pub(super) fn apply_delta(j: &Journal, x: &Value) -> Result<Value> {
    let store_id = local_store_id(j)?;
    let peer = x["peer"]
        .as_str()
        .filter(|s| !s.is_empty())
        .unwrap_or("peer");
    let peer_store_id = x["peer_store_id"].as_str();
    let events = x["events"]
        .as_array()
        .ok_or_else(|| invalid("Provide an events array for todo.sync apply."))?;
    let mut applied = 0u64;
    let mut skipped = 0u64;
    let cursor_seq = x["cursor_seq"].as_i64().unwrap_or(0);
    j.transaction(|| {
        for ev in events {
            let orig_sid = ev["origin_store_id"]
                .as_str()
                .filter(|s| !s.is_empty())
                .ok_or_else(|| invalid("Event missing origin_store_id."))?;
            let orig_seq = ev["origin_seq"]
                .as_i64()
                .filter(|&n| n >= 1)
                .ok_or_else(|| invalid("Event missing valid origin_seq."))?;
            let dup: bool = j
                .db
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM issue_events WHERE origin_store_id=?1 AND origin_seq=?2)",
                    params![orig_sid, orig_seq],
                    |r| r.get(0),
                )
                .map_err(failure)?;
            if dup {
                skipped += 1;
                continue;
            }
            let orig_issue = ev["issue"]
                .as_i64()
                .filter(|&n| n >= 1)
                .ok_or_else(|| invalid("Event missing valid issue ID."))?;
            let action = ev["action"].as_str().unwrap_or("comment");
            let local_issue = resolve_or_create_issue(
                j,
                orig_sid,
                orig_seq,
                orig_issue,
                action,
                ev.get("issue_snapshot"),
            )?;
            let related = match ev["related"].as_i64() {
                Some(r) => {
                    let mapped = map_issue_id(j, orig_sid, r)?.unwrap_or(r);
                    let exists: bool = j
                        .db
                        .query_row("SELECT EXISTS(SELECT 1 FROM issues WHERE id=?1)", [mapped], |row| row.get(0))
                        .map_err(failure)?;
                    exists.then_some(mapped)
                }
                None => None,
            };
            j.db.execute(
                "INSERT INTO issue_events(issue,time_ms,actor,task,action,state,revision,note,related,origin_store_id,origin_seq)
                 VALUES(?1,?2,?3,NULL,?4,?5,?6,?7,?8,?9,?10)",
                params![
                    local_issue,
                    ev["time_ms"].as_i64().unwrap_or_else(now),
                    ev["actor"].as_str().unwrap_or("{}"),
                    action,
                    ev["state"].as_str().unwrap_or("Todo"),
                    ev["revision"].as_i64().unwrap_or(0),
                    ev["note"].as_str(),
                    related,
                    orig_sid,
                    orig_seq,
                ],
            )
            .map_err(failure)?;
            let local_seq = j.db.last_insert_rowid();
            super::honor_store::ingest(j, local_issue, action, ev["note"].as_str(), orig_sid, orig_seq)?;
            if let Some(c) = ev.get("comment_snapshot").filter(|v| v.is_object()) {
                let resolved = c["resolved"].as_bool().unwrap_or(false);
                let workpad = c["workpad"].as_bool().unwrap_or(false);
                if workpad && !resolved {
                    j.db.execute(
                        "UPDATE todo_comments SET resolved=1 WHERE issue=?1 AND workpad=1 AND resolved=0",
                        [local_issue],
                    )
                    .map_err(failure)?;
                }
                j.db.execute(
                    "INSERT INTO todo_comments(id,issue,body,resolved,workpad,updated_ms) VALUES(?1,?2,?3,?4,?5,?6)",
                    params![
                        local_seq,
                        local_issue,
                        c["body"].as_str().unwrap_or(""),
                        i64::from(resolved),
                        i64::from(workpad),
                        c["updated_ms"].as_i64().unwrap_or_else(now),
                    ],
                )
                .map_err(failure)?;
            }
            applied += 1;
        }
        if let Some(quota) = x["quota"].as_array() {
            for q in quota {
                if let Some(h) = q["harness"].as_str().filter(|s| !s.is_empty()) {
                    j.db.execute(
                        "INSERT INTO todo_quota(harness,remaining,quota_limit,context_headroom,reset_at_ms,exhausted,updated_ms)
                         VALUES(?1,?2,?3,?4,?5,?6,?7)
                         ON CONFLICT(harness) DO UPDATE SET
                           remaining=excluded.remaining, quota_limit=excluded.quota_limit,
                           context_headroom=excluded.context_headroom, reset_at_ms=excluded.reset_at_ms,
                           exhausted=excluded.exhausted, updated_ms=excluded.updated_ms
                         WHERE excluded.updated_ms >= todo_quota.updated_ms",
                        params![
                            h,
                            q["remaining"].as_i64(),
                            q["quota_limit"].as_i64(),
                            q["context_headroom"].as_i64(),
                            q["reset_at_ms"].as_i64(),
                            i64::from(q["exhausted"].as_bool().unwrap_or(false)),
                            q["updated_ms"].as_i64().unwrap_or_else(now),
                        ],
                    )
                    .map_err(failure)?;
                }
            }
        }
        j.db.execute(
            "INSERT INTO todo_sync_cursors(peer,peer_store_id,last_pulled_seq,last_pushed_seq,updated_ms)
             VALUES(?1,?2,?3,0,?4)
             ON CONFLICT(peer) DO UPDATE SET
               peer_store_id=COALESCE(excluded.peer_store_id,todo_sync_cursors.peer_store_id),
               last_pulled_seq=MAX(todo_sync_cursors.last_pulled_seq,excluded.last_pulled_seq),
               updated_ms=excluded.updated_ms",
            params![peer, peer_store_id, cursor_seq, now()],
        )
        .map_err(failure)?;
        Ok(())
    })?;
    super::honor_store::reconcile(j)?;
    Ok(json!({
        "mode": "apply",
        "store_id": store_id,
        "peer": peer,
        "peer_store_id": peer_store_id,
        "applied": applied,
        "skipped": skipped,
        "cursor_seq": cursor_seq,
    }))
}
