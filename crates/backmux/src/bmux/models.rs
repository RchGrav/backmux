use crate::vault::Vault;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{path::Path, time::Duration};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Provider {
    Venice,
    OpenRouter,
    Compatible,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Model {
    pub provider: Provider,
    pub provider_id: String,
    pub name: String,
    pub max_output: Option<u64>,
    pub vision: Option<bool>,
    pub reasoning: Option<bool>,
    pub streaming: Option<bool>,
    pub id: String,
    pub tools: Option<bool>,
    pub context: Option<u64>,
    pub input_usd_per_million: Option<f64>,
    pub output_usd_per_million: Option<f64>,
}

pub(super) fn valid_model_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 256
        && id.bytes().all(|c| c.is_ascii_alphanumeric() || b"/-_.:@+".contains(&c))
}

pub(super) fn failure(e: crate::http_client::HttpError) -> String {
    match e {
        crate::http_client::HttpError::Status(code) => format!("Provider returned HTTP {code}."),
        _ => "Provider request failed. Check the connection.".into(),
    }
}
impl Provider {
    pub fn name(self) -> &'static str {
        match self {
            Self::Venice => "Venice",
            Self::OpenRouter => "OpenRouter",
            Self::Compatible => "compatible",
        }
    }
    pub fn secret(self) -> &'static str {
        match self {
            Self::Venice => "venice",
            Self::OpenRouter => "openrouter",
            Self::Compatible => "compatible",
        }
    }
    pub(super) fn base(self) -> &'static str {
        match self {
            Self::Venice => "https://api.venice.ai/api/v1",
            Self::OpenRouter => "https://openrouter.ai/api/v1",
            Self::Compatible => "compatible",
        }
    }
    pub fn catalog(self) -> Result<Vec<Model>, String> {
        let opts = crate::http_client::RequestOpts {
            timeout: Duration::from_secs(20),
            max_bytes: 8 * 1024 * 1024,
            ..Default::default()
        };
        let value = crate::http_client::get_json(&format!("{}/models", self.base()), &[], &[], &opts)
            .map_err(|e| match e {
                crate::http_client::HttpError::Decode(_) => "Invalid model catalog.".into(),
                other => failure(other),
            })?;
        self.parse(&value)
    }
    pub(super) fn parse(self, value: &Value) -> Result<Vec<Model>, String> {
        let mut models: Vec<_> = value["data"]
            .as_array()
            .ok_or("Missing model list.")?
            .iter()
            .filter_map(|v| {
                let id = v["id"].as_str()?;
                if !valid_model_id(id) {
                    return None;
                }
                let spec = &v["model_spec"];
                let (tools, input, output) = match self {
                    Self::Venice => {
                        if v["type"] != "text" {
                            return None;
                        }
                        let price =
                            |key: &str| spec["pricing"][key]["usd"].as_f64().filter(|p| *p >= 0.);
                        (
                            spec["capabilities"]["supportsFunctionCalling"].as_bool(),
                            price("input"),
                            price("output"),
                        )
                    }
                    Self::Compatible => (v["tools"].as_bool(), None, None),
                    Self::OpenRouter => {
                        if !v["architecture"]["output_modalities"]
                            .as_array()?
                            .iter()
                            .any(|x| x == "text")
                        {
                            return None;
                        }
                        let price = |key: &str| {
                            v["pricing"][key]
                                .as_str()?
                                .parse::<f64>()
                                .ok()
                                .map(|p| p * 1e6)
                                .filter(|p| p.is_finite() && *p >= 0.)
                        };
                        (
                            v["supported_parameters"]
                                .as_array()
                                .map(|a| a.iter().any(|x| x == "tools")),
                            price("prompt"),
                            price("completion"),
                        )
                    }
                };
                Some(Model {
                    provider: self,
                    provider_id: self.secret().into(),
                    name: spec["name"]
                        .as_str()
                        .or_else(|| v["name"].as_str())
                        .unwrap_or(id)
                        .chars()
                        .filter(|c| !c.is_control())
                        .take(160)
                        .collect(),
                    max_output: spec["maxCompletionTokens"]
                        .as_u64()
                        .or_else(|| v["top_provider"]["max_completion_tokens"].as_u64()),
                    vision: spec["capabilities"]["supportsVision"]
                        .as_bool()
                        .or_else(|| {
                            v["architecture"]["input_modalities"]
                                .as_array()
                                .map(|a| a.iter().any(|x| x == "image"))
                        }),
                    reasoning: spec["capabilities"]["supportsReasoning"]
                        .as_bool()
                        .or_else(|| {
                            v["supported_parameters"]
                                .as_array()
                                .map(|a| a.iter().any(|x| x == "reasoning"))
                        }),
                    streaming: spec["capabilities"]["supportsStreaming"].as_bool(),
                    id: id.into(),
                    tools,
                    context: v["context_length"]
                        .as_u64()
                        .or_else(|| spec["availableContextTokens"].as_u64()),
                    input_usd_per_million: input,
                    output_usd_per_million: output,
                })
            })
            .collect();
        if models.is_empty() {
            return Err("No text models in the catalog.".into());
        }
        models.sort_by(|a, b| a.id.cmp(&b.id));
        models.dedup_by(|a, b| a.id == b.id);
        Ok(models)
    }
    pub fn filter<'a>(self, models: &'a [Model], search: &str, tools: bool) -> Vec<&'a Model> {
        Model::matching(models, search, tools, false)
            .into_iter()
            .filter(|m| m.provider == self)
            .collect()
    }
}

