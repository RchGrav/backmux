//! A durable broker outlives the client that asks Backmux to start it.
use super::records::is_valid_record_alias;
use crate::api::launch::{operator_broker, BrokerLaunch, BrokerPlan, BrokerReceipt};
use std::path::Path;

pub struct OperatorBroker<'a> {
    pub store: &'a Path,
    pub cwd: &'a Path,
    pub harness: &'a str,
    pub command: &'a [String],
    pub credential: Option<(String, String)>,
    pub policy: Option<&'a str>,
    pub session_name: Option<&'a str>,
    pub add_dirs: &'a [String],
}

/// An occupied process alias can still serve as the session display name.
/// Retry only when the native reservation rejected that alias.
pub fn start_broker(
    request: OperatorBroker<'_>,
) -> Result<(BrokerReceipt, Option<String>), String> {
    let alias = request.session_name.filter(|s| is_valid_record_alias(s));
    let launch = |name: Option<&str>| {
        operator_broker(
            request.store,
            request.cwd,
            BrokerLaunch {
                operator: true,
                plan: BrokerPlan {
                    harness: Some(request.harness.to_owned()),
                    command: request.command.to_owned(),
                    credentials: request.credential.clone().into_iter().collect(),
                    name: name.map(str::to_owned),
                    ..Default::default()
                },
                policy: request.policy.filter(|s| !s.is_empty()).map(str::to_owned),
                dirs: request
                    .add_dirs
                    .iter()
                    .filter(|dir| !dir.is_empty())
                    .cloned()
                    .collect(),
                ..Default::default()
            },
        )
    };
    with_alias(alias, launch)
}

fn with_alias<T>(
    alias: Option<&str>,
    mut launch: impl FnMut(Option<&str>) -> Result<T, crate::api::Reply>,
) -> Result<(T, Option<String>), String> {
    let message = |reply: crate::api::Reply| {
        let text = reply.body["error"]["message"]
            .as_str()
            .unwrap_or("Could not start the broker.")
            .trim();
        text.strip_prefix("backmux: error: ")
            .unwrap_or(text)
            .to_owned()
    };
    match (alias, launch(alias)) {
        (_, Ok(receipt)) => Ok((receipt, None)),
        (Some(name), Err(reply)) if reply.body["error"]["code"] == "name_taken" => {
            let note = format!(
                "Record alias '{name}' is already in use. Kept '{name}' as the session name only."
            );
            launch(None)
                .map(|receipt| (receipt, Some(note)))
                .map_err(message)
        }
        (_, Err(reply)) => Err(message(reply)),
    }
}

#[cfg(test)]
mod tests {
    use super::with_alias;
    use crate::api::Reply;

    #[test]
    fn retry_only_a_rejected_alias() {
        for code in [
            "command_failed",
            "access_denied",
            "launch_unknown",
            "name_taken",
        ] {
            let mut attempts = Vec::new();
            let result = with_alias(Some("review"), |alias| {
                attempts.push(alias.map(str::to_owned));
                if alias.is_none() {
                    return Ok(());
                }
                Err(Reply::fail(code, "launch failed", "agent.start"))
            });
            assert_eq!(result.is_ok(), code == "name_taken");
            assert_eq!(attempts.len(), if code == "name_taken" { 2 } else { 1 });
        }
    }
}
