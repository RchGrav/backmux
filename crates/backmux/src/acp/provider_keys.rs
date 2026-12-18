//! Local key bindings. A provider's vault names are independent of the
//! variable a particular adapter reads. Never infer the recipient from a key.
mod catalog;
use super::harnesses::find_harness;
use crate::vault::Vault;
use catalog::{CATALOG, CLINE, OPENCODE, PI};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Key {
    pub provider: &'static str,
    pub label: &'static str,
    pub variable: &'static str,
    pub legacy: &'static str,
}

impl Key {
    pub fn description(self) -> String {
        match self.variable {
            "OPENROUTER_API_KEY" => {
                "OpenRouter routes requests to models from multiple providers using one API key."
            }
            "VENICE_API_KEY" => {
                "Venice hosts text and chat models behind an OpenAI-compatible API."
            }
            "ANTHROPIC_API_KEY" => "Anthropic provides direct API access to Claude models.",
            "OPENAI_API_KEY" => "OpenAI provides API access to GPT and reasoning models.",
            "GEMINI_API_KEY" => "Google provides access to Gemini models through the Gemini API.",
            "GROQ_API_KEY" => "Groq runs language models on its inference service.",
            "XAI_API_KEY" => "xAI provides access to Grok models through its API.",
            "MISTRAL_API_KEY" => "Mistral provides chat and code models through its API.",
            "DEEPSEEK_API_KEY" => "DeepSeek provides chat and reasoning models through its API.",
            "MOONSHOT_API_KEY" => "Moonshot AI provides API access to Kimi models.",
            "FIREWORKS_API_KEY" => "Fireworks AI hosts open models for inference.",
            "TOGETHER_API_KEY" => "Together AI hosts open models for inference.",
            "PERPLEXITY_API_KEY" => "Perplexity provides search and language model APIs.",
            _ => {
                return format!(
                    "{} supplies models through its API. Requests use your {} account.",
                    self.label, self.label
                )
            }
        }
        .into()
    }

    pub fn matches(self, name: &str) -> bool {
        name == self.legacy || name == self.variable
    }

    pub fn target(self, harness: &str) -> &'static str {
        if harness == "cline" {
            "CLINE_API_KEY"
        } else {
            self.variable
        }
    }
}

// Shared names for protocol endpoints, harness variables and older vaults.
// Client eligibility comes from direct() or advertised protocol slots.
#[rustfmt::skip]
pub(crate) const KEYS: &[Key] = &[
    Key { provider:"openrouter", label:"OpenRouter", variable:"OPENROUTER_API_KEY", legacy:"openrouter" },
    Key { provider:"venice", label:"Venice", variable:"VENICE_API_KEY", legacy:"venice" },
    Key { provider:"anthropic", label:"Anthropic", variable:"ANTHROPIC_API_KEY", legacy:"anthropic-api-key" },
    Key { provider:"openai", label:"OpenAI", variable:"OPENAI_API_KEY", legacy:"openai-api-key" },
    Key { provider:"google", label:"Gemini", variable:"GEMINI_API_KEY", legacy:"gemini-api-key" },
    Key { provider:"cerebras", label:"Cerebras", variable:"CEREBRAS_API_KEY", legacy:"cerebras" },
    Key { provider:"deepseek", label:"DeepSeek", variable:"DEEPSEEK_API_KEY", legacy:"deepseek" },
    Key { provider:"groq", label:"Groq", variable:"GROQ_API_KEY", legacy:"groq" },
    Key { provider:"minimax", label:"MiniMax", variable:"MINIMAX_API_KEY", legacy:"minimax" },
    Key { provider:"mistral", label:"Mistral", variable:"MISTRAL_API_KEY", legacy:"mistral" },
    Key { provider:"xai", label:"xAI", variable:"XAI_API_KEY", legacy:"xai" },
    Key { provider:"fireworks-ai", label:"Fireworks", variable:"FIREWORKS_API_KEY", legacy:"fireworks" },
    Key { provider:"moonshotai", label:"Moonshot", variable:"MOONSHOT_API_KEY", legacy:"moonshot" },
    Key { provider:"togetherai", label:"Together", variable:"TOGETHER_API_KEY", legacy:"together" },
    Key { provider:"cohere", label:"Cohere", variable:"COHERE_API_KEY", legacy:"cohere" },
    Key { provider:"perplexity", label:"Perplexity", variable:"PERPLEXITY_API_KEY", legacy:"perplexity" },
];

fn catalog_key(provider: &'static str, variable: &'static str) -> Key {
    let base = KEYS.iter().find(|k| k.variable == variable);
    let label = match provider {
        "openai-native" => "OpenAI",
        "gemini" => "Gemini",
        "together" => "Together",
        "fireworks" => "Fireworks",
        "moonshot" => "Moonshot",
        _ => base
            .filter(|k| k.provider == provider)
            .map_or(provider, |k| k.label),
    };
    Key {
        provider,
        variable,
        label,
        legacy: base.map_or(variable, |k| k.legacy),
    }
}

