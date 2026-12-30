//! Canonical replay is scoped to the connected component of a governance target.
use crate::personas::{store::PersonaStore, PersonaRoleTier};
use rusqlite::{params, OptionalExtension};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

type Marker = (i64, String, i64);
#[derive(Clone)]
struct Event {
    kind: String,
    target: String,
    other: Option<String>,
    marker: Marker,
    payload: Value,
}
#[derive(Clone, Default)]
struct State {
    parent: Option<String>,
    role: PersonaRoleTier,
    role_marker: Marker,
    retired: bool,
    whammies: i64,
    whammy: Marker,
}
fn root(states: &BTreeMap<String, State>, id: &str) -> String {
    let mut id = id;
    while let Some(parent) = states[id].parent.as_deref() {
        id = parent;
    }
    id.to_owned()
}

impl PersonaStore {
    pub(crate) fn ensure_honor_governance_schema(&self) -> Result<(), String> {
        self.db.execute_batch("CREATE TABLE IF NOT EXISTS persona_governance_baseline AS SELECT persona_id,consolidated_into FROM personas WHERE consolidated_into IS NOT NULL;
            CREATE UNIQUE INDEX IF NOT EXISTS honor_governance_baseline_id ON persona_governance_baseline(persona_id);
            CREATE INDEX IF NOT EXISTS honor_governance_baseline_parent ON persona_governance_baseline(consolidated_into);
            CREATE TABLE IF NOT EXISTS persona_governance_evidence(
            event_uid TEXT PRIMARY KEY,kind TEXT NOT NULL,target_id TEXT NOT NULL,other_id TEXT,
            ts_ms INTEGER NOT NULL,origin_store_id TEXT NOT NULL,origin_seq INTEGER NOT NULL,payload_json TEXT NOT NULL);
            CREATE INDEX IF NOT EXISTS honor_governance_target ON persona_governance_evidence(target_id);
            CREATE INDEX IF NOT EXISTS honor_governance_other ON persona_governance_evidence(other_id) WHERE kind='HonorConsolidated';").map_err(|e|e.to_string())
    }

    pub(crate) fn retain_governance(&self, ev: &Value, p: &Value) -> Result<bool, String> {
        let target = ev["persona_id"]
            .as_str()
            .ok_or("Missing governance target")?;
        self.review_root(target)?;
        let kind = ev["kind"].as_str().ok_or("Missing governance kind")?;
        let ts = ev["ts_ms"].as_i64().ok_or("Missing governance timestamp")?;
        let origin = ev["origin_store_id"]
            .as_str()
            .ok_or("Missing governance origin")?;
        let seq = ev["origin_seq"]
            .as_i64()
            .ok_or("Missing governance sequence")?;
        if kind == "HonorConsolidated" {
            let other = ev["counterparty_id"]
                .as_str()
                .ok_or("Missing consolidation target")?;
            if target == other {
                return Err("Cannot consolidate a persona into itself".into());
            }
            self.review_root(other)?;
        }
        match kind {
            "HonorRoleSet" | "HonorConsolidated" => {
                PersonaRoleTier::parse(p["role"].as_str().ok_or("Missing role")?)?;
            }
            "HonorRetired" => {
                p["retired"].as_bool().ok_or("Missing retirement state")?;
            }
            "SupervisorWhammy" => {}
            _ => return Err("Unsupported governance projection".into()),
        }
        self.db
            .execute(
                "INSERT OR IGNORE INTO persona_governance_evidence VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",
                params![
                    format!("{origin}:{seq}"),
                    kind,
                    target,
                    ev["counterparty_id"].as_str(),
                    ts,
                    origin,
                    seq,
                    p.to_string()
                ],
            )
            .map(|n| n > 0)
            .map_err(|e| e.to_string())
    }

    pub(crate) fn replay_governance_component(&self, start: &str) -> Result<(), String> {
        let mut ids = BTreeSet::new();
        let mut pending = vec![start.to_owned()];
        while let Some(id) = pending.pop() {
            if !ids.insert(id.clone()) {
                continue;
            }
            let mut q=self.db.prepare("SELECT other_id FROM persona_governance_evidence WHERE target_id=?1 AND kind='HonorConsolidated' UNION SELECT target_id FROM persona_governance_evidence WHERE other_id=?1 AND kind='HonorConsolidated' UNION SELECT consolidated_into FROM persona_governance_baseline WHERE persona_id=?1 UNION SELECT persona_id FROM persona_governance_baseline WHERE consolidated_into=?1").map_err(|e|e.to_string())?;
            let neighbors = q
                .query_map([&id], |r| r.get::<_, String>(0))
                .map_err(|e| e.to_string())?
                .collect::<Result<Vec<_>, _>>()
                .map_err(|e| e.to_string())?;
            pending.extend(neighbors.into_iter().filter(|id| !ids.contains(id)));
        }
        let old_roots = ids
            .iter()
            .map(|id| self.review_root(id))
            .collect::<Result<BTreeSet<_>, _>>()?;
        let mut events = Vec::new();
        for id in &ids {
            let mut q=self.db.prepare("SELECT kind,target_id,other_id,ts_ms,origin_store_id,origin_seq,payload_json FROM persona_governance_evidence WHERE target_id=?1").map_err(|e|e.to_string())?;
            let rows = q
                .query_map([id], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, Option<String>>(2)?,
                        r.get::<_, i64>(3)?,
                        r.get::<_, String>(4)?,
                        r.get::<_, i64>(5)?,
                        r.get::<_, String>(6)?,
                    ))
                })
                .map_err(|e| e.to_string())?
                .collect::<Result<Vec<_>, _>>()
                .map_err(|e| e.to_string())?;
            for (kind, target, other, ts, origin, seq, payload) in rows {
                events.push(Event {
                    kind,
                    target,
                    other,
                    marker: (ts, origin, seq),
                    payload: serde_json::from_str(&payload).map_err(|e| e.to_string())?,
                });
            }
        }
        events.sort_by(|a, b| a.marker.cmp(&b.marker));
        let mut states: BTreeMap<String, State> = ids
            .iter()
            .map(|id| (id.clone(), State::default()))
            .collect();
        for id in &ids {
            let parent: Option<String> = self
                .db
                .query_row(
                    "SELECT consolidated_into FROM persona_governance_baseline WHERE persona_id=?1",
                    [id],
                    |r| r.get(0),
                )
                .optional()
                .map_err(|e| e.to_string())?;
            if let Some(parent) = parent {
                states.get_mut(id).unwrap().parent = Some(parent);
            }
        }
        for event in events {
            let id = root(&states, &event.target);
            match event.kind.as_str() {
                "HonorRoleSet" => {
                    states.get_mut(&id).unwrap().role =
                        PersonaRoleTier::parse(event.payload["role"].as_str().unwrap())?;
                    states.get_mut(&id).unwrap().role_marker = event.marker;
                }
                "HonorRetired" => {
                    states.get_mut(&id).unwrap().retired =
                        event.payload["retired"].as_bool().unwrap()
                }
                "SupervisorWhammy" => {
                    let state = states.get_mut(&id).unwrap();
                    state.whammies = state
                        .whammies
                        .checked_add(1)
                        .ok_or("Whammy count overflow")?;
                    state.whammy = state.whammy.clone().max(event.marker);
                }
                "HonorConsolidated" => {
                    let into = root(&states, event.other.as_deref().unwrap());
                    // Concurrent inverse edges become an already-merged no-op in canonical order.
                    if id == into {
                        continue;
                    }
                    let old = states[&id].clone();
                    let target = states.get_mut(&into).unwrap();
                    target.role = PersonaRoleTier::parse(event.payload["role"].as_str().unwrap())?;
                    target.role_marker = event.marker;
                    target.retired |= old.retired;
                    target.whammies = target
                        .whammies
                        .checked_add(old.whammies)
                        .ok_or("Whammy count overflow")?;
                    target.whammy = target.whammy.clone().max(old.whammy);
                    states.get_mut(&id).unwrap().parent = Some(into);
                }
                _ => unreachable!(),
            }
        }
        let canonical = root(&states, start);
        let final_state = &states[&canonical];
        let mut needs_projection = old_roots.len() > 1 || !old_roots.contains(&canonical);
        for id in &ids {
            if id == &canonical {
                continue;
            }
            self.db.execute("UPDATE personas SET consolidated_into=?2,status='consolidated',whammy_count=0 WHERE persona_id=?1",params![id,canonical]).map_err(|e|e.to_string())?;
        }
        let old: (String,bool,i64)=self.db.query_row("SELECT role_tier,retired_by_operator,whammy_count FROM personas WHERE persona_id=?1",[&canonical],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).map_err(|e|e.to_string())?;
        needs_projection |= old.0 != final_state.role.as_str();
        self.db.execute("UPDATE personas SET consolidated_into=NULL,role_tier=?2,retired_by_operator=?3,whammy_count=?4,status=CASE WHEN status='consolidated' THEN 'retired' ELSE status END WHERE persona_id=?1",params![canonical,final_state.role.as_str(),final_state.retired,final_state.whammies]).map_err(|e|e.to_string())?;
        self.db.execute("INSERT INTO persona_governance_markers VALUES(?1,'HonorRoleSet',?2,?3,?4) ON CONFLICT(persona_root_id,kind) DO UPDATE SET ts_ms=excluded.ts_ms,origin_store_id=excluded.origin_store_id,origin_seq=excluded.origin_seq",params![canonical,final_state.role_marker.0,final_state.role_marker.1,final_state.role_marker.2]).map_err(|e|e.to_string())?;
        let previous:Option<Marker>=self.db.query_row("SELECT ts_ms,origin_store_id,origin_seq FROM persona_whammy_markers WHERE persona_root_id=?1",[&canonical],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional().map_err(|e|e.to_string())?;
        needs_projection |= previous.as_ref() != Some(&final_state.whammy);
        self.db.execute("INSERT INTO persona_whammy_markers VALUES(?1,?2,?3,?4) ON CONFLICT(persona_root_id) DO UPDATE SET ts_ms=excluded.ts_ms,origin_store_id=excluded.origin_store_id,origin_seq=excluded.origin_seq",params![canonical,final_state.whammy.0,final_state.whammy.1,final_state.whammy.2]).map_err(|e|e.to_string())?;
        for old in old_roots {
            if old != canonical {
                self.db
                    .execute(
                        "UPDATE persona_active_leases SET persona_id=?2 WHERE persona_id=?1",
                        params![old, canonical],
                    )
                    .map_err(|e| e.to_string())?;
                self.replay_consolidated_roots(&old, &canonical)?;
            }
        }
        self.db.execute("UPDATE personas SET status='active' WHERE persona_id=?1 AND EXISTS(SELECT 1 FROM persona_active_leases WHERE persona_id=?1)",[&canonical]).map_err(|e|e.to_string())?;
        if needs_projection {
            self.reproject_supervisor(&canonical)?;
        }
        Ok(())
    }
}

