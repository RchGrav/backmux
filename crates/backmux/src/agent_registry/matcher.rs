//! Identify terminal programs from local native registry metadata.
use super::{all_harnesses, find_harness, load_manifest_cached_only, NativeAgentManifest};
use crate::settings::{setting_in, settings_path};
use std::{collections::HashMap, path::Path};

const OTHER_PROGRAMS: &[&str] = &["hermes", "crush"];
const KNOWN_PACKAGES: &[(&str, &str)] = &[
    ("@github/copilot", "copilot"),
    ("@anthropic-ai/claude-code", "claude"),
    ("@openai/codex", "codex"),
    ("@google/gemini-cli", "gemini"),
];

fn basename(word: &str) -> String {
    let mut name = word.rsplit('/').next().unwrap_or("").to_ascii_lowercase();
    if let Some((stem, ext)) = name.rsplit_once('.') {
        if matches!(ext, "js" | "mjs" | "cjs" | "ts" | "py" | "exe" | "sh" | "cmd") {
            name.truncate(stem.len());
        }
    }
    name
}

fn interpreter(name: &str) -> bool {
    matches!(
        name,
        "node" | "nodejs" | "bun" | "bunx" | "deno" | "npx" | "pnpx" | "pnpm"
            | "yarn" | "tsx" | "ts-node" | "uv" | "uvx" | "pipx" | "env" | "ruby" | "perl"
    ) || name.starts_with("python") || name.starts_with("pypy")
}

fn shell(name: &str) -> bool {
    matches!(name, "sh" | "bash" | "zsh" | "dash" | "fish" | "ksh" | "mksh")
}

fn generic(name: &str) -> bool {
    interpreter(name)
        || shell(name)
        || matches!(name, "cli" | "main" | "index" | "run" | "agent" | "server" | "npm" | "backmux" | "backmux-test")
}

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('-')
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

fn runner_arg<'a>(args: &[&'a str]) -> Option<&'a str> {
    args.iter()
        .copied()
        .find(|a| !a.starts_with('-') && !a.contains('=') && !matches!(*a, "run" | "exec" | "x" | "tool" | "dlx"))
}

fn matches_name(word: &str, name: &str) -> bool {
    word.strip_prefix(name)
        .is_some_and(|suffix| suffix.is_empty() || suffix.starts_with(['-', '_']))
}

pub fn program_name(argv: &[&str]) -> Option<String> {
    let name = basename(argv.first()?);
    let name = if interpreter(&name) {
        basename(runner_arg(&argv[1..])?)
    } else {
        name
    };
    valid_name(&name).then_some(name)
}

#[derive(Default)]
pub struct AgentMatcher {
    programs: HashMap<String, Option<String>>,
    extra: Vec<String>,
}

impl AgentMatcher {
    pub fn cached(home: &Path) -> Self {
        let extra = std::fs::read_to_string(settings_path(home))
            .ok()
            .and_then(|s| setting_in(&s, "agents"))
            .unwrap_or_default();
        Self::new(&load_manifest_cached_only(home), &extra)
    }

    pub fn new(manifest: &NativeAgentManifest, extra: &str) -> Self {
        let mut programs: HashMap<String, Option<String>> = HashMap::new();
        for agent in &manifest.agents {
            for candidate in [agent.bin.as_str(), agent.id.as_str()] {
                let name = basename(candidate);
                if valid_name(&name) && !generic(&name) {
                    programs
                        .entry(name)
                        .and_modify(|old| {
                            if old.as_deref() != Some(&agent.id) {
                                *old = None;
                            }
                        })
                        .or_insert_with(|| Some(agent.id.clone()));
                }
            }
        }
        Self {
            programs,
            extra: extra
                .split([',', ' ', '\t'])
                .filter(|s| valid_name(s))
                .map(str::to_ascii_lowercase)
                .collect(),
        }
    }

    pub fn identify(&self, argv: &[&str]) -> Option<&str> {
        let label = self.label(argv, true)?;
        Some(find_harness(label).map_or(label, |h| h.id))
    }

    pub fn label(&self, argv: &[&str], allow_registry: bool) -> Option<&str> {
        let executable = basename(argv.first()?);
        if let Some(label) = self.by_name(&executable, allow_registry) {
            return Some(label);
        }
        if shell(&executable) {
            if allow_registry && argv.get(1).is_some_and(|a| !a.starts_with('-')) {
                return self.by_script(argv[1], true);
            }
            let command = argv.windows(2).find(|p| matches!(p[0], "-c" | "-lc" | "-ic"))?[1];
            let word = command
                .trim_start_matches([' ', '\t', '(', '{'])
                .split([';', '&', '|', ')'])
                .next()?
                .split_ascii_whitespace()
                .find(|w| !matches!(*w, "exec" | "env" | "command") && !w.contains('='))?;
            return self.by_script(word, allow_registry);
        }
        if !interpreter(&executable) {
            return None;
        }
        self.by_script(runner_arg(&argv[1..])?, allow_registry)
    }

    fn by_name(&self, word: &str, allow_registry: bool) -> Option<&str> {
        let all = all_harnesses();
        for spec in all.iter().filter(|s| !s.is_legacy()) {
            for &name in std::iter::once(&spec.id).chain(spec.aliases) {
                if matches_name(word, name) {
                    return Some(spec.id);
                }
            }
        }
        for spec in all.iter().filter(|s| s.is_legacy()) {
            for &name in std::iter::once(&spec.id).chain(spec.aliases) {
                if matches_name(word, name) {
                    return Some(spec.id);
                }
            }
        }
        if let Some(&name) = OTHER_PROGRAMS.iter().find(|n| matches_name(word, n)) {
            return Some(name);
        }
        if let Some(name) = self.extra.iter().find(|n| matches_name(word, n)) {
            return Some(name);
        }
        allow_registry.then(|| self.programs.get(word)?.as_deref()).flatten()
    }

    fn by_script(&self, word: &str, allow_registry: bool) -> Option<&str> {
        for &(pkg, name) in KNOWN_PACKAGES {
            if word.contains(&format!("/{pkg}/")) {
                return Some(name);
            }
        }
        self.by_name(&basename(word), allow_registry)
    }
}
