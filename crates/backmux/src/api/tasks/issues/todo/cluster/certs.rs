//! Pure-core Ed25519 certificates for planned master transfer (`TransferCertificate`)
//! and unplanned quorum failover (`VotePromise` + `QuorumCertificate`).
use crate::peer_mesh::identity::{verify_domain, NodeIdentity};
use base64::Engine;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

pub(super) const TRANSFER_DOMAIN: &str = "BMTODO01-TRANSFER";
pub(super) const VOTE_DOMAIN: &str = "BMTODO01-VOTE";
pub(super) const WITNESS_LEASE_MS: i64 = 15_000;

/// Voter member recorded in `todo_cluster_meta.voters_json`.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub(super) struct VoterEntry {
    pub node_id: String,
    pub alias: String,
    pub public_key_b64: String,
}

/// Dual-signed certificate authorizing a planned `from_epoch -> to_epoch` handoff.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub(super) struct TransferCertificate {
    pub cluster_scope: String,
    pub from_epoch: i64,
    pub to_epoch: i64,
    pub old_master_node_id: String,
    pub new_master_node_id: String,
    pub final_seq: i64,
    pub head_hash: String,
    pub timestamp_ms: i64,
    pub old_sig_b64: String,
    pub new_sig_b64: String,
}

/// Single persisted voter promise for `(cluster_scope, epoch, candidate_node_id)`.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub(super) struct VotePromise {
    pub cluster_scope: String,
    pub epoch: i64,
    pub candidate_node_id: String,
    pub voter_node_id: String,
    pub last_seq: i64,
    pub head_hash: String,
    pub voted_ms: i64,
    pub sig_b64: String,
}

/// Quorum certificate proving `floor(|V|/2) + 1` distinct voters elected `master_node_id`.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub(super) struct QuorumCertificate {
    pub cluster_scope: String,
    pub epoch: i64,
    pub master_node_id: String,
    pub final_seq: i64,
    pub head_hash: String,
    pub votes: Vec<VotePromise>,
}

