//! Portable repository snapshot of project issues, Todo tickets, and review
//! history under `.backmux/tickets.json`. Local run handles, process records,
//! and workspace bindings stay in the private SQLite store.
use super::{failure, invalid, Journal, Result, Runner};
use crate::{project::Project, vault::mask::mask_json_value};
use rusqlite::params;
use serde_json::{json, Value};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    os::unix::fs::OpenOptionsExt,
    path::{Component, Path, PathBuf},
};

const DEFAULT_FILE: &str = ".backmux/tickets.json";
const FORMAT: &str = "backmux.tickets.v1";
const MAX_IMPORT_BYTES: u64 = 16 * 1024 * 1024;

fn resolve_sync_path(root: &Path, raw: Option<&str>) -> Result<(String, PathBuf)> {
    let trimmed = raw
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(DEFAULT_FILE);
    if trimmed.chars().any(char::is_control) || trimmed.starts_with('/') {
        return Err(invalid("Use a relative path inside the project repository."));
    }
    let rel_path = Path::new(trimmed);
    let mut parts = Vec::new();
    for comp in rel_path.components() {
        match comp {
            Component::Normal(s) => {
                let s = s
                    .to_str()
                    .ok_or_else(|| invalid("Use a valid UTF-8 repository path."))?;
                if s.is_empty() || s == ".git" {
                    return Err(invalid("Cannot read or write inside .git."));
                }
                parts.push(s);
            }
            _ => {
                return Err(invalid("Use a relative path without . or .. components."));
            }
        }
    }
    if parts.is_empty() {
        return Err(invalid("Specify a ticket snapshot file path."));
    }
    let rel = parts.join("/");
    Ok((rel.clone(), root.join(rel)))
}

