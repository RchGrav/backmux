//! Operator-origin governance with immutable evidence and deterministic replay.
use super::{store::PersonaStore, PersonaAccount, PersonaRoleTier};
use rusqlite::{params, OptionalExtension};
use serde_json::{json, Value};

impl PersonaStore {
    pub fn honor_set_role(
        &self,
        selector: &str,
        role: &str,
        actor: &str,
    ) -> Result<PersonaAccount, String> {
        let role = PersonaRoleTier::parse(role)?;
        let p = self.resolve_root_account(selector)?;
        self.write_governance(
            "HonorRoleSet",
            &p.persona_id,
            None,
            actor,
            json!({"role":role.as_str()}),
        )
    }
    pub fn honor_retire(
        &self,
        selector: &str,
        retired: bool,
        actor: &str,
    ) -> Result<PersonaAccount, String> {
        let p = self.resolve_root_account(selector)?;
        self.write_governance(
            "HonorRetired",
            &p.persona_id,
            None,
            actor,
            json!({"retired":retired}),
        )
    }
    pub fn honor_whammy(
        &self,
        selector: &str,
        actor: &str,
        reason: &str,
    ) -> Result<PersonaAccount, String> {
        if reason.trim().is_empty() {
            return Err("Provide a concrete reason for the Whammy".into());
        }
        let p = self.resolve_root_account(selector)?;
        if p.role_tier != PersonaRoleTier::Supervisor {
            return Err("Whammy requires a supervisor persona".into());
        }
        self.write_governance(
            "SupervisorWhammy",
            &p.persona_id,
            None,
            actor,
            json!({"reason":reason}),
        )
    }
    pub fn honor_consolidate(
        &self,
        from: &str,
        into: &str,
        role: Option<&str>,
        actor: &str,
    ) -> Result<PersonaAccount, String> {
        let source = self.resolve_root_account(from)?;
        let target = self.resolve_root_account(into)?;
        if source.persona_id == target.persona_id {
            return Err("Consolidation needs two distinct persona roots".into());
        }
        let role = match role {
            Some(r) => PersonaRoleTier::parse(r)?,
            None if source.role_tier == target.role_tier => target.role_tier,
            None => {
                return Err("Choose --role explicitly when consolidating different roles".into())
            }
        };
        self.write_governance(
            "HonorConsolidated",
            &source.persona_id,
            Some(&target.persona_id),
            actor,
            json!({"role":role.as_str()}),
        )
    }
    fn write_governance(
        &self,
        kind: &str,
        target: &str,
        other: Option<&str>,
        actor: &str,
        payload: Value,
    ) -> Result<PersonaAccount, String> {
        self.transaction(|| {
            let seq=self.append_event(kind,target,other,None,None,0,0,actor,payload["reason"].as_str(),Some(&payload.to_string()))?;
            let ev=self.db.query_row("SELECT ts_ms,origin_store_id,origin_seq FROM persona_events WHERE seq=?1",[seq],|r|Ok(json!({"kind":kind,"persona_id":target,"counterparty_id":other,"ts_ms":r.get::<_,i64>(0)?,"origin_store_id":r.get::<_,String>(1)?,"origin_seq":r.get::<_,i64>(2)?}))).map_err(|e|e.to_string())?;
            self.apply_honor_governance(&ev,&payload)?;
            self.seal_honor_event(seq)?;
            self.resolve_root_account(other.unwrap_or(target))
        })
    }
    pub(crate) fn apply_honor_governance(&self, ev: &Value, p: &Value) -> Result<(), String> {
        let kind = ev["kind"].as_str().ok_or("Missing governance kind")?;
        let raw = ev["persona_id"]
            .as_str()
            .ok_or("Missing governance target")?;
        if !matches!(kind, "HonorRenamed" | "AliasChanged") {
            self.ensure_honor_governance_schema()?;
            if self.retain_governance(ev, p)? && !self.apply_monotonic_governance(ev, p)? {
                self.replay_governance_component(raw)?;
            }
            return Ok(());
        }
        let root = self.review_root(raw)?;
        let ts = ev["ts_ms"].as_i64().ok_or("Missing governance timestamp")?;
        let origin = ev["origin_store_id"]
            .as_str()
            .ok_or("Missing governance origin")?;
        let seq = ev["origin_seq"]
            .as_i64()
            .ok_or("Missing governance sequence")?;
        let name = p["name"]
            .as_str()
            .or_else(|| ev["memo"].as_str())
            .ok_or("Missing display name")?;
        if !super::perks::valid_custom_alias(name) {
            return Err("Display names must match ^[a-z]{1,7}_[a-z]{1,7}$".into());
        }
        self.db.execute("INSERT OR IGNORE INTO persona_identity_history VALUES(?1,?2,'name')",params![name,raw]).map_err(|e|e.to_string())?;
        let previous:Option<(i64,String,i64)>=self.db.query_row("SELECT ts_ms,origin_store_id,origin_seq FROM persona_governance_markers WHERE persona_root_id=?1 AND kind='AliasChanged'",[&root],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional().map_err(|e|e.to_string())?;
        if previous.is_some_and(|old| old >= (ts, origin.to_owned(), seq)) {
            return Ok(());
        }
        let used:bool=self.db.query_row("SELECT EXISTS(SELECT 1 FROM personas WHERE display_name=?1 COLLATE NOCASE AND persona_id!=?2 AND status!='consolidated')",params![name,root],|r|r.get(0)).map_err(|e|e.to_string())?;
        if used {
            return Err("Display name already belongs to another persona".into());
        }
        self.db
            .execute(
                "UPDATE personas SET display_name=?2,is_custom_name=1 WHERE persona_id=?1",
                params![root, name],
            )
            .map_err(|e| e.to_string())?;
        self.db.execute("INSERT INTO persona_governance_markers VALUES(?1,'AliasChanged',?2,?3,?4) ON CONFLICT(persona_root_id,kind) DO UPDATE SET ts_ms=excluded.ts_ms,origin_store_id=excluded.origin_store_id,origin_seq=excluded.origin_seq",params![root,ts,origin,seq]).map_err(|e|e.to_string())?;
        Ok(())
    }
}

#[path = "honor_governance_replay.rs"]
mod replay;
#[cfg(test)]
#[path = "honor_governance_tests.rs"]
mod tests;
