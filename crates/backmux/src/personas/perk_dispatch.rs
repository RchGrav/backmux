//! Authenticated caller persona resolution and scoped self-service authorization
//! separated from `api/persona_api.rs` so each module stays focused and < 500 lines.
use super::{store::PersonaStore, PersonaAccount};
use crate::api::Reply;
use serde_json::Value;

/// Resolve the caller's authenticated persona strictly from the verified `Host` actor
/// (`actor["persona_id"]` or bound `actor["process"]` active lease).
pub(crate) fn authenticated_caller_persona(
    store: &PersonaStore,
    actor: &Value,
) -> Result<Option<PersonaAccount>, String> {
    if let Some(pid) = actor["persona_id"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if let Some(p) = store.get_by_id(pid)? {
            return Ok(Some(p));
        }
    }
    if let Some(run_id) = actor["process"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if let Some(p) = store.resolve_active_run(run_id)? {
            return Ok(Some(p));
        }
    }
    Ok(None)
}

pub(crate) fn resolve_owned_target(
    store: &PersonaStore,
    actor: &Value,
    human: bool,
    requested: Option<&str>,
    action: &str,
) -> Result<PersonaAccount, Reply> {
    let fail = |e: String| Reply::fail("persona_error", &e, action);
    if human {
        if let Some(sel) = requested.map(str::trim).filter(|s| !s.is_empty()) {
            return store.resolve(sel).map_err(fail)?.ok_or_else(|| {
                Reply::fail("not_found", &format!("Unknown persona '{sel}'."), action)
            });
        }
        return authenticated_caller_persona(store, actor)
            .map_err(fail)?
            .ok_or_else(|| Reply::fail("invalid_operand", "Specify a target persona.", action));
    }
    let caller_p = authenticated_caller_persona(store, actor)
        .map_err(fail)?
        .ok_or_else(|| {
            Reply::fail(
                "caller_unavailable",
                "Cannot verify caller persona from an active Backmux process lease.",
                action,
            )
        })?;
    if let Some(sel) = requested.map(str::trim).filter(|s| !s.is_empty()) {
        let resolved = store.resolve(sel).map_err(fail)?.ok_or_else(|| {
            Reply::fail("not_found", &format!("Unknown persona '{sel}'."), action)
        })?;
        if resolved.persona_id != caller_p.persona_id {
            return Err(Reply::fail(
                "forbidden",
                "Agents may only act on their own bound persona.",
                action,
            ));
        }
    }
    Ok(caller_p)
}
