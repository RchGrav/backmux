//! Error type shared by the ACP client, proxy, and broker.

use std::fmt;

#[derive(Debug)]
pub enum AcpError {
    Io(String),
    Json(String),
    Rpc {
        code: i64,
        message: String,
    },
    Protocol(String),
    Closed,
    /// Another broker process holds the lock for this broker id.
    AlreadyRunning(String),
}

impl AcpError {
    pub(crate) fn startup_error(&self) -> (i64, String) {
        match self {
            Self::Rpc { code, message } => (*code, message.clone()),
            other => (-32603, other.to_string()),
        }
    }
}

impl fmt::Display for AcpError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AcpError::Io(msg) => write!(f, "ACP I/O error: {msg}"),
            AcpError::Json(msg) => write!(f, "ACP JSON error: {msg}"),
            AcpError::Rpc { code, message } => write!(f, "ACP RPC error ({code}): {message}"),
            AcpError::Protocol(msg) => write!(f, "ACP protocol error: {msg}"),
            AcpError::Closed => write!(f, "ACP transport closed"),
            AcpError::AlreadyRunning(id) => write!(f, "error: broker {id} is already running"),
        }
    }
}

impl std::error::Error for AcpError {}

/// Project the human-readable fields shared by broker events, the native
/// interface and local API replies. Never stringify an opaque error payload.
pub(crate) fn rpc_message(error: &serde_json::Value) -> String {
    diagnostic(
        error["message"].as_str().or_else(|| error.as_str()),
        error.get("data"),
    )
}

pub(crate) fn diagnostic(message: Option<&str>, data: Option<&serde_json::Value>) -> String {
    fn clean(text: &str) -> String {
        // Bound both the temporary buffer and the displayed diagnostic.
        let end = text.floor_char_boundary(2048.min(text.len()));
        let clean = crate::agent_text::sanitize_agent_text(&text[..end]);
        let mut out = clean.split_whitespace().collect::<Vec<_>>().join(" ");
        if end < text.len() || out.len() > 2048 {
            out.truncate(out.floor_char_boundary(2045.min(out.len())));
            out.push('…');
        }
        out
    }
    let summary = clean(message.unwrap_or_default());
    let detail = data.and_then(|d| {
        ["details", "message"]
            .iter()
            .filter_map(|key| d[*key].as_str().map(clean))
            .find(|s| !s.is_empty())
    });
    if let Some(detail) = detail {
        if summary.is_empty()
            || summary.eq_ignore_ascii_case("Internal error")
            || summary.eq_ignore_ascii_case("Internal server error")
            || detail.contains(&summary)
        {
            return detail;
        }
        if !summary.contains(&detail) {
            return clean(&format!("{summary} — {detail}"));
        }
    }
    if summary.is_empty() {
        "The agent reported an error.".into()
    } else {
        summary
    }
}

#[cfg(test)]
mod tests {
    use super::rpc_message;
    use serde_json::json;

    #[test]
    fn rpc_diagnostic_retains_specific_summary_and_limits_detail() {
        let err =
            json!({"message":"Access denied","data":{"details":{},"message":"\nUse a new key."}});
        assert_eq!(rpc_message(&err), "Access denied — Use a new key.");
        let limit = rpc_message(&json!({"message": "試".repeat(8192)}));
        assert!(limit.ends_with('…') && limit.len() <= 2048);
        assert_eq!(
            rpc_message(&json!({"message":"  ", "data":{"payload":"private"}})),
            "The agent reported an error."
        );
    }
}
