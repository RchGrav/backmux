//! Structured inline Server failure diagnostics and secret scrubbing (`#84` / `A2`).
//!
//! Classifies bind, routing, certificate, pairing, authentication, and restart
//! failures into actionable records showing the failing operation, endpoint,
//! actual OS/protocol cause, surviving previous listener (if any), and next step.
use super::state::WebStatusFile;
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FailureCategory {
    Bind,
    Routing,
    Certificate,
    Pairing,
    Auth,
    Restart,
}

impl FailureCategory {
    pub fn label(self) -> &'static str {
        match self {
            Self::Bind => "Bind failure",
            Self::Routing => "Routing / policy failure",
            Self::Certificate => "Certificate / TLS failure",
            Self::Pairing => "Device pairing failure",
            Self::Auth => "Authentication required",
            Self::Restart => "Service restart failure",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct WebFailureDiag {
    pub category: FailureCategory,
    pub operation: String,
    pub endpoint: String,
    pub cause: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub surviving_listener: Option<String>,
    pub next_step: String,
}

impl WebFailureDiag {
    pub fn classify(
        operation: &str,
        endpoint: &str,
        raw_err: &str,
        surviving: Option<&WebStatusFile>,
        store_dir: &Path,
        active_phrase: Option<&str>,
    ) -> Self {
        let cause = scrub_secrets(raw_err.trim(), store_dir, active_phrase);
        let lower = cause.to_ascii_lowercase();
        let category = if lower.contains("pairing")
            || lower.contains("7-word")
            || lower.contains("phrase")
            || lower.contains("invitation")
        {
            FailureCategory::Pairing
        } else if lower.contains("acme")
            || lower.contains("certificate")
            || lower.contains("tls")
            || lower.contains("spki")
            || lower.contains("authority key identifier")
        {
            FailureCategory::Certificate
        } else if lower.contains("already in use")
            || lower.contains("already held by")
            || lower.contains("permission denied")
            || lower.contains("not assigned to any active")
            || lower.contains("cannot assign requested address")
            || lower.contains("addrnotavailable")
            || lower.contains("two listeners would use port")
            || lower.contains("failed to bind")
            || lower.contains("cannot bind")
        {
            FailureCategory::Bind
        } else if lower.contains("password")
            || lower.contains("authentication")
            || lower.contains("sign in")
            || lower.contains("passkey")
            || lower.contains("oidc")
            || lower.contains("step-up")
        {
            FailureCategory::Auth
        } else if lower.contains("authorized proxy")
            || lower.contains("proxy protocol")
            || lower.contains("refusing unencrypted")
            || lower.contains("off-lan")
            || lower.contains("host header")
        {
            FailureCategory::Routing
        } else {
            FailureCategory::Restart
        };

        let next_step = derive_next_step(category, &lower);
        let surviving_listener = surviving
            .filter(|s| s.running)
            .map(describe_active_listener);
        Self {
            category,
            operation: operation.to_string(),
            endpoint: scrub_secrets(endpoint.trim(), store_dir, active_phrase),
            cause,
            surviving_listener,
            next_step,
        }
    }

    pub fn with_surviving_note(mut self, note: impl Into<String>) -> Self {
        self.surviving_listener = Some(note.into());
        self
    }

    pub fn to_lines(&self) -> Vec<String> {
        let mut lines = vec![format!(
            "{} during {} ({})",
            self.category.label(),
            self.operation,
            if self.endpoint.is_empty() {
                "server"
            } else {
                self.endpoint.as_str()
            }
        )];
        lines.push(format!("Cause: {}", self.cause));
        if let Some(ref surv) = self.surviving_listener {
            lines.push(format!("Listener: {surv}"));
        }
        lines.push(format!("Next: {}", self.next_step));
        lines
    }

    pub fn to_copy_text(&self) -> String {
        self.to_lines().join("\n")
    }
}

pub fn describe_active_listener(st: &WebStatusFile) -> String {
    let mut binds = Vec::new();
    for b in [
        st.https_addr.as_deref().map(|a| format!("https://{a}")),
        st.local_http_addr
            .as_deref()
            .or(st.http_addr.as_deref().filter(|_| !st.tls))
            .map(|a| format!("http://{a}")),
        st.proxy_https_addr
            .as_deref()
            .map(|a| format!("proxy-https://{a}")),
        st.proxy_http_addr
            .as_deref()
            .map(|a| format!("proxy-http://{a}")),
    ]
    .into_iter()
    .flatten()
    {
        if !binds.contains(&b) {
            binds.push(b);
        }
    }
    let addr = if binds.is_empty() {
        st.local_url
            .clone()
            .unwrap_or_else(|| "bound listener".into())
    } else {
        binds.join(", ")
    };
    format!("Still active on {addr} (PID {})", st.pid.unwrap_or(0))
}

fn derive_next_step(cat: FailureCategory, lower: &str) -> String {
    match cat {
        FailureCategory::Bind => {
            if lower.contains("not assigned") || lower.contains("cannot assign") {
                "Edit Host/IP to 0.0.0.0 (all IPv4 interfaces), 127.0.0.1, or an assigned NIC IP, then press Apply.".into()
            } else if lower.contains("permission denied") {
                "Choose a high port (>= 1024, e.g. 8443) or switch Certificate to LAN to skip port 80.".into()
            } else {
                "Edit Port to an open port or stop the conflicting PID shown above, then press Apply.".into()
            }
        }
        FailureCategory::Certificate => {
            "For Local network use LAN CA / Pair device; for Internet verify port 80 reachability and domain DNS.".into()
        }
        FailureCategory::Pairing => {
            "Press p (Pair device) to generate a fresh 7-word phrase and retry pairing.".into()
        }
        FailureCategory::Auth => {
            "Set a web password in the Server window (or press p to pair a device on Local network).".into()
        }
        FailureCategory::Routing => {
            "Use 127.0.0.1 / ::1 for unencrypted local HTTP, or enable HTTPS / Authorized proxy IPs.".into()
        }
        FailureCategory::Restart => {
            "Inspect `backmux logs backmux-web` or adjust listener settings and press Apply.".into()
        }
    }
}

/// Scrub operator/viewer tokens, fragment login codes, bearer tokens, paired-device
/// secrets, and any active 7-word pairing phrase before rendering or copying diagnostics.
pub fn scrub_secrets(raw: &str, store_dir: &Path, active_phrase: Option<&str>) -> String {
    let mut out = raw.to_string();
    let web_dir = store_dir.join("web");
    for file in ["operator.token", "viewer.token"] {
        if let Ok(tok) = std::fs::read_to_string(web_dir.join(file)) {
            let t = tok.trim();
            if t.len() >= 8 {
                out = out.replace(t, "[redacted-token]");
            }
        }
    }
    if let Some(phrase) = active_phrase.map(str::trim).filter(|s| !s.is_empty()) {
        out = replace_ascii_case_insensitive(&out, phrase, "[redacted-phrase]");
        let hyphen = phrase.split_whitespace().collect::<Vec<_>>().join("-");
        if hyphen.len() >= 8 {
            out = replace_ascii_case_insensitive(&out, &hyphen, "[redacted-phrase]");
        }
    }
    out = scrub_prefix_token(&out, "#login=", "#login=[redacted]");
    out = scrub_prefix_token(&out, "Bearer ", "Bearer [redacted]");
    out = scrub_prefix_token(&out, "bm_pair_", "bm_pair_[redacted]");
    out
}

fn replace_ascii_case_insensitive(haystack: &str, needle: &str, replacement: &str) -> String {
    if needle.is_empty() || haystack.len() < needle.len() {
        return haystack.to_string();
    }
    let h_low = haystack.to_ascii_lowercase();
    let n_low = needle.to_ascii_lowercase();
    let mut out = String::with_capacity(haystack.len());
    let mut cursor = 0;
    while let Some(rel) = h_low[cursor..].find(&n_low) {
        let start = cursor + rel;
        let end = start + n_low.len();
        if haystack.is_char_boundary(start) && haystack.is_char_boundary(end) {
            out.push_str(&haystack[cursor..start]);
            out.push_str(replacement);
            cursor = end;
        } else {
            break;
        }
    }
    out.push_str(&haystack[cursor..]);
    out
}

fn scrub_prefix_token(input: &str, prefix: &str, replacement: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    let lower_prefix = prefix.to_ascii_lowercase();
    while let Some(idx) = rest.to_ascii_lowercase().find(&lower_prefix) {
        out.push_str(&rest[..idx]);
        out.push_str(replacement);
        let after = &rest[idx + prefix.len()..];
        let end = after
            .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | ')' | ']' | ',' | ';'))
            .unwrap_or(after.len());
        rest = &after[end..];
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scrubs_tokens_codes_bearers_and_pairing_phrases_and_classifies_causes() {
        let dir = tempfile::tempdir().unwrap();
        let web = dir.path().join("web");
        std::fs::create_dir_all(&web).unwrap();
        std::fs::write(web.join("operator.token"), "op_secret_token_1234567890\n").unwrap();
        std::fs::write(web.join("viewer.token"), "vw_secret_token_0987654321\n").unwrap();

        let phrase = "amber breeze cedar delta ember frost grove";
        let raw = "Error with op_secret_token_1234567890, vw_secret_token_0987654321, \
                   https://127.0.0.1:8443/#login=abcdef123, bearer xyz987, \
                   bm_pair_dev1:sec999, and AMBER-BREEZE-CEDAR-DELTA-EMBER-FROST-GROVE";
        let clean = scrub_secrets(raw, dir.path(), Some(phrase));
        assert!(!clean.contains("op_secret_token"));
        assert!(!clean.contains("vw_secret_token"));
        assert!(!clean.contains("abcdef123"));
        assert!(!clean.contains("xyz987"));
        assert!(!clean.contains("sec999"));
        assert!(!clean.to_ascii_lowercase().contains("amber-breeze"));

        let live = WebStatusFile {
            running: true,
            pid: Some(4242),
            http_addr: Some("127.0.0.1:8787".into()),
            ..Default::default()
        };
        let diag = WebFailureDiag::classify(
            "Apply",
            "0.0.0.0:9999",
            "Port 9999 is already in use on 0.0.0.0 (held by 'python3' PID 5555).",
            Some(&live),
            dir.path(),
            None,
        );
        assert_eq!(diag.category, FailureCategory::Bind);
        assert!(diag
            .surviving_listener
            .as_deref()
            .unwrap()
            .contains("PID 4242"));
    }
}
