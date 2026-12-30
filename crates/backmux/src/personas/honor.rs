//! Todo journal to persona ledger bridge. Durable semantic IDs make retries harmless.
use super::{store::PersonaStore, PersonaAccount, PersonaRoleTier};
use rusqlite::{params, OptionalExtension};
use serde_json::{json, Value};
use std::{collections::BTreeSet, path::Path};

pub fn resolve_root(store_dir: &Path, selector: &str) -> Result<String, String> {
    let store = PersonaStore::open_readonly(store_dir)?.ok_or("Persona ledger unavailable")?;
    Ok(store.resolve_root_account(selector)?.persona_id)
}
impl PersonaStore {
    pub(crate) fn resolve_root_account(&self, selector: &str) -> Result<PersonaAccount, String> {
        let account = self
            .resolve(selector)?
            .ok_or_else(|| format!("Unknown persona '{selector}'"))?;
        let root = self.review_root(&account.persona_id)?;
        self.get_by_id(&root)?
            .ok_or_else(|| "Canonical persona missing".into())
    }
    fn identity_markers(&self, root: &str) -> Result<BTreeSet<String>, String> {
        let mut q = self.db.prepare("WITH RECURSIVE family(id) AS (
            SELECT ?1 UNION SELECT p.persona_id FROM personas p JOIN family f ON p.consolidated_into=f.id)
            SELECT p.persona_id FROM personas p JOIN family f ON p.persona_id=f.id
            UNION SELECT p.display_name FROM personas p JOIN family f ON p.persona_id=f.id
            UNION SELECT h.alias FROM persona_identity_history h JOIN family f ON h.persona_id=f.id
            UNION SELECT l.run_id FROM persona_active_leases l JOIN family f ON l.persona_id=f.id
            UNION SELECT l.harness_thread_id FROM persona_active_leases l JOIN family f ON l.persona_id=f.id WHERE l.harness_thread_id IS NOT NULL")
            .map_err(|e|e.to_string())?;
        let markers = q
            .query_map([root], |r| r.get::<_, String>(0))
            .map_err(|e| e.to_string())?
            .map(|r| r.map(|s| s.to_ascii_lowercase()))
            .collect::<rusqlite::Result<BTreeSet<_>>>()
            .map_err(|e| e.to_string());
        markers
    }
    fn active_session(&self, persona: Option<&str>) -> Result<Option<String>, String> {
        let Some(id) = persona else { return Ok(None) };
        self.db.query_row("SELECT session_uid FROM persona_active_leases WHERE persona_id=?1 AND session_uid!='' ORDER BY started_ms DESC LIMIT 1",[id],|r|r.get(0)).optional().map_err(|e|e.to_string())
    }
    pub(crate) fn apply_honor_event(&self, ev: &Value) -> Result<(), String> {
        let payload = if let Some(raw) = ev["payload_json"].as_str() {
            serde_json::from_str::<Value>(raw).map_err(|e| e.to_string())?
        } else {
            ev["payload"].clone()
        };
        match ev["kind"].as_str().unwrap_or("") {
            "HonorReview" | "HonorCompletion" => {
                let kind = ev["kind"].as_str().unwrap();
                let key = if kind == "HonorReview" {
                    "review_uid"
                } else {
                    "completion_uid"
                };
                let uid = payload[key]
                    .as_str()
                    .ok_or("Missing canonical Todo event UID")?;
                // Imported ledger row IDs differ from remote IDs. Resolve locally by immutable origin.
                let seq: i64 = self
                    .db
                    .query_row(
                        "SELECT seq FROM persona_events WHERE origin_store_id=?1 AND origin_seq=?2",
                        params![ev["origin_store_id"].as_str(), ev["origin_seq"].as_i64()],
                        |r| r.get(0),
                    )
                    .map_err(|e| e.to_string())?;
                self.db.execute("INSERT OR IGNORE INTO persona_honor_ingested(event_uid,kind,ledger_event_seq) VALUES(?1,?2,?3)",params![uid,kind,seq]).map_err(|e|e.to_string())?;
                if kind == "HonorReview" {
                    self.apply_review_payload(&payload)
                } else {
                    self.apply_completion_payload(&payload)
                }
            }
            "HonorSessionStarted" | "HonorSessionEnded" => self.apply_honor_session(&payload),
            "HonorRoleSet" | "HonorRetired" | "SupervisorWhammy" | "HonorConsolidated"
            | "HonorRenamed" | "AliasChanged" => self.apply_honor_governance(ev, &payload),
            other => Err(format!("Unsupported honor event '{other}'")),
        }
    }
}

