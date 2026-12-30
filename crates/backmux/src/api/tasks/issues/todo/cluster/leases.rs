//! Offline `CheckoutLease`, `todo_outbox`, `DRAFT-<id>` queuing, `PendingCheckin`
//! state capping, and `lease_gen` stale-write fencing (`BM-51`).
use super::super::{failure, invalid, now, open, replicate, Journal, Reply, Result, Runner};
use super::master_rpc::ensure_master_write_authority;
use super::schema::{load_or_init_meta, refresh_hash_chain};
use super::transport::call_peer_todo;
use crate::project::Project;
use rand::RngCore;
use rusqlite::{params, OptionalExtension};
use serde_json::{json, Value};
use std::path::Path;

fn new_hex_id(bytes: usize) -> String {
    let mut buf = vec![0u8; bytes];
    rand::rngs::OsRng.fill_bytes(&mut buf);
    buf.iter().map(|b| format!("{b:02x}")).collect()
}

pub(super) fn list_leases(j: &Journal) -> Result<Vec<Value>> {
    let mut q = j
        .db
        .prepare(
            "SELECT issue,holder_node_id,holder_alias,epoch,lease_gen,checked_out_ms,updated_ms
             FROM todo_checkout_leases ORDER BY issue ASC",
        )
        .map_err(failure)?;
    let rows = q
        .query_map([], |r| {
            Ok(json!({
                "issue": r.get::<_, i64>(0)?,
                "holder_node_id": r.get::<_, String>(1)?,
                "holder_alias": r.get::<_, String>(2)?,
                "epoch": r.get::<_, i64>(3)?,
                "lease_gen": r.get::<_, i64>(4)?,
                "checked_out_ms": r.get::<_, i64>(5)?,
                "updated_ms": r.get::<_, i64>(6)?,
            }))
        })
        .map_err(failure)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(failure)?;
    Ok(rows)
}

pub(super) fn apply_lease_snapshot(j: &Journal, leases: &Value) -> Result<()> {
    let Some(arr) = leases.as_array() else { return Ok(()) };
    for l in arr {
        let Some(issue) = l["issue"].as_i64() else { continue };
        let holder_node = l["holder_node_id"].as_str().unwrap_or("");
        let holder_alias = l["holder_alias"].as_str().unwrap_or("");
        let epoch = l["epoch"].as_i64().unwrap_or(1);
        let lease_gen = l["lease_gen"].as_i64().unwrap_or(1);
        let co_ms = l["checked_out_ms"].as_i64().unwrap_or_else(now);
        let upd_ms = l["updated_ms"].as_i64().unwrap_or(co_ms);
        j.db.execute(
            "INSERT INTO todo_checkout_leases(issue,holder_node_id,holder_alias,epoch,lease_gen,checked_out_ms,updated_ms)
             VALUES(?1,?2,?3,?4,?5,?6,?7)
             ON CONFLICT(issue) DO UPDATE SET
               holder_node_id=excluded.holder_node_id,
               holder_alias=excluded.holder_alias,
               epoch=excluded.epoch,
               lease_gen=MAX(todo_checkout_leases.lease_gen,excluded.lease_gen),
               updated_ms=excluded.updated_ms",
            params![issue, holder_node, holder_alias, epoch, lease_gen, co_ms, upd_ms],
        )
        .map_err(failure)?;
    }
    Ok(())
}

pub(super) fn read_lease(j: &Journal, issue: i64) -> Result<Option<(String, String, i64, i64)>> {
    j.db.query_row(
        "SELECT holder_node_id,holder_alias,epoch,lease_gen FROM todo_checkout_leases WHERE issue=?1",
        [issue],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
    )
    .optional()
    .map_err(failure)
}

fn cap_offline_state(args: &mut Value) -> Option<String> {
    if args["action"] != "state" {
        return None;
    }
    let req = args["state"].as_str()?;
    let restricted = matches!(
        req.trim().to_ascii_lowercase().as_str(),
        "merging" | "done" | "closed" | "cancelled" | "canceled" | "duplicate"
    );
    if restricted {
        let orig = req.to_string();
        args["state"] = json!("PendingCheckin");
        return Some(orig);
    }
    None
}

