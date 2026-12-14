//! Context and cumulative cost reported by the attached agent.
//! Keep these separate from the inference gateway's request accounting.
use serde_json::Value;

#[derive(Default, Debug)]
pub(super) struct SessionUsage {
    used: Option<u64>,
    size: Option<u64>,
    cost: Option<String>,
}

impl SessionUsage {
    pub fn update(&mut self, patch: &Value) {
        // v1 reports both token counts. v2 also permits partial updates
        // and explicitly clears individual fields with null.
        if let Some(used) = patch.get("used") {
            self.used = used.as_u64();
        }
        if let Some(size) = patch.get("size") {
            self.size = size.as_u64().filter(|n| *n > 0);
        }
        if let Some(cost) = patch.get("cost") {
            self.cost = cost["currency"]
                .as_str()
                .filter(|s| s.len() == 3 && s.bytes().all(|b| b.is_ascii_alphabetic()))
                .zip(cost["amount"].as_number())
                .map(|(currency, amount)| format!("{amount} {currency}"));
        }
    }

    pub fn percent(&self) -> Option<String> {
        let scaled = u128::from(self.used?) * 100;
        let limit = u128::from(self.size?);
        Some(if scaled > 0 && scaled < limit {
            "<1%".into()
        } else {
            format!("{}%", scaled / limit)
        })
    }

    pub fn describe(&self) -> String {
        let context = match (self.used, self.size, self.percent()) {
            (Some(used), Some(size), Some(pct)) => {
                format!("Context used · {used} of {size} tokens ({pct})")
            }
            (Some(used), _, _) => format!("Context used · {used} tokens · limit unknown"),
            (_, Some(size), _) => format!("Context limit · {size} tokens · usage unknown"),
            _ => "The agent has not reported context usage.".into(),
        };
        let cost = self.cost.as_deref().unwrap_or("not reported");
        format!("{context}\nAgent-reported cost · {cost}")
    }
}

impl super::session::Session {
    pub(super) fn route(&self) -> Option<&crate::bmux::gateway::Route> {
        self.gateway
            .as_ref()
            .map(|g| &g.route)
            .or(self.legacy_route.as_ref())
    }

    pub(super) fn update_gateway(&mut self, meta: &Value) {
        if let Some(field) = meta.get("gateway") {
            use crate::bmux::gateway::monitor::Snapshot;
            self.legacy_route = None;
            self.gateway = serde_json::from_value::<Snapshot>(field.clone())
                .ok()
                .filter(|snapshot| snapshot.route.validate().is_ok());
        }
    }

    pub(super) fn gateway_usage(&self) -> Vec<String> {
        let Some(g) = self.gateway.as_ref() else {
            return Vec::new();
        };
        let mut lines = vec![format!(
            "Since broker start · Requests {} · Replies {} · Errors {}",
            g.requests, g.responses, g.errors
        )];
        if !g.protocol.is_empty() {
            lines.push(format!(
                "Last request · {}",
                crate::agent_text::sanitize_agent_text(&g.protocol)
            ));
        }
        if g.responses > 0 {
            if g.incomplete > 0 {
                lines.push(format!(
                    "Replies with incomplete token counts · {}",
                    g.incomplete
                ));
            } else {
                lines.push(format!(
                    "Gateway tokens · {} input · {} output",
                    g.input, g.output
                ));
            }
        }
        if let Some(budget) = g.route.budget.filter(|_| !g.route.offline) {
            lines.push(format!(
                "Budget reserved · {:.6} of {budget} USD",
                g.reserved_usd
            ));
        }
        if let Some(message) = &g.last_error {
            lines.push(format!(
                "Last gateway error · {}",
                crate::agent_text::sanitize_agent_text(message)
            ));
        }
        if g.omitted_web_search {
            lines.push("The gateway omitted hosted web search.".into());
        }
        if g.usage_write_failed {
            lines.push("The gateway could not save all usage records.".into());
        }
        lines
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_small_nonzero_context_is_distinct_from_empty_and_unknown() {
        let mut u = SessionUsage::default();
        assert_eq!(u.percent(), None);
        u.update(&json!({"size": 1_000_000, "used": 0}));
        assert_eq!(u.percent().as_deref(), Some("0%"));
        u.update(&json!({"used": 335}));
        assert!(u.describe().contains("335 of 1000000 tokens (<1%)"));
        u.update(&json!({"used": 10_000}));
        assert_eq!(u.percent().as_deref(), Some("1%"));
    }

    #[test]
    fn usage_patches_are_independent_and_clearable() {
        let mut u = SessionUsage::default();
        u.update(&json!({"size": 200, "used": 25}));
        u.update(&json!({"cost": {"amount": 0.068, "currency": "USD"}}));
        assert_eq!(u.percent().as_deref(), Some("12%"));
        assert!(u.describe().contains("0.068 USD"));
        u.update(&json!({"used": 100}));
        assert!(u.describe().contains("100 of 200 tokens (50%)"));
        u.update(&json!({"used": null, "cost": null}));
        assert_eq!(u.percent(), None);
        assert!(u.describe().contains("200 tokens"));
        assert!(!u.describe().contains("USD"));
        u.update(&json!({"used": u64::MAX, "size": 0}));
        assert_eq!(u.percent(), None);
        u.update(&json!({"size": u64::MAX}));
        assert_eq!(u.percent().as_deref(), Some("100%"));
    }
}
