//! Universal 47-harness launch detection and atomic pre-launch persona
//! reservation/rollback across `Runner::publish` (#160 / #133).
use super::briefing::{build_persona_card_with_note_ids, write_launch_briefing_file};
use super::lottery::{select_reincarnation, select_reincarnation_with_rng};
use super::perks_extra::existing_personal_workspace;
use super::store::PersonaStore;
use super::{new_persona_id, PersonaAccount, PersonaRoleTier};
use rusqlite::params;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

fn matches_any_registered_harness(word: &str) -> bool {
    let base = Path::new(word.trim_matches(['"', '\'']))
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(word)
        .trim_matches(['"', '\'']);
    if base.is_empty() || base.starts_with('-') || base.contains('=') {
        return false;
    }
    crate::agent_registry::all_harnesses().iter().any(|h| {
        h.bin.eq_ignore_ascii_case(base)
            || h.id.eq_ignore_ascii_case(base)
            || h.aliases.iter().any(|a| a.eq_ignore_ascii_case(base))
    })
}

pub(crate) fn extract_inline_env_from_argv(argv: &[String]) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    for tok in argv {
        if let Some((k, v)) = tok.split_once('=') {
            if !k.is_empty()
                && !k.starts_with('-')
                && k.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
            {
                map.insert(k.to_string(), v.to_string());
            }
        }
    }
    map
}

fn positional_args_invoke_harness(args: &[String]) -> bool {
    let mut iter = args.iter().map(String::as_str);
    while let Some(tok) = iter.next() {
        if matches!(tok, "--" | "env" | "exec" | "command") || tok.contains('=') {
            continue;
        }
        if matches!(tok, "npx" | "bunx" | "uvx" | "pnpx") {
            return iter
                .find(|a| !a.starts_with('-'))
                .is_some_and(matches_any_registered_harness);
        }
        return matches_any_registered_harness(tok);
    }
    false
}

fn shell_script_invokes_harness(script: &str, trailing_args: &[String]) -> bool {
    for segment in script.split([';', '\n', '&', '|', '(', ')']) {
        let mut words = segment
            .split_ascii_whitespace()
            .map(|w| w.trim_matches(['"', '\'', '{', '}']))
            .filter(|w| !w.is_empty());
        while let Some(w) = words.next() {
            if matches!(
                w,
                "if" | "then"
                    | "elif"
                    | "else"
                    | "fi"
                    | "do"
                    | "done"
                    | "exec"
                    | "env"
                    | "command"
                    | "nohup"
                    | "true"
                    | "false"
            ) || w.contains('=')
            {
                continue;
            }
            if matches!(w, "$@" | "$0" | "$1") {
                if positional_args_invoke_harness(trailing_args) {
                    return true;
                }
                break;
            }
            if matches!(w, "npx" | "bunx" | "uvx" | "pnpx") {
                if words
                    .find(|a| !a.starts_with('-'))
                    .is_some_and(matches_any_registered_harness)
                {
                    return true;
                }
                break;
            }
            if matches_any_registered_harness(w) {
                return true;
            }
            break;
        }
    }
    false
}

/// Detect whether `(argv, env)` launches any of the 47 curated native agent harnesses
/// directly, via explicit env markers (`BACKMUX_HARNESS`, `BACKMUX_PERSONA_LAUNCH`,
/// `BACKMUX_HARNESS_THREAD_ID`, `BACKMUX_REGISTRY_ID`), or via a shell `-c` wrapper
/// (without triggering on plain interactive `/bin/zsh` shells!).
pub fn detect_persona_harness_launch(argv: &[String], env: &BTreeMap<String, String>) -> bool {
    let inline_env = extract_inline_env_from_argv(argv);
    let get_env = |k: &str| env.get(k).or_else(|| inline_env.get(k));

    if get_env("BACKMUX_HARNESS").is_some_and(|v| !v.trim().is_empty())
        || get_env("BACKMUX_HARNESS_THREAD_ID").is_some_and(|v| !v.trim().is_empty())
        || get_env("BACKMUX_PERSONA_LAUNCH")
            .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"))
    {
        return true;
    }
    if let Some(reg) = get_env("BACKMUX_REGISTRY_ID") {
        if let Some(rest) = reg.strip_prefix("backmux-registry://native/") {
            let hid = rest.split('@').next().unwrap_or(rest);
            if matches_any_registered_harness(hid) {
                return true;
            }
        }
    }

    let Some(prog) = argv.first().map(String::as_str) else {
        return false;
    };
    if matches_any_registered_harness(prog) {
        return true;
    }
    let bin = Path::new(prog)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(prog)
        .to_ascii_lowercase();
    if bin == "env" {
        return positional_args_invoke_harness(&argv[1..]);
    }
    if matches!(bin.as_str(), "npx" | "bunx" | "uvx" | "pnpx") {
        return argv[1..]
            .iter()
            .find(|a| !a.starts_with('-'))
            .is_some_and(|a| matches_any_registered_harness(a));
    }
    if matches!(bin.as_str(), "sh" | "bash" | "zsh" | "dash") {
        for (i, arg) in argv.iter().enumerate().skip(1) {
            if arg == "--" {
                break;
            }
            let is_c_flag = arg == "-c"
                || (arg.starts_with('-')
                    && !arg.starts_with("--")
                    && arg[1..].bytes().all(|b| b.is_ascii_alphabetic())
                    && arg.ends_with('c'));
            if is_c_flag {
                if let Some(script) = argv.get(i + 1) {
                    let trailing = argv.get(i + 2..).unwrap_or(&[]);
                    return shell_script_invokes_harness(script, trailing);
                }
                return false;
            }
        }
    }
    false
}