fn b64_encode(bytes: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

fn b64_decode_32(s: &str) -> std::result::Result<[u8; 32], String> {
    let raw = base64::engine::general_purpose::STANDARD
        .decode(s.trim())
        .map_err(|e| format!("invalid pubkey base64: {e}"))?;
    raw.try_into()
        .map_err(|_| "expected 32-byte Ed25519 public key".to_string())
}

fn b64_decode_64(s: &str) -> std::result::Result<[u8; 64], String> {
    let raw = base64::engine::general_purpose::STANDARD
        .decode(s.trim())
        .map_err(|e| format!("invalid sig base64: {e}"))?;
    raw.try_into()
        .map_err(|_| "expected 64-byte Ed25519 signature".to_string())
}

fn transfer_payload(c: &TransferCertificate) -> Vec<u8> {
    serde_json::to_vec(&serde_json::json!({
        "cluster_scope": c.cluster_scope,
        "from_epoch": c.from_epoch,
        "to_epoch": c.to_epoch,
        "old_master_node_id": c.old_master_node_id,
        "new_master_node_id": c.new_master_node_id,
        "final_seq": c.final_seq,
        "head_hash": c.head_hash,
        "timestamp_ms": c.timestamp_ms,
    }))
    .expect("transfer payload serialization")
}

fn vote_payload(v: &VotePromise) -> Vec<u8> {
    serde_json::to_vec(&serde_json::json!({
        "cluster_scope": v.cluster_scope,
        "epoch": v.epoch,
        "candidate_node_id": v.candidate_node_id,
        "voter_node_id": v.voter_node_id,
        "last_seq": v.last_seq,
        "head_hash": v.head_hash,
        "voted_ms": v.voted_ms,
    }))
    .expect("vote payload serialization")
}

#[allow(clippy::too_many_arguments)]
pub(super) fn sign_transfer_old(
    old_id: &NodeIdentity,
    cluster_scope: &str,
    from_epoch: i64,
    to_epoch: i64,
    new_master_node_id: &str,
    final_seq: i64,
    head_hash: &str,
    timestamp_ms: i64,
) -> std::result::Result<TransferCertificate, String> {
    let mut cert = TransferCertificate {
        cluster_scope: cluster_scope.to_string(),
        from_epoch,
        to_epoch,
        old_master_node_id: old_id.node_id.clone(),
        new_master_node_id: new_master_node_id.to_string(),
        final_seq,
        head_hash: head_hash.to_string(),
        timestamp_ms,
        old_sig_b64: String::new(),
        new_sig_b64: String::new(),
    };
    let sig = old_id.sign_domain(TRANSFER_DOMAIN, &transfer_payload(&cert))?;
    cert.old_sig_b64 = b64_encode(&sig);
    Ok(cert)
}

pub(super) fn cosign_transfer_new(
    new_id: &NodeIdentity,
    cert: &mut TransferCertificate,
    voters: &[VoterEntry],
) -> std::result::Result<(), String> {
    if cert.new_master_node_id != new_id.node_id {
        return Err("transfer certificate targets a different node".into());
    }
    if cert.to_epoch != cert.from_epoch + 1 {
        return Err("transfer certificate must advance epoch by 1".into());
    }
    let old_voter = voters
        .iter()
        .find(|v| v.node_id == cert.old_master_node_id)
        .ok_or("old master is not a recognized voter")?;
    let old_pub = b64_decode_32(&old_voter.public_key_b64)?;
    let old_sig = b64_decode_64(&cert.old_sig_b64)?;
    verify_domain(&old_pub, TRANSFER_DOMAIN, &transfer_payload(cert), &old_sig)?;
    let sig = new_id.sign_domain(TRANSFER_DOMAIN, &transfer_payload(cert))?;
    cert.new_sig_b64 = b64_encode(&sig);
    Ok(())
}

pub(super) fn verify_transfer_cert(
    cert: &TransferCertificate,
    voters: &[VoterEntry],
) -> std::result::Result<(), String> {
    if cert.to_epoch != cert.from_epoch + 1 {
        return Err("transfer certificate epoch must increment by 1".into());
    }
    let old_v = voters
        .iter()
        .find(|v| v.node_id == cert.old_master_node_id)
        .ok_or("transfer old_master_node_id not in voter set")?;
    let new_v = voters
        .iter()
        .find(|v| v.node_id == cert.new_master_node_id)
        .ok_or("transfer new_master_node_id not in voter set")?;
    let payload = transfer_payload(cert);
    verify_domain(
        &b64_decode_32(&old_v.public_key_b64)?,
        TRANSFER_DOMAIN,
        &payload,
        &b64_decode_64(&cert.old_sig_b64)?,
    )?;
    verify_domain(
        &b64_decode_32(&new_v.public_key_b64)?,
        TRANSFER_DOMAIN,
        &payload,
        &b64_decode_64(&cert.new_sig_b64)?,
    )?;
    Ok(())
}

pub(super) fn sign_vote(
    voter_id: &NodeIdentity,
    cluster_scope: &str,
    epoch: i64,
    candidate_node_id: &str,
    last_seq: i64,
    head_hash: &str,
    voted_ms: i64,
) -> std::result::Result<VotePromise, String> {
    let mut vote = VotePromise {
        cluster_scope: cluster_scope.to_string(),
        epoch,
        candidate_node_id: candidate_node_id.to_string(),
        voter_node_id: voter_id.node_id.clone(),
        last_seq,
        head_hash: head_hash.to_string(),
        voted_ms,
        sig_b64: String::new(),
    };
    let sig = voter_id.sign_domain(VOTE_DOMAIN, &vote_payload(&vote))?;
    vote.sig_b64 = b64_encode(&sig);
    Ok(vote)
}

pub(super) fn verify_vote(
    vote: &VotePromise,
    voters: &[VoterEntry],
) -> std::result::Result<(), String> {
    let voter = voters
        .iter()
        .find(|v| v.node_id == vote.voter_node_id)
        .ok_or("vote signer is not in voter set")?;
    verify_domain(
        &b64_decode_32(&voter.public_key_b64)?,
        VOTE_DOMAIN,
        &vote_payload(vote),
        &b64_decode_64(&vote.sig_b64)?,
    )
}

pub(super) fn verify_quorum_cert(
    qc: &QuorumCertificate,
    voters: &[VoterEntry],
) -> std::result::Result<(), String> {
    if voters.is_empty() {
        return Err("empty voter set".into());
    }
    let required = (voters.len() / 2) + 1;
    let mut seen = HashSet::new();
    for vote in &qc.votes {
        if vote.cluster_scope != qc.cluster_scope
            || vote.epoch != qc.epoch
            || vote.candidate_node_id != qc.master_node_id
        {
            return Err("vote promise does not match quorum certificate target".into());
        }
        verify_vote(vote, voters)?;
        seen.insert(vote.voter_node_id.as_str());
    }
    if seen.len() < required {
        return Err(format!(
            "quorum not met: got {} distinct valid votes, need {required} of {}",
            seen.len(),
            voters.len()
        ));
    }
    Ok(())
}
