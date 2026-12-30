//! Immutable node signatures for honor events, checked against local enrollment.
//! The request's `peer`/`actor_id` fields never grant authority.
use super::super::store::PersonaStore;
use crate::peer_mesh::{
    b64_decode_32, b64_decode_64, b64_encode,
    identity::{verify_domain, NodeIdentity},
    roster::PeerRoster,
};
use rusqlite::{params, OptionalExtension};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::Path;

const DOMAIN: &str = "BMPERSONA02-EVENT";
const FIELDS: &[&str] = &[
    "origin_store_id",
    "origin_seq",
    "ts_ms",
    "kind",
    "persona_id",
    "counterparty_id",
    "project_id",
    "issue_id",
    "amount",
    "delta_heat",
    "actor_id",
    "memo",
    "payload_json",
];

pub(crate) fn is_honor(kind: &str) -> bool {
    matches!(
        kind,
        "HonorReview"
            | "HonorCompletion"
            | "HonorRoleSet"
            | "HonorRetired"
            | "SupervisorWhammy"
            | "HonorConsolidated"
            | "HonorRenamed"
            | "HonorSessionStarted"
            | "HonorSessionEnded"
    )
}

fn governance(kind: &str) -> bool {
    matches!(
        kind,
        "HonorRoleSet" | "HonorRetired" | "SupervisorWhammy" | "HonorConsolidated"
    )
}

fn canonical(ev: &Value) -> Result<Vec<u8>, String> {
    let fields: BTreeMap<&str, &Value> = FIELDS.iter().map(|key| (*key, &ev[*key])).collect();
    serde_json::to_vec(&fields).map_err(|e| e.to_string())
}

struct EnrolledKey {
    public: [u8; 32],
    operator: bool,
    epoch: u64,
}
pub(crate) struct Verifier {
    keys: BTreeMap<String, EnrolledKey>,
}
impl Verifier {
    pub(crate) fn load(store: &PersonaStore) -> Result<Self, String> {
        let dir = store.persona_store_dir()?;
        let roster = PeerRoster::load(dir)?;
        let mut keys = BTreeMap::new();
        for peer in &roster.trusted_peers {
            if !peer.capabilities.todo_sync || roster.is_revoked(&peer.node_id) {
                continue;
            }
            keys.insert(
                peer.node_id.clone(),
                EnrolledKey {
                    public: b64_decode_32(&peer.public_key_b64)?,
                    operator: peer.capabilities.shell_control,
                    epoch: peer.key_epoch,
                },
            );
        }
        // A round trip may return our own event through another enrolled node.
        if NodeIdentity::identity_path(dir).exists() {
            let own = NodeIdentity::load(dir)?;
            keys.insert(
                own.node_id.clone(),
                EnrolledKey {
                    public: own.public_key_bytes()?,
                    operator: true,
                    epoch: own.key_epoch,
                },
            );
        }
        Ok(Self { keys })
    }
    pub(crate) fn verify(&self, ev: &Value) -> Result<(), String> {
        let p = &ev["provenance"];
        let node = p["node_id"]
            .as_str()
            .ok_or("honor_provenance_required: missing signer")?;
        let key = self
            .keys
            .get(node)
            .ok_or("honor_provenance_required: signer is not an enrolled peer")?;
        if p["key_epoch"].as_u64() != Some(key.epoch) {
            return Err("honor_provenance_required: signing key epoch mismatch".into());
        }
        if governance(ev["kind"].as_str().unwrap_or("")) && !key.operator {
            return Err("forbidden: governance requires an operator-enrolled peer".into());
        }
        let sig = b64_decode_64(
            p["signature"]
                .as_str()
                .ok_or("missing honor event signature")?,
        )?;
        verify_domain(&key.public, DOMAIN, &canonical(ev)?, &sig)
    }
}

impl PersonaStore {
    pub(crate) fn persona_store_dir(&self) -> Result<&Path, String> {
        self.db
            .path()
            .and_then(|p| Path::new(p).parent()?.parent())
            .ok_or_else(|| "Persona ledger has no on-disk store directory".into())
    }
    /// Called only after locally authorized creation, inside its transaction.
    pub(crate) fn seal_honor_event(&self, seq: i64) -> Result<(), String> {
        let ev = self.db.query_row(
            "SELECT origin_store_id,origin_seq,ts_ms,kind,persona_id,counterparty_id,
                    project_id,issue_id,amount,delta_heat,actor_id,memo,payload_json
             FROM persona_events WHERE seq=?1", [seq], |r| Ok(json!({
                "origin_store_id": r.get::<_, String>(0)?, "origin_seq": r.get::<_, i64>(1)?,
                "ts_ms": r.get::<_, i64>(2)?, "kind": r.get::<_, String>(3)?,
                "persona_id": r.get::<_, String>(4)?, "counterparty_id": r.get::<_, Option<String>>(5)?,
                "project_id": r.get::<_, Option<String>>(6)?, "issue_id": r.get::<_, Option<i64>>(7)?,
                "amount": r.get::<_, i64>(8)?, "delta_heat": r.get::<_, i64>(9)?,
                "actor_id": r.get::<_, String>(10)?, "memo": r.get::<_, Option<String>>(11)?,
                "payload_json": r.get::<_, Option<String>>(12)?,
            }))).map_err(|e| e.to_string())?;
        if !is_honor(ev["kind"].as_str().unwrap_or("")) && ev["kind"] != "AliasChanged" {
            return Err("Only honor events may be sealed".into());
        }
        let own = NodeIdentity::load_or_create(self.persona_store_dir()?)?;
        let signature = own.sign_domain(DOMAIN, &canonical(&ev)?)?;
        self.save_event_provenance(
            &ev,
            &json!({
                "node_id": own.node_id, "key_epoch": own.key_epoch,
                "signature": b64_encode(&signature),
            }),
        )
    }
    pub(crate) fn save_event_provenance(
        &self,
        ev: &Value,
        provenance: &Value,
    ) -> Result<(), String> {
        self.db
            .execute(
                "INSERT INTO persona_event_provenance(origin_store_id,origin_seq,provenance_json)
             VALUES(?1,?2,?3)",
                params![
                    ev["origin_store_id"].as_str(),
                    ev["origin_seq"].as_i64(),
                    provenance.to_string()
                ],
            )
            .map_err(|e| e.to_string())?;
        Ok(())
    }
    pub(crate) fn event_provenance(&self, sid: &str, seq: i64) -> Result<Option<Value>, String> {
        let raw: Option<String> = self.db.query_row(
            "SELECT provenance_json FROM persona_event_provenance WHERE origin_store_id=?1 AND origin_seq=?2",
            params![sid, seq], |r| r.get(0)).optional().map_err(|e| e.to_string())?;
        raw.map(|s| serde_json::from_str(&s).map_err(|e| e.to_string()))
            .transpose()
    }
}
