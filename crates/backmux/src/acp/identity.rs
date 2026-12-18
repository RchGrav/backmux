//! Identify terminal programs from local registry metadata. This code never
//! probes a program or grants permission to send it input.
use super::{
    harnesses::{all_harnesses, find_harness},
    registry::{self, AcpRegistry, Platform},
};
use crate::settings::{setting_in, settings_path};
use std::{collections::HashMap, path::Path};

#[cfg(test)]
mod tests;

const OTHER_PROGRAMS: &[&str] = &["pi", "hermes", "crush", "aider", "goose", "copilot"];
const KNOWN_PACKAGES: &[(&str, &str)] = &[
    ("@github/copilot", "copilot"),
    ("@anthropic-ai/claude-code", "claude"),
    ("@agentclientprotocol/claude-agent-acp", "claude"),
    ("@openai/codex", "codex"),
    ("@agentclientprotocol/codex-acp", "codex"),
    ("@google/gemini-cli", "gemini"),
];

fn basename(word: &str) -> String {
    let mut name = word.rsplit('/').next().unwrap_or("").to_ascii_lowercase();
    if let Some((stem, ext)) = name.rsplit_once('.') {
        if matches!(
            ext,
            "js" | "mjs" | "cjs" | "ts" | "py" | "exe" | "sh" | "cmd"
        ) {
            name.truncate(stem.len());
        }
    }
    name
}

fn interpreter(name: &str) -> bool {
    matches!(
        name,
        "node"
            | "nodejs"
            | "bun"
            | "bunx"
            | "deno"
            | "npx"
            | "pnpx"
            | "pnpm"
            | "yarn"
            | "tsx"
            | "ts-node"
            | "uv"
            | "uvx"
            | "pipx"
            | "env"
            | "ruby"
            | "perl"
    ) || name.starts_with("python")
        || name.starts_with("pypy")
        || name
            .strip_prefix("node")
            .is_some_and(|v| v.starts_with(|ch: char| ch.is_ascii_digit()))
}

fn shell(name: &str) -> bool {
    matches!(
        name,
        "sh" | "bash" | "zsh" | "dash" | "fish" | "ksh" | "mksh"
    )
}

fn generic(name: &str) -> bool {
    interpreter(name)
        || shell(name)
        || matches!(
            name,
            "cli"
                | "main"
                | "index"
                | "run"
                | "acp"
                | "acp-run"
                | "agent"
                | "server"
                | "npm"
                | "java"
                | "backmux"
                | "backmux-test"
        )
}

fn runner_arg<'a>(args: &[&'a str]) -> Option<&'a str> {
    args.iter().copied().find(|a| {
        !a.starts_with('-')
            && !a.contains('=')
            && !matches!(*a, "run" | "exec" | "x" | "tool" | "dlx")
    })
}

/// Select the program name saved by `--agent`.
pub fn program_name(argv: &[&str]) -> Option<String> {
    let name = basename(argv.first()?);
    let name = if interpreter(&name) {
        basename(runner_arg(&argv[1..])?)
    } else {
        name
    };
    valid_name(&name).then_some(name)
}

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('-')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

fn package_name(spec: &str) -> &str {
    let spec = spec.split_once("==").map_or(spec, |(pkg, _)| pkg);
    match spec.rsplit_once('@') {
        Some((pkg, _)) if !pkg.is_empty() => pkg,
        _ => spec,
    }
}

fn matches_name(word: &str, name: &str) -> bool {
    word.strip_prefix(name)
        .is_some_and(|suffix| suffix.is_empty() || suffix.starts_with(['-', '_']))
}

type Names = HashMap<String, Option<String>>;

fn insert(map: &mut Names, key: &str, id: &str) {
    // A basename shared by unrelated distributions cannot identify either.
    map.entry(key.to_ascii_lowercase())
        .and_modify(|old| {
            if old.as_deref() != Some(id) {
                *old = None;
            }
        })
        .or_insert_with(|| Some(id.to_owned()));
}

#[derive(Default)]
pub struct AgentMatcher {
    programs: Names,
    packages: Names,
    extra: Vec<String>,
}

impl AgentMatcher {
    /// Read the same registry and additional program names used for terminal discovery.
    pub fn cached(home: &Path) -> Self {
        let extra = std::fs::read_to_string(settings_path(home))
            .ok()
            .and_then(|s| setting_in(&s, "agents"))
            .unwrap_or_default();
        Self::new(&registry::load_registry_cached_only(home), &extra)
    }

