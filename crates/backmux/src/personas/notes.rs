//! Accomplishments search and strictly project-scoped self-notes ("Notes to Future Self") (#133).
use super::help_read::{read_accomplishments, read_project_notes_conn, row_to_acc};
use super::store::PersonaStore;
use super::{
    now_ms, AccomplishmentRecord, PersonaAccount, SelfNoteRecord, MAX_PROJECT_NOTES_RING,
    MAX_SELF_NOTE_CHARS,
};
use rusqlite::params;

impl PersonaStore {
    pub fn accomplishments_for(
        &self,
        persona_id: &str,
        limit: usize,
    ) -> Result<Vec<AccomplishmentRecord>, String> {
        read_accomplishments(&self.db, persona_id, limit)
    }

    pub fn search_accomplishments(
        &self,
        keywords: &str,
        limit: usize,
    ) -> Result<Vec<(PersonaAccount, AccomplishmentRecord)>, String> {
        let pat = format!("%{}%", keywords.trim().to_ascii_lowercase());
        let mut q = self
            .db
            .prepare(
                "SELECT id,persona_id,earned_by_persona_id,project_id,project_label,issue_id,award_kind,supervisor_id,summary,created_ms
                 FROM persona_accomplishments
                 WHERE lower(summary) LIKE ?1 OR lower(project_label) LIKE ?1
                 ORDER BY id DESC LIMIT ?2",
            )
            .map_err(|e| e.to_string())?;
        let accs = q
            .query_map(params![pat, limit.clamp(1, 100) as i64], row_to_acc)
            .map_err(|e| e.to_string())?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        for a in accs {
            if let Some(p) = self.get_by_id(&a.persona_id)? {
                out.push((p, a));
            }
        }
        Ok(out)
    }

    /// Record a strictly project-scoped "Note to Future Self" (bounded ring of latest 3 per project).
    pub fn record_self_note(
        &self,
        project_id: &str,
        persona_id: &str,
        raw_body: &str,
        actor_id: &str,
    ) -> Result<SelfNoteRecord, String> {
        if project_id.trim().is_empty() {
            return Err("Notes to Future Self require an active project_id.".into());
        }
        let body = crate::agent_text::sanitize_agent_text(raw_body)
            .replace(['\r', '\n'], " ")
            .trim()
            .chars()
            .take(MAX_SELF_NOTE_CHARS)
            .collect::<String>();
        if body.is_empty() {
            return Err("Self-note text must not be empty.".into());
        }
        let ts = now_ms();
        self.transaction(|| {
            if self.get_by_id(persona_id)?.is_none() {
                return Err(format!("Unknown persona '{persona_id}'."));
            }
            self.db
                .execute(
                    "INSERT INTO persona_project_notes(project_id,persona_id,body,created_ms) VALUES(?1,?2,?3,?4)",
                    params![project_id, persona_id, body, ts],
                )
                .map_err(|e| e.to_string())?;
            let id = self.db.last_insert_rowid();
            self.db
                .execute(
                    "DELETE FROM persona_project_notes
                     WHERE project_id=?1 AND persona_id=?2
                       AND id NOT IN (
                         SELECT id FROM persona_project_notes
                         WHERE project_id=?1 AND persona_id=?2
                         ORDER BY id DESC LIMIT ?3
                       )",
                    params![project_id, persona_id, MAX_PROJECT_NOTES_RING as i64],
                )
                .map_err(|e| e.to_string())?;
            self.append_event(
                "SelfNoteRecorded",
                persona_id,
                None,
                Some(project_id),
                None,
                0,
                0,
                actor_id,
                Some(&body),
                None,
            )?;
            Ok(SelfNoteRecord {
                id,
                project_id: project_id.to_string(),
                persona_id: persona_id.to_string(),
                body,
                created_ms: ts,
            })
        })
    }

    /// Read self-notes filtered strictly to `caller_current_project_id` (empty if `None`).
    pub fn read_project_notes(
        &self,
        persona_id: &str,
        caller_current_project_id: Option<&str>,
    ) -> Result<Vec<SelfNoteRecord>, String> {
        read_project_notes_conn(&self.db, persona_id, caller_current_project_id)
    }
}