/// `operator` is supplied only by the authenticated Runner, never taken from caller JSON.
pub fn validate_todo_review(
    store_dir: &Path,
    actor: &Value,
    target_selector: &str,
    historical_selectors: &[String],
    bound_supervisor: Option<&str>,
    active_reviewer: bool,
    operator: bool,
) -> Result<Value, String> {
    let store = PersonaStore::open_readonly(store_dir)?.ok_or("Persona ledger unavailable")?;
    let target = store.resolve_root_account(target_selector)?;
    let supervisor = match bound_supervisor {
        Some(selector) => match store.resolve_root_account(selector) {
            Ok(account) => Some(account),
            Err(_) if operator => None,
            Err(error) => return Err(error),
        },
        None => None,
    };
    let mut marker = None;
    for key in ["persona_id", "process", "id", "name"] {
        if let Some(s) = actor[key].as_str() {
            if let Some(p) = store.resolve(s)? {
                marker = Some(store.resolve_root_account(&p.persona_id)?);
                break;
            }
        }
    }
    if !operator {
        let reviewer = marker
            .as_ref()
            .ok_or("Review caller has no verified persona")?;
        let bound = supervisor
            .as_ref()
            .is_some_and(|p| p.persona_id == reviewer.persona_id);
        if !bound && !(active_reviewer && reviewer.role_tier == PersonaRoleTier::Reviewer) {
            return Err(
                "Only this ticket's bound supervisor or assigned independent reviewer may review"
                    .into(),
            );
        }
    }
    if let Some(marker) = marker.as_ref() {
        let markers = store.identity_markers(&marker.persona_id)?;
        let mut subjects = Vec::with_capacity(historical_selectors.len() + 1);
        subjects.push(target.persona_id.clone());
        subjects.extend(historical_selectors.iter().cloned());
        for subject in subjects {
            if markers.contains(&subject.to_ascii_lowercase()) {
                return Err("Review marker overlaps ticket implementation identity".into());
            }
            if let Some(account) = store.resolve(&subject)? {
                let root = store.review_root(&account.persona_id)?;
                if !markers.is_disjoint(&store.identity_markers(&root)?) {
                    return Err("Review marker shares persona, process, or harness thread with an implementer".into());
                }
            }
        }
    }
    let reviewer = marker.as_ref().map(|p| p.persona_id.as_str());
    let supervisor_id = supervisor.as_ref().map(|p| p.persona_id.as_str());
    Ok(
        json!({"target_root_id":target.persona_id,"reviewer_id":reviewer,
        "supervisor_id":supervisor_id,"target_session_uid":store.active_session(Some(&target.persona_id))?,
        "reviewer_session_uid":store.active_session(reviewer)?,"supervisor_session_uid":store.active_session(supervisor_id)?}),
    )
}

pub fn record_todo_review(store_dir: &Path, payload: &Value) -> Result<Value, String> {
    record(store_dir, payload, "HonorReview", "review_uid")
}
pub fn record_todo_completion(store_dir: &Path, payload: &Value) -> Result<Value, String> {
    record(store_dir, payload, "HonorCompletion", "completion_uid")
}
fn record(store_dir: &Path, payload: &Value, kind: &str, key: &str) -> Result<Value, String> {
    let store = PersonaStore::open(store_dir, true)?;
    store.transaction(|| {
        let uid = payload[key]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or("Canonical Todo event UID required")?;
        let old: Option<i64> = store
            .db
            .query_row(
                "SELECT ledger_event_seq FROM persona_honor_ingested WHERE event_uid=?1",
                [uid],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| e.to_string())?;
        if old.is_none() {
            let target = payload["target_root_id"]
                .as_str()
                .ok_or("Builder persona required")?;
            let seq = store.append_event(
                kind,
                target,
                None,
                payload["project_id"].as_str(),
                payload["issue_id"].as_i64(),
                0,
                0,
                payload["reviewer_id"].as_str().unwrap_or("operator"),
                payload["note"].as_str(),
                Some(&payload.to_string()),
            )?;
            store
                .db
                .execute(
                    "INSERT INTO persona_honor_ingested VALUES(?1,?2,?3)",
                    params![uid, kind, seq],
                )
                .map_err(|e| e.to_string())?;
            if kind == "HonorReview" {
                store.apply_review_payload(payload)?;
            } else {
                store.apply_completion_payload(payload)?;
            }
            store.seal_honor_event(seq)?;
        } else if kind == "HonorReview" {
            store.apply_review_payload(payload)?;
        } else {
            store.apply_completion_payload(payload)?;
        }
        store.review_receipt(payload)
    })
}

/// Imported journal entries wait for independently authenticated persona evidence.
pub fn replicated_todo_receipt(
    store_dir: &Path,
    payload: &Value,
    kind: &str,
) -> Result<Option<Value>, String> {
    let Some(store) = PersonaStore::open_readonly(store_dir)? else {
        return Ok(None);
    };
    let key = if kind.contains("completion") {
        "completion_uid"
    } else {
        "review_uid"
    };
    let uid = payload[key]
        .as_str()
        .ok_or("Missing replicated review identity")?;
    let evidence:Option<String>=store.db.query_row("SELECT e.payload_json FROM persona_honor_ingested i JOIN persona_events e ON e.seq=i.ledger_event_seq JOIN persona_event_provenance p ON p.origin_store_id=e.origin_store_id AND p.origin_seq=e.origin_seq WHERE i.event_uid=?1",[uid],|r|r.get(0)).optional().map_err(|e|e.to_string())?;
    let Some(evidence) = evidence else {
        return Ok(None);
    };
    let evidence: Value = serde_json::from_str(&evidence).map_err(|e| e.to_string())?;
    if evidence != *payload {
        return Ok(Some(
            json!({"rejected_reason":"Replicated Todo review differs from authenticated persona evidence","authenticated_payload":evidence}),
        ));
    }
    store.review_receipt(payload).map(Some)
}
