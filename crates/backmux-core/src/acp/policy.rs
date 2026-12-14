//! Named permission and sandbox policies (`~/.config/backmux/policies/<name>.txt`).
//!
//! Plain-text `key value` format with `#` comments. Fails closed on unknown
//! keys, unknown tool kinds, invalid values, or symlinks (`O_NOFOLLOW`).

pub use super::policy_store::{
    ensure_default_policy, list_policy_names, load_policy, policies_dir, policy_file_path,
};

/// Maximum policy name length.
pub const MAX_POLICY_NAME_LEN: usize = 64;

/// ACP tool call kinds (`session/request_permission` `toolCall.kind`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(usize)]
pub enum ToolKind {
    Read = 0,
    Edit = 1,
    Delete = 2,
    Move = 3,
    Search = 4,
    Execute = 5,
    Think = 6,
    Fetch = 7,
    Other = 8,
}

pub const ALL_TOOL_KINDS: [ToolKind; 9] = [
    ToolKind::Read,
    ToolKind::Edit,
    ToolKind::Delete,
    ToolKind::Move,
    ToolKind::Search,
    ToolKind::Execute,
    ToolKind::Think,
    ToolKind::Fetch,
    ToolKind::Other,
];

impl ToolKind {
    /// Strict parser for policy files; fails closed on unknown kinds.
    pub fn parse_strict(s: &str) -> Option<Self> {
        match s {
            "read" => Some(Self::Read),
            "edit" => Some(Self::Edit),
            "delete" => Some(Self::Delete),
            "move" => Some(Self::Move),
            "search" => Some(Self::Search),
            "execute" => Some(Self::Execute),
            "think" => Some(Self::Think),
            "fetch" => Some(Self::Fetch),
            "other" => Some(Self::Other),
            _ => None,
        }
    }

    /// Maps an ACP `toolCall.kind` string to `ToolKind` (missing/unrecognized -> `Other`).
    pub fn from_acp(s: Option<&str>) -> Self {
        s.and_then(Self::parse_strict).unwrap_or(Self::Other)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::Edit => "edit",
            Self::Delete => "delete",
            Self::Move => "move",
            Self::Search => "search",
            Self::Execute => "execute",
            Self::Think => "think",
            Self::Fetch => "fetch",
            Self::Other => "other",
        }
    }
}

/// Decision for an ACP `session/request_permission` tool call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PermissionDecision {
    Allow,
    Ask,
    Deny,
}

impl PermissionDecision {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "allow" => Some(Self::Allow),
            "ask" => Some(Self::Ask),
            "deny" => Some(Self::Deny),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Allow => "allow",
            Self::Ask => "ask",
            Self::Deny => "deny",
        }
    }
}

/// Parsed permission and sandbox policy specification.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PolicySpec {
    pub(crate) builtin_system: bool,
    pub name: String,
    pub sandbox: Option<bool>,
    pub network: Option<String>,
    pub read_only: Option<bool>,
    pub volumes: Vec<String>,
    pub tmpfs: Vec<String>,
    pub ports: Vec<String>,
    pub exclude_sections: Vec<String>,
    pub skip_permissions: Option<bool>,
    pub default_permission: PermissionDecision,
    pub permissions: [Option<PermissionDecision>; 9],
}

impl PolicySpec {
    /// Returns the effective decision for `kind`, falling back to `default_permission`.
    pub fn permission_for(&self, kind: ToolKind) -> PermissionDecision {
        self.permissions[kind as usize].unwrap_or(self.default_permission)
    }

    /// True if at least one tool kind is auto-allowed by this policy.
    pub fn allows_any_tool(&self) -> bool {
        ALL_TOOL_KINDS
            .iter()
            .any(|&k| self.permission_for(k) == PermissionDecision::Allow)
    }

    /// True if every tool kind is auto-allowed by this policy.
    pub fn allows_all_tools(&self) -> bool {
        ALL_TOOL_KINDS
            .iter()
            .all(|&k| self.permission_for(k) == PermissionDecision::Allow)
    }
}

/// A named policy's decision for `kind`. An `allow` becomes `ask` when the
/// agent runs outside a sandbox that the policy did not turn off, for example
/// after `--no-sandbox` or with no `sandbox` setting. A policy with
/// `sandbox off`, such as the built-in `system` role, keeps its `allow`: the
/// person chose that access. `deny` rules always deny.
pub(crate) fn named_decision(spec: &PolicySpec, kind: ToolKind, sandboxed: bool) -> PermissionDecision {
    let d = spec.permission_for(kind);
    if !sandboxed && d == PermissionDecision::Allow && spec.sandbox != Some(false) {
        PermissionDecision::Ask
    } else {
        d
    }
}

/// Single source of truth for whether a local ACP broker runs sandboxed:
/// remote `--host` launches never use the local sandbox, an explicit
/// `--sandbox`/`--no-sandbox` overrides the policy, and an unset `sandbox`
/// setting in a policy defaults to off (must be explicitly `sandbox on`).
pub fn policy_wants_local_sandbox(
    has_host: bool,
    explicit_sandbox: Option<bool>,
    policy_sandbox: Option<bool>,
) -> bool {
    if has_host {
        return false;
    }
    if let Some(explicit) = explicit_sandbox {
        return explicit;
    }
    policy_sandbox == Some(true)
}