impl Model {
    pub(crate) fn prices(&self) -> Option<(f64, f64)> {
        let rates = self.input_usd_per_million.zip(self.output_usd_per_million)?;
        [rates.0, rates.1].iter().all(|p| p.is_finite() && *p >= 0.).then_some(rates)
    }

    /// Keep catalog order unless the caller requests the lowest known input
    /// price first. Tools must be advertised when that filter is active.
    pub fn matching<'a>(
        models: &'a [Self],
        search: &str,
        tools: bool,
        by_price: bool,
    ) -> Vec<&'a Self> {
        let q = search.trim().to_lowercase();
        let mut matches = models
            .iter()
            .filter(|m| {
                (!tools || m.tools == Some(true))
                    && (q.is_empty()
                        || m.id.to_lowercase().contains(&q)
                        || m.name.to_lowercase().contains(&q))
            })
            .collect::<Vec<_>>();
        if by_price {
            matches.sort_by(|a, b| {
                a.input_usd_per_million
                    .unwrap_or(f64::INFINITY)
                    .total_cmp(&b.input_usd_per_million.unwrap_or(f64::INFINITY))
            });
        }
        matches
    }

    /// The host must obtain explicit approval for this billable request.
    pub(crate) fn check(&self, store: &Path) -> Result<(), String> {
        let name = self.provider.secret();
        let missing = || format!("Run backmux vault create {name} first.");
        let path = store.join("vault");
        if !path.exists() {
            return Err(missing());
        }
        let vault = Vault::open(path).map_err(|_| "Cannot open the Backmux vault.")?;
        let key = vault
            .get(crate::util::provider_keys::default_name(&vault, name))
            .filter(|k| !k.is_empty())
            .ok_or_else(missing)?;
        if let Some(k)=crate::util::provider_keys::by_name(name){
            crate::util::provider_keys::check_prefix(k,key)?;
        }
        let opts = crate::http_client::RequestOpts {
            timeout: Duration::from_secs(20),
            max_bytes: 128 * 1024,
            ..Default::default()
        };
        self.send_check(&opts, self.provider.base(), key)
    }

    pub(crate) fn check_endpoint(&self,store:&Path,ep:&super::providers::Endpoint)->Result<(),String>{
        if self.provider_id!=ep.id {return Err("Select a model from this provider.".into())}
        if self.provider!=Provider::Compatible {return self.check(store)}
        let key=ep.key(store)?.ok_or("No provider key configured.")?;
        let opts = crate::http_client::RequestOpts {
            timeout: Duration::from_secs(20),
            max_bytes: 128 * 1024,
            ..Default::default()
        };
        self.send_check(&opts, &ep.base, &key)
    }
    fn send_check(&self, opts: &crate::http_client::RequestOpts, base: &str, key: &str) -> Result<(), String> {
        let request = json!({
            "model":self.id,
            "messages":[{"role":"user","content":"Reply with only OK."}],
            "max_tokens":16,
            "stream":false
        });
        let auth = format!("Bearer {key}");
        let body = crate::http_client::post_json(
            &format!("{base}/chat/completions"),
            &[("Authorization", &auth)],
            &request,
            opts,
        )
        .map_err(|e| match e {
            crate::http_client::HttpError::Decode(_) => "Invalid provider response.".into(),
            other => failure(other),
        })?;
        if body["choices"][0]["message"]["content"]
            .as_str()
            .is_some_and(|s| s.trim() == "OK")
        {
            Ok(())
        } else {
            Err("The provider did not return the expected reply.".into())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bmux::{Query, Snapshot};

    #[test]
    fn normalize_catalogs_and_limit_workflow_queries() {
        let mut models=Provider::Venice.parse(&json!({"data":[
            {"type":"image","id":"image"},
            {"type":"text","id":"bad\nname"},
            {"type":"text","id":"invalid|id"},
            {"type":"text","id":"coder","model_spec":{"pricing":{"input":{"usd":0.35}},"capabilities":{"supportsFunctionCalling":true}}}
        ]})).unwrap();
        assert_eq!(models.len(), 1);
        assert_eq!(models[0].input_usd_per_million, Some(0.35));
        models.extend(
            Provider::OpenRouter
                .parse(&json!({"data":[{
                    "id":"test/code","architecture":{"output_modalities":["text"]},
                    "pricing":{"prompt":"0.000001","completion":"-1"},"supported_parameters":[]
                }]}))
                .unwrap(),
        );
        assert_eq!(models[1].input_usd_per_million, Some(1.));
        assert_eq!(models[1].output_usd_per_million, None);
        let snapshot = Snapshot {
            agents: &[],
            models: &models,
        };
        let result=snapshot.query(serde_json::from_value(json!({"method":"models.list","provider":"venice","search":"CODE","tools":true})).unwrap()).unwrap();
        assert_eq!(result.as_array().unwrap().len(), 1);
        assert_eq!(result[0]["id"], "coder");
        assert!(Provider::OpenRouter.filter(&models, "", true).is_empty());
        assert!(serde_json::from_value::<Query>(
            json!({"method":"models.list","provider":"venice","secret":"other"})
        )
        .is_err());
        assert!(serde_json::from_value::<Query>(json!({"method":"models.test"})).is_err());
    }

    #[test]
    fn check_sends_only_the_fixed_prompt_and_accepts_an_exact_reply() {
        use std::io::{BufRead, BufReader, Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(4)))
                .unwrap();
            let mut reader = BufReader::new(&socket);
            let headers: Vec<_> = reader
                .by_ref()
                .lines()
                .map(Result::unwrap)
                .take_while(|l| !l.is_empty())
                .collect();
            assert!(headers[0].starts_with("POST /chat/completions "));
            assert!(headers
                .iter()
                .any(|h| h.eq_ignore_ascii_case("authorization: bearer dummy")));
            let size = headers
                .iter()
                .find_map(|h| {
                    h.to_ascii_lowercase()
                        .strip_prefix("content-length: ")?
                        .parse::<usize>()
                        .ok()
                })
                .unwrap();
            let mut body = vec![0; size];
            reader.read_exact(&mut body).unwrap();
            assert_eq!(
                serde_json::from_slice::<Value>(&body).unwrap(),
                json!({
                    "model":"example","messages":[{"role":"user","content":"Reply with only OK."}],"max_tokens":16,"stream":false
                })
            );
            let response = r#"{"choices":[{"message":{"content":"OK"}}]}"#;
            write!(
                socket,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{response}",
                response.len()
            )
            .unwrap();
        });
        let model = Provider::Venice
            .parse(&json!({"data":[{"type":"text","id":"example"}]}))
            .unwrap()
            .pop()
            .unwrap();
        let opts = crate::http_client::RequestOpts {
            timeout: Duration::from_secs(4),
            max_bytes: 128 * 1024,
            no_proxy: true,
            ..Default::default()
        };
        model.send_check(&opts, &base, "dummy").unwrap();
        server.join().unwrap();
    }

    #[test]
    #[ignore = "contacts the public catalogs"]
    fn public_catalogs() {
        for provider in [Provider::Venice, Provider::OpenRouter] {
            let models = provider.catalog().unwrap();
            assert!(!provider.filter(&models, "", true).is_empty());
            println!("{provider:?} {} text models", models.len());
        }
    }
}
