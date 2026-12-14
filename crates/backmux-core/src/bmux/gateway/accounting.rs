//! One completed response contributes at most one usage record.
use super::{json, providers, Session, Value};

impl Session {
    pub(super) fn record(&self, usage: &Value, model: Option<&str>, stream: bool) {
        let input = usage["prompt_tokens"]
            .as_u64()
            .or_else(|| usage["input_tokens"].as_u64());
        let output = usage["completion_tokens"]
            .as_u64()
            .or_else(|| usage["output_tokens"].as_u64());
        let reported = usage["cost"].as_f64().filter(|v| v.is_finite() && *v >= 0.);
        let cost = reported.or_else(|| {
            let (i, o) = input.zip(output)?;
            let (a, b) = self.prices?;
            let estimate = (a * i as f64 + b * o as f64) / 1e6;
            estimate.is_finite().then_some(estimate)
        });
        {
            let mut stats = self.stats.lock().unwrap();
            let i = stats.input.checked_add(input.unwrap_or_default());
            let o = stats.output.checked_add(output.unwrap_or_default());
            stats.input = i.unwrap_or(u64::MAX);
            stats.output = o.unwrap_or(u64::MAX);
            stats.incomplete +=
                usize::from(input.is_none() || output.is_none() || i.is_none() || o.is_none());
            stats.responses += 1;
            stats.streams += usize::from(stream);
            if let Some(c) = cost {
                *stats.cost.get_or_insert(0.) += c;
            } else if !self.route.offline {
                stats.unpriced += 1;
            }
            if let Some(m) = model {
                stats.upstream_model = Some(m.to_owned());
            }
        }
        let row = json!({
            "time":providers::now(),"session":self.id,"provider":self.route.provider,
            "model":self.route.model,"reported_model":model,"offline":self.route.offline,
            "input":input,"output":output,"usd":cost,
            "estimated":cost.is_some() && reported.is_none(),"stream":stream,
        });
        if let Err(error) = providers::append(&self.store, crate::bmux::journal::USAGE, &row) {
            self.stats.lock().unwrap().usage_error = Some(error);
        }
    }
}