/// Random identity digits map bijectively to lower-case letters, preserving entropy.
fn fresh_identity(
    store: &PersonaStore,
    requested: Option<&str>,
) -> Result<(String, String), String> {
    for _ in 0..16 {
        let id = new_persona_id();
        let word = |hex: &str| {
            hex.bytes()
                .map(|b| {
                    char::from(
                        b'a' + if b.is_ascii_digit() {
                            b - b'0'
                        } else {
                            b - b'a' + 10
                        },
                    )
                })
                .collect::<String>()
        };
        let generated = format!("{}_{}", word(&id[3..9]), word(&id[9..15]));
        let requested = requested
            .map(str::trim)
            .filter(|s| super::perks::valid_custom_alias(s));
        let name = if let Some(name) = requested {
            if store.resolve(name)?.is_none() {
                name.to_string()
            } else {
                generated
            }
        } else {
            generated
        };
        if store.resolve(&name)?.is_none() && store.get_by_id(&id)?.is_none() {
            return Ok((id, name));
        }
    }
    Err("Cannot allocate a unique persona name".into())
}

/// Provisional launch-time persona reservation held across `Runner::publish`.
pub struct PersonaLaunchReservation {
    pub account: PersonaAccount,
    pub reincarnated: bool,
    pub workspace_dir: Option<PathBuf>,
    pub briefing_file: Option<PathBuf>,
    pub(crate) prov_run_id: String,
    pub(crate) node_id: String,
    pub(crate) created_new: bool,
    pub(crate) had_personas_dir: bool,
    pub(crate) pre_draw_accounts: Vec<PersonaAccount>,
    pub(crate) event_seqs: Vec<i64>,
}

/// Pre-claim or reincarnate a persona before `Runner::publish`.
#[allow(clippy::too_many_arguments)]
pub fn preclaim_persona_for_launch(
    store_dir: &Path,
    node_id: &str,
    requested_name: Option<&str>,
    harness_thread_id: Option<&str>,
    explicit_persona: Option<&str>,
    current_project_id: Option<&str>,
    current_project_label: Option<&str>,
    deterministic_seed: Option<u64>,
) -> Result<PersonaLaunchReservation, String> {
    preclaim_persona_for_launch_with_note_ids(
        store_dir,
        node_id,
        requested_name,
        harness_thread_id,
        explicit_persona,
        &current_project_id
            .map(str::to_owned)
            .into_iter()
            .collect::<Vec<_>>(),
        current_project_label,
        deterministic_seed,
    )
}

