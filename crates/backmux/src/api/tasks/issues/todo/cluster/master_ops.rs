//! Selectable/migratable `backmux todo` master operations, quorum elections,
//! witness-lease fencing, and SHA-256 hash-chain recovery (`BM-51`).
use super::master_rpc::{ensure_master_write_authority, store_epoch_cert};
use super::super::{failure, invalid, now, open, replicate, Result, Runner};
use super::certs::{
    sign_transfer_old, sign_vote, verify_quorum_cert, verify_transfer_cert, QuorumCertificate,
    TransferCertificate, VotePromise, VoterEntry, WITNESS_LEASE_MS,
};
use super::leases::{apply_lease_snapshot, list_leases};
use super::outbox::reconcile_outbox_with_master;
use super::schema::{
    load_or_init_meta, refresh_hash_chain, save_meta, verify_hash_chain, ChainEvent, ClusterMeta,
};
use super::transport::call_peer_todo;
use crate::peer_mesh::identity::NodeIdentity;
use crate::peer_mesh::roster::PeerRoster;
use crate::project::Project;
use rusqlite::{params, OptionalExtension};
use serde_json::{json, Value};
use std::path::Path;

pub(super) fn master_status(
    store_dir: &Path,
    path: &Path,
    project: Option<&Project>,
) -> Result<Value> {
    let j = open(path, true)?;
    let _ = refresh_hash_chain(&j)?;
    let meta = load_or_init_meta(&j, store_dir, project)?;
    let leases = list_leases(&j)?;
    let outbox_count: i64 = j
        .db
        .query_row("SELECT count(*) FROM todo_outbox", [], |r| r.get(0))
        .map_err(failure)?;
    let draft_keys: Vec<String> = j
        .db
        .prepare("SELECT draft_key FROM todo_outbox WHERE draft_key IS NOT NULL ORDER BY seq")
        .map_err(failure)?
        .query_map([], |r| r.get::<_, String>(0))
        .map_err(failure)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(failure)?;
    let fenced_count: i64 = j
        .db
        .query_row("SELECT count(*) FROM todo_fenced_runs", [], |r| r.get(0))
        .map_err(failure)?;
    let witness_rem = if meta.voters.len() >= 3 && meta.is_master() {
        (meta.witness_lease_until_ms - now()).max(0)
    } else {
        0
    };
    Ok(json!({
        "mode": "status",
        "cluster_scope": meta.cluster_scope,
        "local_node_id": meta.local_node_id,
        "local_alias": meta.local_alias,
        "master_node_id": meta.master_node_id,
        "master_alias": meta.master_alias,
        "is_master": meta.is_master(),
        "epoch": meta.epoch,
        "demoted_at_epoch": meta.demoted_at_epoch,
        "quorum_size": meta.quorum_size(),
        "voters": meta.voters,
        "witness_lease_remaining_ms": witness_rem,
        "head_seq": meta.head_seq,
        "head_hash": meta.head_hash,
        "leases": leases,
        "outbox_pending": outbox_count,
        "draft_keys": draft_keys,
        "fenced_runs": fenced_count,
    }))
}

fn configure_voters(
    store_dir: &Path,
    path: &Path,
    project: Option<&Project>,
    explicit: Option<&Value>,
) -> Result<Value> {
    let id = NodeIdentity::load_or_create(store_dir).map_err(|e| invalid(&e))?;
    let roster = PeerRoster::load(store_dir).map_err(|e| invalid(&e))?;
    let wanted: Option<Vec<String>> = explicit.and_then(|v| {
        v.as_array().map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(str::to_string))
                .collect()
        })
    });
    let mut voters = vec![VoterEntry {
        node_id: id.node_id.clone(),
        alias: id.alias.clone(),
        public_key_b64: id.public_key_b64.clone(),
    }];
    for p in &roster.trusted_peers {
        if !p.capabilities.todo_sync {
            continue;
        }
        if let Some(ref list) = wanted {
            if !list.iter().any(|w| w == &p.node_id || w.eq_ignore_ascii_case(&p.alias)) {
                continue;
            }
        }
        if !voters.iter().any(|v| v.node_id == p.node_id) {
            voters.push(VoterEntry {
                node_id: p.node_id.clone(),
                alias: p.alias.clone(),
                public_key_b64: p.public_key_b64.clone(),
            });
        }
    }
    let meta = {
        let j = open(path, true)?;
        let mut meta = load_or_init_meta(&j, store_dir, project)?;
        meta.voters = voters.clone();
        if meta.is_master() && meta.voters.len() >= 3 {
            meta.witness_lease_until_ms = now() + WITNESS_LEASE_MS;
        }
        save_meta(&j, &meta)?;
        meta
    };
    for v in meta.voters.iter().filter(|v| v.node_id != meta.local_node_id) {
        let _ = call_peer_todo(
            store_dir,
            &v.node_id,
            None,
            "todo.cluster_rpc",
            json!({
                "op": "sync_voters",
                "payload": {
                    "cluster_scope": meta.cluster_scope,
                    "epoch": meta.epoch,
                    "master_node_id": meta.master_node_id,
                    "master_alias": meta.master_alias,
                    "voters": meta.voters,
                }
            }),
        );
    }
    master_status(store_dir, path, project)
}

