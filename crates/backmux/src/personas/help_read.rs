//! Strictly read-only `backmux help` dossier query, active-lease lookup for
//! `Runner::participant()`, and project-scoped self-note helpers (#133).
use super::store::PersonaStore;
use super::{AccomplishmentRecord, HelpPersonaCard, SelfNoteRecord, MAX_PROJECT_NOTES_RING};
use rusqlite::{params, Connection, OptionalExtension};
use std::path::Path;

/// A fixed-size singleton probe preserves historical note namespaces in existing stores.
pub(crate) fn retained_project_id(store_dir: &Path, scope: &str) -> Option<String> {
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    let tasks = store_dir.join("tasks");
    let meta = tasks.symlink_metadata().ok()?;
    if !meta.is_dir() || meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o077 != 0 {
        return None;
    }
    let path = tasks.canonicalize().ok()?.join(format!("{scope}.sqlite"));
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(&path)
        .ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o077 != 0 {
        return None;
    }
    drop(file);
    let db = Connection::open_with_flags(
        path,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )
    .ok()?;
    db.busy_timeout(std::time::Duration::ZERO).ok()?;
    db.query_row(
        "SELECT project_id FROM todo_sync_meta WHERE singleton=1",
        [],
        |r| r.get::<_, Option<String>>(0),
    )
    .optional()
    .ok()
    .flatten()
    .flatten()
    .filter(|id| !id.trim().is_empty())
}

pub(crate) fn row_to_acc(r: &rusqlite::Row<'_>) -> rusqlite::Result<AccomplishmentRecord> {
    Ok(AccomplishmentRecord {
        id: r.get(0)?,
        persona_id: r.get(1)?,
        earned_by_persona_id: r.get(2)?,
        project_id: r.get(3)?,
        project_label: r.get(4)?,
        issue_id: r.get(5)?,
        award_kind: r.get(6)?,
        supervisor_id: r.get(7)?,
        summary: r.get(8)?,
        created_ms: r.get(9)?,
    })
}

pub(crate) fn read_accomplishments(
    db: &Connection,
    persona_id: &str,
    limit: usize,
) -> Result<Vec<AccomplishmentRecord>, String> {
    let mut q = db
        .prepare(
            "SELECT id,persona_id,earned_by_persona_id,project_id,project_label,issue_id,award_kind,supervisor_id,summary,created_ms
             FROM persona_accomplishments WHERE persona_id=?1 ORDER BY id DESC LIMIT ?2",
        )
        .map_err(|e| e.to_string())?;
    let rows = q
        .query_map(params![persona_id, limit as i64], row_to_acc)
        .map_err(|e| e.to_string())?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(|e| e.to_string())?;
    Ok(rows)
}

/// Strictly project-scoped diary/self-note query (Comment 551):
/// Returns empty whenever `caller_current_project_id` is `None` or empty, and
/// filters strictly to `WHERE persona_id=?1 AND project_id=?2`.
pub(crate) fn read_project_notes_conn(
    db: &Connection,
    persona_id: &str,
    caller_current_project_id: Option<&str>,
) -> Result<Vec<SelfNoteRecord>, String> {
    let Some(pid) = caller_current_project_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return Ok(Vec::new());
    };
    let mut q = db
        .prepare(
            "SELECT id,project_id,persona_id,body,created_ms
             FROM persona_project_notes
             WHERE persona_id=?1 AND project_id=?2
             ORDER BY id DESC LIMIT ?3",
        )
        .map_err(|e| e.to_string())?;
    let rows = q
        .query_map(
            params![persona_id, pid, MAX_PROJECT_NOTES_RING as i64],
            |r| {
                Ok(SelfNoteRecord {
                    id: r.get(0)?,
                    project_id: r.get(1)?,
                    persona_id: r.get(2)?,
                    body: r.get(3)?,
                    created_ms: r.get(4)?,
                })
            },
        )
        .map_err(|e| e.to_string())?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(|e| e.to_string())?;
    Ok(rows)
}

