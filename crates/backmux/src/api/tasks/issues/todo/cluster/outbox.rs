//! Outbox replay reconciliation and incoming lease/mutation cluster RPCs.
use super::super::{failure, invalid, now, open, replicate, Result, Runner};
use super::leases::{
    apply_lease_snapshot, apply_master_mutation_local, grant_checkout_local, list_leases,
    read_lease, unlock_local,
};
use super::master_rpc::ensure_master_write_authority;
use super::schema::{load_or_init_meta, refresh_hash_chain};
use super::transport::call_peer_todo;
use crate::project::Project;
use rusqlite::params;
use serde_json::{json, Value};
use std::path::Path;

/// Replay queued `todo_outbox` items to the active Master on reconnect.
pub(in crate::api::tasks::issues::todo) fn reconcile_outbox_with_master(
    store_dir: &Path,
    path: &Path,
    project: Option<&Project>,
) -> Result<Value> {
    let (meta, rows) = {
        let j = open(path, true)?;
        let meta = load_or_init_meta(&j, store_dir, project)?;
        let mut q = j
            .db
            .prepare(
                "SELECT seq,event_id,kind,draft_key,issue,lease_gen,payload_json
                 FROM todo_outbox ORDER BY seq ASC",
            )
            .map_err(failure)?;
        let rows = q
            .query_map([], |r| {
                let payload: Value =
                    serde_json::from_str(&r.get::<_, String>(6)?).unwrap_or(Value::Null);
                Ok(json!({
                    "seq": r.get::<_, i64>(0)?,
                    "event_id": r.get::<_, String>(1)?,
                    "kind": r.get::<_, String>(2)?,
                    "draft_key": r.get::<_, Option<String>>(3)?,
                    "issue": r.get::<_, Option<i64>>(4)?,
                    "lease_gen": r.get::<_, Option<i64>>(5)?,
                    "payload": payload,
                }))
            })
            .map_err(failure)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(failure)?;
        (meta, rows)
    };
    if rows.is_empty() || meta.is_master() {
        return Ok(json!({ "reconciled": 0, "fenced": 0, "remaining": rows.len() }));
    }
    let val = call_peer_todo(
        store_dir,
        &meta.master_node_id,
        None,
        "todo.cluster_rpc",
        json!({
            "op": "reconcile_outbox",
            "payload": {
                "origin_node_id": meta.local_node_id,
                "origin_alias": meta.local_alias,
                "items": rows,
            }
        }),
    )
    .map_err(|e| invalid(&e))?;
    let j = open(path, true)?;
    replicate::auth::authorize_pull(store_dir, &meta.master_node_id, &val["delta"])?;
    let _ = replicate::apply_delta(&j, &val["delta"])?;
    apply_lease_snapshot(&j, &val["leases"])?;
    if let Some(fenced) = val["fenced_items"].as_array() {
        for f in fenced {
            let _ = j.db.execute(
                "INSERT OR IGNORE INTO todo_fenced_runs(event_id,issue,holder_node_id,stale_lease_gen,current_lease_gen,payload_json,reason,fenced_ms)
                 VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",
                params![
                    f["event_id"].as_str().unwrap_or(""),
                    f["issue"].as_i64().unwrap_or(0),
                    meta.local_node_id,
                    f["stale_lease_gen"].as_i64().unwrap_or(0),
                    f["current_lease_gen"].as_i64().unwrap_or(0),
                    f["payload"].to_string(),
                    f["reason"].as_str().unwrap_or("stale_lease_gen"),
                    now(),
                ],
            );
        }
    }
    if let Some(acked) = val["acked_event_ids"].as_array() {
        for id in acked {
            if let Some(ev) = id.as_str() {
                let _ = j.db.execute("DELETE FROM todo_outbox WHERE event_id=?1", [ev]);
            }
        }
    }
    let _ = refresh_hash_chain(&j)?;
    Ok(json!({
        "reconciled": val["reconciled"],
        "fenced": val["fenced"],
        "acked": val["acked_event_ids"].as_array().map_or(0, Vec::len),
    }))
}

