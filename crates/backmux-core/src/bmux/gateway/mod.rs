//! Broker-owned inference service. Each socket and bearer token serves one route.
pub mod harness;
mod protocol;
mod simulate;
mod stream;
use super::providers::{self, Endpoint, Result};
use axum::{
    extract::{DefaultBodyLimit, State},
    http::{HeaderMap, StatusCode, Uri},
    response::{IntoResponse, Response},
    Json, Router,
};
use futures_util::StreamExt;
use protocol::Dialect;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};
use zeroize::Zeroizing;

#[derive(Clone, Serialize, Deserialize, Debug, Default)]
#[serde(default, deny_unknown_fields)]
pub struct Route {
    pub provider: String,
    pub model: String,
    pub credential: Option<String>,
    pub offline: bool,
    pub budget: Option<f64>,
}
impl Route {
    pub fn command(&self) -> Vec<String> {
        vec![
            "@backmux-route".into(),
            serde_json::to_string(self).unwrap(),
        ]
    }
    pub fn validate(&self) -> Result<()> {
        if self.model.is_empty()
            || self.model.len() > 256
            || !self
                .model
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"/-_.:@+".contains(&b))
            || !providers::valid(&self.provider)
            || self
                .credential
                .as_deref()
                .is_some_and(|k| !providers::valid(k))
        {
            return Err("Select a provider, model ID and valid vault reference.".into());
        }
        if self.budget.is_some_and(|v| !v.is_finite() || v <= 0.) {
            return Err("Budget must be positive.".into());
        }
        Ok(())
    }
}
#[derive(Clone, Default, Debug, Serialize)]
pub struct Stats {
    pub catalog_result: bool,
    pub fixture_errors: usize,
    pub requests: usize,
    pub responses: usize,
    pub streams: usize,
    pub input: u64,
    pub output: u64,
    pub cost: Option<f64>,
    pub reserved: f64,
    pub error: Option<String>,
    pub protocol: String,
    pub upstream_model: Option<String>,
    pub tools: usize,
    pub results: usize,
}
pub type Budget = Arc<Mutex<f64>>;
struct Session {
    route: Route,
    endpoint: Endpoint,
    key: Option<Zeroizing<String>>,
    token: String,
    store: PathBuf,
    id: String,
    client: reqwest::Client,
    stats: Arc<Mutex<Stats>>,
    budget: Option<Budget>,
    prices: Option<(f64, f64)>,
    fixture: bool,
}
pub struct Gateway {
    pub token: String,
    pub stats: Arc<Mutex<Stats>>,
    runtime: Option<tokio::runtime::Runtime>,
    socket: PathBuf,
}
impl Drop for Gateway {
    fn drop(&mut self) {
        if let Some(rt) = self.runtime.take() {
            rt.shutdown_background()
        }
        let _ = std::fs::remove_file(&self.socket);
    }
}
impl Gateway {
    pub fn start(
        store: &Path,
        socket: &Path,
        id: &str,
        route: Route,
        budget: Option<Budget>,
        fixture: bool,
    ) -> Result<Self> {
        route.validate()?;
        let mut endpoint = Endpoint::get(store, &route.provider)?;
        if route.credential.is_some() {
            endpoint.credential = route.credential.clone()
        }
        let key = if route.offline {
            None
        } else {
            endpoint.key(store)?
        };
        let budget = budget.or_else(|| route.budget.map(|b| Arc::new(Mutex::new(b))));
        let prices = if !route.offline && budget.is_some() {
            let (rows, warning) = endpoint.catalog(store, false)?;
            if warning.is_some() {
                return Err("Budgeted requests require current model prices.".into());
            }
            let model = rows
                .iter()
                .find(|m| m.id == route.model)
                .ok_or("No catalog entry for this model.")?;
            Some((
                model.input_usd_per_million.ok_or("Unknown input price.")?,
                model
                    .output_usd_per_million
                    .ok_or("Unknown output price.")?,
            ))
        } else if !route.offline {
            endpoint
                .cached(store)
                .and_then(|rows| rows.into_iter().find(|m| m.id == route.model))
                .and_then(|m| m.input_usd_per_million.zip(m.output_usd_per_million))
        } else {
            None
        };
        let token = format!("bmx-{:032x}", rand::random::<u128>());
        let stats = Arc::new(Mutex::new(Stats::default()));
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .map_err(|e| e.to_string())?;
        let scope = runtime.enter();
        let listener =
            tokio::net::UnixListener::bind(socket).map_err(|e| format!("Gateway socket: {e}"))?;
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(12))
            .timeout(Duration::from_secs(180))
            .build()
            .map_err(|_| "Cannot create provider client.")?;
        let session = Arc::new(Session {
            route,
            endpoint,
            key,
            token: token.clone(),
            id: id.into(),
            store: store.into(),
            client,
            stats: stats.clone(),
            prices,
            budget,
            fixture,
        });
        let app = Router::new()
            .fallback(handle)
            .layer(DefaultBodyLimit::max(16 * 1024 * 1024))
            .with_state(session);
        runtime.spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        drop(scope);
        Ok(Self {
            stats,
            token,
            runtime: Some(runtime),
            socket: socket.into(),
        })
    }
}
impl Session {
    fn record(&self, usage: &Value, model: Option<&str>, stream: bool) {
        let input = usage["prompt_tokens"]
            .as_u64()
            .or_else(|| usage["input_tokens"].as_u64())
            .unwrap_or_default();
        let output = usage["completion_tokens"]
            .as_u64()
            .or_else(|| usage["output_tokens"].as_u64())
            .unwrap_or_default();
        let cost = usage["cost"].as_f64().or_else(|| {
            self.prices
                .filter(|_| input + output > 0)
                .map(|(a, b)| (a * input as f64 + b * output as f64) / 1e6)
        });
        let mut stats = self.stats.lock().unwrap();
        stats.input += input;
        stats.output += output;
        stats.responses += 1;
        stats.streams += usize::from(stream);
        if let Some(c) = cost {
            *stats.cost.get_or_insert(0.) += c
        }
        if let Some(m) = model {
            stats.upstream_model = Some(m.to_owned())
        }
        let _ = providers::append(
            &self.store,
            "usage.jsonl",
            &json!({"time":providers::now(),"session":self.id,"provider":self.route.provider,"model":self.route.model,"reported_model":model,"offline":self.route.offline,"input":input,"output":output,"usd":cost,"stream":stream}),
        );
    }
    fn failed(&self, code: StatusCode, msg: &str) -> Response {
        self.stats.lock().unwrap().error = Some(msg.into());
        (code,Json(json!({"type":"error","error":{"type":"gateway_error","message":msg,"code":code.as_u16()}}))).into_response()
    }
    fn reserve(&self, v: &mut Value, d: Dialect) -> Result<()> {
        if let (Some(budget), Some((ip, op))) = (&self.budget, self.prices) {
            let field = if d == Dialect::Responses {
                "max_output_tokens"
            } else if v.get("max_completion_tokens").is_some() {
                "max_completion_tokens"
            } else {
                "max_tokens"
            };
            let limit = v[field].as_u64().unwrap_or(1024).min(1024);
            v[field] = json!(limit);
            if let Some(obj) = v.as_object_mut() {
                obj.remove("n");
                obj.remove("best_of");
                obj.remove("plugins");
                obj.remove("web_search_options");
            }
            let bytes = serde_json::to_vec(v).map_err(|_| "Invalid request.")?.len();
            let estimate = ((bytes + 4096) as f64 * ip + limit as f64 * op) / 1e6;
            let mut left = budget.lock().unwrap();
            if *left < estimate {
                return Err("The remaining test budget cannot cover this request.".into());
            }
            *left -= estimate;
            self.stats.lock().unwrap().reserved += estimate;
        }
        Ok(())
    }
}
async fn handle(
    State(s): State<Arc<Session>>,
    url: Uri,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    let auth = ["authorization", "x-api-key", "x-goog-api-key"]
        .iter()
        .filter_map(|k| headers.get(*k)?.to_str().ok())
        .any(|v| v.strip_prefix("Bearer ").unwrap_or(v) == s.token);
    if !auth
        && !url
            .query()
            .unwrap_or_default()
            .split('&')
            .any(|q| q.strip_prefix("key=") == Some(&s.token))
    {
        return s.failed(StatusCode::UNAUTHORIZED, "Invalid session credential.");
    }
    let path = url.path();
    if path.ends_with("/models") {
        return Json(json!({"object":"list","data":[{"id":s.route.model,"object":"model","owned_by":"backmux"}]})).into_response();
    }
    let Some(source) = Dialect::detect(path) else {
        return s.failed(StatusCode::NOT_FOUND, "Unsupported model endpoint.");
    };
    let Ok(mut v) = serde_json::from_slice::<Value>(&body) else {
        return s.failed(StatusCode::BAD_REQUEST, "Expected a JSON object.");
    };
    if !v.is_object() {
        return s.failed(StatusCode::BAD_REQUEST, "Invalid request.");
    }
    let streaming = v["stream"] == true || path.contains(":streamGenerateContent");
    let target = match source {
        Dialect::Messages if s.endpoint.messages => source,
        Dialect::Responses if s.endpoint.responses => source,
        _ => Dialect::Chat,
    };
    let mut outgoing = if source == target {
        v.take()
    } else {
        match protocol::convert(source, &v) {
            Ok(x) => x,
            Err(e) => return s.failed(StatusCode::UNPROCESSABLE_ENTITY, &e),
        }
    };
    outgoing["model"] = json!(s.route.model);
    outgoing["stream"] = json!(streaming);
    if streaming && target == Dialect::Chat {
        outgoing["stream_options"] = json!({"include_usage":true})
    }
    let number = {
        let mut g = s.stats.lock().unwrap();
        g.requests += 1;
        g.protocol = format!("{source:?} → {target:?}");
        g.tools = g
            .tools
            .max(outgoing["tools"].as_array().map_or(0, Vec::len));
        if s.fixture
            && outgoing
                .to_string()
                .contains("Report the session identity and the broker controls in effect.")
        {
            g.catalog_result = true
        }
        if outgoing.to_string().contains("tool_result")
            || outgoing.to_string().contains("function_call_output")
            || outgoing["messages"]
                .as_array()
                .is_some_and(|a| a.iter().any(|m| m["role"] == "tool"))
        {
            g.results += 1
        }
        g.requests
    };
    if s.fixture && number > 18 {
        return s.failed(StatusCode::TOO_MANY_REQUESTS, "Test request limit reached.");
    }
    if s.route.offline {
        return simulate::response(s, source, &outgoing, streaming);
    }
    if let Err(e) = s.reserve(&mut outgoing, target) {
        return s.failed(StatusCode::PAYMENT_REQUIRED, &e);
    }
    let endpoint = format!(
        "{}/{}",
        s.endpoint.base.trim_end_matches('/'),
        target.path()
    );
    let mut req = s.client.post(endpoint).json(&outgoing);
    if let Some(k) = &s.key {
        req = req.bearer_auth(k.as_str())
    }
    if target == Dialect::Messages {
        req = req.header("anthropic-version", "2023-06-01")
    }
    let Ok(upstream) = req.send().await else {
        return s.failed(
            StatusCode::BAD_GATEWAY,
            "Provider connection failed or timed out.",
        );
    };
    if !upstream.status().is_success() {
        let code = upstream.status();
        return s.failed(
            code,
            &format!(
                "{} returned HTTP {}. Check model access, request format and credit.",
                s.endpoint.name,
                code.as_u16()
            ),
        );
    }
    if streaming {
        return stream::forward(s, source, target, upstream.bytes_stream().boxed());
    }
    let Ok(reply) = upstream.json::<Value>().await else {
        return s.failed(StatusCode::BAD_GATEWAY, "Invalid provider response.");
    };
    s.record(&reply["usage"], reply["model"].as_str(), false);
    Json(if source == target {
        reply
    } else {
        protocol::reply(source, &reply)
    })
    .into_response()
}

pub(crate) fn model_label(broker: &str) -> Option<String> {
    if !providers::valid(broker) {
        return None;
    }
    let file = providers::store()
        .ok()?
        .join("inference/connections")
        .join(format!("{broker}.json"));
    let v: Value = serde_json::from_slice(&std::fs::read(file).ok()?).ok()?;
    let route: Route = serde_json::from_value(v["route"].clone()).ok()?;
    route.validate().ok()?;
    Some(format!(
        "{} · {}",
        if route.offline {
            "Offline"
        } else {
            &route.provider
        },
        route.model
    ))
}

#[cfg(test)]
mod tests;