impl PersonaStore {
    /// Merge two bounded indexed rings, never searching unrelated projects or history.
    pub fn read_project_notes_for_ids(
        &self,
        persona_id: &str,
        ids: &[String],
    ) -> Result<Vec<SelfNoteRecord>, String> {
        let mut notes = Vec::with_capacity(MAX_PROJECT_NOTES_RING * 2);
        for (index, id) in ids.iter().take(2).enumerate() {
            if index == 0 || id != &ids[0] {
                notes.extend(read_project_notes_conn(&self.db, persona_id, Some(id))?);
            }
        }
        notes.sort_unstable_by_key(|note| std::cmp::Reverse(note.id));
        notes.truncate(MAX_PROJECT_NOTES_RING);
        Ok(notes)
    }
}

pub(crate) fn read_help_card_for_projects(
    store_dir: &Path,
    run_id: Option<&str>,
    persona_id: Option<&str>,
    ids: &[String],
) -> Option<HelpPersonaCard> {
    let store = PersonaStore::open_readonly(store_dir).ok()??;
    read_help_card_with_note_ids(&store, run_id, persona_id, ids)
}

fn read_help_card_with_note_ids(
    store: &PersonaStore,
    run_id: Option<&str>,
    persona_id: Option<&str>,
    ids: &[String],
) -> Option<HelpPersonaCard> {
    let mut card = read_help_card(store, run_id, persona_id, None)?;
    card.project_notes = store
        .read_project_notes_for_ids(&card.account.persona_id, ids)
        .ok()?;
    card.current_project_label = card
        .accomplishments
        .iter()
        .find(|acc| ids.iter().take(2).any(|id| id == &acc.project_id))
        .map(|acc| acc.project_label.clone());
    Some(card)
}

/// Strictly read-only active-lease lookup (`run_id -> persona_id`) for `Runner::participant()`.
/// NEVER creates directories, lock files, or database files when absent.
pub(crate) fn lookup_active_persona_id(store_dir: &Path, run_id: &str) -> Option<String> {
    let rid = run_id.trim();
    if store_dir.as_os_str().is_empty() || rid.is_empty() {
        return None;
    }
    let store = PersonaStore::open_readonly(store_dir).ok()??;
    store
        .db
        .query_row(
            if store.has_honor_cols { "SELECT persona_id FROM persona_active_leases WHERE run_id=?1 COLLATE NOCASE" } else { "SELECT persona_id FROM persona_active_leases WHERE run_id=?1" },
            [rid],
            |r| r.get::<_, String>(0),
        )
        .optional()
        .ok()
        .flatten()
}

/// Strictly read-only returning-agent dossier query for `backmux help` (Comment 551).
/// Uses shared read-only access (zero `SQLITE_BUSY` vs concurrent writers) and
/// NEVER creates directories, lock files, or database files when absent!
pub fn read_only_help_card(
    store_dir: &Path,
    run_id: Option<&str>,
    env_persona_id: Option<&str>,
    current_project_id: Option<&str>,
) -> Option<HelpPersonaCard> {
    let store = PersonaStore::open_readonly(store_dir).ok()??;
    read_help_card(&store, run_id, env_persona_id, current_project_id)
}

fn read_help_card(
    store: &PersonaStore,
    run_id: Option<&str>,
    env_persona_id: Option<&str>,
    current_project_id: Option<&str>,
) -> Option<HelpPersonaCard> {
    let db = &store.db;

    // Prefer bound run_id lease over environment hint so real process identity always wins.
    let pid = run_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .and_then(|rid| {
            db.query_row(
                if store.has_honor_cols { "SELECT persona_id FROM persona_active_leases WHERE run_id=?1 COLLATE NOCASE" } else { "SELECT persona_id FROM persona_active_leases WHERE run_id=?1" },
                [rid],
                |r| r.get::<_, String>(0),
            )
            .optional()
            .ok()
            .flatten()
        })
        .or_else(|| {
            env_persona_id
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        })?;

    let account = store.get_by_id(&pid).ok().flatten()?;

    let accomplishments = read_accomplishments(db, &account.persona_id, 1).unwrap_or_default();
    let project_notes =
        read_project_notes_conn(db, &account.persona_id, current_project_id).unwrap_or_default();
    let current_project_label = current_project_id.and_then(|cp| {
        accomplishments
            .iter()
            .find(|a| a.project_id == cp)
            .map(|a| a.project_label.clone())
    });

    Some(HelpPersonaCard {
        account,
        run_id: run_id
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
        leaderboard_rank: 0,
        accomplishments,
        project_notes,
        current_project_label,
    })
}

#[cfg(test)]
#[path = "help_read_tests.rs"]
mod tests;