#[allow(clippy::too_many_arguments)]
pub(super) fn apply_master_mutation_local(
    path: &Path,
    store_dir: &Path,
    project: Option<&Project>,
    create: bool,
    args: &Value,
    actor: &Value,
    human: bool,
    event_id: &str,
    checkout_holder: Option<(&str, &str)>,
) -> Result<(Value, Value, Value)> {
    let meta = ensure_master_write_authority(store_dir, path, project)?;
    let j = open(path, true)?;
    // Idempotency by event_id: return existing issue summary if already applied.
    if let Some((seq, issue_id)) = j
        .db
        .query_row(
            "SELECT seq,issue FROM issue_events WHERE event_id=?1",
            [event_id],
            |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)),
        )
        .optional()
        .map_err(failure)?
    {
        let receipt = json!({
            "issue": j.summary(issue_id)?,
            "event": seq,
            "comment_id": Value::Null,
            "deduplicated": true,
        });
        let delta = replicate::pull_delta(&j, (seq - 1).max(0), 50, None)?;
        let leases = json!(list_leases(&j)?);
        return Ok((receipt, delta, leases));
    }
    let prev_seq: i64 = j
        .db
        .query_row("SELECT COALESCE(MAX(seq),0) FROM issue_events", [], |r| r.get(0))
        .map_err(failure)?;
    let receipt = j.transaction(|| {
        let res = j.write_ticket(create, args, actor, human)?;
        if let Some(ev) = res["event"].as_i64() {
            j.db.execute(
                "UPDATE issue_events SET event_id=?1 WHERE seq=?2",
                params![event_id, ev],
            )
            .map_err(failure)?;
        }
        if let (Some((nid, alias)), Some(issue_id)) = (checkout_holder, res["issue"]["id"].as_i64())
        {
            if args["state"] == "In Progress" {
                let ts = now();
                let next_gen = read_lease(&j, issue_id)?.map_or(1, |(_, _, _, g)| g);
                j.db.execute(
                    "INSERT INTO todo_checkout_leases(issue,holder_node_id,holder_alias,epoch,lease_gen,checked_out_ms,updated_ms)
                     VALUES(?1,?2,?3,?4,?5,?6,?6)
                     ON CONFLICT(issue) DO UPDATE SET
                       holder_node_id=excluded.holder_node_id,
                       holder_alias=excluded.holder_alias,
                       epoch=excluded.epoch,
                       updated_ms=excluded.updated_ms",
                    params![issue_id, nid, alias, meta.epoch, next_gen, ts],
                )
                .map_err(failure)?;
            }
        }
        Ok(res)
    })?;
    let _ = refresh_hash_chain(&j)?;
    let delta = replicate::pull_delta(&j, prev_seq, 50, None)?;
    let leases = json!(list_leases(&j)?);
    Ok((receipt, delta, leases))
}