/// Active permission policy held by an ACP broker server.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum BrokerPolicy {
    #[default]
    Ask,
    AllowAll,
    Named(PolicySpec),
}

impl BrokerPolicy {
    pub fn evaluate(&self, kind: ToolKind) -> PermissionDecision {
        match self {
            Self::Ask => PermissionDecision::Ask,
            Self::AllowAll => PermissionDecision::Allow,
            Self::Named(spec) => spec.permission_for(kind),
        }
    }

    pub fn mode_str(&self) -> &'static str {
        match self {
            Self::Ask => "ask",
            Self::AllowAll => "allow_all",
            Self::Named(_) => "named",
        }
    }

    pub fn policy_name(&self) -> Option<&str> {
        match self {
            Self::Ask => None,
            Self::AllowAll => Some("allow-all"),
            Self::Named(spec) => Some(&spec.name),
        }
    }
}

/// Text written to `~/.config/backmux/policies/default.txt` on first run.
pub const DEFAULT_POLICY_TEXT: &str = "\
# Backmux default permission and sandbox policy.
# Edit this file to change defaults for `--policy default`.
sandbox on
network default
skip_permissions on
permission read allow
permission edit allow
permission delete allow
permission move allow
permission search allow
permission execute allow
permission think allow
permission fetch allow
permission other allow
";

/// Compiled-in `default` policy used when `default.txt` does not exist.
pub fn default_policy() -> PolicySpec {
    PolicySpec {
        builtin_system: false,
        name: "default".to_string(),
        sandbox: Some(true),
        network: Some("default".to_string()),
        read_only: None,
        volumes: Vec::new(),
        tmpfs: Vec::new(),
        ports: Vec::new(),
        exclude_sections: Vec::new(),
        skip_permissions: Some(true),
        default_permission: PermissionDecision::Allow,
        permissions: [Some(PermissionDecision::Allow); 9],
    }
}

/// Validates a policy name: `[a-z0-9][a-z0-9_-]*`, 1..=64 chars.
pub fn validate_policy_name(name: &str) -> bool {
    let b = name.as_bytes();
    if b.is_empty() || b.len() > MAX_POLICY_NAME_LEN {
        return false;
    }
    if !(b[0].is_ascii_lowercase() || b[0].is_ascii_digit()) {
        return false;
    }
    b.iter()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'_' || *c == b'-')
}

fn parse_on_off(s: &str, lineno: usize, key: &str) -> Result<bool, String> {
    match s {
        "on" => Ok(true),
        "off" => Ok(false),
        _ => Err(format!(
            "line {lineno}: invalid value '{s}' for '{key}' (expected 'on' or 'off')"
        )),
    }
}

fn strip_comment(raw: &str) -> &str {
    let trimmed = raw.trim_start_matches([' ', '\t']);
    if trimmed.starts_with('#') {
        return "";
    }
    let bytes = trimmed.as_bytes();
    for i in 1..bytes.len() {
        if bytes[i] == b'#' && (bytes[i - 1] == b' ' || bytes[i - 1] == b'\t') {
            return trimmed[..i].trim_end_matches([' ', '\t', '\r']);
        }
    }
    trimmed.trim_end_matches([' ', '\t', '\r'])
}

/// Compiled default sandbox allow-list used to validate `exclude_section` names.
const DEFAULT_ALLOW_TXT: &str = include_str!("../../../../data/sandbox/default-allow.txt");

/// Returns true if `section` is a named `[section]` in `data/sandbox/default-allow.txt`.
pub fn is_known_default_allow_section(section: &str) -> bool {
    if section.is_empty() {
        return false;
    }
    for raw in DEFAULT_ALLOW_TXT.lines() {
        let trimmed = raw.trim();
        if let Some(rest) = trimmed.strip_prefix('[') {
            if let Some(name) = rest.strip_suffix(']') {
                if name.trim() == section {
                    return true;
                }
            }
        }
    }
    false
}