fn ensure_safe_parent(root: &Path, target: &Path) -> Result<()> {
    let parent = target
        .parent()
        .ok_or_else(|| invalid("Specify a valid ticket snapshot file path."))?;
    let rel = parent
        .strip_prefix(root)
        .map_err(|_| invalid("Snapshot path must stay inside the project repository."))?;
    let mut cur = root.to_path_buf();
    for comp in rel.components() {
        cur.push(comp);
        match cur.symlink_metadata() {
            Ok(meta) => {
                if meta.file_type().is_symlink() || !meta.is_dir() {
                    return Err(invalid("Snapshot parent directory cannot be a symlink or file."));
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                fs::create_dir(&cur).map_err(|_| invalid("Cannot create snapshot directory."))?;
            }
            Err(_) => return Err(invalid("Cannot inspect snapshot directory.")),
        }
    }
    Ok(())
}

fn sanitize_actor(raw: &str) -> String {
    let Ok(mut val) = serde_json::from_str::<Value>(raw) else {
        return raw.to_owned();
    };
    if let Some(obj) = val.as_object_mut() {
        obj.remove("execution");
        obj.remove("process");
    }
    val.to_string()
}

pub(super) fn export(r: &Runner<'_>, j: &Journal, p: &Project, x: &Value) -> Result<Value> {
    let (rel, target) = resolve_sync_path(&p.root, x["file"].as_str())?;
    let mut stmt = j
        .db
        .prepare(
            "SELECT i.id,i.title,i.state,i.priority,i.assignee,i.revision,i.duplicate_of,
                    i.updated_ms,t.issue IS NOT NULL,t.description
             FROM issues i LEFT JOIN todo_tickets t ON t.issue=i.id
             ORDER BY i.id ASC",
        )
        .map_err(failure)?;
    let mut issues = stmt
        .query_map([], |row| {
            Ok(json!({
                "id": row.get::<_, i64>(0)?,
                "title": row.get::<_, String>(1)?,
                "state": row.get::<_, String>(2)?,
                "priority": row.get::<_, String>(3)?,
                "assignee": row.get::<_, Option<String>>(4)?,
                "revision": row.get::<_, i64>(5)?,
                "duplicate_of": row.get::<_, Option<i64>>(6)?,
                "updated_ms": row.get::<_, i64>(7)?,
                "ticket": row.get::<_, bool>(8)?,
                "description": row.get::<_, Option<String>>(9)?,
            }))
        })
        .map_err(failure)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(failure)?;

    let mut q_labels = j
        .db
        .prepare("SELECT label FROM issue_labels WHERE issue=?1 ORDER BY label ASC")
        .map_err(failure)?;
    let mut q_deps = j
        .db
        .prepare("SELECT requires FROM issue_dependencies WHERE issue=?1 ORDER BY requires ASC")
        .map_err(failure)?;
    let mut q_att = j
        .db
        .prepare("SELECT url,title FROM todo_attachments WHERE issue=?1 ORDER BY url ASC")
        .map_err(failure)?;

    for item in &mut issues {
        let id = item["id"].as_i64().unwrap();
        let labels = q_labels
            .query_map([id], |row| row.get::<_, String>(0))
            .map_err(failure)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(failure)?;
        let blocked_by = q_deps
            .query_map([id], |row| row.get::<_, i64>(0))
            .map_err(failure)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(failure)?;
        let attachments = q_att
            .query_map([id], |row| {
                Ok(json!({
                    "url": row.get::<_, String>(0)?,
                    "title": row.get::<_, Option<String>>(1)?,
                }))
            })
            .map_err(failure)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(failure)?;
        item["labels"] = json!(labels);
        item["blocked_by"] = json!(blocked_by);
        item["attachments"] = json!(attachments);
    }

    let mut q_rel = j
        .db
        .prepare("SELECT lhs,rhs FROM todo_relations ORDER BY lhs ASC, rhs ASC")
        .map_err(failure)?;
    let relations = q_rel
        .query_map([], |row| Ok(json!([row.get::<_, i64>(0)?, row.get::<_, i64>(1)?])))
        .map_err(failure)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(failure)?;

    let mut q_ev = j
        .db
        .prepare(
            "SELECT seq,issue,time_ms,actor,action,state,revision,note,related,origin_store_id,origin_seq
             FROM issue_events ORDER BY seq ASC",
        )
        .map_err(failure)?;
    let events = q_ev
        .query_map([], |row| {
            let actor = sanitize_actor(&row.get::<_, String>(3)?);
            Ok(json!({
                "seq": row.get::<_, i64>(0)?,
                "issue": row.get::<_, i64>(1)?,
                "time_ms": row.get::<_, i64>(2)?,
                "actor": actor,
                "action": row.get::<_, String>(4)?,
                "state": row.get::<_, String>(5)?,
                "revision": row.get::<_, i64>(6)?,
                "note": row.get::<_, Option<String>>(7)?,
                "related": row.get::<_, Option<i64>>(8)?,
                "origin_store_id": row.get::<_, Option<String>>(9)?,
                "origin_seq": row.get::<_, Option<i64>>(10)?,
            }))
        })
        .map_err(failure)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(failure)?;

    let mut q_comments = j
        .db
        .prepare(
            "SELECT id,issue,body,resolved,workpad,updated_ms
             FROM todo_comments ORDER BY id ASC",
        )
        .map_err(failure)?;
    let comments = q_comments
        .query_map([], |row| {
            Ok(json!({
                "id": row.get::<_, i64>(0)?,
                "issue": row.get::<_, i64>(1)?,
                "body": row.get::<_, String>(2)?,
                "resolved": row.get::<_, i64>(3)? != 0,
                "workpad": row.get::<_, i64>(4)? != 0,
                "updated_ms": row.get::<_, i64>(5)?,
            }))
        })
        .map_err(failure)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(failure)?;

    let issues_len = issues.len();
    let events_len = events.len();
    let comments_len = comments.len();
    let mut doc = json!({
        "format": FORMAT,
        "issues": issues,
        "relations": relations,
        "events": events,
        "comments": comments,
    });
    if let Some(mask) = r.masker {
        mask_json_value(&mut doc, mask);
    }
    let mut bytes = serde_json::to_vec_pretty(&doc)
        .map_err(|_| invalid("Failed to serialize ticket snapshot."))?;
    bytes.push(b'\n');

    ensure_safe_parent(&p.root, &target)?;
    if let Ok(meta) = target.symlink_metadata() {
        if meta.file_type().is_symlink() || !meta.is_file() {
            return Err(invalid("Snapshot target must be a regular file, not a symlink."));
        }
    }
    let tmp_name = format!(
        ".{}.{:016x}.tmp",
        target.file_name().and_then(|s| s.to_str()).unwrap_or("tickets.json"),
        rand::random::<u64>()
    );
    let tmp_path = target.parent().unwrap().join(tmp_name);
    let write_res = (|| -> std::io::Result<()> {
        let mut f = OpenOptions::new()
            .write(true)
            .create_new(true)
            .custom_flags(libc::O_NOFOLLOW)
            .mode(0o644)
            .open(&tmp_path)?;
        f.write_all(&bytes)?;
        f.sync_all()?;
        Ok(())
    })();
    if write_res.is_err() {
        let _ = fs::remove_file(&tmp_path);
        return Err(invalid("Cannot write ticket snapshot file."));
    }
    if fs::rename(&tmp_path, &target).is_err() {
        let _ = fs::remove_file(&tmp_path);
        return Err(invalid("Cannot finalize ticket snapshot file."));
    }
    Ok(json!({
        "mode": "exported",
        "file": rel,
        "issues": issues_len,
        "events": events_len,
        "comments": comments_len,
    }))
}

fn req_i64(obj: &Value, field: &str, min: i64) -> Result<i64> {
    obj[field]
        .as_i64()
        .filter(|&v| v >= min)
        .ok_or_else(|| invalid(&format!("Invalid integer field '{field}' in ticket snapshot.")))
}

fn req_str<'a>(obj: &'a Value, field: &str) -> Result<&'a str> {
    obj[field]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| invalid(&format!("Invalid text field '{field}' in ticket snapshot.")))
}

