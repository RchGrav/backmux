//! A durable broker outlives the client that asks Backmux to start it.
use super::records::is_valid_record_alias;
use crate::executable::backmux_output;
use std::path::Path;

/// Starts a broker with `backmux acp --serve --role operator` and returns its
/// record ID plus an optional notice when an in-use alias fell back to session
/// display name only.
pub fn start_broker(
    harness: &str,
    command: &[String],
    cwd: &Path,
    policy: Option<&str>,
    sandbox_mode: Option<bool>,
    session_name: Option<&str>,
    add_dirs: &[String],
) -> Result<(String, Option<String>), String> {
    let valid_alias = session_name.filter(|s| is_valid_record_alias(s));
    let build_args = |use_alias: bool| {
        let mut args = vec!["acp", "--serve", "--role", "operator", "--agent", harness];
        if use_alias {
            if let Some(name) = valid_alias {
                args.push("--name");
                args.push(name);
            }
        }
        if let Some(pol) = policy.filter(|s| !s.is_empty()) {
            args.push("--policy");
            args.push(pol);
        }
        match sandbox_mode {
            Some(true) => args.push("--sandbox"),
            Some(false) => args.push("--no-sandbox"),
            None => {}
        }
        for dir in add_dirs {
            if !dir.is_empty() {
                args.push("--add-dir");
                args.push(dir.as_str());
            }
        }
        if !command.is_empty() {
            args.push("--");
            args.extend(command.iter().map(String::as_str));
        }
        args
    };
    let mut alias_note = None;
    let out = match backmux_output(&build_args(true), cwd) {
        Ok(o) => o,
        Err(_) if valid_alias.is_some_and(|a| backmux_output(&["inspect", a], cwd).is_ok()) => {
            if let Some(a) = valid_alias {
                alias_note = Some(format!(
                    "Record alias '{a}' is already in use; kept '{a}' as the session name only."
                ));
            }
            backmux_output(&build_args(false), cwd)?
        }
        Err(e) => return Err(e),
    };
    let id = out
        .lines()
        .next()
        .map(|l| l.trim().to_string())
        .filter(|id| !id.is_empty())
        .ok_or_else(|| "backmux acp --serve printed no ID".to_string())?;
    Ok((id, alias_note))
}