/// Parses policy text, failing closed on any unknown key, kind, duplicate key,
/// unknown `exclude_section`, or invalid value.
pub fn parse_policy_text(name: &str, text: &str) -> Result<PolicySpec, String> {
    if !validate_policy_name(name) {
        return Err(format!("invalid policy name '{name}'"));
    }
    let mut spec = PolicySpec {
        builtin_system: false,
        name: name.to_string(),
        sandbox: None,
        network: None,
        read_only: None,
        volumes: Vec::new(),
        tmpfs: Vec::new(),
        ports: Vec::new(),
        exclude_sections: Vec::new(),
        skip_permissions: None,
        default_permission: PermissionDecision::Ask,
        permissions: [None; 9],
    };
    let mut seen_default_perm = false;

    for (idx, raw_line) in text.lines().enumerate() {
        let lineno = idx + 1;
        let line = strip_comment(raw_line);
        if line.is_empty() {
            continue;
        }
        let mut parts = line.split_whitespace();
        let key = parts.next().unwrap_or("");
        match key {
            "sandbox" => {
                if spec.sandbox.is_some() {
                    return Err(format!("line {lineno}: duplicate 'sandbox' key"));
                }
                let val = single_arg(parts, lineno, key)?;
                spec.sandbox = Some(parse_on_off(val, lineno, key)?);
            }
            "read_only" => {
                if spec.read_only.is_some() {
                    return Err(format!("line {lineno}: duplicate 'read_only' key"));
                }
                let val = single_arg(parts, lineno, key)?;
                spec.read_only = Some(parse_on_off(val, lineno, key)?);
            }
            "skip_permissions" => {
                if spec.skip_permissions.is_some() {
                    return Err(format!("line {lineno}: duplicate 'skip_permissions' key"));
                }
                let val = single_arg(parts, lineno, key)?;
                spec.skip_permissions = Some(parse_on_off(val, lineno, key)?);
            }
            "network" => {
                if spec.network.is_some() {
                    return Err(format!("line {lineno}: duplicate 'network' key"));
                }
                let val = single_arg(parts, lineno, key)?;
                if !validate_policy_name(val) {
                    return Err(format!("line {lineno}: invalid network name '{val}'"));
                }
                spec.network = Some(val.to_string());
            }
            "volume" => {
                let val = single_arg(parts, lineno, key)?;
                if !val.contains(':') {
                    return Err(format!(
                        "line {lineno}: invalid volume '{val}' (expected HOST:PATH[:ro])"
                    ));
                }
                spec.volumes.push(val.to_string());
            }
            "tmpfs" => {
                let val = single_arg(parts, lineno, key)?;
                if !val.starts_with('/') {
                    return Err(format!(
                        "line {lineno}: invalid tmpfs path '{val}' (must be absolute)"
                    ));
                }
                spec.tmpfs.push(val.to_string());
            }
            "port" => {
                let val = single_arg(parts, lineno, key)?;
                let segs: Vec<&str> = val.split(':').collect();
                let valid = match segs.as_slice() {
                    [hp, sp] => hp.parse::<u16>().is_ok_and(|p| p > 0) && sp.parse::<u16>().is_ok_and(|p| p > 0),
                    [ip, hp, sp] => {
                        ip.parse::<std::net::IpAddr>().is_ok()
                            && hp.parse::<u16>().is_ok_and(|p| p > 0)
                            && sp.parse::<u16>().is_ok_and(|p| p > 0)
                    }
                    _ => false,
                };
                if !valid {
                    return Err(format!(
                        "line {lineno}: invalid port '{val}' (expected [HOSTIP:]HOSTPORT:PORT)"
                    ));
                }
                spec.ports.push(val.to_string());
            }
            "exclude_section" => {
                let val = single_arg(parts, lineno, key)?;
                if val.len() >= 64
                    || val.bytes().any(|c| c <= 0x20 || c >= 0x7f || c == b'[' || c == b']')
                {
                    return Err(format!("line {lineno}: invalid section name '{val}'"));
                }
                if !is_known_default_allow_section(val) {
                    return Err(format!(
                        "line {lineno}: unknown default allow-list section '{val}'"
                    ));
                }
                spec.exclude_sections.push(val.to_string());
            }
            "permission" => {
                let kind_str = parts
                    .next()
                    .ok_or_else(|| format!("line {lineno}: 'permission' requires <kind> <decision>"))?;
                let dec_str = parts
                    .next()
                    .ok_or_else(|| format!("line {lineno}: 'permission {kind_str}' requires allow|ask|deny"))?;
                if parts.next().is_some() {
                    return Err(format!("line {lineno}: unexpected extra token after 'permission {kind_str} {dec_str}'"));
                }
                let decision = PermissionDecision::parse(dec_str).ok_or_else(|| {
                    format!(
                        "line {lineno}: invalid permission decision '{dec_str}' (expected allow, ask, or deny)"
                    )
                })?;
                if kind_str == "default" {
                    if seen_default_perm {
                        return Err(format!("line {lineno}: duplicate 'permission default' entry"));
                    }
                    seen_default_perm = true;
                    spec.default_permission = decision;
                } else if let Some(kind) = ToolKind::parse_strict(kind_str) {
                    if spec.permissions[kind as usize].is_some() {
                        return Err(format!(
                            "line {lineno}: duplicate 'permission {kind_str}' entry"
                        ));
                    }
                    spec.permissions[kind as usize] = Some(decision);
                } else {
                    return Err(format!("line {lineno}: unknown permission tool kind '{kind_str}'"));
                }
            }
            other => {
                return Err(format!("line {lineno}: unknown policy key '{other}'"));
            }
        }
    }
    Ok(spec)
}

fn single_arg<'a>(
    mut parts: impl Iterator<Item = &'a str>,
    lineno: usize,
    key: &str,
) -> Result<&'a str, String> {
    let val = parts
        .next()
        .ok_or_else(|| format!("line {lineno}: '{key}' requires a value"))?;
    if parts.next().is_some() {
        return Err(format!("line {lineno}: unexpected extra token for '{key}'"));
    }
    Ok(val)
}
