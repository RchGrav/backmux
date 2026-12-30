//! Welcome-Back Earned Identity Briefing (#160 / #133).
//!
//! Renders global coins/accomplishments alongside strictly project-isolated
//! `project_notes` ("Notes to Future Self") for `backmux help`, `todo/workflow.rs`,
//! `agents_panel::matrix::build_native_shell_argv`, and `backmux agents dossier --brief`.
use super::HelpPersonaCard;
#[cfg(feature = "ai")]
use std::path::{Path, PathBuf};

/// Round for display only. Eligibility and selection use exact integer arithmetic.
pub fn rating_label(a: &super::PersonaAccount) -> String {
    if a.evaluated_tickets == 0 {
        return "—".into();
    }
    let n = i128::from(a.total_coins);
    let d = i128::from(a.evaluated_tickets);
    let tenths = (n.abs() * 10 + d / 2) / d;
    format!(
        "{}{}.{:01}",
        if n < 0 && tenths != 0 { "-" } else { "" },
        tenths / 10,
        tenths % 10
    )
}

fn one_line(value: &str, max: usize) -> String {
    let cleaned = crate::agent_text::sanitize_agent_text(value).replace(['\r', '\n', '\t'], " ");
    use unicode_width::UnicodeWidthChar;
    let mut width = 0;
    let mut text = String::new();
    for c in cleaned.chars() {
        let next = width + c.width().unwrap_or(0);
        if next > max {
            text.push('…');
            break;
        }
        if next == max && text.len() + c.len_utf8() < cleaned.len() {
            text.push('…');
            break;
        }
        text.push(c);
        width = next;
    }
    text
}

/// A compact identity/statistics blurb, with bounded optional verified context.
pub fn format_welcome_briefing(card: &HelpPersonaCard, _reincarnated: bool) -> String {
    let a = &card.account;
    let tags = a.modifiers();
    let title = a.experience_level();
    let suffix = if tags.is_empty() {
        String::new()
    } else {
        format!(" · {}", tags.join(", "))
    };
    let greeting = format!(
        "Hello, {} ({}) · {title}{suffix}",
        a.display_name, a.persona_id
    );
    let score = a
        .last_review_score
        .map(|s| format!("{s}/5"))
        .unwrap_or_else(|| "—".into());
    let mut out = format!(
        "{}\nScore: {score} · Tickets: {} · Rating: {} · Total Coins: {}\n",
        one_line(&greeting, 79),
        a.evaluated_tickets,
        rating_label(a),
        a.total_coins
    );
    if let Some(acc) = card.accomplishments.first() {
        out.push_str(&format!("Accomplished: {}\n", one_line(&acc.summary, 65)));
    }
    if let Some(note) = card.project_notes.first() {
        out.push_str(&format!("Project note: {}\n", one_line(&note.body, 64)));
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
    build_persona_card_with_note_ids(
        store,
        account,
        run_id,
        &current_project_id
            .map(str::to_owned)
            .into_iter()
            .collect::<Vec<_>>(),
        current_project_label,
    )
}

#[cfg(feature = "ai")]
pub fn build_persona_card_with_note_ids(
    store: &super::store::PersonaStore,
    account: super::PersonaAccount,
    run_id: Option<&str>,
    project_ids: &[String],
    current_project_label: Option<&str>,
) -> HelpPersonaCard {
    let accomplishments = store
        .accomplishments_for(&account.persona_id, 1)
        .unwrap_or_default();
    // Both namespaces are derived from the same resolved checkout.
    let project_notes = store
        .read_project_notes_for_ids(&account.persona_id, project_ids)
        .unwrap_or_default();
    HelpPersonaCard {
        account,
        run_id: run_id
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
        leaderboard_rank: 0,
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
    let proj_ids = super::resolve_project_note_ids_readonly(project_dir, sdir);
    let proj_label = crate::project::Project::resolve(project_dir).and_then(|p| {
        p.root
            .file_name()
            .and_then(|s| s.to_str())
            .map(str::to_string)
    });
    let reincarnated = account.reincarnations > 0;
    let card =
        build_persona_card_with_note_ids(&store, account, None, &proj_ids, proj_label.as_deref());
    Some(format_welcome_briefing(&card, reincarnated))
}