pub(super) fn handle_lease_rpc(
    r: &Runner<'_>,
    path: &Path,
    project: &Project,
    op: &str,
    payload: &Value,
) -> Result<Value> {
    let store = &r.config.store_dir;
    match op {
        "checkout" => grant_checkout_local(
            store,
            path,
            Some(project),
            payload["issue"].as_i64().unwrap_or(0),
            payload["holder_node_id"].as_str().unwrap_or(""),
            payload["holder_alias"].as_str().unwrap_or(""),
            payload["force"].as_bool().unwrap_or(false),
        ),
        "unlock" => unlock_local(
            store,
            path,
            Some(project),
            payload["issue"].as_i64().unwrap_or(0),
            payload["caller_node_id"].as_str().unwrap_or(""),
            payload["force"].as_bool().unwrap_or(false),
        ),
        "forward_mutation" => {
            let create = payload["create"].as_bool().unwrap_or(false);
            let event_id = payload["event_id"].as_str().unwrap_or("");
            let origin_nid = payload["origin_node_id"].as_str().unwrap_or("");
            let origin_alias = payload["origin_alias"].as_str().unwrap_or("");
            let (receipt, delta, leases) = apply_master_mutation_local(
                path,
                store,
                Some(project),
                create,
                &payload["args"],
                &payload["actor"],
                payload["human"].as_bool().unwrap_or(false),
                event_id,
                Some((origin_nid, origin_alias)),
            )?;
            Ok(json!({ "receipt": receipt, "delta": delta, "leases": leases }))
        }
        "reconcile_outbox" => {
            let _meta = ensure_master_write_authority(store, path, Some(project))?;
            let origin_nid = payload["origin_node_id"].as_str().unwrap_or("");
            let origin_alias = payload["origin_alias"].as_str().unwrap_or("");
            let items = payload["items"].as_array().cloned().unwrap_or_default();
            let prev_seq: i64 = open(path, true)?
                .db
                .query_row("SELECT COALESCE(MAX(seq),0) FROM issue_events", [], |r| r.get(0))
                .map_err(failure)?;
            let mut reconciled = 0u64;
            let mut fenced_items = Vec::new();
            let mut acked = Vec::new();
            for item in items {
                let ev_id = item["event_id"].as_str().unwrap_or("").to_string();
                let kind = item["kind"].as_str().unwrap_or("update");
                let p = &item["payload"];
                if kind == "create" {
                    let _ = apply_master_mutation_local(
                        path,
                        store,
                        Some(project),
                        true,
                        &p["args"],
                        &p["actor"],
                        p["human"].as_bool().unwrap_or(false),
                        &ev_id,
                        Some((origin_nid, origin_alias)),
                    )?;
                    reconciled += 1;
                    acked.push(ev_id);
                    continue;
                }
                let issue = item["issue"].as_i64().unwrap_or(0);
                let stale_gen = item["lease_gen"].as_i64().unwrap_or(0);
                let cur_lease = read_lease(&open(path, true)?, issue)?;
                let valid = matches!(
                    cur_lease,
                    Some((ref h, _, _, g)) if h == origin_nid && g == stale_gen
                );
                if valid {
                    let _ = apply_master_mutation_local(
                        path,
                        store,
                        Some(project),
                        false,
                        &p["args"],
                        &p["actor"],
                        p["human"].as_bool().unwrap_or(false),
                        &ev_id,
                        Some((origin_nid, origin_alias)),
                    )?;
                    reconciled += 1;
                    acked.push(ev_id);
                } else {
                    let cur_gen = cur_lease.map_or(0, |(_, _, _, g)| g);
                    let reason = format!(
                        "stale_lease_gen: offline gen {stale_gen} does not match current gen {cur_gen}"
                    );
                    let j = open(path, true)?;
                    j.db.execute(
                        "INSERT OR IGNORE INTO todo_fenced_runs(event_id,issue,holder_node_id,stale_lease_gen,current_lease_gen,payload_json,reason,fenced_ms)
                         VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",
                        params![ev_id, issue, origin_nid, stale_gen, cur_gen, p.to_string(), reason, now()],
                    )
                    .map_err(failure)?;
                    let note = format!(
                        "[Fenced stale offline update from {origin_alias} (lease_gen {stale_gen} != {cur_gen})]"
                    );
                    let _ = j.write_ticket(
                        false,
                        &json!({"id": issue, "action": "comment", "note": note}),
                        &json!({"id": format!("fence:{origin_alias}")}),
                        false,
                    );
                    fenced_items.push(json!({
                        "event_id": ev_id,
                        "issue": issue,
                        "stale_lease_gen": stale_gen,
                        "current_lease_gen": cur_gen,
                        "reason": reason,
                        "payload": p,
                    }));
                    acked.push(ev_id);
                }
            }
            let j = open(path, true)?;
            let _ = refresh_hash_chain(&j)?;
            let delta = replicate::pull_delta(&j, prev_seq, replicate::MAX_LIMIT, None)?;
            let leases = json!(list_leases(&j)?);
            Ok(json!({
                "reconciled": reconciled,
                "fenced": fenced_items.len(),
                "fenced_items": fenced_items,
                "acked_event_ids": acked,
                "delta": delta,
                "leases": leases,
            }))
        }
        _ => Err(invalid("Unknown lease RPC op.")),
    }
}