fn broadcast_epoch(store_dir: &Path, meta: &ClusterMeta, kind: &str, cert_json: &Value) {
    for v in meta.voters.iter().filter(|v| v.node_id != meta.local_node_id) {
        let _ = call_peer_todo(
            store_dir,
            &v.node_id,
            None,
            "todo.cluster_rpc",
            json!({
                "op": "announce_epoch",
                "payload": {
                    "cluster_scope": meta.cluster_scope,
                    "epoch": meta.epoch,
                    "kind": kind,
                    "master_node_id": meta.master_node_id,
                    "master_alias": meta.master_alias,
                    "voters": meta.voters,
                    "final_seq": meta.head_seq,
                    "head_hash": meta.head_hash,
                    "cert": cert_json,
                }
            }),
        );
    }
}

fn planned_transfer(
    store_dir: &Path,
    path: &Path,
    project: Option<&Project>,
    target_peer: &str,
) -> Result<Value> {
    let mut meta = ensure_master_write_authority(store_dir, path, project)?;
    let target_voter = meta
        .voters
        .iter()
        .find(|v| v.node_id == target_peer || v.alias.eq_ignore_ascii_case(target_peer))
        .cloned()
        .ok_or_else(|| invalid(&format!("Target '{target_peer}' is not in cluster voter set.")))?;
    if target_voter.node_id == meta.local_node_id {
        return master_status(store_dir, path, project);
    }
    // 1. Push latest deltas + leases to target so head matches before handoff.
    let (page, leases) = {
        let j = open(path, true)?;
        let _ = refresh_hash_chain(&j)?;
        let p = replicate::pull_delta(&j, 0, replicate::MAX_LIMIT, None)?;
        let l = list_leases(&j)?;
        meta = load_or_init_meta(&j, store_dir, project)?;
        (p, l)
    };
    let _ = call_peer_todo(
        store_dir,
        &target_voter.node_id,
        None,
        "todo.sync",
        json!({
            "mode": "apply",
            "peer": meta.local_node_id,
            "peer_store_id": page["store_id"],
            "events": page["events"],
            "quota": page["quota"],
            "cursor_seq": page["next_seq"],
        }),
    )
    .map_err(|e| invalid(&e))?;

    // 2. Persist demoted_at_epoch = e + 1 BEFORE signing TransferCertificate.
    let next_epoch = meta.epoch + 1;
    let id = NodeIdentity::load_or_create(store_dir).map_err(|e| invalid(&e))?;
    let partial_cert = sign_transfer_old(
        &id,
        &meta.cluster_scope,
        meta.epoch,
        next_epoch,
        &target_voter.node_id,
        meta.head_seq,
        &meta.head_hash,
        now(),
    )
    .map_err(|e| invalid(&e))?;
    {
        let j = open(path, true)?;
        meta.demoted_at_epoch = next_epoch;
        save_meta(&j, &meta)?;
    }

    // 3. Target verifies old_sig + head, co-signs new_sig, and promotes to next_epoch.
    let reply = call_peer_todo(
        store_dir,
        &target_voter.node_id,
        None,
        "todo.cluster_rpc",
        json!({
            "op": "install_transfer",
            "payload": {
                "cert": partial_cert,
                "voters": meta.voters,
                "leases": leases,
            }
        }),
    )
    .map_err(|e| invalid(&e))?;
    let completed: TransferCertificate = serde_json::from_value(reply["cert"].clone())
        .map_err(|_| invalid("Invalid completed TransferCertificate from target."))?;
    verify_transfer_cert(&completed, &meta.voters).map_err(|e| invalid(&e))?;
    let cert_json = serde_json::to_value(&completed).map_err(|e| invalid(&e.to_string()))?;
    {
        let j = open(path, true)?;
        meta.epoch = next_epoch;
        meta.master_node_id = target_voter.node_id.clone();
        meta.master_alias = target_voter.alias.clone();
        meta.witness_lease_until_ms = 0;
        store_epoch_cert(
            &j,
            next_epoch,
            "transfer",
            &meta.master_node_id,
            Some(&meta.local_node_id),
            meta.head_seq,
            &meta.head_hash,
            &cert_json.to_string(),
        )?;
        save_meta(&j, &meta)?;
    }
    broadcast_epoch(store_dir, &meta, "transfer", &cert_json);
    Ok(json!({
        "mode": "set",
        "epoch": next_epoch,
        "master_node_id": target_voter.node_id,
        "master_alias": target_voter.alias,
        "certificate": cert_json,
    }))
}

