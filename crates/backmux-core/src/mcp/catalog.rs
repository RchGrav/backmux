//! The broker uses the same action definitions for discovery and validation.
use super::{discovery::text_result, McpError, McpServerConfig};
use serde_json::{json, Value};
use std::sync::OnceLock;

pub(super) const BASIC: &[&str] = &[
    "list", "ps", "info", "inspect", "peek", "logs", "wait", "msg", "inbox", "help", "ports",
    "stats", "resize",
];

pub(super) fn invalid(message: impl Into<String>) -> McpError {
    McpError::InvalidArg(message.into())
}

pub(super) fn registry() -> &'static [Value] {
    static ACTIONS: OnceLock<Vec<Value>> = OnceLock::new();
    ACTIONS.get_or_init(|| {
        serde_json::from_str(include_str!("actions.json")).expect("MCP action definitions")
    })
}

impl McpServerConfig {
    pub(super) fn allows(&self, verb: &str) -> bool {
        if verb.is_empty() || BASIC.contains(&verb) {
            return true;
        }
        if matches!(verb, "sandbox" | "network") {
            return self.admin();
        }
        if self.caller_sandbox.operator
            && matches!(verb, "config" | "layout" | "open" | "swap" | "rename" | "mcp")
        {
            return true;
        }
        self.control
            && !self.caller_sandbox.sandboxed
            && self.verbs.iter().any(|v| v == verb)
            && !matches!(verb, "shell" | "attach" | "secret" | "connect")
    }

    pub(crate) fn check(&self, args: &[String]) -> Result<(), McpError> {
        let verb = args
            .first()
            .ok_or_else(|| invalid("Provide a Backmux command."))?
            .as_str();
        if verb.is_empty() || !self.allows(verb) {
            return Err(invalid(format!(
                "Command '{verb}' is not available in this session."
            )));
        }
        let op = args.get(1).map(String::as_str).unwrap_or("");
        let unavailable = match verb {
            "remote" => !matches!(
                op,
                "ls" | "add"
                    | "rm"
                    | "link"
                    | "unlink"
                    | "check"
                    | "color"
                    | "rename"
                    | "agent-install"
                    | "agent-auth"
            ),
            "msg" => args
                .iter()
                .take_while(|a| a.as_str() != "--")
                .any(|a| a == "--as" || a.starts_with("--as=")),
            "layout" => op == "_start",
            "mcp" => !matches!(op, "add" | "ls" | "rm"),
            "acp" => op != "--serve",
            "interface" => !matches!(op, "-p" | "--print"),
            "manager" => {
                !args[1..].iter().any(|v| !v.starts_with('-'))
                    || args[1..].iter().any(|v| v == "play")
            }
            "config" => !self.admin() && args.iter().any(|v| v == "default-policy"),
            "peek" | "send" => args.iter().any(|v| v == "--mux"),
            "logs" => args.iter().any(|v| v == "--view"),
            _ => false,
        };
        if unavailable {
            return Err(invalid(
                "This command form is unavailable. Use backmux_describe for the supported forms.",
            ));
        }
        let launch = matches!(
            verb,
            "run" | "call" | "create" | "server" | "detach" | "open" | "acp" | "mcp" | "interface"
        );
        if !launch
            && verb != "send"
            && args
                .iter()
                .any(|v| v == "--secret" || v.starts_with("--secret="))
        {
            return Err(invalid(
                "Use credential references in typed launch actions.",
            ));
        }
        let admin = launch && self.admin();
        for a in args.iter().take_while(|a| launch && a.as_str() != "--") {
            if a == "--secret" || a.starts_with("--secret=") {
                return Err(invalid(
                    "Use credential references in typed launch actions.",
                ));
            }
            if !admin
                && !(verb == "interface" && a == "-p")
                && matches!(
                    a.split('=').next().unwrap(),
                    "--secret"
                        | "--policy"
                        | "--sandbox"
                        | "--no-sandbox"
                        | "--network"
                        | "--net"
                        | "-p"
                        | "-v"
                        | "--volume"
                        | "--tmpfs"
                        | "--read-only"
                        | "--publish"
                        | "--dangerously-skip-permissions"
                        | "--permission-mode"
                )
            {
                return Err(invalid(
                    "The broker does not accept credential or policy options.",
                ));
            }
        }
        super::bridge_guard::check_bridge_call_scope(
            &self.backmux_bin,
            args,
            &self.session_id,
            &self.caller_sandbox,
        )
    }

