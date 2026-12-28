//! Strictly read-only `backmux help` dossier query and project-scoped self-note helpers (#133).
use super::store::{ledger_path, PersonaStore};
use super::{AccomplishmentRecord, HelpPersonaCard, SelfNoteRecord, MAX_PROJECT_NOTES_RING};
use rusqlite::{params, Connection, OpenFlags, OptionalExtension};
use std::path::Path;
use std::time::Duration;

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

/// Strictly read-only returning-agent dossier query for `backmux help` (Comment 551).
/// NEVER creates directories, lock files, or database files when absent!
pub fn read_only_help_card(
    store_dir: &Path,
    run_id: Option<&str>,
    env_persona_id: Option<&str>,
    current_project_id: Option<&str>,
) -> Option<HelpPersonaCard> {
    let dir = store_dir.join("personas");
    let dir_meta = dir.symlink_metadata().ok()?;
    if !dir_meta.is_dir() {
        return None;
    }
    let path = dir.canonicalize().ok()?.join("ledger.sqlite");
    let meta = path.symlink_metadata().ok()?;
    if !meta.is_file() || meta.len() == 0 {
        return None;
    }
    let _ = ledger_path;
    let db = Connection::open_with_flags(
        &path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )
    .ok()?;
    let _ = db.busy_timeout(Duration::from_millis(50));

    let pid = env_persona_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| {
            let rid = run_id?.trim();
            if rid.is_empty() {
                return None;
            }
            db.query_row(
                "SELECT persona_id FROM persona_active_leases WHERE lower(run_id)=lower(?1)",
                [rid],
                |r| r.get::<_, String>(0),
            )
            .optional()
            .ok()
            .flatten()
        })?;

    let account = db
        .query_row(
            "SELECT persona_id,display_name,is_custom_name,custom_color,status,consolidated_into,
                    coin_balance,lifetime_earned_coins,gifted_coins_received,gifted_coins_sent,
                    reincarnations,projects_count,completed_tickets,supervisor_commendations,
                    recency_heat,skip_streak,last_selected_seq,created_ms,updated_ms
             FROM personas WHERE persona_id=?1",
            [&pid],
            PersonaStore::row_to_account,
        )
        .optional()
        .ok()
        .flatten()?;

    let rank: i64 = db
        .query_row(
            "SELECT 1 + COUNT(*) FROM personas WHERE status!='consolidated' AND lifetime_earned_coins > ?1",
            [account.lifetime_earned_coins as i64],
            |r| r.get(0),
        )
        .unwrap_or(1);

    let accomplishments = read_accomplishments(&db, &account.persona_id, 3).unwrap_or_default();
    let project_notes =
        read_project_notes_conn(&db, &account.persona_id, current_project_id).unwrap_or_default();

    Some(HelpPersonaCard {
        account,
        run_id: run_id
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
        leaderboard_rank: rank.max(1) as u64,
        accomplishments,
        project_notes,
    })
}
