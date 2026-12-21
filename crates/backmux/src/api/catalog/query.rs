//! Search only the names, descriptions and input fields visible to the client.
//! Examples can include a caller's process ID or a request grant.
use super::Config;
#[cfg(any(feature = "ai", test))]
use super::{invalid, Error};
use serde_json::Value;

pub(in crate::api) struct Query(Vec<String>);

impl Query {
    pub(in crate::api) fn new(args: &Value) -> Self {
        Self(
            args["query"]
                .as_str()
                .unwrap_or_default()
                .split_whitespace()
                .map(str::to_lowercase)
                .collect(),
        )
    }

    pub(in crate::api) fn matches(&self, spec: &Value) -> bool {
        if self.0.is_empty() {
            return true;
        }
        let mut fields = ["name", "action", "group", "description"]
            .iter()
            .filter_map(|k| spec[*k].as_str())
            .map(str::to_lowercase)
            .collect::<Vec<_>>();
        if let Some(properties) = spec["inputSchema"]["properties"].as_object() {
            fields.extend(properties.keys().map(|key| key.to_lowercase()));
        }
        self.0
            .iter()
            .all(|word| fields.iter().any(|field| field.contains(word)))
    }
}

impl Config {
    #[cfg(any(feature = "ai", test))]
    pub(crate) fn search_actions(&self, args: &Value) -> Result<String, Error> {
        if !args["query"]
            .as_str()
            .is_some_and(|q| (1..=256).contains(&q.chars().count()))
        {
            return Err(invalid("Use a query of 1 to 256 characters."));
        }
        let group = args
            .get("group")
            .map(|v| v.as_str().ok_or_else(|| invalid("Expected a group name.")))
            .transpose()?;
        let query = Query::new(args);
        let rows: Vec<String> = if group == Some("cli") {
            self.group("cli")?
                .lines()
                .filter(|name| query.0.iter().all(|term| name.contains(term)))
                .map(str::to_owned)
                .collect()
        } else {
            self.actions()
                .filter(|spec| group.is_none_or(|g| spec["group"] == g) && query.matches(spec))
                .map(|spec| {
                    format!(
                        "{}  {}",
                        spec["name"].as_str().unwrap(),
                        spec["description"].as_str().unwrap()
                    )
                })
                .collect()
        };
        Ok(if rows.is_empty() {
            "No available actions match this query.".to_owned()
        } else {
            rows.join("\n")
        })
    }
}

#[test]
fn embedded_hosts_search_only_visible_actions_and_fields() {
    let plain = Config {
        control: false,
        ..Config::default()
    };
    let search = |query| {
        plain
            .search_actions(&serde_json::json!({"query":query}))
            .unwrap()
    };
    assert!(!search("process.launch").contains("process.launch"));
    assert!(search("process.observe").contains("process.observe"));
    assert!(!search("process.observe machine").contains("process.observe"));
}