/// Context-aware launch retains both stable and legacy notes for this checkout only.
#[allow(clippy::too_many_arguments)]
pub fn preclaim_persona_for_launch_with_note_ids(
    store_dir: &Path,
    node_id: &str,
    requested_name: Option<&str>,
    harness_thread_id: Option<&str>,
    explicit_persona: Option<&str>,
    project_note_ids: &[String],
    current_project_label: Option<&str>,
    deterministic_seed: Option<u64>,
) -> Result<PersonaLaunchReservation, String> {
    let had_personas_dir = store_dir.join("personas").exists();
    let prov_run_id = format!("prov_{}", new_persona_id());
    let holder_pid = Some(std::process::id() as i32);
    let store = PersonaStore::open(store_dir, true)?;

    let (account, reincarnated, created_new, pre_draw_accounts, event_seqs) =
        store.transaction(|| {
            let _ = store.reclaim_stale_leases(store_dir, node_id);
            if let Some(tid) = harness_thread_id.map(str::trim).filter(|s| !s.is_empty()) {
                if let Some(existing_pid) = store.lookup_lease_by_thread(tid)? {
                    if let Some(acct) = store.get_by_id(&existing_pid)? {
                        if let Some(exp) = explicit_persona.map(str::trim).filter(|s| !s.is_empty()) {
                            let selected = store.resolve(exp)?
                                .ok_or_else(|| format!("Unknown persona '{exp}'."))?;
                            if selected.persona_id != acct.persona_id {
                                return Err(format!(
                                    "one_persona_per_thread: harness_thread_id '{tid}' is already leased to '{}'",
                                    acct.persona_id
                                ));
                            }
                        }
                        let snap = acct.clone();
                        store.bind_active_lease_with_pid(
                            &prov_run_id,
                            &acct.persona_id,
                            node_id,
                            Some(tid),
                            holder_pid,
                        )?;
                        return Ok((
                            store.get_by_id(&acct.persona_id)?.unwrap(),
                            false,
                            false,
                            vec![snap],
                            Vec::new(),
                        ));
                    }
                }
            }
            if let Some(exp) = explicit_persona.map(str::trim).filter(|s| !s.is_empty()) {
                let acct = store
                    .resolve(exp)?
                    .ok_or_else(|| format!("Unknown persona '{exp}'."))?;
                if let Some(ref into) = acct.consolidated_into {
                    return Err(format!(
                        "Persona '{}' is consolidated into '{into}'; select '{into}' instead.",
                        acct.persona_id
                    ));
                }
                store.verify_no_conflicting_lease(
                    &acct.persona_id,
                    &prov_run_id,
                    harness_thread_id,
                )?;
                let snap = acct.clone();
                if acct.retired_by_operator {
                    return Err("persona_retired: the operator retired this persona".into());
                }
                let had_history = acct.prev_session_end_ms.is_some() || acct.evaluated_tickets > 0;
                if acct.status != super::PersonaStatus::Active && had_history
                    && acct.role_tier == PersonaRoleTier::Worker
                    && !super::lottery::has_return_rating(&acct)
                {
                    return Err("persona_not_eligible: select another idle persona".into());
                }
                store.bind_active_lease_with_pid(
                    &prov_run_id,
                    &acct.persona_id,
                    node_id,
                    harness_thread_id,
                    holder_pid,
                )?;
                return Ok((
                    store.get_by_id(&acct.persona_id)?.unwrap(),
                    had_history,
                    false,
                    vec![snap],
                    Vec::new(),
                ));
            }
            let all = store.idle_draw_candidates()?;
            if all.len() > super::lottery::MAX_DRAW_CANDIDATES {
                return Err("persona_pool_limit: too many idle worker candidates".into());
            }
            let next_seq: i64 = store
                .db
                .query_row(
                    "SELECT COALESCE(MAX(seq),0)+1 FROM persona_events",
                    [],
                    |r| r.get(0),
                )
                .unwrap_or(1);
            let draw_opt = match deterministic_seed {
                Some(seed) => select_reincarnation(&all, seed, next_seq as u64),
                None => select_reincarnation_with_rng(
                    &all,
                    || {
                        use rand::RngCore;
                        let mut buf = [0u8; 16];
                        rand::rngs::OsRng.fill_bytes(&mut buf);
                        u128::from_le_bytes(buf)
                    },
                    next_seq as u64,
                ),
            };
            if let Some(draw) = draw_opt {
                let original = all.iter().find(|a| a.persona_id == draw.winner_persona_id)
                    .expect("draw winner exists").clone();
                let pre_snaps = vec![original];
                let seqs = Vec::new();
                store.bind_active_lease_with_pid(
                    &prov_run_id,
                    &draw.winner_persona_id,
                    node_id,
                    harness_thread_id,
                    holder_pid,
                )?;
                let winner = store.get_by_id(&draw.winner_persona_id)?.unwrap();
                return Ok((winner, true, false, pre_snaps, seqs));
            }

            let (pid_str,dname)=fresh_identity(&store,requested_name)?;
            let created = store.create_persona(&pid_str, &dname, node_id)?;
            let ev_seq: i64 = store
                .db
                .query_row(
                    "SELECT COALESCE(MAX(seq),0) FROM persona_events WHERE persona_id=?1",
                    [&created.persona_id],
                    |r| r.get(0),
                )
                .unwrap_or(0);
            store.bind_active_lease_with_pid(
                &prov_run_id,
                &created.persona_id,
                node_id,
                harness_thread_id,
                holder_pid,
            )?;
            let acct = store.get_by_id(&created.persona_id)?.unwrap();
            let seqs = if ev_seq > 0 { vec![ev_seq] } else { Vec::new() };
            Ok((acct, false, true, Vec::new(), seqs))
        })?;

    if reincarnated {
        store.transaction(|| store.mark_returned_session(&prov_run_id))?;
    }
    let account = store
        .get_by_id(&account.persona_id)?
        .ok_or("Missing reserved persona")?;
    let card = build_persona_card_with_note_ids(
        &store,
        account.clone(),
        None,
        project_note_ids,
        current_project_label,
    );
    let briefing_file = write_launch_briefing_file(store_dir, &card, reincarnated).ok();
    let workspace_dir = existing_personal_workspace(store_dir, &account);

    Ok(PersonaLaunchReservation {
        account,
        reincarnated,
        workspace_dir,
        briefing_file,
        prov_run_id,
        node_id: node_id.to_string(),
        created_new,
        had_personas_dir,
        pre_draw_accounts,
        event_seqs,
    })
}