    pub(super) fn action(&self, name: &str) -> Result<&'static Value, McpError> {
        registry()
            .iter()
            .find(|a| a["name"] == name && self.allows(a["verb"].as_str().unwrap()))
            .ok_or_else(|| invalid(format!("Action '{name}' is unavailable in this session.")))
    }

    pub(super) fn group(&self, group: &str) -> Result<Value, McpError> {
        let mut lines = Vec::new();
        if group == "cli" {
            let verbs = if self.verbs.is_empty() {
                BASIC.iter().copied().collect::<Vec<_>>()
            } else {
                self.verbs.iter().map(String::as_str).collect()
            };
            for v in verbs {
                if self.allows(v) {
                    lines.push(format!("cli.{v}"))
                }
            }
        } else {
            for a in registry() {
                if a["group"] == group && self.allows(a["verb"].as_str().unwrap()) {
                    lines.push(format!(
                        "{}  {}",
                        a["name"].as_str().unwrap(),
                        a["description"].as_str().unwrap()
                    ));
                }
            }
        }
        if lines.is_empty() {
            return Err(invalid("This group has no available actions."));
        }
        Ok(text_result(&lines.join("\n")))
    }

    pub(super) fn index(&self) -> String {
        let mut groups = Vec::new();
        for a in registry() {
            let g = a["group"].as_str().unwrap();
            if !groups.contains(&g) && self.allows(a["verb"].as_str().unwrap()) {
                groups.push(g)
            }
        }
        groups.push("cli");
        format!("Groups: {}\nUse backmux_catalog with group for actions. Use backmux_describe with target backmux and action for an example.",groups.join(", "))
    }

    pub(super) fn describe_action(&self, name: &str) -> Result<Value, McpError> {
        if let Some(v) = name.strip_prefix("cli.") {
            if v.is_empty() || !self.allows(v) {
                return Err(invalid("This command is unavailable."));
            }
            let help = super::native::Runner::new(self, None)
                .run(&["help".into(), "--full".into(), v.into()], None)?;
            return Ok(text_result(&json!({"name":name,"usage":help.stdout,"example":{"target":"backmux","args":["help",v]},"returns":"Native text or a PNG image. A nonzero command status sets isError."}).to_string()));
        }
        let a = self.action(name)?;
        let mut schema = a["inputSchema"].clone();
        if !self.control {
            schema["properties"]
                .as_object_mut()
                .unwrap()
                .remove("machine");
        }
        Ok(text_result(&json!({"name":name,"description":a["description"],"inputSchema":schema,"example":a["example"],"returns":a["returns"]}).to_string()))
    }
}

// Only the keywords used in the embedded schemas are accepted. Check the
// registry in tests whenever a new constraint is added.
pub(super) fn valid(s: &Value, v: &Value) -> bool {
    if let Some(keys) = s["required"].as_array() {
        if !keys.iter().all(|k| v.get(k.as_str().unwrap()).is_some()) {
            return false;
        }
    }
    if let Some(en) = s["enum"].as_array() {
        if !en.contains(v) {
            return false;
        }
    }
    for key in ["oneOf", "anyOf"] {
        if let Some(options) = s[key].as_array() {
            let n = options.iter().filter(|o| valid(o, v)).count();
            if n == 0 || key == "oneOf" && n != 1 {
                return false;
            }
        }
    }
    if s.get("not").is_some() && valid(&s["not"], v) {
        return false;
    }
    if let Some(deps) = s["dependentRequired"].as_object() {
        for (key, keys) in deps {
            if v.get(key).is_some() && !valid(&json!({"required":keys}), v) {
                return false;
            }
        }
    }
    match s["type"].as_str() {
        Some("object") => v.as_object().is_some_and(|o| {
            o.iter().all(|(k, x)| {
                let field = s["properties"].get(k).unwrap_or(&s["additionalProperties"]);
                field.is_null() || field.is_object() && valid(field, x)
            })
        }),
        Some("array") => v.as_array().is_some_and(|a| {
            a.len() >= s["minItems"].as_u64().unwrap_or(0) as usize
                && a.iter().all(|x| valid(&s["items"], x))
        }),
        Some("string") => v.as_str().is_some_and(|x| {
            !x.contains('\0') && x.chars().count() >= s["minLength"].as_u64().unwrap_or(0) as usize
        }),
        Some("integer") => v.as_u64().is_some_and(|n| {
            n >= s["minimum"].as_u64().unwrap_or(0)
                && n <= s["maximum"].as_u64().unwrap_or(u64::MAX)
        }),
        Some("boolean") => v.is_boolean(),
        None => s.get("properties").is_none_or(|props| {
            props
                .as_object()
                .unwrap()
                .iter()
                .all(|(k, schema)| v.get(k).is_none_or(|x| valid(schema, x)))
        }),
        _ => false,
    }
}