fn promote_master(
    store_dir: &Path,
    path: &Path,
    project: Option<&Project>,
    force_detach: bool,
) -> Result<Value> {
    let mut meta = {
        let j = open(path, true)?;
        let _ = refresh_hash_chain(&j)?;
        load_or_init_meta(&j, store_dir, project)?
    };
    let next_epoch = meta.epoch + 1;
    if force_detach {
        let cert_json = json!({
            "kind": "force_detach",
            "cluster_scope": meta.cluster_scope,
            "epoch": next_epoch,
            "master_node_id": meta.local_node_id,
            "final_seq": meta.head_seq,
            "head_hash": meta.head_hash,
            "timestamp_ms": now(),
        });
        let j = open(path, true)?;
        meta.epoch = next_epoch;
        meta.master_node_id = meta.local_node_id.clone();
        meta.master_alias = meta.local_alias.clone();
        meta.demoted_at_epoch = 0;
        meta.witness_lease_until_ms = now() + WITNESS_LEASE_MS;
        store_epoch_cert(
            &j,
            next_epoch,
            "force_detach",
            &meta.master_node_id,
            None,
            meta.head_seq,
            &meta.head_hash,
            &cert_json.to_string(),
        )?;
        save_meta(&j, &meta)?;
        return Ok(json!({
            "mode": "promote",
            "kind": "force_detach",
            "epoch": next_epoch,
            "master_node_id": meta.master_node_id,
            "master_alias": meta.master_alias,
        }));
    }
    let id = NodeIdentity::load_or_create(store_dir).map_err(|e| invalid(&e))?;
    let self_vote = sign_vote(
        &id,
        &meta.cluster_scope,
        next_epoch,
        &meta.local_node_id,
        meta.head_seq,
        &meta.head_hash,
        now(),
    )
    .map_err(|e| invalid(&e))?;
    // Persist self-vote BEFORE soliciting remote votes (single-vote-per-epoch invariant).
    {
        let j = open(path, true)?;
        let existing: Option<String> = j
            .db
            .query_row(
                "SELECT candidate_node_id FROM todo_votes WHERE cluster_scope=?1 AND epoch=?2",
                params![meta.cluster_scope, next_epoch],
                |r| r.get(0),
            )
            .optional()
            .map_err(failure)?;
        if let Some(prev) = existing {
            if prev != meta.local_node_id {
                return Err(invalid(&format!(
                    "Already voted for '{prev}' in epoch {next_epoch}."
                )));
            }
        } else {
            j.db.execute(
                "INSERT INTO todo_votes(cluster_scope,epoch,candidate_node_id,voted_ms,sig_b64)
                 VALUES(?1,?2,?3,?4,?5)",
                params![
                    meta.cluster_scope,
                    next_epoch,
                    meta.local_node_id,
                    self_vote.voted_ms,
                    self_vote.sig_b64
                ],
            )
            .map_err(failure)?;
        }
    }
    let mut votes = vec![self_vote];
    for v in meta.voters.iter().filter(|v| v.node_id != meta.local_node_id) {
        let res = call_peer_todo(
            store_dir,
            &v.node_id,
            None,
            "todo.cluster_rpc",
            json!({
                "op": "request_vote",
                "payload": {
                    "cluster_scope": meta.cluster_scope,
                    "epoch": next_epoch,
                    "candidate_node_id": meta.local_node_id,
                    "last_seq": meta.head_seq,
                    "head_hash": meta.head_hash,
                }
            }),
        );
        if let Ok(val) = res {
            if val["granted"] == true {
                if let Ok(vp) = serde_json::from_value::<VotePromise>(val["vote"].clone()) {
                    votes.push(vp);
                }
            }
        }
    }
    let qc = QuorumCertificate {
        cluster_scope: meta.cluster_scope.clone(),
        epoch: next_epoch,
        master_node_id: meta.local_node_id.clone(),
        final_seq: meta.head_seq,
        head_hash: meta.head_hash.clone(),
        votes,
    };
    verify_quorum_cert(&qc, &meta.voters).map_err(|e| invalid(&e))?;
    let cert_json = serde_json::to_value(&qc).map_err(|e| invalid(&e.to_string()))?;
    {
        let j = open(path, true)?;
        meta.epoch = next_epoch;
        meta.master_node_id = meta.local_node_id.clone();
        meta.master_alias = meta.local_alias.clone();
        meta.demoted_at_epoch = 0;
        meta.witness_lease_until_ms = now() + WITNESS_LEASE_MS;
        store_epoch_cert(
            &j,
            next_epoch,
            "quorum",
            &meta.master_node_id,
            None,
            meta.head_seq,
            &meta.head_hash,
            &cert_json.to_string(),
        )?;
        save_meta(&j, &meta)?;
    }
    broadcast_epoch(store_dir, &meta, "quorum", &cert_json);
    Ok(json!({
        "mode": "promote",
        "kind": "quorum",
        "epoch": next_epoch,
        "master_node_id": meta.master_node_id,
        "master_alias": meta.master_alias,
        "certificate": cert_json,
    }))
}