/// Swap the provisional reservation lease onto `(real_run_id, real_pid)` once `publish()` succeeds.
pub fn finalize_persona_launch(
    store_dir: &Path,
    res: &PersonaLaunchReservation,
    real_run_id: &str,
    real_pid: Option<i32>,
) -> Result<(), String> {
    let store = PersonaStore::open(store_dir, false)?;
    store.transaction(|| store.finalize_session_lease(&res.prov_run_id, real_run_id, real_pid))
}

/// Roll back every SQLite and filesystem side effect of `preclaim_persona_for_launch` when `publish()` fails.
pub fn rollback_persona_launch(store_dir: &Path, res: PersonaLaunchReservation) {
    if res.created_new {
        if let Some(ref bf) = res.briefing_file {
            let _ = fs::remove_file(bf);
        }
    }
    if let Ok(store) = PersonaStore::open(store_dir, false) {
        let _ = store.transaction(|| {
            store.db.execute("DELETE FROM persona_sessions WHERE session_uid IN
                (SELECT session_uid FROM persona_active_leases WHERE run_id=?1)
                AND session_uid LIKE ?2",params![res.prov_run_id,format!("%:{}:%",res.prov_run_id)])
                .map_err(|e|e.to_string())?;
            store
                .db
                .execute(
                    "DELETE FROM persona_active_leases WHERE run_id=?1",
                    [&res.prov_run_id],
                )
                .map_err(|e| e.to_string())?;
            for seq in &res.event_seqs {
                store
                    .db
                    .execute("DELETE FROM persona_events WHERE seq=?1", [seq])
                    .map_err(|e| e.to_string())?;
            }
            if res.created_new {
                store
                    .db
                    .execute(
                        "DELETE FROM personas WHERE persona_id=?1",
                        [&res.account.persona_id],
                    )
                    .map_err(|e| e.to_string())?;
            } else {
                for orig in &res.pre_draw_accounts {
                    let active_cnt: i64 = store
                        .db
                        .query_row(
                            "SELECT COUNT(*) FROM persona_active_leases WHERE persona_id=?1",
                            [&orig.persona_id],
                            |r| r.get(0),
                        )
                        .unwrap_or(0);
                    let st = if active_cnt > 0 {
                        "active"
                    } else {
                        orig.status.as_db_str()
                    };
                    store
                        .db
                        .execute(
                            "UPDATE personas SET status=?1, updated_ms=?2,
                             current_session_start_ms=?3,is_returned_session=?4 WHERE persona_id=?5",
                            params![st, orig.updated_ms,orig.current_session_start_ms,
                                    orig.is_returned_session,orig.persona_id],
                        )
                        .map_err(|e| e.to_string())?;
                }
            }
            Ok(())
        });
    }
    if !res.had_personas_dir && res.created_new {
        let _ = fs::remove_dir_all(store_dir.join("personas"));
    }
}

#[cfg(test)]
#[path = "launch_claim_tests.rs"]
mod tests;
