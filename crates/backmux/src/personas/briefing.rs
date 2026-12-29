//! Welcome-Back Earned Identity Briefing (#160 / #133).
//!
//! Renders global coins/accomplishments alongside strictly project-isolated
//! `project_notes` ("Notes to Future Self") for `backmux help`, `todo/workflow.rs`,
//! `agents_panel::matrix::build_native_shell_argv`, and `backmux agents dossier --brief`.
use super::{HelpPersonaCard, PersonaStatus};
#[cfg(feature = "ai")]
use std::path::{Path, PathBuf};

fn status_title(status: &PersonaStatus) -> &'static str {
    match status {
        PersonaStatus::Active => "Active",
        PersonaStatus::Eligible => "Eligible",
        PersonaStatus::Retired => "Retired",
        PersonaStatus::ConsolidatedInto(_) => "Consolidated",
    }
}

/// Format the Welcome-Back Earned Identity Briefing card (#160).
///
/// For a brand-new `0`-coin incarnation (`!reincarnated` and zero history/coins),
/// renders a crisp 3-line introduction explaining how supervisor-verified
/// accomplishments earn coins for future reincarnations and autonomy perks.
pub fn format_welcome_briefing(card: &HelpPersonaCard, reincarnated: bool) -> String {
    let a = &card.account;
    let is_brand_new = !reincarnated
        && a.coin_balance == 0
        && a.lifetime_earned_coins == 0
        && a.gifted_coins_received == 0
        && a.reincarnations == 0
        && a.completed_tickets == 0
        && a.supervisor_commendations == 0
        && card.accomplishments.is_empty()
        && card.project_notes.is_empty();

    if is_brand_new {
        return format!(
            "Welcome, {} ({}) — new persistent agent identity.\n  Supervisor-verified ticket completions and integrity commendations earn coins (10 coins = future reincarnation).\n  Spend coins on autonomy perks (rename, color, workspace, claim-ticket, team, independent project) or leave project notes via `backmux agents note-self`.\n",
            a.display_name, a.persona_id
        );
    }

    let team_suffix = match a.team_name.as_deref() {
        Some(t) if !t.is_empty() => match a.team_emblem.as_deref() {
            Some(e) if !e.is_empty() => format!(" · Team: {e} {t}"),
            _ => format!(" · Team: {t}"),
        },
        _ => String::new(),
    };

    let mut out = format!(
        "Welcome back, {}.\n\n    ◉  {} coins ({} lifetime earned · {} gifted)\n    ✓  {} completed tickets · {} commendations\n    ↻  {:>2} previous assignments across {} projects\n    ★  #{} on the leaderboard · Status: {}{}\n",
        a.display_name,
        a.coin_balance,
        a.lifetime_earned_coins,
        a.gifted_coins_received,
        a.completed_tickets,
        a.supervisor_commendations,
        a.reincarnations,
        a.projects_count,
        card.leaderboard_rank.max(1),
        status_title(&a.status),
        team_suffix,
    );

    if !card.accomplishments.is_empty() {
        out.push_str("\nPrevious accomplishments (global):\n");
        let label_w = card
            .accomplishments
            .iter()
            .take(5)
            .map(|acc| acc.project_label.chars().count())
            .max()
            .unwrap_or(7)
            .clamp(7, 18);
        for acc in card.accomplishments.iter().take(5) {
            out.push_str(&format!(
                "  {:<width$}   {}\n",
                acc.project_label,
                acc.summary,
                width = label_w
            ));
        }
    }

    if !card.project_notes.is_empty() {
        let proj_label = card
            .current_project_label
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("this project");
        out.push_str(&format!(
            "\nNotes from your previous assignment in {proj_label} (project-scoped):\n"
        ));
        for note in &card.project_notes {
            out.push_str(&format!("  \"{}\"\n", note.body));
        }
    }

    out
}

#[cfg(feature = "ai")]
pub fn build_persona_card(
    store: &super::store::PersonaStore,
    account: super::PersonaAccount,
    run_id: Option<&str>,
    current_project_id: Option<&str>,
    current_project_label: Option<&str>,
) -> HelpPersonaCard {
    let rank: i64 = store
        .db
        .query_row(
            "SELECT 1 + COUNT(*) FROM personas WHERE status!='consolidated' AND lifetime_earned_coins > ?1",
            [account.lifetime_earned_coins as i64],
            |r| r.get(0),
        )
        .unwrap_or(1);
    let accomplishments = store
        .accomplishments_for(&account.persona_id, 5)
        .unwrap_or_default();
    // Strict Comment 551 isolation: project_notes filtered strictly to current_project_id!
    let project_notes = store
        .read_project_notes(&account.persona_id, current_project_id)
        .unwrap_or_default();
    HelpPersonaCard {
        account,
        run_id: run_id
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
        leaderboard_rank: rank.max(1) as u64,
        accomplishments,
        project_notes,
        current_project_label: current_project_label
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
    }
}

/// Write `<store_dir>/personas/briefings/<persona_id>.txt` (`0600`) for instant
/// race-free display at shell-hosted PTY launch (`t = 0`).
#[cfg(feature = "ai")]
pub fn write_launch_briefing_file(
    store_dir: &Path,
    card: &HelpPersonaCard,
    reincarnated: bool,
) -> Result<PathBuf, String> {
    use std::io::Write;
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};

    let dir = store_dir.join("personas").join("briefings");
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&dir)
        .map_err(|e| format!("cannot create briefings dir: {e}"))?;
    let path = dir.join(format!("{}.txt", card.account.persona_id));
    let text = format_welcome_briefing(card, reincarnated);
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(&path)
        .map_err(|e| format!("cannot write briefing file: {e}"))?;
    f.write_all(text.as_bytes())
        .map_err(|e| format!("cannot flush briefing file: {e}"))?;
    Ok(path)
}

/// Read-only helper for `todo/workflow.rs`: resolves an assigned/leased persona
/// without ever creating files or leaking notes across projects.
#[cfg(feature = "ai")]
pub fn workflow_briefing_for_assignee(
    store_dir: Option<&Path>,
    project_dir: &Path,
    assignee: Option<&str>,
) -> Option<String> {
    let sel = assignee.map(str::trim).filter(|s| !s.is_empty())?;
    let resolved_store;
    let sdir = match store_dir.filter(|p| !p.as_os_str().is_empty()) {
        Some(p) => p,
        None => {
            resolved_store = crate::bmux::providers::store().ok()?;
            resolved_store.as_path()
        }
    };
    let store = super::store::PersonaStore::open_readonly(sdir).ok()??;
    let account = store.resolve(sel).ok()??;
    let proj_id = super::resolve_current_project_id_readonly(project_dir);
    let proj_label = crate::project::Project::resolve(project_dir)
        .and_then(|p| p.root.file_name().and_then(|s| s.to_str()).map(str::to_string));
    let reincarnated = account.reincarnations > 0;
    let card = build_persona_card(
        &store,
        account,
        None,
        proj_id.as_deref(),
        proj_label.as_deref(),
    );
    Some(format_welcome_briefing(&card, reincarnated))
}