    pub fn new(registry: &AcpRegistry, extra: &str) -> Self {
        let mut matcher = Self {
            extra: extra
                .split([',', ' ', '\t'])
                .filter(|s| valid_name(s))
                .map(str::to_ascii_lowercase)
                .collect(),
            ..Self::default()
        };
        let platform = Platform::current().key();
        for agent in &registry.agents {
            let id = &agent.id;
            if !valid_name(id) {
                continue;
            }
            let dist = &agent.distribution;
            if let Some(bin) = dist.binary.get(&platform) {
                matcher.binary(&bin.cmd, id);
            }
            for pkg in [&dist.npx, &dist.uvx].into_iter().flatten() {
                let name = package_name(&pkg.package);
                if !name.is_empty() {
                    insert(&mut matcher.packages, name, id);
                    matcher.binary(name, id);
                }
            }
            matcher.binary(id, id);
        }
        matcher
    }

    fn binary(&mut self, command: &str, id: &str) {
        let name = basename(command);
        if valid_name(&name) && !generic(&name) {
            insert(&mut self.programs, &name, id);
        }
    }

    pub fn identify(&self, argv: &[&str]) -> Option<&str> {
        let label = self.label(argv, true)?;
        Some(find_harness(label).map_or(label, |spec| spec.registry_id))
    }

    /// Use the same short harness name for live peers and saved sessions.
    pub(crate) fn harness(&self, argv: &[&str]) -> Option<&str> {
        let id = self.identify(argv)?;
        Some(find_harness(id).map_or(id, |spec| spec.name))
    }

    /// Only built-in names and user choices qualify for automatic input.
    pub fn label(&self, argv: &[&str], allow_registry: bool) -> Option<&str> {
        let first = *argv.first()?;
        let executable = basename(first);
        if let Some(label) = self.by_name(&executable, allow_registry) {
            return Some(label);
        }
        if shell(&executable) {
            // A script with a shell shebang appears as `sh /path/to/script`.
            if allow_registry && argv.get(1).is_some_and(|a| !a.starts_with('-')) {
                return self.by_script(argv[1], true);
            }
            let command = argv
                .windows(2)
                .find(|pair| matches!(pair[0], "-c" | "-lc" | "-ic"))?[1];
            let word = command
                .trim_start_matches([' ', '\t', '(', '{'])
                .split([';', '&', '|', ')'])
                .next()?
                .split_ascii_whitespace()
                .find(|word| !matches!(*word, "exec" | "env" | "command") && !word.contains('='))?;
            return self.by_script(word, allow_registry);
        }
        if !interpreter(&executable) {
            return None;
        }
        let runner = matches!(
            executable.as_str(),
            "uvx" | "uv" | "npx" | "pnpx" | "bunx" | "pnpm" | "pipx" | "yarn"
        );
        // Inline source and its positional arguments are not a program name.
        if !runner
            && executable != "env"
            && argv[1..]
                .iter()
                .take_while(|a| a.starts_with('-') && **a != "--")
                .any(|a| matches!(*a, "-c" | "-e" | "--eval" | "-p" | "--print"))
        {
            return None;
        }
        if allow_registry && runner {
            if let Some(spec) = argv[1..].iter().find(|a| {
                !a.starts_with('-') && !matches!(**a, "run" | "x" | "dlx" | "tool" | "exec")
            }) {
                if let Some(Some(id)) = self.packages.get(package_name(spec)) {
                    return Some(id);
                }
            }
        }
        self.by_script(runner_arg(&argv[1..])?, allow_registry)
    }

    fn by_name(&self, word: &str, allow_registry: bool) -> Option<&str> {
        for spec in all_harnesses() {
            for &name in std::iter::once(&spec.name).chain(spec.aliases) {
                if matches_name(word, name) {
                    return Some(name);
                }
            }
        }
        if let Some(&name) = OTHER_PROGRAMS.iter().find(|name| matches_name(word, name)) {
            return Some(name);
        }
        if let Some(name) = self.extra.iter().find(|name| matches_name(word, name)) {
            return Some(name);
        }
        if allow_registry {
            return self.programs.get(word)?.as_deref();
        }
        None
    }

    fn by_script(&self, word: &str, allow_registry: bool) -> Option<&str> {
        for &(pkg, name) in KNOWN_PACKAGES {
            if word.contains(&format!("/{pkg}/")) {
                return Some(name);
            }
        }
        if allow_registry {
            if let Some((_, script)) = word.rsplit_once("/node_modules/") {
                let mut parts = script.split('/');
                let first = parts.next()?;
                let package = if first.starts_with('@') {
                    format!("{first}/{}", parts.next()?)
                } else {
                    first.to_string()
                };
                if let Some(Some(id)) = self.packages.get(&package) {
                    return Some(id);
                }
            }
        }
        self.by_name(&basename(word), allow_registry)
    }
}
