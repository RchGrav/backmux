//! Broker-owned inference service. Each socket and bearer token serves one route.
mod accounting;
mod diagnostics;
mod fixture;
pub(crate) mod monitor;
pub mod harness;
mod protocol;
mod simulate;
mod stream;
mod tools;
use tools::ToolMap;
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

#[derive(Clone, PartialEq, Serialize, Deserialize, Debug, Default)]
#[serde(default, deny_unknown_fields)]
pub struct Route {
    pub provider: String,
    pub model: String,
    pub credential: Option<String>,
    pub offline: bool,
    pub budget: Option<f64>,
}
impl Route {
    /// An absent route override selects the provider's configured vault name.
    pub(crate) fn credential_for<'a>(&'a self, endpoint: &'a Endpoint) -> Option<&'a str> {
        self.credential.as_deref().or(endpoint.credential.as_deref())
    }

    pub fn command(&self) -> Vec<String> {
        vec![
            "@backmux-route".into(),
            serde_json::to_string(self).unwrap(),
        ]
    }
    pub fn validate(&self) -> Result<()> {
        if !super::models::valid_model_id(&self.model) {
            return Err("Use a model ID of 1 to 256 letters, digits or /-_.:@+ characters.".into());
        }
        if !providers::valid(&self.provider)
            || self
                .credential
                .as_deref()
                .is_some_and(|k| !providers::valid(k))
        {
            return Err("Use a provider ID and a valid vault name.".into());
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
    pub file_result: bool,
    pub read_tool: Option<String>,
    pub edit_tool: Option<String>,
    pub catalog_tool: Option<String>,
    pub fixture_errors: usize,
    pub requests: usize,
    pub responses: usize,
    pub streams: usize,
    pub input: u64,
    pub output: u64,
    pub cost: Option<f64>,
    pub incomplete: usize,
    pub unpriced: usize,
    pub usage_error: Option<String>,
    pub reserved: f64,
    pub error: Option<String>,
    pub errors: usize,
    pub protocol: String,
    pub upstream_model: Option<String>,
    pub tools: usize,
    pub omitted_web_search: bool,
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
    glm_usage: bool,
    gate: Arc<fixture::Gate>,
}
pub struct Gateway {
    pub token: String,
    pub stats: Arc<Mutex<Stats>>,
    gate: Arc<fixture::Gate>,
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
        Self::start_for_harness(store, socket, id, route, budget, fixture, "")
    }

    pub(super) fn start_for_harness(
        store: &Path,
        socket: &Path,
        id: &str,
        route: Route,
        budget: Option<Budget>,
        fixture: bool,
        harness: &str,
    ) -> Result<Self> {
        route.validate()?;
        let mut endpoint = Endpoint::get(store, &route.provider)?;
        endpoint.credential = route.credential_for(&endpoint).map(str::to_owned);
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
            Some(model.prices().ok_or("Live tests require known input and output prices.")?)
        } else if !route.offline {
            endpoint
                .cached(store)
                .and_then(|rows| rows.into_iter().find(|m| m.id == route.model))
                .and_then(|m| m.prices())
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
        crate::http_client::ensure_ring_provider();
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(12))
            .timeout(Duration::from_secs(180))
            .build()
            .map_err(|_| "Cannot create provider client.")?;
        let gate = Arc::new(fixture::Gate::default());
        let session = Arc::new(Session {
            gate: gate.clone(),
            glm_usage: harness == "glm-acp-agent" && route.provider == "openrouter",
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
        let listener = crate::acp::sock::bind_service_socket(socket)
            .map_err(|e| format!("Cannot open the model gateway socket. {e}"))?;
        let listener = listener.set_nonblocking(true)
            .and_then(|()| tokio::net::UnixListener::from_std(listener))
            .map_err(|e| {
                let _ = std::fs::remove_file(socket);
                format!("Cannot start the model gateway. {e}")
            })?;
        runtime.spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        drop(scope);
        Ok(Self {
            gate,
            stats,
            token,
            runtime: Some(runtime),
            socket: socket.into(),
        })
    }
}
impl Session {
    fn failed(&self, code: StatusCode, msg: &str) -> Response {
        self.stats.lock().unwrap().failure(msg);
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
    let mut names = ToolMap::default();
    let mut outgoing = if source == target {
        v.take()
    } else {
        match protocol::convert(source, &v, &mut names) {
            Ok(x) => x,
            Err(e) => return s.failed(StatusCode::UNPROCESSABLE_ENTITY, &e),
        }
    };
    outgoing["model"] = json!(s.route.model);
    outgoing["stream"] = json!(streaming);
    if streaming && target == Dialect::Chat {
        outgoing["stream_options"] = json!({"include_usage":true})
    }
    let input = fixture::Input::inspect(&outgoing);
    let number = {
        let mut g = s.stats.lock().unwrap();
        g.requests += 1;
        g.omitted_web_search |= names.omitted_web_search;
        g.protocol = format!("{source:?} → {target:?}");
        g.tools = g.tools.max(outgoing["tools"].as_array().map_or(0, Vec::len));
        g.results += usize::from(input.result);
        if s.fixture {
            g.catalog_result |= input.catalog;
            g.file_result |= input.file;
        }
        g.requests
    };
    // Some harnesses retry the deliberate error and send metadata requests.
    let test_limit = if s.route.offline { 32 } else { 18 };
    if s.fixture && number > test_limit {
        return s.failed(StatusCode::TOO_MANY_REQUESTS, "Test request limit reached.");
    }
    if s.route.offline {
        if s.fixture && input.step == fixture::Step::Cancel {
            s.gate.arrived().await;
        }
        return simulate::response(s, source, &outgoing, streaming, input, names);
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
    let upstream = match req.send().await {
        Ok(response) => response,
        Err(e) => {
            let (code, message) = if e.is_timeout() {
                (StatusCode::GATEWAY_TIMEOUT, "Provider request timed out.")
            } else if e.is_connect() {
                (StatusCode::BAD_GATEWAY, "Cannot connect to the provider. Check the URL and network access.")
            } else {
                (StatusCode::BAD_GATEWAY, "Could not send the provider request.")
            };
            return s.failed(code, message);
        }
    };
    if !upstream.status().is_success() {
        let code = upstream.status();
        let message = diagnostics::provider_error(&s.endpoint.name, code, upstream.headers());
        return s.failed(code, &message);
    }
    if streaming {
        return stream::forward(s, source, target, upstream.bytes_stream().boxed(), names);
    }
    let Ok(reply) = upstream.json::<Value>().await else {
        return s.failed(StatusCode::BAD_GATEWAY, "Invalid provider response.");
    };
    if !reply.is_object() || !reply["error"].is_null() || reply["type"] == "error" || reply["status"] == "failed" {
        return s.failed(StatusCode::BAD_GATEWAY, "The provider reported an error in its response.");
    }
    s.record(&reply["usage"], reply["model"].as_str(), false);
    Json(if source == target {
        reply
    } else {
        protocol::reply(source, &reply, &names)
    })
    .into_response()
}

pub(crate) fn broker_route(broker: &str) -> Option<Route> {
    let store = providers::store().ok()?;
    Some(super::saved::Connection::get(&store, broker).ok()?.route)
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod stream_tests;
