//! One gateway lives for the broker process. Keep its cumulative counts
//! separate from a harness session's context and any single prompt.
use super::{Route, Stats};
use serde::{Deserialize, Serialize};
use std::sync::{Arc, Mutex};

pub(crate) struct Monitor {
    route: Route,
    stats: Arc<Mutex<Stats>>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct Snapshot {
    pub route: Route,
    pub protocol: String,
    pub requests: usize,
    pub responses: usize,
    pub streams: usize,
    pub errors: usize,
    pub last_error: Option<String>,
    pub input: u64,
    pub output: u64,
    pub incomplete: usize,
    pub unpriced: usize,
    pub cost_usd: Option<f64>,
    pub reserved_usd: f64,
    pub usage_write_failed: bool,
    pub omitted_web_search: bool,
}

impl Monitor {
    pub(crate) fn new(mut route: Route, stats: Arc<Mutex<Stats>>) -> Self {
        route.credential = None;
        Self { route, stats }
    }

    pub(crate) fn snapshot(&self) -> Snapshot {
        let stats = self.stats.lock().unwrap();
        Snapshot {
            route: self.route.clone(),
            protocol: stats.protocol.clone(),
            requests: stats.requests,
            responses: stats.responses,
            streams: stats.streams,
            errors: stats.errors,
            last_error: stats.error.clone(),
            input: stats.input,
            output: stats.output,
            incomplete: stats.incomplete,
            unpriced: stats.unpriced,
            cost_usd: stats.cost,
            reserved_usd: stats.reserved,
            usage_write_failed: stats.usage_error.is_some(),
            omitted_web_search: stats.omitted_web_search,
        }
    }
}

impl Stats {
    pub(super) fn failure(&mut self, message: &str) {
        self.errors += 1;
        self.error = Some(message.into());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshots_count_failures_and_omit_private_fields() {
        let route = Route {
            provider: "test".into(),
            model: "one".into(),
            credential: Some("private-vault-name".into()),
            ..Default::default()
        };
        let stats = Arc::new(Mutex::new(Stats {
            usage_error: Some("private path".into()),
            upstream_model: Some("private upstream metadata".into()),
            ..Default::default()
        }));
        let monitor = Monitor::new(route, stats.clone());
        let first = monitor.snapshot();
        stats.lock().unwrap().failure("Connection failed.");
        let current = monitor.snapshot();
        assert_eq!(first.errors, 0);
        assert_eq!(current.errors, 1);
        assert!(current.usage_write_failed);
        let body = serde_json::to_string(&current).unwrap();
        assert!(!body.contains("private"));
        let decoded: Snapshot = serde_json::from_str(&body).unwrap();
        assert_eq!(decoded.route.model, "one");
    }
}
