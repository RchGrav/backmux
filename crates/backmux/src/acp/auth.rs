//! Authentication methods and sign-in evidence shared by discovery and attached sessions.

use super::probe::{AuthMethodInfo, SignInState};
use serde_json::Value;

pub(crate) fn parse_auth_methods(result: &Value) -> Vec<AuthMethodInfo> {
    result["authMethods"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|m| {
            let id = m
                .get("methodId")
                .or_else(|| m.get("id"))?
                .as_str()?
                .to_owned();
            let name = m["name"].as_str().unwrap_or(&id).to_owned();
            let kind = m["type"].as_str().unwrap_or("agent").to_owned();
            // Reject the entire descriptor if one argument or variable is
            // malformed. Dropping an argument could change the login command.
            let args = match m.get("args") {
                Some(v) => serde_json::from_value::<Vec<String>>(v.clone()).ok()?,
                None => vec![],
            };
            if args.iter().any(|s| s.contains('\0')) {
                return None;
            }
            let env = match m.get("env") {
                Some(Value::Object(map)) => map
                    .iter()
                    .map(|(k, v)| Some((k.clone(), v.as_str()?.to_owned())))
                    .collect::<Option<Vec<_>>>()?,
                Some(Value::Array(pairs)) => pairs
                    .iter()
                    .map(|v| {
                        Some((
                            v["name"].as_str()?.to_owned(),
                            v["value"].as_str()?.to_owned(),
                        ))
                    })
                    .collect::<Option<Vec<_>>>()?,
                None => vec![],
                _ => return None,
            };
            Some(AuthMethodInfo {
                id,
                name,
                kind,
                args,
                env,
            })
        })
        .collect()
}

pub(crate) fn supports_auth_status(result: &Value) -> bool {
    let cap_auth = result
        .pointer("/agentCapabilities/auth/status")
        .or_else(|| result.pointer("/capabilities/auth/status"));
    if cap_auth.is_some_and(|v| v.as_bool() == Some(true) || v.is_object()) {
        return true;
    }
    result
        .get("_meta")
        .and_then(|m| {
            m.get("auth_status_supported")
                .or_else(|| m.get("authStatusSupported"))
        })
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

pub(crate) fn parse_auth_status_result(
    result: &Value,
    auth_methods: &[AuthMethodInfo],
) -> Option<SignInState> {
    match result["state"].as_str() {
        Some("authenticated") => return Some(SignInState::SignedIn),
        Some("unauthenticated") => {
            return Some(SignInState::SignedOut {
                auth_methods: auth_methods.to_vec(),
            })
        }
        Some("not_required") => return Some(SignInState::NotRequired),
        Some(_) => return None,
        None => {}
    }
    if let Some(b) = result
        .get("authenticated")
        .or_else(|| result.get("signedIn"))
        .and_then(Value::as_bool)
    {
        return Some(if b {
            SignInState::SignedIn
        } else {
            SignInState::SignedOut {
                auth_methods: auth_methods.to_vec(),
            }
        });
    }
    if let Some(s) = result.get("status").and_then(Value::as_str) {
        let low = s.to_ascii_lowercase();
        if matches!(low.as_str(), "authenticated" | "signed_in") {
            return Some(SignInState::SignedIn);
        }
        if matches!(
            low.as_str(),
            "unauthenticated" | "signed_out" | "auth_required" | "expired"
        ) {
            return Some(SignInState::SignedOut {
                auth_methods: auth_methods.to_vec(),
            });
        }
    }
    None
}

pub(crate) fn logout_method(init: &Value, version: u32) -> Option<&'static str> {
    if version == 2 {
        return init["authMethods"]
            .as_array()
            .is_some_and(|m| !m.is_empty())
            .then_some("auth/logout");
    }
    let logout = &init["agentCapabilities"]["auth"]["logout"];
    (logout.is_object() || logout == true).then_some("logout")
}

/// Account identity belongs to the connection, not the replayable transcript.
pub(super) fn redact_identity(msg: &mut Value) {
    match msg["method"].as_str() {
        Some("auth/status_update") => {
            if let Some(accounts) = msg
                .pointer_mut("/params/accounts")
                .and_then(Value::as_array_mut)
            {
                for a in accounts.iter_mut().filter_map(Value::as_object_mut) {
                    a.retain(|key, _| matches!(key.as_str(), "label" | "description" | "active"));
                }
            }
        }
        Some("_auth/status_update") => {
            if let Some(status) = msg
                .pointer_mut("/params/authStatus")
                .and_then(Value::as_object_mut)
            {
                status.retain(|key, _| matches!(key.as_str(), "kind" | "label" | "detail"));
            }
        }
        _ => {}
    }
}

/// Use a cached executable for sign-in. A package installer must never see
/// the selected key or interpret arguments supplied by a terminal method.
pub(crate) fn installed_argv(
    id: &str,
    home: &std::path::Path,
    argv: &[String],
) -> Option<Vec<String>> {
    let mut command = argv.to_vec();
    if super::discover::is_package_runner_argv(argv) {
        let cache = home.join(".cache/backmux/eval").join(id);
        super::prepared::resolve_package(id, &cache, &cache, &mut command)
            .or_else(|_| super::prepared::resolve_package(id, home, home, &mut command))
            .ok()?;
    }
    (!command.is_empty() && !super::discover::is_package_runner_argv(&command)).then_some(command)
}

/// A prepared Pi ACP wrapper starts the Pi CLI as a separate process.
pub(crate) fn adapter_path(id:&str,home:&std::path::Path,env:&mut Vec<(String,String)>) {
    if id!="pi-acp" {return}
    let root=home.join(".cache/backmux/eval/pi-acp/pi/node_modules");
    let bin=root.join(".bin");
    let path=std::env::var("PATH").unwrap_or_default();
    if super::registry::find_on_path(&path,"pi").is_none()
        && bin.join("pi").canonicalize().is_ok_and(|exe|exe.starts_with(&root) && super::registry::is_executable(&exe)) {
        env.push(("PATH".into(),format!("{path}:{}",bin.display())));
    }
}

pub(crate) fn login_rpc(version: u32) -> &'static str {
    if version == 2 { "auth/login" } else { "authenticate" }
}

pub(crate) const LOGIN: &str = "@backmux-login";
pub(crate) const KEY: &str = "@backmux-key";