fn recover_from_peer(
    store_dir: &Path,
    path: &Path,
    project: Option<&Project>,
    peer: &str,
) -> Result<Value> {
    let reply = call_peer_todo(
        store_dir,
        peer,
        None,
        "todo.cluster_rpc",
        json!({ "op": "export_recovery", "payload": {} }),
    )
    .map_err(|e| invalid(&e))?;
    let chain: Vec<ChainEvent> = serde_json::from_value(reply["chain"].clone())
        .map_err(|_| invalid("Invalid recovery hash chain from peer."))?;
    let (verified_seq, verified_hash) = verify_hash_chain(&chain).map_err(|e| invalid(&e))?;
    let peer_meta: ClusterMeta = serde_json::from_value(reply["meta"].clone())
        .map_err(|_| invalid("Invalid recovery cluster metadata from peer."))?;
    let j = open(path, true)?;
    replicate::auth::authorize_pull(store_dir, peer, &reply["delta"])?;
    let _ = replicate::apply_delta(&j, &reply["delta"])?;
    apply_lease_snapshot(&j, &reply["leases"])?;
    let mut local_meta = load_or_init_meta(&j, store_dir, project)?;
    local_meta.master_node_id = peer_meta.master_node_id;
    local_meta.master_alias = peer_meta.master_alias;
    local_meta.epoch = local_meta.epoch.max(peer_meta.epoch);
    local_meta.voters = peer_meta.voters;
    local_meta.head_seq = verified_seq;
    local_meta.head_hash = verified_hash.clone();
    save_meta(&j, &local_meta)?;
    Ok(json!({
        "mode": "recover",
        "from_peer": peer,
        "epoch": local_meta.epoch,
        "head_seq": verified_seq,
        "head_hash": verified_hash,
        "events_verified": chain.len(),
    }))
}

pub(in crate::api::tasks::issues::todo) fn master_dispatch(
    r: &Runner<'_>,
    path: &Path,
    project: &Project,
    x: &Value,
) -> Result<Value> {
    let mode = x["mode"].as_str().unwrap_or("status");
    let store = &r.config.store_dir;
    match mode {
        "status" => master_status(store, path, Some(project)),
        "voters" => configure_voters(store, path, Some(project), x.get("peers")),
        "set" => {
            let peer = x["peer"]
                .as_str()
                .filter(|s| !s.trim().is_empty())
                .ok_or_else(|| invalid("Specify peer for todo.master set."))?;
            planned_transfer(store, path, Some(project), peer)
        }
        "promote" => {
            let force = x["force_detach"].as_bool().unwrap_or(false);
            promote_master(store, path, Some(project), force)
        }
        "recover" => {
            let peer = x["peer"]
                .as_str()
                .filter(|s| !s.trim().is_empty())
                .ok_or_else(|| invalid("Specify peer for todo.master recover."))?;
            recover_from_peer(store, path, Some(project), peer)
        }
        "reconcile" => reconcile_outbox_with_master(store, path, Some(project)),
        _ => Err(invalid("Unknown todo.master mode.")),
    }
}
