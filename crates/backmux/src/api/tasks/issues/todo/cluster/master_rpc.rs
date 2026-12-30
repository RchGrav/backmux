//! Incoming `todo.cluster_rpc` handlers for master transfer, quorum voting,
//! witness lease renewal, voter sync, epoch announcements, and recovery export.
use super::super::{failure, invalid, now, open, replicate, Result, Runner};
use super::certs::{
    cosign_transfer_new, sign_vote, verify_quorum_cert, verify_transfer_cert, QuorumCertificate,
    TransferCertificate, VotePromise, VoterEntry, WITNESS_LEASE_MS,
};
use super::leases::{apply_lease_snapshot, list_leases};
use super::schema::{export_chain, load_or_init_meta, save_meta};
use crate::peer_mesh::identity::NodeIdentity;
use crate::project::Project;
use rusqlite::{params, OptionalExtension};
use serde_json::{json, Value};
use std::path::Path;

/// Store one certified epoch transition in `todo_epoch_certs`.
#[allow(clippy::too_many_arguments)]
pub(super) fn store_epoch_cert(
    j: &super::super::Journal,
    epoch: i64,
    kind: &str,
    master_node_id: &str,
    prev_master_node_id: Option<&str>,
    final_seq: i64,
    head_hash: &str,
    cert_json: &str,
) -> Result<()> {
    j.db.execute(
        "INSERT OR REPLACE INTO todo_epoch_certs(
           epoch,kind,master_node_id,prev_master_node_id,final_seq,head_hash,cert_json,created_ms
         ) VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",
        params![epoch, kind, master_node_id, prev_master_node_id, final_seq, head_hash, cert_json, now()],
    )
    .map_err(failure)?;
    Ok(())
}

/// Verify this node still holds valid master write authority (including `WitnessLease`
/// when `|V| >= 3` so an isolated old master cannot accept writes after partition).
pub(super) fn ensure_master_write_authority(
    store_dir: &Path,
    path: &Path,
    project: Option<&Project>,
) -> Result<super::schema::ClusterMeta> {
    let mut meta = {
        let j = open(path, true)?;
        load_or_init_meta(&j, store_dir, project)?
    };
    if !meta.is_master() {
        return Err(invalid(&format!(
            "Node '{}' is not the active todo master (master is '{}' at epoch {}).",
            meta.local_alias, meta.master_alias, meta.epoch
        )));
    }
    if meta.voters.len() < 3 || now() <= meta.witness_lease_until_ms {
        return Ok(meta);
    }
    let mut acks = 0usize;
    let mut higher_epoch: Option<(i64, String, String)> = None;
    for voter in meta.voters.iter().filter(|v| v.node_id != meta.local_node_id) {
        let res = super::transport::call_peer_todo(
            store_dir,
            &voter.node_id,
            None,
            "todo.cluster_rpc",
            json!({
                "op": "witness_renew",
                "payload": {
                    "cluster_scope": meta.cluster_scope,
                    "epoch": meta.epoch,
                    "master_node_id": meta.local_node_id,
                }
            }),
        );
        if let Ok(val) = res {
            let peer_epoch = val["epoch"].as_i64().unwrap_or(0);
            if peer_epoch > meta.epoch {
                let pm = val["master_node_id"].as_str().unwrap_or("").to_string();
                let pa = val["master_alias"].as_str().unwrap_or("").to_string();
                higher_epoch = Some((peer_epoch, pm, pa));
                break;
            }
            if val["ok"] == true {
                acks += 1;
            }
        }
    }
    if let Some((ep, pm, pa)) = higher_epoch {
        let j = open(path, true)?;
        meta.epoch = ep;
        meta.demoted_at_epoch = ep;
        if !pm.is_empty() {
            meta.master_node_id = pm;
            meta.master_alias = pa.clone();
        }
        save_meta(&j, &meta)?;
        return Err(invalid(&format!(
            "master_fenced: stepped down to epoch {ep} (new master '{pa}')."
        )));
    }
    if acks == 0 {
        return Err(invalid(
            "master_fenced: witness lease expired while isolated from quorum.",
        ));
    }
    meta.witness_lease_until_ms = now() + WITNESS_LEASE_MS;
    let j = open(path, true)?;
    save_meta(&j, &meta)?;
    Ok(meta)
}

