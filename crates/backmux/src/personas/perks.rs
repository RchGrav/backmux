//! Free persona naming, workspaces, and managed-harness launch hooks.
use super::store::PersonaStore;
use super::PersonaAccount;
use rusqlite::{params, OptionalExtension};
use std::path::Path;

pub use super::perks_extra::{
    ensure_personal_workspace, existing_personal_workspace, finalize_persona_launch,
    is_default_harness_launch_name, personal_workspace_dir, preclaim_persona_for_launch,
    rollback_persona_launch, PersonaLaunchReservation,
};

/// New display names are two short lowercase ASCII words.
pub(crate) fn valid_custom_alias(name: &str) -> bool {
    let Some((first, second)) = name.split_once('_') else {
        return false;
    };
    [first, second]
        .into_iter()
        .all(|word| (1..=7).contains(&word.len()) && word.bytes().all(|b| b.is_ascii_lowercase()))
}

/// Rename a persona without changing its immutable identity or review accounting.
pub fn rename_persona(
    store: &PersonaStore,
    store_dir: &Path,
    persona_selector: &str,
    new_name: &str,
    actor_id: &str,
) -> Result<PersonaAccount, String> {
    let clean = new_name;
    if !valid_custom_alias(clean) {
        return Err(format!(
            "Invalid persona name '{clean}' (required pattern: ^[a-z]{{1,7}}_[a-z]{{1,7}}$)."
        ));
    }
    let updated = store.transaction(|| {
        let p = store
            .resolve_root_account(persona_selector)?;
        let taken: bool = store.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM personas WHERE display_name=?1 COLLATE NOCASE AND persona_id!=?2 AND status!='consolidated')",
            params![clean, p.persona_id], |r| r.get(0),
        ).map_err(|e| e.to_string())?;
        if taken { return Err(format!("Display name '{clean}' is already taken.")); }
        let seq = store.append_event(
            "AliasChanged",
            &p.persona_id,
            None,
            None,
            None,
            0,
            0,
            actor_id,
            Some(clean),
            Some(r#"{"honor_version":2}"#),
        )?;
        let event=store.db.query_row("SELECT ts_ms,origin_store_id,origin_seq FROM persona_events WHERE seq=?1",[seq],|r|Ok(serde_json::json!({"kind":"AliasChanged","persona_id":p.persona_id,"memo":clean,"ts_ms":r.get::<_,i64>(0)?,"origin_store_id":r.get::<_,String>(1)?,"origin_seq":r.get::<_,i64>(2)?}))).map_err(|e|e.to_string())?;
        store.apply_honor_governance(&event,&serde_json::json!({"name":clean}))?;
        store.seal_honor_event(seq)?;
        Ok(store.get_by_id(&p.persona_id)?.unwrap())
    })?;
    #[cfg(feature = "http")]
    if !store_dir.as_os_str().is_empty() {
        if let Ok(nid) = crate::peer_mesh::identity::NodeIdentity::load_or_create(store_dir) {
            let run_id: Option<String> = store
                .db
                .query_row(
                    "SELECT run_id FROM persona_active_leases WHERE persona_id=?1 LIMIT 1",
                    [&updated.persona_id],
                    |r| r.get(0),
                )
                .optional()
                .ok()
                .flatten();
            let rid = run_id.as_deref().unwrap_or(&updated.persona_id);
            let _ = crate::peer_mesh::aliases::record_alias_update(
                store_dir,
                &nid.node_id,
                rid,
                Some(&updated.persona_id),
                &updated.display_name,
            );
            crate::peer_mesh::session_pool::broadcast_alias_updated(
                &nid.node_id,
                rid,
                Some(&updated.persona_id),
                &updated.display_name,
            );
        }
    }
    Ok(updated)
}

/// Launch-time reincarnation hook (#133 §4 + Addendum 2 Invariant A).
pub fn claim_or_reincarnate_on_launch(
    store_dir: &Path,
    run_id: &str,
    node_id: &str,
    requested_name: Option<&str>,
    harness_thread_id: Option<&str>,
    explicit_persona: Option<&str>,
    deterministic_seed: Option<u64>,
) -> Result<(PersonaAccount, bool), String> {
    claim_or_reincarnate_on_launch_with_pid(
        store_dir,
        run_id,
        node_id,
        requested_name,
        harness_thread_id,
        explicit_persona,
        None,
        deterministic_seed,
    )
}

/// Launch-time reincarnation hook recording the owning process PID for dead-PID lease reclamation.
#[allow(clippy::too_many_arguments)]
pub fn claim_or_reincarnate_on_launch_with_pid(
    store_dir: &Path,
    run_id: &str,
    node_id: &str,
    requested_name: Option<&str>,
    harness_thread_id: Option<&str>,
    explicit_persona: Option<&str>,
    pid: Option<i32>,
    deterministic_seed: Option<u64>,
) -> Result<(PersonaAccount, bool), String> {
    if let Some(store) = PersonaStore::open_readonly(store_dir)? {
        if let Some(account) = store.resolve_active_run(run_id)? {
            if let Some(want) = explicit_persona {
                let chosen = store.resolve(want)?.ok_or("Unknown persona")?;
                if chosen.persona_id != account.persona_id {
                    return Err(
                        "persona_lease_conflict: run already belongs to another persona".into(),
                    );
                }
            }
            return Ok((account, false));
        }
    }
    let res = preclaim_persona_for_launch(
        store_dir,
        node_id,
        requested_name,
        harness_thread_id,
        explicit_persona,
        None,
        None,
        deterministic_seed,
    )?;
    if let Err(err) = finalize_persona_launch(store_dir, &res, run_id, pid) {
        rollback_persona_launch(store_dir, res);
        return Err(err);
    }
    let reincarnated = res.reincarnated;
    let store = PersonaStore::open_readonly(store_dir)?.ok_or("Missing persona ledger")?;
    let account = store
        .get_by_id(&res.account.persona_id)?
        .ok_or("Missing persona")?;
    Ok((account, reincarnated))
}