pub(super) fn import(j: &Journal, p: &Project, x: &Value) -> Result<Value> {
    let (rel, target) = resolve_sync_path(&p.root, x["file"].as_str())?;
    let f = File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(&target)
        .map_err(|_| invalid("Cannot open ticket snapshot file."))?;
    let meta = f
        .metadata()
        .map_err(|_| invalid("Cannot inspect ticket snapshot file."))?;
    if !meta.is_file() || meta.len() > MAX_IMPORT_BYTES {
        return Err(invalid("Ticket snapshot must be a regular file under 16 MiB."));
    }
    let mut text = String::new();
    f.take(MAX_IMPORT_BYTES + 1)
        .read_to_string(&mut text)
        .map_err(|_| invalid("Ticket snapshot must be valid UTF-8."))?;
    let doc: Value = serde_json::from_str(&text)
        .map_err(|_| invalid("Ticket snapshot is not valid JSON."))?;
    if doc["format"].as_str() != Some(FORMAT) {
        return Err(invalid("Unsupported ticket snapshot format."));
    }
    let issues = doc["issues"]
        .as_array()
        .ok_or_else(|| invalid("Snapshot missing issues array."))?;
    let relations = doc["relations"]
        .as_array()
        .ok_or_else(|| invalid("Snapshot missing relations array."))?;
    let events = doc["events"]
        .as_array()
        .ok_or_else(|| invalid("Snapshot missing events array."))?;
    let comments = doc["comments"]
        .as_array()
        .ok_or_else(|| invalid("Snapshot missing comments array."))?;
    let replace = x["replace"].as_bool().unwrap_or(false);

    j.transaction(|| {
        if replace {
            let has_local: bool = j
                .db
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM todo_runs) OR EXISTS(SELECT 1 FROM todo_workspaces)",
                    [],
                    |r| r.get(0),
                )
                .map_err(failure)?;
            if has_local {
                return Err(invalid("Clear or stop local runs before --replace import."));
            }
            j.db.execute_batch(
                "DELETE FROM todo_comments; DELETE FROM todo_attachments;
                 DELETE FROM todo_relations; DELETE FROM todo_tickets;
                 DELETE FROM issue_dependencies; DELETE FROM issue_labels;
                 DELETE FROM issue_events; DELETE FROM issues;",
            )
            .map_err(failure)?;
        }

        // Pass 1: upsert issues without duplicate_of so self/forward refs succeed.
        for item in issues {
            let id = req_i64(item, "id", 1)?;
            let title = req_str(item, "title")?;
            let state = req_str(item, "state")?;
            let priority = req_str(item, "priority")?;
            let assignee = item["assignee"].as_str();
            let revision = req_i64(item, "revision", 0)?;
            let updated_ms = req_i64(item, "updated_ms", 0)?;
            j.db.execute(
                "INSERT INTO issues(id,title,state,priority,assignee,revision,duplicate_of,updated_ms)
                 VALUES(?1,?2,?3,?4,?5,?6,NULL,?7)
                 ON CONFLICT(id) DO UPDATE SET
                   title=excluded.title,state=excluded.state,priority=excluded.priority,
                   assignee=excluded.assignee,revision=excluded.revision,
                   duplicate_of=NULL,updated_ms=excluded.updated_ms",
                params![id, title, state, priority, assignee, revision, updated_ms],
            )
            .map_err(failure)?;
        }

        // Pass 2: duplicate links, Todo ticket rows, labels, dependencies, attachments.
        for item in issues {
            let id = req_i64(item, "id", 1)?;
            if let Some(dup) = item["duplicate_of"].as_i64() {
                j.db.execute("UPDATE issues SET duplicate_of=?1 WHERE id=?2", params![dup, id])
                    .map_err(failure)?;
            }
            let desc = item["description"].as_str();
            if item["ticket"].as_bool().unwrap_or(false) || desc.is_some() {
                j.db.execute(
                    "INSERT INTO todo_tickets(issue,description) VALUES(?1,?2)
                     ON CONFLICT(issue) DO UPDATE SET description=excluded.description",
                    params![id, desc],
                )
                .map_err(failure)?;
            } else {
                j.db.execute("DELETE FROM todo_tickets WHERE issue=?1", [id])
                    .map_err(failure)?;
            }
            j.db.execute("DELETE FROM issue_labels WHERE issue=?1", [id])
                .map_err(failure)?;
            if let Some(labels) = item["labels"].as_array() {
                for l in labels {
                    if let Some(s) = l.as_str().filter(|s| !s.is_empty()) {
                        j.db.execute(
                            "INSERT OR IGNORE INTO issue_labels(issue,label) VALUES(?1,?2)",
                            params![id, s],
                        )
                        .map_err(failure)?;
                    }
                }
            }
            j.db.execute("DELETE FROM issue_dependencies WHERE issue=?1", [id])
                .map_err(failure)?;
            if let Some(deps) = item["blocked_by"].as_array() {
                for d in deps {
                    if let Some(req_id) = d.as_i64().filter(|&v| v >= 1) {
                        j.db.execute(
                            "INSERT OR IGNORE INTO issue_dependencies(issue,requires) VALUES(?1,?2)",
                            params![id, req_id],
                        )
                        .map_err(failure)?;
                    }
                }
            }
            j.db.execute("DELETE FROM todo_attachments WHERE issue=?1", [id])
                .map_err(failure)?;
            if let Some(atts) = item["attachments"].as_array() {
                for a in atts {
                    let url = req_str(a, "url")?;
                    let title = a["title"].as_str();
                    j.db.execute(
                        "INSERT OR REPLACE INTO todo_attachments(issue,url,title) VALUES(?1,?2,?3)",
                        params![id, url, title],
                    )
                    .map_err(failure)?;
                }
            }
        }

        for pair in relations {
            let arr = pair
                .as_array()
                .filter(|a| a.len() == 2)
                .ok_or_else(|| invalid("Invalid relation entry in ticket snapshot."))?;
            let lhs = arr[0]
                .as_i64()
                .filter(|&v| v >= 1)
                .ok_or_else(|| invalid("Invalid relation issue ID."))?;
            let rhs = arr[1]
                .as_i64()
                .filter(|&v| v >= 1)
                .ok_or_else(|| invalid("Invalid relation issue ID."))?;
            j.db.execute(
                "INSERT OR IGNORE INTO todo_relations(lhs,rhs) VALUES(?1,?2)",
                params![lhs, rhs],
            )
            .map_err(failure)?;
        }

        for ev in events {
            let seq = req_i64(ev, "seq", 1)?;
            let issue = req_i64(ev, "issue", 1)?;
            let time_ms = req_i64(ev, "time_ms", 0)?;
            let actor = req_str(ev, "actor")?;
            let action = req_str(ev, "action")?;
            let state = req_str(ev, "state")?;
            let revision = req_i64(ev, "revision", 0)?;
            let note = ev["note"].as_str();
            let related = ev["related"].as_i64();
            let orig_sid = ev["origin_store_id"].as_str();
            let orig_seq = ev["origin_seq"].as_i64();
            j.db.execute(
                "INSERT INTO issue_events(seq,issue,time_ms,actor,task,action,state,revision,note,related,origin_store_id,origin_seq)
                 VALUES(?1,?2,?3,?4,NULL,?5,?6,?7,?8,?9,?10,?11)
                 ON CONFLICT(seq) DO UPDATE SET
                   issue=excluded.issue,time_ms=excluded.time_ms,actor=excluded.actor,
                   action=excluded.action,state=excluded.state,revision=excluded.revision,
                   note=excluded.note,related=excluded.related,
                   origin_store_id=COALESCE(excluded.origin_store_id,issue_events.origin_store_id),
                   origin_seq=COALESCE(excluded.origin_seq,issue_events.origin_seq)",
                params![seq, issue, time_ms, actor, action, state, revision, note, related, orig_sid, orig_seq],
            )
            .map_err(failure)?;
        }

        for c in comments {
            let id = req_i64(c, "id", 1)?;
            let issue = req_i64(c, "issue", 1)?;
            let body = c["body"]
                .as_str()
                .ok_or_else(|| invalid("Invalid comment body in ticket snapshot."))?;
            let resolved = i64::from(c["resolved"].as_bool().unwrap_or(false));
            let workpad = i64::from(c["workpad"].as_bool().unwrap_or(false));
            let updated_ms = req_i64(c, "updated_ms", 0)?;
            j.db.execute(
                "INSERT INTO todo_comments(id,issue,body,resolved,workpad,updated_ms)
                 VALUES(?1,?2,?3,?4,?5,?6)
                 ON CONFLICT(id) DO UPDATE SET
                   issue=excluded.issue,body=excluded.body,resolved=excluded.resolved,
                   workpad=excluded.workpad,updated_ms=excluded.updated_ms",
                params![id, issue, body, resolved, workpad, updated_ms],
            )
            .map_err(failure)?;
        }

        let fk_broken: bool = j
            .db
            .query_row("SELECT EXISTS(SELECT 1 FROM pragma_foreign_key_check)", [], |r| r.get(0))
            .map_err(failure)?;
        if fk_broken {
            return Err(invalid("Imported ticket references are inconsistent."));
        }
        Ok(())
    })?;

    Ok(json!({
        "mode": "imported",
        "file": rel,
        "issues": issues.len(),
        "events": events.len(),
        "comments": comments.len(),
    }))
}