impl PersonaStore {
    /// New Whammies and already-projected role changes use retained markers directly.
    pub(crate) fn apply_monotonic_governance(&self, ev: &Value, p: &Value) -> Result<bool, String> {
        let kind = ev["kind"].as_str().unwrap();
        if !matches!(kind, "SupervisorWhammy" | "HonorRoleSet") {
            return Ok(false);
        }
        let root = self.review_root(ev["persona_id"].as_str().unwrap())?;
        let marker = (
            ev["ts_ms"].as_i64().unwrap(),
            ev["origin_store_id"].as_str().unwrap().to_owned(),
            ev["origin_seq"].as_i64().unwrap(),
        );
        if kind == "SupervisorWhammy" {
            self.db
                .execute(
                    "UPDATE personas SET whammy_count=whammy_count+1 WHERE persona_id=?1",
                    [&root],
                )
                .map_err(|e| e.to_string())?;
            let changed=self.db.execute("INSERT INTO persona_whammy_markers VALUES(?1,?2,?3,?4) ON CONFLICT(persona_root_id) DO UPDATE SET ts_ms=excluded.ts_ms,origin_store_id=excluded.origin_store_id,origin_seq=excluded.origin_seq WHERE (excluded.ts_ms,excluded.origin_store_id,excluded.origin_seq)>(persona_whammy_markers.ts_ms,persona_whammy_markers.origin_store_id,persona_whammy_markers.origin_seq)",params![root,marker.0,marker.1,marker.2]).map_err(|e|e.to_string())?;
            if changed > 0 {
                self.reproject_supervisor(&root)?;
            }
            return Ok(true);
        }
        let old:Option<Marker>=self.db.query_row("SELECT ts_ms,origin_store_id,origin_seq FROM persona_governance_markers WHERE persona_root_id=?1 AND kind='HonorRoleSet'",[&root],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional().map_err(|e|e.to_string())?;
        let Some(old) = old else { return Ok(false) };
        if marker > old {
            self.db
                .execute(
                    "UPDATE personas SET role_tier=?2 WHERE persona_id=?1",
                    params![root, p["role"].as_str()],
                )
                .map_err(|e| e.to_string())?;
            self.db.execute("UPDATE persona_governance_markers SET ts_ms=?2,origin_store_id=?3,origin_seq=?4 WHERE persona_root_id=?1 AND kind='HonorRoleSet'",params![root,marker.0,marker.1,marker.2]).map_err(|e|e.to_string())?;
            self.reproject_supervisor(&root)?;
        }
        Ok(true)
    }
}