/// Route `todo.create` / `todo.update` through Master authority or offline `todo_outbox`.
pub(in crate::api::tasks::issues::todo) fn route_todo_mutation(
    store_dir: &Path,
    path: &Path,
    project: Option<&Project>,
    create: bool,
    args: &Value,
    actor: &Value,
    human: bool,
) -> Result<Value> {
    let event_id = args["_event_id"]
        .as_str()
        .map(str::to_string)
        .unwrap_or_else(|| format!("ev-{}", new_hex_id(16)));
    let mut clean_args = args.clone();
    if let Some(m) = clean_args.as_object_mut() {
        m.remove("_event_id");
    }
    let meta = {
        let j = open(path, true)?;
        load_or_init_meta(&j, store_dir, project)?
    };
    if meta.is_master() {
        let (receipt, _delta, _leases) = apply_master_mutation_local(
            path,
            store_dir,
            project,
            create,
            &clean_args,
            actor,
            human,
            &event_id,
            Some((&meta.local_node_id, &meta.local_alias)),
        )?;
        return Ok(receipt);
    }
    // Replica path: try forwarding online to current Master first.
    let fwd = call_peer_todo(
        store_dir,
        &meta.master_node_id,
        None,
        "todo.cluster_rpc",
        json!({
            "op": "forward_mutation",
            "payload": {
                "create": create,
                "args": clean_args,
                "actor": actor,
                "human": human,
                "event_id": event_id,
                "origin_node_id": meta.local_node_id,
                "origin_alias": meta.local_alias,
            }
        }),
    );
    if let Ok(val) = fwd {
        let j = open(path, true)?;
        replicate::auth::authorize_pull(store_dir, &meta.master_node_id, &val["delta"])?;
        let _ = replicate::apply_delta(&j, &val["delta"])?;
        apply_lease_snapshot(&j, &val["leases"])?;
        let _ = refresh_hash_chain(&j)?;
        return Ok(val["receipt"].clone());
    }
    // Offline fallback: DRAFT-* for create, leased PendingCheckin-capped update for owned tickets.
    let j = open(path, true)?;
    if create {
        let draft_key = format!("DRAFT-{}", new_hex_id(4));
        let payload = json!({
            "create": true,
            "args": clean_args,
            "actor": actor,
            "human": human,
        });
        j.db.execute(
            "INSERT INTO todo_outbox(event_id,kind,draft_key,issue,lease_gen,payload_json,created_ms)
             VALUES(?1,'create',?2,NULL,NULL,?3,?4)",
            params![event_id, draft_key, payload.to_string(), now()],
        )
        .map_err(failure)?;
        return Ok(json!({
            "draft": true,
            "queued": true,
            "identifier": draft_key,
            "event_id": event_id,
            "title": clean_args["title"],
        }));
    }
    let issue_id = clean_args["id"]
        .as_i64()
        .ok_or_else(|| invalid("Supply issue id."))?;
    let Some((holder, _, _, lease_gen)) = read_lease(&j, issue_id)? else {
        return Err(Reply::fail(
            "master_unreachable",
            "Master is unreachable and this ticket is not checked out to this node.",
            "todo",
        ));
    };
    if holder != meta.local_node_id {
        return Err(Reply::fail(
            "master_unreachable",
            "Master is unreachable and this ticket is checked out to another node.",
            "todo",
        ));
    }
    let capped_from = cap_offline_state(&mut clean_args);
    let receipt = j.transaction(|| j.write_ticket(false, &clean_args, actor, human))?;
    let payload = json!({
        "create": false,
        "args": clean_args,
        "actor": actor,
        "human": human,
        "capped_from_state": capped_from,
    });
    j.db.execute(
        "INSERT INTO todo_outbox(event_id,kind,draft_key,issue,lease_gen,payload_json,created_ms)
         VALUES(?1,'update',NULL,?2,?3,?4,?5)",
        params![event_id, issue_id, lease_gen, payload.to_string(), now()],
    )
    .map_err(failure)?;
    let mut out = receipt;
    out["queued"] = json!(true);
    out["event_id"] = json!(event_id);
    if let Some(orig) = capped_from {
        out["capped_from_state"] = json!(orig);
        out["state"] = json!("PendingCheckin");
    }
    Ok(out)
}

pub(in crate::api::tasks::issues::todo) fn checkout_dispatch(
    r: &Runner<'_>,
    path: &Path,
    project: &Project,
    x: &Value,
) -> Result<Value> {
    let issue = x["id"]
        .as_i64()
        .ok_or_else(|| invalid("Supply issue id."))?;
    let force = x["force"].as_bool().unwrap_or(false);
    let store = &r.config.store_dir;
    let meta = {
        let j = open(path, true)?;
        load_or_init_meta(&j, store, Some(project))?
    };
    if meta.is_master() {
        let lease = grant_checkout_local(
            store,
            path,
            Some(project),
            issue,
            &meta.local_node_id,
            &meta.local_alias,
            force,
        )?;
        return Ok(lease);
    }
    let val = call_peer_todo(
        store,
        &meta.master_node_id,
        None,
        "todo.cluster_rpc",
        json!({
            "op": "checkout",
            "payload": {
                "issue": issue,
                "holder_node_id": meta.local_node_id,
                "holder_alias": meta.local_alias,
                "force": force,
            }
        }),
    )
    .map_err(|e| invalid(&e))?;
    let j = open(path, true)?;
    apply_lease_snapshot(&j, &json!([val.clone()]))?;
    Ok(val)
}