/// Handle incoming peer `todo.cluster_rpc` calls.
pub(in crate::api::tasks::issues::todo) fn cluster_rpc_dispatch(
    r: &Runner<'_>,
    path: &Path,
    project: &Project,
    x: &Value,
) -> Result<Value> {
    r.require_replication_authority("todo.cluster_rpc")?;
    let op = x["op"].as_str().unwrap_or("");
    let payload = &x["payload"];
    if let Some(node) = &r.config.caller.authenticated_peer {
        if matches!(op, "forward_mutation" | "reconcile_outbox") {
            if payload["origin_node_id"].as_str() != Some(node) {
                return Err(crate::api::Reply::fail("forbidden", "Forwarded origin must match the authenticated peer.", "todo.cluster_rpc"));
            }
            let requests: Vec<&Value> = if op == "reconcile_outbox" {
                payload["items"].as_array().map(|items| items.iter().map(|i| &i["payload"]).collect()).unwrap_or_default()
            } else { vec![payload] };
            if !r.config.caller.operator && requests.iter().any(|p| p["human"] == true) {
                return Err(crate::api::Reply::fail("forbidden", "Peer member cannot assert operator authority.", "todo.cluster_rpc"));
            }
        }
    }
    let store = &r.config.store_dir;
    match op {
        "witness_renew" => {
            let req_epoch = payload["epoch"].as_i64().unwrap_or(0);
            let j = open(path, true)?;
            let meta = load_or_init_meta(&j, store, Some(project))?;
            Ok(json!({
                "ok": meta.epoch == req_epoch,
                "epoch": meta.epoch,
                "master_node_id": meta.master_node_id,
                "master_alias": meta.master_alias,
            }))
        }
        "sync_voters" => {
            let j = open(path, true)?;
            let mut meta = load_or_init_meta(&j, store, Some(project))?;
            let voters: Vec<VoterEntry> = serde_json::from_value(payload["voters"].clone())
                .map_err(|_| invalid("Invalid voters list."))?;
            let ep = payload["epoch"].as_i64().unwrap_or(meta.epoch);
            if ep >= meta.epoch {
                meta.voters = voters;
                meta.epoch = ep;
                if let Some(m) = payload["master_node_id"].as_str() {
                    meta.master_node_id = m.to_string();
                }
                if let Some(a) = payload["master_alias"].as_str() {
                    meta.master_alias = a.to_string();
                }
                save_meta(&j, &meta)?;
            }
            Ok(json!({ "ok": true, "epoch": meta.epoch }))
        }
        "install_transfer" => {
            let mut cert: TransferCertificate = serde_json::from_value(payload["cert"].clone())
                .map_err(|_| invalid("Invalid TransferCertificate."))?;
            let voters: Vec<VoterEntry> = serde_json::from_value(payload["voters"].clone())
                .map_err(|_| invalid("Invalid voters list."))?;
            let id = NodeIdentity::load_or_create(store).map_err(|e| invalid(&e))?;
            cosign_transfer_new(&id, &mut cert, &voters).map_err(|e| invalid(&e))?;
            let cert_json = serde_json::to_value(&cert).map_err(|e| invalid(&e.to_string()))?;
            let j = open(path, true)?;
            let mut meta = load_or_init_meta(&j, store, Some(project))?;
            meta.voters = voters;
            meta.epoch = cert.to_epoch;
            meta.master_node_id = id.node_id.clone();
            meta.master_alias = id.alias.clone();
            meta.demoted_at_epoch = 0;
            meta.witness_lease_until_ms = now() + WITNESS_LEASE_MS;
            store_epoch_cert(
                &j,
                cert.to_epoch,
                "transfer",
                &id.node_id,
                Some(&cert.old_master_node_id),
                cert.final_seq,
                &cert.head_hash,
                &cert_json.to_string(),
            )?;
            save_meta(&j, &meta)?;
            if payload.get("leases").is_some() {
                apply_lease_snapshot(&j, &payload["leases"])?;
            }
            Ok(json!({ "ok": true, "cert": cert_json }))
        }
        "request_vote" => {
            let scope = payload["cluster_scope"].as_str().unwrap_or("");
            let epoch = payload["epoch"].as_i64().unwrap_or(0);
            let candidate = payload["candidate_node_id"].as_str().unwrap_or("");
            let cand_seq = payload["last_seq"].as_i64().unwrap_or(0);
            let j = open(path, true)?;
            let meta = load_or_init_meta(&j, store, Some(project))?;
            if epoch <= meta.epoch || cand_seq < meta.head_seq {
                return Ok(json!({
                    "granted": false,
                    "epoch": meta.epoch,
                    "head_seq": meta.head_seq,
                    "reason": "stale_candidate_or_epoch",
                }));
            }
            let existing: Option<(String, String, i64)> = j
                .db
                .query_row(
                    "SELECT candidate_node_id,sig_b64,voted_ms FROM todo_votes WHERE cluster_scope=?1 AND epoch=?2",
                    params![scope, epoch],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()
                .map_err(failure)?;
            let id = NodeIdentity::load_or_create(store).map_err(|e| invalid(&e))?;
            if let Some((prev, sig_b64, voted_ms)) = existing {
                if prev != candidate {
                    return Ok(json!({
                        "granted": false,
                        "epoch": meta.epoch,
                        "reason": format!("already_voted_for_{prev}"),
                    }));
                }
                let vote = VotePromise {
                    cluster_scope: scope.to_string(),
                    epoch,
                    candidate_node_id: prev,
                    voter_node_id: id.node_id,
                    last_seq: meta.head_seq,
                    head_hash: meta.head_hash,
                    voted_ms,
                    sig_b64,
                };
                return Ok(json!({ "granted": true, "vote": vote }));
            }
            let vote = sign_vote(&id, scope, epoch, candidate, meta.head_seq, &meta.head_hash, now())
                .map_err(|e| invalid(&e))?;
            j.db.execute(
                "INSERT INTO todo_votes(cluster_scope,epoch,candidate_node_id,voted_ms,sig_b64)
                 VALUES(?1,?2,?3,?4,?5)",
                params![scope, epoch, candidate, vote.voted_ms, vote.sig_b64],
            )
            .map_err(failure)?;
            Ok(json!({ "granted": true, "vote": vote }))
        }
        "announce_epoch" => {
            let epoch = payload["epoch"].as_i64().unwrap_or(0);
            let kind = payload["kind"].as_str().unwrap_or("quorum");
            let j = open(path, true)?;
            let mut meta = load_or_init_meta(&j, store, Some(project))?;
            if epoch < meta.epoch {
                return Ok(json!({ "ok": false, "epoch": meta.epoch }));
            }
            let voters: Vec<VoterEntry> = serde_json::from_value(payload["voters"].clone())
                .unwrap_or_else(|_| meta.voters.clone());
            if kind == "transfer" {
                let cert: TransferCertificate = serde_json::from_value(payload["cert"].clone())
                    .map_err(|_| invalid("Invalid TransferCertificate."))?;
                verify_transfer_cert(&cert, &voters).map_err(|e| invalid(&e))?;
            } else if kind == "quorum" {
                let qc: QuorumCertificate = serde_json::from_value(payload["cert"].clone())
                    .map_err(|_| invalid("Invalid QuorumCertificate."))?;
                verify_quorum_cert(&qc, &voters).map_err(|e| invalid(&e))?;
            }
            meta.epoch = epoch;
            meta.voters = voters;
            meta.master_node_id = payload["master_node_id"].as_str().unwrap_or("").to_string();
            meta.master_alias = payload["master_alias"].as_str().unwrap_or("").to_string();
            if meta.master_node_id != meta.local_node_id {
                meta.demoted_at_epoch = epoch;
            }
            store_epoch_cert(
                &j,
                epoch,
                kind,
                &meta.master_node_id,
                None,
                payload["final_seq"].as_i64().unwrap_or(meta.head_seq),
                payload["head_hash"].as_str().unwrap_or(&meta.head_hash),
                &payload["cert"].to_string(),
            )?;
            save_meta(&j, &meta)?;
            Ok(json!({ "ok": true, "epoch": epoch }))
        }
        "export_recovery" => {
            let j = open(path, true)?;
            let chain = export_chain(&j)?;
            let meta = load_or_init_meta(&j, store, Some(project))?;
            let delta = replicate::pull_delta(&j, 0, replicate::MAX_LIMIT, None)?;
            let leases = list_leases(&j)?;
            Ok(json!({ "meta": meta, "chain": chain, "delta": delta, "leases": leases }))
        }
        "forward_mutation" | "reconcile_outbox" | "checkout" | "unlock" => {
            super::outbox::handle_lease_rpc(r, path, project, op, payload)
        }
        _ => Err(invalid("Unknown todo.cluster_rpc op.")),
    }
}