pub(crate) fn by_name(name: &str) -> Option<Key> {
    KEYS.iter().copied().find(|k| k.matches(name)).or_else(|| {
        CATALOG
            .iter()
            .find(|(_, v, _)| *v == name)
            .map(|&(id, v, _)| catalog_key(id, v))
    })
}

/// A catalog may add new provider IDs, but may not reassign a known key.
pub(crate) fn catalog_matches(provider: &str, var: &str) -> bool {
    if let Some(k) = by_name(var) {
        return k.provider == provider
            || CATALOG.iter().any(|&(id, v, _)| id == provider && v == var);
    }
    var == format!("{}_API_KEY",provider.replace('-', "_").to_ascii_uppercase())
        && !KEYS.iter().any(|k| k.provider == provider)
        && !CATALOG.iter().any(|&(id, _, _)| id == provider)
}

pub(crate) fn direct(harness: &str) -> impl Iterator<Item = Key> + '_ {
    let client = match harness {
        "cline" => CLINE,
        "opencode" => OPENCODE,
        "pi-acp" => PI,
        _ => 0,
    };
    CATALOG
        .iter()
        .filter(move |(_, _, flags)| flags & client != 0)
        .map(|&(id, v, _)| catalog_key(id, v))
        .chain(KEYS.iter().copied().filter(move |key| {
            client == 0
                && find_harness(harness).is_some_and(|spec| {
                    spec.secret_mappings
                        .iter()
                        .any(|(var, _)| *var == key.variable)
                })
        }))
}

/// Keep an existing default when both names are present. Explicit overrides
/// always refer to exactly the selected entry.
pub(crate) fn default_name<'a>(vault: &Vault, name: &'a str) -> &'a str {
    if vault.get(name).is_none() {
        if let Some(k) = by_name(name).filter(|k| vault.get(k.variable).is_some()) {
            return k.variable;
        }
    }
    name
}

pub(crate) fn prefix(value: &str) -> Option<&'static str> {
    [
        ("sk-or-v1-", "openrouter"),
        ("VCE_", "venice"),
        ("VCE-", "venice"),
        ("vce_", "venice"),
        ("vce-", "venice"),
        ("sk-ant-", "anthropic"),
        ("sk-proj-", "openai"),
        ("gsk_", "groq"),
        ("xai-", "xai"),
    ]
    .into_iter()
    .find_map(|(pattern, id)| value.starts_with(pattern).then_some(id))
}

pub(crate) fn usable(key: Key, value: &str) -> bool {
    value.len() >= crate::vault::mask::MIN_SECRET_LEN
        && value.bytes().all(|b| b.is_ascii_graphic())
        && check_prefix(key, value).is_ok()
}

pub(crate) fn check_prefix(key: Key, value: &str) -> Result<(), String> {
    if let Some(other) = prefix(value).filter(|id| {
        !KEYS
            .iter()
            .any(|k| k.provider == *id && k.variable == key.variable)
    }) {
        return Err(format!(
            "The key prefix suggests {other}. Check the provider."
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn one_name_can_bind_to_different_client_variables() {
        let key = by_name("OPENROUTER_API_KEY").unwrap();
        assert_eq!(by_name("openrouter"), Some(key));
        for agent in ["cline", "opencode", "pi-acp"] {
            assert!(direct(agent).any(|k| k == key));
        }
        assert_eq!(key.target("cline"), "CLINE_API_KEY");
        assert_eq!(key.target("opencode"), "OPENROUTER_API_KEY");
        assert!(!direct("cline").any(|k| k.provider == "venice"));
        assert!(!direct("unknown").any(|k| k == key));
        assert!(check_prefix(key, "VCE_example").is_err());
        assert!(check_prefix(key, "new-format").is_ok());
    }
    #[test]
    fn explicit_and_legacy_references_remain_distinct() {
        let dir = tempfile::tempdir().unwrap();
        let mut vault = Vault::open(dir.path().join("vault")).unwrap();
        vault.set("OPENROUTER_API_KEY", "first-example").unwrap();
        assert_eq!(default_name(&vault, "openrouter"), "OPENROUTER_API_KEY");
        let get = || crate::bmux::providers::Endpoint::get(dir.path(), "openrouter").unwrap();
        assert_eq!(get().credential.as_deref(), Some("OPENROUTER_API_KEY"));
        vault.set("openrouter", "second-example").unwrap();
        assert_eq!(get().credential.as_deref(), Some("openrouter"));
        assert_eq!(
            default_name(&vault, "OPENROUTER_API_KEY"),
            "OPENROUTER_API_KEY"
        );
    }
}