pub(in crate::api::tasks::issues::todo) fn unlock_dispatch(
    r: &Runner<'_>,
    path: &Path,
    project: &Project,
    x: &Value,
) -> Result<Value> {
    let issue = x["id"]
        .as_i64()
        .ok_or_else(|| invalid("Supply issue id."))?;
    let force = x["force"].as_bool().unwrap_or(false);
    let store = &r.config.store_dir;
    let meta = {
        let j = open(path, true)?;
        load_or_init_meta(&j, store, Some(project))?
    };
    if meta.is_master() {
        return unlock_local(store, path, Some(project), issue, &meta.local_node_id, force);
    }
    let val = call_peer_todo(
        store,
        &meta.master_node_id,
        None,
        "todo.cluster_rpc",
        json!({
            "op": "unlock",
            "payload": {
                "issue": issue,
                "caller_node_id": meta.local_node_id,
                "force": force,
            }
        }),
    )
    .map_err(|e| invalid(&e))?;
    let j = open(path, true)?;
    apply_lease_snapshot(&j, &json!([val.clone()]))?;
    Ok(val)
}

pub(super) fn grant_checkout_local(
    store_dir: &Path,
    path: &Path,
    project: Option<&Project>,
    issue: i64,
    holder_node: &str,
    holder_alias: &str,
    force: bool,
) -> Result<Value> {
    let meta = ensure_master_write_authority(store_dir, path, project)?;
    let j = open(path, true)?;
    let _ = j.summary(issue)?;
    let cur = read_lease(&j, issue)?;
    let next_gen = match cur {
        Some((ref h, ref a, _, g)) if h == holder_node || h.is_empty() => {
            if h.is_empty() { g } else { let _ = a; g }
        }
        Some((_, ref a, _, _)) if !force => {
            return Err(invalid(&format!(
                "BM-{issue} is already checked out to '{a}' (use --force to reassign)."
            )));
        }
        Some((_, _, _, g)) => g + 1,
        None => 1,
    };
    let ts = now();
    j.db.execute(
        "INSERT INTO todo_checkout_leases(issue,holder_node_id,holder_alias,epoch,lease_gen,checked_out_ms,updated_ms)
         VALUES(?1,?2,?3,?4,?5,?6,?6)
         ON CONFLICT(issue) DO UPDATE SET
           holder_node_id=excluded.holder_node_id,
           holder_alias=excluded.holder_alias,
           epoch=excluded.epoch,
           lease_gen=excluded.lease_gen,
           updated_ms=excluded.updated_ms",
        params![issue, holder_node, holder_alias, meta.epoch, next_gen, ts],
    )
    .map_err(failure)?;
    Ok(json!({
        "issue": issue,
        "holder_node_id": holder_node,
        "holder_alias": holder_alias,
        "epoch": meta.epoch,
        "lease_gen": next_gen,
        "checked_out_ms": ts,
        "updated_ms": ts,
    }))
}

pub(super) fn unlock_local(
    store_dir: &Path,
    path: &Path,
    project: Option<&Project>,
    issue: i64,
    caller_node: &str,
    force: bool,
) -> Result<Value> {
    let meta = ensure_master_write_authority(store_dir, path, project)?;
    let j = open(path, true)?;
    let cur = read_lease(&j, issue)?
        .ok_or_else(|| invalid(&format!("BM-{issue} has no active checkout lease.")))?;
    if !force && cur.0 != caller_node && !cur.0.is_empty() {
        return Err(invalid(&format!(
            "BM-{issue} is held by '{}' (use --force to unlock).",
            cur.1
        )));
    }
    let next_gen = cur.3 + 1;
    let ts = now();
    j.db.execute(
        "UPDATE todo_checkout_leases SET holder_node_id='',holder_alias='',epoch=?2,lease_gen=?3,updated_ms=?4 WHERE issue=?1",
        params![issue, meta.epoch, next_gen, ts],
    )
    .map_err(failure)?;
    Ok(json!({
        "issue": issue,
        "holder_node_id": "",
        "holder_alias": "",
        "epoch": meta.epoch,
        "lease_gen": next_gen,
        "updated_ms": ts,
    }))
}
