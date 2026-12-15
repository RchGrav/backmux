//! The broker uses the same action definitions for discovery and validation.
mod links;
pub(crate) use super::validation::valid;
use super::{Config, Error};
use serde_json::{json, Value};
use std::sync::OnceLock;

/// Read a canonical command page from the running application's compiled help.
pub type CommandHelp = fn(&str) -> Option<String>;
static COMMAND_HELP: OnceLock<CommandHelp> = OnceLock::new();

pub fn install_command_help(command: CommandHelp) -> Result<(), CommandHelp> {
    COMMAND_HELP.set(command)
}

pub(super) const BASIC: &[&str] = &[
    "list", "ps", "info", "inspect", "peek", "logs", "wait", "msg", "inbox", "help", "ports",
    "stats", "resize",
];

pub(super) fn invalid(message: impl Into<String>) -> Error {
    Error::InvalidArg(message.into())
}

pub(crate) fn registry() -> &'static [Value] {
    static ACTIONS: OnceLock<Vec<Value>> = OnceLock::new();
    ACTIONS.get_or_init(|| {
        serde_json::from_str(include_str!("actions.json")).expect("Backmux action definitions")
    })
}

impl Config {
    pub(super) fn allows(&self, verb: &str) -> bool {
        if verb.is_empty() || BASIC.contains(&verb) {
            return true;
        }
        if matches!(verb, "sandbox" | "network") {
            return self.admin();
        }
        if self.caller_sandbox.operator
            && matches!(
                verb,
                "config" | "layout" | "open" | "swap" | "rename" | "mcp"
            )
        {
            return true;
        }
        self.control
            && !self.caller_sandbox.sandboxed
            && self.verbs.iter().any(|v| v == verb)
            && !matches!(
                verb,
                "shell" | "attach" | "secret" | "connect" | "bmux" | "models" | "provider"
            )
    }

    pub(crate) fn check(&self, args: &[String]) -> Result<(), Error> {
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
                "This command form is unavailable. Check the command description for supported forms.",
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

    pub(super) fn action(&self, name: &str) -> Result<&'static Value, Error> {
        registry()
            .iter()
            .find(|a| a["name"] == name && self.allows(a["verb"].as_str().unwrap()))
            .ok_or_else(|| invalid(format!("Action '{name}' is unavailable in this session.")))
    }

    pub(super) fn validate(&self, name: &str, args: &Value) -> Result<&'static Value, Error> {
        let action = self.action(name)?;
        if !self.control && args.get("machine").is_some() {
            return Err(invalid("Selecting a machine requires a control session."));
        }
        super::validation::verify(name, &action["inputSchema"], args)?;
        if matches!(name, "message.send" | "agent.delegate") {
            self.validate_delivery(name, args)?;
        }
        if name == "message.received"
            && args["id"]
                .as_str()
                .is_some_and(|id| !id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')))
        {
            return Err(invalid(
                "Use six lowercase hexadecimal digits for a delivery ID.",
            ));
        }
        Ok(action)
    }

    fn available(&self) -> impl Iterator<Item = &'static Value> + '_ {
        registry()
            .iter()
            .filter(|a| self.allows(a["verb"].as_str().unwrap()))
    }

    /// Return the public action descriptions for this caller. Each schema
    /// includes only arguments the host can accept in the current scope.
    pub fn actions(&self) -> impl Iterator<Item = Value> + '_ {
        self.available().map(|a| self.describe(a))
    }

    pub fn group(&self, group: &str) -> Result<String, Error> {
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
            for a in self.available() {
                if a["group"] == group {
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
        Ok(lines.join("\n"))
    }

    pub fn groups(&self) -> Vec<&'static str> {
        let mut groups = Vec::new();
        for a in self.available() {
            let g = a["group"].as_str().unwrap();
            if !groups.contains(&g) {
                groups.push(g)
            }
        }
        groups.push("cli");
        groups
    }

    pub fn describe_action(&self, name: &str) -> Result<Value, Error> {
        if let Some(v) = name.strip_prefix("cli.") {
            if v.is_empty() || !self.allows(v) {
                return Err(invalid("This command is unavailable."));
            }
            let help = match COMMAND_HELP.get().and_then(|lookup| lookup(v)) {
                Some(page) => page,
                None => {
                    let result = super::native::Runner::new(self, None)
                        .run(&["help".into(), "--full".into(), v.into()], None)?;
                    if result.code != 0 {
                        return Err(invalid("This command has no help page."));
                    }
                    result.stdout
                }
            };
            return Ok(
                json!({"name":name,"usage":help,"example":{"target":"backmux","args":["help",v]},"returns":"Native text or a PNG image. A nonzero command status sets isError."}),
            );
        }
        Ok(self.describe(self.action(name)?))
    }

    fn describe(&self, a: &Value) -> Value {
        let mut schema = a["inputSchema"].clone();
        if !self.control {
            schema["properties"]
                .as_object_mut()
                .unwrap()
                .remove("machine");
        }
        if a["name"] == "agent.delegate" && (!self.control || self.caller_sandbox.sandboxed) {
            let properties = schema["properties"].as_object_mut().unwrap();
            properties.remove("cwd");
            properties.remove("host");
        }
        let mut spec = json!({"name":a["name"],"group":a["group"],"description":a["description"],
               "inputSchema":schema,"example":a["example"],"returns":a["returns"]});
        let links = self.result_links(a["name"].as_str().unwrap());
        if !links.is_empty() {
            spec["resultLinks"] = Value::Array(links);
        }
        spec
    }
}
