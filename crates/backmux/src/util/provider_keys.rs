//! Provider API key metadata, prefix checks, and OpenAI/Anthropic endpoints.
use crate::vault::Vault;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Key {
    pub provider: &'static str,
    pub label: &'static str,
    pub variable: &'static str,
    pub legacy: &'static str,
}

impl Key {
    pub fn matches(self, name: &str) -> bool {
        name == self.legacy || name == self.variable
    }
}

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

pub(crate) fn by_name(name: &str) -> Option<Key> {
    KEYS.iter().copied().find(|k| k.matches(name))
}

pub(crate) fn catalog_name(provider: &str, var: &str) -> Option<String> {
    if let Some(k) = by_name(var) {
        return (k.provider == provider).then(|| var.to_owned());
    }
    if KEYS.iter().any(|k| k.provider == provider) {
        return None;
    }
    if var
        == format!(
            "{}_API_KEY",
            provider.replace('-', "_").to_ascii_uppercase()
        )
    {
        return Some(var.to_owned());
    }
    let scoped = format!("proxy-{provider}-{var}");
    #[cfg(feature = "ai")]
    {
        crate::bmux::providers::valid(&scoped).then_some(scoped)
    }
    #[cfg(not(feature = "ai"))]
    {
        (!scoped.is_empty()
            && scoped.len() <= 128
            && scoped.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b)))
            .then_some(scoped)
    }
}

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

pub(crate) fn endpoint(key: Key) -> Option<(&'static str, &'static str)> {
    let url = match key.provider {
        "anthropic" => return Some(("anthropic", "https://api.anthropic.com")),
        "openai" => "https://api.openai.com/v1",
        "openrouter" => "https://openrouter.ai/api/v1",
        "venice" => "https://api.venice.ai/api/v1",
        "groq" => "https://api.groq.com/openai/v1",
        "deepseek" => "https://api.deepseek.com/v1",
        "mistral" => "https://api.mistral.ai/v1",
        "xai" => "https://api.xai.com/v1",
        "cerebras" => "https://api.cerebras.ai/v1",
        "fireworks-ai" => "https://api.fireworks.ai/inference/v1",
        "togetherai" => "https://api.together.xyz/v1",
        "moonshotai" => "https://api.moonshot.ai/v1",
        "perplexity" => "https://api.perplexity.ai",
        "google" => "https://generativelanguage.googleapis.com/v1beta/openai/",
        "cohere" => "https://api.cohere.ai/compatibility/v1",
        "minimax" => "https://api.minimax.io/v1",
        _ => return None,
    };
    Some(("openai", url))
}
