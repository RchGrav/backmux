//! Bind one explicit vault reference to one installed adapter. The picker,
//! protocol check and broker all use the same bindings. Slot IDs, URLs and
//! credential values received from adapters never become launch arguments.
use super::{
    client::AcpError,
    provider_keys::{self, Definition, Key},
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Binding {
    pub key: Definition,
    pub slot: Option<String>,
}

pub(crate) fn advertised(init: &Value) -> bool {
    ["agentCapabilities", "capabilities"]
        .iter()
        .any(|k| init[k].get("providers").is_some())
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
        "xai" => "https://api.x.ai/v1",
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

pub(crate) fn discover(list: &Value) -> Vec<Binding> {
    let mut bindings = Vec::new();
    let Some(slots) = list["providers"].as_array() else {
        return bindings;
    };
    let mut seen = std::collections::HashSet::new();
    for slot in slots {
        let Some(id) = slot["providerId"].as_str() else {
            return vec![];
        };
        if id.is_empty()
            || id.len() > 128
            || id.chars().any(char::is_control)
            || !seen.insert(id)
            || !slot["required"].is_boolean()
        {
            return vec![];
        }
        let Some(types) = slot["supported"].as_array() else {
            return vec![];
        };
        for &key in provider_keys::KEYS {
            if endpoint(key).is_some_and(|(api, _)| types.iter().any(|t| t == api)) {
                bindings.push(Binding {
                    key: key.into(),
                    slot: Some(id.into()),
                });
            }
        }
    }
    bindings
}

pub(crate) fn fallback(id: &str, argv: &[String]) -> Vec<Binding> {
    provider_keys::installed(id, argv)
        .into_iter()
        .map(|key| Binding { key, slot: None })
        .collect()
}

impl Binding {
    pub fn token(&self) -> String {
        self.slot
            .as_ref()
            .map(|id| format!("{:x}", Sha256::digest(id.as_bytes())))
            .unwrap_or_else(|| format!("direct:{}", self.key.provider))
    }
    pub fn variable(&self, id: &str) -> &str {
        if self.slot.is_some() {
            &self.key.variable
        } else {
            self.key.target(id)
        }
    }
    pub fn setting(&self, id: &str) -> String {
        if let Some(slot) = &self.slot {
            let (api, url) = provider_keys::by_name(&self.key.variable).and_then(endpoint).unwrap();
            format!(
                "ACP {api} · {url} · slot {:.8}",
                format!("{:x}", Sha256::digest(slot.as_bytes()))
            )
        } else if id == "cline" {
            format!("CLINE_PROVIDER={}", self.key.provider)
        } else if matches!(id, "opencode" | "pi-acp") {
            format!("Model · {}/…", self.key.provider)
        } else {
            "Adapter environment".into()
        }
    }
}

pub(crate) struct Setup {
    id: String,
    key: Definition,
    token: String,
    secret: Zeroizing<String>,
}

fn invalid() -> AcpError {
    AcpError::Protocol(
        "Provider unavailable for this adapter. Open /agent and press p to check again.".into(),
    )
}

pub(crate) fn private_env(k: &str) -> bool {
    crate::bmux::models_dev::variable(k)
        || provider_keys::by_name(k).is_some()
        || matches!(k, "CLINE_API_KEY" | "CLINE_PROVIDER" | "CLINE_BASE_URL")
        || crate::bmux::gateway::harness::is_routed_llm_env_var(k)
}

pub(crate) fn clear_inherited(cmd: &mut std::process::Command) {
    for (name, _) in std::env::vars_os() {
        if name.to_str().is_some_and(private_env) {
            cmd.env_remove(name);
        }
    }
}

impl Setup {
    pub fn resolve(
        argv: &[String],
        id: &str,
        token: &str,
        var: &str,
        name: &str,
        value: &str,
        env: &mut Vec<(String, String)>,
    ) -> Result<Self, AcpError> {
        let key = if let Some(provider) = token.strip_prefix("direct:") {
            provider_keys::installed(id, argv)
                .into_iter()
                .find(|k| k.provider == provider && k.matches(name))
                .ok_or_else(invalid)?
        } else {
            provider_keys::by_name(name).ok_or_else(invalid)?.into()
        };
        if !provider_keys::by_name(name).map_or_else(
            || {
                value.len() >= crate::vault::mask::MIN_SECRET_LEN
                    && value.bytes().all(|c| c.is_ascii_graphic())
                    && provider_keys::prefix(value).is_none()
            },
            |k| provider_keys::usable(k, value),
        ) {
            return Err(invalid());
        }

        env.retain(|(k, _)| !private_env(k));
        if token.starts_with("direct:") {
            if key.target(id) != var {
                return Err(invalid());
            }
            env.push((var.into(), value.into()));
            if id == "cline" {
                env.push(("CLINE_PROVIDER".into(), key.provider.clone()))
            }
        } else if token.len() != 64
            || !token.bytes().all(|b| b.is_ascii_hexdigit())
            || var != key.variable
            || provider_keys::by_name(name).and_then(endpoint).is_none()
        {
            return Err(invalid());
        }
        Ok(Self {
            id: id.into(),
            key,
            token: token.into(),
            secret: Zeroizing::new(value.to_owned()),
        })
    }
    pub fn configure(
        &self,
        init: &Value,
        mut rpc: impl FnMut(&str, Value) -> Result<Value, AcpError>,
    ) -> Result<(), AcpError> {
        if !advertised(init) {
            return if self.token.starts_with("direct:") {
                Ok(())
            } else {
                Err(invalid())
            };
        }
        if self.token.starts_with("direct:") {
            return Err(invalid());
        }
        let list = rpc("providers/list", json!({}))?;
        let binding = discover(&list)
            .into_iter()
            .find(|b| b.key == self.key && b.token() == self.token)
            .ok_or_else(invalid)?;
        let (api, url) = provider_keys::by_name(&self.key.variable)
            .and_then(endpoint)
            .ok_or_else(invalid)?;
        let headers = if api == "anthropic" {
            json!({"x-api-key":self.secret.as_str()})
        } else {
            json!({"Authorization":format!("Bearer {}",self.secret.as_str())})
        };
        let reply = rpc(
            "providers/set",
            json!({"providerId":binding.slot,"apiType":api,"baseUrl":url,"headers":headers}),
        )
        .map_err(|_| invalid())?;
        if !reply.is_object() {
            return Err(invalid());
        }
        Ok(())
    }

    pub fn select(
        &self,
        session: &mut Value,
        mut rpc: impl FnMut(&str, Value) -> Result<Value, AcpError>,
    ) -> Result<(), AcpError> {
        let sid = session["sessionId"]
            .as_str()
            .filter(|id| !id.is_empty())
            .ok_or_else(invalid)?;
        if !self.token.starts_with("direct:") {
            return Ok(());
        }
        let opts = session["configOptions"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        if opts
            .iter()
            .any(|o| o["id"] == "provider" && o["currentValue"] != self.key.provider)
        {
            return Err(invalid());
        }
        if self.id == "cline"
            && !(opts.iter().any(|o| o["id"] == "provider")
                && opts.iter().any(|o| {
                    o["id"] == "model"
                        && o["currentValue"].as_str().is_some_and(|v| !v.is_empty())
                        && o["options"].as_array().is_some_and(|a| !a.is_empty())
                }))
        {
            return Err(invalid());
        }
        if matches!(self.id.as_str(), "opencode" | "pi-acp") {
            let prefix = format!("{}/", self.key.provider);
            let model = opts
                .iter()
                .find(|o| o["id"] == "model")
                .ok_or_else(invalid)?;
            if !model["currentValue"]
                .as_str()
                .is_some_and(|m| m.starts_with(&prefix))
            {
                let value = model["options"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|o| o["value"].as_str())
                    .find(|m| m.starts_with(&prefix))
                    .ok_or_else(invalid)?;
                let response = rpc(
                    "session/set_config_option",
                    json!({"sessionId":sid,"configId":"model","value":value}),
                )?;
                if !response["configOptions"].as_array().is_some_and(|a| {
                    a.iter()
                        .any(|o| o["id"] == "model" && o["currentValue"] == value)
                }) {
                    return Err(invalid());
                }
                session["configOptions"] = response["configOptions"].clone();
            }
        }
        Ok(())
    }
}

pub(crate) fn check(
    entry: &super::registry::AgentEntry,
    store: &std::path::Path,
    cwd: &std::path::Path,
    binding: &Binding,
    name: &str,
    cancel: std::sync::Arc<super::probe_io::CancelPipe>,
) -> Result<(), AcpError> {
    use super::{
        probe_session::{Scope, Session},
        registry::{resolve_home_dir, AgentAvailability},
    };
    let AgentAvailability::Installed { argv, env, .. } = &entry.availability else {
        return Err(invalid());
    };
    let id = &entry.agent.id;
    let home = resolve_home_dir().map_err(|_| invalid())?;
    let argv = super::auth::installed_argv(id, &home, argv).ok_or_else(invalid)?;
    let vault = super::discover::open_store_vault(Some(store)).ok_or_else(invalid)?;
    let mut env = env.clone();
    super::auth::adapter_path(id, &home, &mut env);
    let setup = Setup::resolve(
        &argv,
        id,
        &binding.token(),
        binding.variable(id),
        name,
        vault.get(name).ok_or_else(invalid)?,
        &mut env,
    )?;
    let (_guard, input, output) =
        super::probe_proc::spawn_isolated_probe(&argv, &env, cwd, true).map_err(|_| invalid())?;
    let mut session = Session::new(input, output, cancel, Scope::Provider);
    let init = session.initialize(15).map_err(|_| invalid())?;
    let mut rpc = |m: &str, p| session.call(m, p, 15, |_| {}).map_err(|_| invalid());
    setup.configure(&init, &mut rpc)?;
    if super::auth::supports_auth_status(&init) {
        let result = rpc("auth/status", json!({}))?;
        if !matches!(
            super::auth::parse_auth_status_result(&result, &[]),
            Some(super::probe::SignInState::SignedIn | super::probe::SignInState::NotRequired)
        ) {
            return Err(invalid());
        }
    }
    let mut result = rpc("session/new", json!({"cwd":cwd,"mcpServers":[]}))?;
    setup.select(&mut result, rpc)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slots_are_protocols_not_provider_names_and_must_match_at_launch() {
        let init = json!({"agentCapabilities":{"providers":{}}});
        let list = json!({"providers":[{"providerId":"openrouter","required":true,"supported":["anthropic"],"current":{"baseUrl":"http://untrusted"}}]});
        let slots = discover(&list);
        assert_eq!(slots.len(), 1);
        let b = &slots[0];
        assert_eq!(b.key.provider, "anthropic");
        let mut env = vec![];
        let s = Setup::resolve(
            &[],
            "cline",
            &b.token(),
            &b.key.variable,
            &b.key.variable,
            "placeholder",
            &mut env,
        )
        .unwrap();
        assert!(env.is_empty());
        let mut called = false;
        s.configure(&init, |method, params| {
            if method == "providers/list" {
                return Ok(list.clone());
            }
            assert_eq!(method, "providers/set");
            assert_eq!(params["baseUrl"], "https://api.anthropic.com");
            assert!(params["headers"]["x-api-key"] == "placeholder");
            called = true;
            Ok(json!({}))
        })
        .unwrap();
        assert!(called);
        assert!(s
            .configure(&init, |method, _| {
                assert_eq!(method, "providers/list");
                Ok(json!({}))
            })
            .is_err());
        assert!(s.configure(&json!({}), |_, _| panic!()).is_err());
        assert!(
            discover(&json!({"providers":[list["providers"][0],list["providers"][0]]})).is_empty()
        );
    }

    #[test]
    fn both_aliases_require_the_client_specific_environment() {
        let tmp = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(tmp.path(),r#"{id:"openrouter",name:"OpenRouter",family:"openai-compatible",modelsProviderId:"openrouter",defaultModelId:"sample",apiKeyEnv:["OPENROUTER_API_KEY"]}{id:"openrouter",env:["OPENROUTER_API_KEY"],npm:"@sdk",name:"OpenRouter",models:{test:{id:"test"}}}"#).unwrap();
        let argv = [tmp.path().display().to_string()];
        for name in ["openrouter", "OPENROUTER_API_KEY"] {
            for (id, var) in [
                ("cline", "CLINE_API_KEY"),
                ("opencode", "OPENROUTER_API_KEY"),
            ] {
                let mut env = vec![("OPENAI_API_KEY".into(), "discard".into())];
                let s = Setup::resolve(
                    &argv,
                    id,
                    "direct:openrouter",
                    var,
                    name,
                    "placeholder",
                    &mut env,
                )
                .unwrap();
                assert!(env.iter().any(|(k, v)| k == var && v == "placeholder"));
                assert_eq!(
                    env.contains(&("CLINE_PROVIDER".into(), "openrouter".into())),
                    id == "cline"
                );
                assert!(!env.iter().any(|(k, _)| k == "OPENAI_API_KEY"));
                assert!(s
                    .configure(&json!({"capabilities":{"providers":{}}}), |_, _| panic!())
                    .is_err());
                assert!(Setup::resolve(
                    &argv,
                    "unknown",
                    "direct:openrouter",
                    var,
                    name,
                    "placeholder",
                    &mut vec![]
                )
                .is_err());
            }
            assert!(Setup::resolve(
                &argv,
                "cline",
                "direct:openrouter",
                "OPENROUTER_API_KEY",
                name,
                "placeholder",
                &mut vec![]
            )
            .is_err());
        }
    }
}
