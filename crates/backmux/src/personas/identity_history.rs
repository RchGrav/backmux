//! Indexed historical names preserve reviewer independence across free renames.
use super::store::PersonaStore;
impl PersonaStore {
    pub(crate) fn ensure_identity_history_schema(&self) -> Result<(), String> {
        let existed:bool=self.db.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='persona_identity_history')",[],|r|r.get(0)).map_err(|e|e.to_string())?;
        self.db.execute_batch("CREATE TABLE IF NOT EXISTS persona_identity_history(alias TEXT COLLATE NOCASE NOT NULL,persona_id TEXT NOT NULL,kind TEXT NOT NULL,PRIMARY KEY(alias,persona_id,kind));
            CREATE INDEX IF NOT EXISTS persona_identity_history_root ON persona_identity_history(persona_id);
            CREATE TRIGGER IF NOT EXISTS persona_identity_created AFTER INSERT ON personas BEGIN
              INSERT OR IGNORE INTO persona_identity_history VALUES(NEW.display_name,NEW.persona_id,'name'); END;
            CREATE TRIGGER IF NOT EXISTS persona_identity_renamed AFTER UPDATE OF display_name ON personas BEGIN
              INSERT OR IGNORE INTO persona_identity_history VALUES(OLD.display_name,OLD.persona_id,'name');
              INSERT OR IGNORE INTO persona_identity_history VALUES(NEW.display_name,NEW.persona_id,'name'); END;
            CREATE TRIGGER IF NOT EXISTS persona_identity_leased AFTER INSERT ON persona_active_leases BEGIN
              INSERT OR IGNORE INTO persona_identity_history VALUES(NEW.run_id,NEW.persona_id,'run');
              INSERT OR IGNORE INTO persona_identity_history SELECT NEW.harness_thread_id,NEW.persona_id,'thread' WHERE NEW.harness_thread_id IS NOT NULL AND NEW.harness_thread_id!=''; END;
            CREATE TRIGGER IF NOT EXISTS persona_identity_lease_updated AFTER UPDATE OF run_id,harness_thread_id ON persona_active_leases BEGIN
              INSERT OR IGNORE INTO persona_identity_history VALUES(NEW.run_id,NEW.persona_id,'run');
              INSERT OR IGNORE INTO persona_identity_history SELECT NEW.harness_thread_id,NEW.persona_id,'thread' WHERE NEW.harness_thread_id IS NOT NULL AND NEW.harness_thread_id!=''; END;") .map_err(|e|e.to_string())?;
        if !existed {
            self.db.execute_batch("INSERT OR IGNORE INTO persona_identity_history SELECT display_name,persona_id,'name' FROM personas;
              INSERT OR IGNORE INTO persona_identity_history SELECT run_id,persona_id,'run' FROM persona_active_leases;
              INSERT OR IGNORE INTO persona_identity_history SELECT harness_thread_id,persona_id,'thread' FROM persona_active_leases WHERE harness_thread_id IS NOT NULL AND harness_thread_id!='';
              INSERT OR IGNORE INTO persona_identity_history SELECT memo,persona_id,'name' FROM persona_events WHERE kind IN ('AliasChanged','PersonaCreated') AND memo IS NOT NULL AND memo!='';") .map_err(|e|e.to_string())?;
        }
        Ok(())
    }
    pub(crate) fn historical_persona_id(&self, alias: &str) -> Result<Option<String>, String> {
        if !self.has_honor_cols {
            return Ok(None);
        }
        let mut q=self.db.prepare("SELECT DISTINCT persona_id FROM persona_identity_history WHERE alias=?1 COLLATE NOCASE AND kind IN ('name','run')").map_err(|e|e.to_string())?;
        let ids = q
            .query_map([alias], |r| r.get::<_, String>(0))
            .map_err(|e| e.to_string())?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|e| e.to_string())?;
        let mut root = None;
        for id in ids {
            let next = self.review_root(&id)?;
            if root.as_ref().is_some_and(|old| old != &next) {
                return Err(
                    "Historical persona selector is ambiguous; use its immutable persona_id".into(),
                );
            }
            root = Some(next);
        }
        Ok(root)
    }
}
