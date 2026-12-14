//! The session's config options (ACP Session Config Options): the values
//! the status line shows by category, lookup by ID or category, value matching
//! by raw value or display name, legacy v1 `modes` synthesis, and Shift-Tab
//! mode cycling.
//!
//! Each option has an `id`, a `name`, an optional `category` (`mode`,
//! `model`, `thought_level`, ...), a `currentValue`, and `options`: values
//! with a `value` and a `name`, or groups whose own `options` hold them.

use serde_json::{json, Value};

/// One selectable value of a config option.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OptionValue {
    pub value: String,
    pub name: String,
}

/// Summary of one session config option for display and inline pickers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigOptionSummary {
    pub id: String,
    pub name: String,
    pub category: Option<String>,
    pub current_value: Option<String>,
    pub current_name: Option<String>,
    pub values: Vec<OptionValue>,
    pub is_legacy_mode: bool,
}

/// The session's config options, as the agent last reported them.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ConfigOptions {
    items: Vec<Value>,
    /// True when the `mode` option was synthesized from legacy v1 `result["modes"]`.
    legacy_mode: bool,
    /// True when the `model` option was synthesized from legacy `result["models"]`.
    legacy_model: bool,
}

impl ConfigOptions {
    /// Replaces the options with `list` when it is an array.
    pub fn replace(&mut self, list: Option<&Value>) {
        if let Some(arr) = list.and_then(Value::as_array) {
            let has_mode = arr.iter().any(|o| category_of(o) == Some("mode"));
            let has_model = arr.iter().any(|o| category_of(o) == Some("model"));
            let prev_legacy_mode = if self.legacy_mode && !has_mode {
                self.items
                    .iter()
                    .find(|o| category_of(o) == Some("mode"))
                    .cloned()
            } else {
                None
            };
            let prev_legacy_model = if self.legacy_model && !has_model {
                self.items
                    .iter()
                    .find(|o| category_of(o) == Some("model"))
                    .cloned()
            } else {
                None
            };
            self.items = arr.clone();
            if has_mode {
                self.legacy_mode = false;
            } else if let Some(legacy) = prev_legacy_mode {
                self.items.push(legacy);
            }
            if has_model {
                self.legacy_model = false;
            } else if let Some(legacy) = prev_legacy_model {
                self.items.push(legacy);
            }
        }
    }

    /// Replaces options from a `session/new`, `session/resume`, or `session/load`
    /// result. Synthesizes `mode` from `result["modes"]` and `model` from
    /// `result["models"]` when `configOptions` omits those categories.
    pub fn replace_from_result(&mut self, result: &Value) {
        if let Some(arr) = result.get("configOptions").and_then(Value::as_array) {
            self.items = arr.clone();
            self.legacy_mode = false;
            self.legacy_model = false;
        }
        let has_mode = self.items.iter().any(|o| category_of(o) == Some("mode"));
        if !has_mode {
            if let Some(synth) = synthesize_legacy_modes(result.get("modes")) {
                self.items.push(synth);
                self.legacy_mode = true;
            }
        }
        let has_model = self.items.iter().any(|o| category_of(o) == Some("model"));
        if !has_model {
            if let Some(synth) = synthesize_legacy_models(result.get("models")) {
                self.items.push(synth);
                self.legacy_model = true;
            }
        }
    }

    /// Sets the current value of the option of `category` (the v1
    /// `current_mode_update` names the mode this way).
    pub fn set_current(&mut self, category: &str, value: &str) {
        if let Some(opt) = self.items.iter_mut().find(|o| category_of(o) == Some(category)) {
            opt["currentValue"] = Value::String(value.to_string());
        }
    }

    /// Sets the current value of the option with ID `id`.
    pub fn set_current_by_id(&mut self, id: &str, value: &str) {
        if let Some(opt) = self.items.iter_mut().find(|o| id_of(o) == Some(id)) {
            opt["currentValue"] = Value::String(value.to_string());
        }
    }

    /// The name of the current value of the option of `category`, or the
    /// value itself when no value of that name is listed.
    pub fn current_name(&self, category: &str) -> Option<String> {
        self.items
            .iter()
            .find(|o| category_of(o) == Some(category))
            .and_then(current_name)
            .map(|s| super::format_ui::sanitize_agent_text(&s))
    }

    /// The name of the current value of the option with ID `id`.
    pub fn current_name_of(&self, id: &str) -> Option<String> {
        self.by_id(id)
            .and_then(current_name)
            .map(|s| super::format_ui::sanitize_agent_text(&s))
    }

    /// The name of the option with ID `id`, or the ID itself.
    pub fn option_name(&self, id: &str) -> String {
        super::format_ui::sanitize_agent_text(
            self.by_id(id)
                .and_then(|o| o.get("name").and_then(Value::as_str))
                .unwrap_or(id),
        )
    }

    /// True if option `id` was synthesized from legacy v1 `result["modes"]`
    /// and should be updated with `session/set_mode`.
    pub fn is_legacy_mode(&self, id: &str) -> bool {
        self.legacy_mode
            && self
                .by_id(id)
                .is_some_and(|o| category_of(o) == Some("mode"))
    }

    /// True if option `id` was synthesized from legacy `result["models"]`
    /// and should be updated with `session/set_model`.
    pub fn is_legacy_model(&self, id: &str) -> bool {
        self.legacy_model
            && self
                .by_id(id)
                .is_some_and(|o| category_of(o) == Some("model"))
    }

    /// Lists all reported session config options.
    pub fn list(&self) -> Vec<ConfigOptionSummary> {
        self.items
            .iter()
            .filter_map(|o| self.summarize(o))
            .collect()
    }

    /// Looks up an option by exact `id` or `category` (case-insensitive).
    pub fn find(&self, key: &str) -> Option<ConfigOptionSummary> {
        let raw = self
            .items
            .iter()
            .find(|o| id_of(o).is_some_and(|id| id.eq_ignore_ascii_case(key)))
            .or_else(|| {
                self.items
                    .iter()
                    .find(|o| category_of(o).is_some_and(|cat| cat.eq_ignore_ascii_case(key)))
            })?;
        self.summarize(raw)
    }

    /// Looks up option `key` (`id` or `category`) and matches `query` against
    /// its values by raw `value` or display `name` (case-insensitive).
    pub fn match_value(&self, key: &str, query: &str) -> Option<(ConfigOptionSummary, OptionValue)> {
        let opt = self.find(key)?;
        let matched = opt
            .values
            .iter()
            .find(|v| v.value.eq_ignore_ascii_case(query))
            .or_else(|| opt.values.iter().find(|v| v.name.eq_ignore_ascii_case(query)))?
            .clone();
        Some((opt, matched))
    }

    fn summarize(&self, opt: &Value) -> Option<ConfigOptionSummary> {
        let id = id_of(opt)?.to_string();
        let name = opt
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or(&id)
            .to_string();
        let category = category_of(opt).map(str::to_string);
        let is_legacy = self.legacy_mode && category.as_deref() == Some("mode");
        Some(ConfigOptionSummary {
            id,
            name,
            category,
            current_value: current_value(opt),
            current_name: current_name(opt),
            values: values(opt),
            is_legacy_mode: is_legacy,
        })
    }

    fn by_id(&self, id: &str) -> Option<&Value> {
        self.items.iter().find(|o| id_of(o) == Some(id))
    }

    /// The option of `category`: its ID and the value after the current one,
    /// wrapping to the first.
    pub fn next_value(&self, category: &str) -> Option<(String, OptionValue)> {
        let opt = self.items.iter().find(|o| category_of(o) == Some(category))?;
        let id = id_of(opt)?.to_string();
        let all = values(opt);
        let current = current_value(opt).unwrap_or_default();
        let at = all.iter().position(|v| v.value == current);
        let next = match at {
            Some(i) => all.get((i + 1) % all.len().max(1)),
            None => all.first(),
        }?;
        Some((id, next.clone()))
    }
}

fn synthesize_legacy_modes(modes: Option<&Value>) -> Option<Value> {
    let modes = modes?;
    let avail = modes.get("availableModes").and_then(Value::as_array)?;
    if avail.is_empty() {
        return None;
    }
    let opts: Vec<Value> = avail
        .iter()
        .filter_map(|m| {
            let id = m.get("id").and_then(Value::as_str)?;
            let name = m.get("name").and_then(Value::as_str).unwrap_or(id);
            Some(json!({"value": id, "name": name}))
        })
        .collect();
    if opts.is_empty() {
        return None;
    }
    let current = modes
        .get("currentModeId")
        .and_then(Value::as_str)
        .map(|s| Value::String(s.to_string()))
        .unwrap_or(Value::Null);
    Some(json!({
        "id": "mode",
        "name": "Mode",
        "category": "mode",
        "type": "select",
        "currentValue": current,
        "options": opts,
    }))
}

fn synthesize_legacy_models(models: Option<&Value>) -> Option<Value> {
    let models = models?;
    let avail = models.get("availableModels").and_then(Value::as_array)?;
    if avail.is_empty() {
        return None;
    }
    let opts: Vec<Value> = avail
        .iter()
        .filter_map(|m| {
            let id = m
                .get("modelId")
                .or_else(|| m.get("id"))
                .and_then(Value::as_str)?;
            let name = m.get("name").and_then(Value::as_str).unwrap_or(id);
            Some(json!({"value": id, "name": name}))
        })
        .collect();
    if opts.is_empty() {
        return None;
    }
    let current = models
        .get("currentModelId")
        .and_then(Value::as_str)
        .map(|s| Value::String(s.to_string()))
        .unwrap_or(Value::Null);
    Some(json!({
        "id": "model",
        "name": "Model",
        "category": "model",
        "type": "select",
        "currentValue": current,
        "options": opts,
    }))
}

fn id_of(opt: &Value) -> Option<&str> {
    opt.get("id").and_then(Value::as_str)
}

fn category_of(opt: &Value) -> Option<&str> {
    opt.get("category").and_then(Value::as_str)
}

fn current_name(opt: &Value) -> Option<String> {
    let current = current_value(opt)?;
    Some(
        values(opt)
            .into_iter()
            .find(|v| v.value == current)
            .map_or(current, |v| v.name),
    )
}

fn current_value(opt: &Value) -> Option<String> {
    match opt.get("currentValue")? {
        Value::String(s) => Some(s.clone()),
        Value::Null => None,
        other => Some(other.to_string()),
    }
}

fn values(opt: &Value) -> Vec<OptionValue> {
    let mut out = Vec::new();
    collect(opt.get("options"), &mut out);
    out
}

fn collect(list: Option<&Value>, out: &mut Vec<OptionValue>) {
    for item in list.and_then(Value::as_array).into_iter().flatten() {
        if let Some(value) = item.get("value").and_then(Value::as_str) {
            let name = item.get("name").and_then(Value::as_str).unwrap_or(value);
            out.push(OptionValue {
                value: value.to_string(),
                name: name.to_string(),
            });
        } else {
            collect(item.get("options"), out);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sample() -> ConfigOptions {
        let mut c = ConfigOptions::default();
        c.replace(Some(&json!([
            {"id": "model", "name": "Model", "category": "model", "currentValue": "opus-4",
             "options": [{"group": "g", "name": "Anthropic", "options": [
                 {"value": "opus-4", "name": "opus"}, {"value": "sonnet-4", "name": "sonnet"}]}]},
            {"id": "effort", "name": "Thinking", "category": "thought_level", "currentValue": "high",
             "options": [{"value": "low", "name": "low"}, {"value": "high", "name": "high"}]},
            {"id": "mode", "name": "Mode", "category": "mode", "currentValue": "plan",
             "options": [{"value": "default", "name": "Default"}, {"value": "plan", "name": "Plan"}]}
        ])));
        c
    }

    #[test]
    fn names_current_values_by_category_through_groups() {
        let c = sample();
        assert_eq!(c.current_name("model").as_deref(), Some("opus"));
        assert_eq!(c.current_name("thought_level").as_deref(), Some("high"));
        assert_eq!(c.current_name("speed"), None);
    }

    #[test]
    fn next_mode_wraps_and_set_current_moves_it() {
        let mut c = sample();
        let (id, next) = c.next_value("mode").unwrap();
        assert_eq!((id.as_str(), next.value.as_str()), ("mode", "default"));
        c.set_current("mode", "default");
        assert_eq!(c.next_value("mode").unwrap().1.name, "Plan");
        assert_eq!(c.current_name_of("mode").as_deref(), Some("Default"));
        assert_eq!(c.option_name("mode"), "Mode");
        assert_eq!(c.next_value("speed"), None);
    }

    #[test]
    fn lists_finds_and_matches_values_by_value_or_display_name() {
        let c = sample();
        assert_eq!(c.list().len(), 3);
        let eff = c.find("thought_level").unwrap();
        assert_eq!(eff.id, "effort");
        let (_, m1) = c.match_value("model", "SONNET").unwrap();
        assert_eq!(m1.value, "sonnet-4");
        let (_, m2) = c.match_value("model", "opus-4").unwrap();
        assert_eq!(m2.name, "opus");
        assert!(c.match_value("model", "nope").is_none());
    }

    #[test]
    fn synthesizes_legacy_v1_modes_when_config_options_omits_mode() {
        let mut c = ConfigOptions::default();
        c.replace_from_result(&json!({
            "configOptions": [
                {"id": "model", "name": "Model", "category": "model", "currentValue": "opus",
                 "options": [{"value": "opus", "name": "opus"}]}
            ],
            "modes": {
                "currentModeId": "ask",
                "availableModes": [
                    {"id": "ask", "name": "Ask"},
                    {"id": "code", "name": "Code"}
                ]
            }
        }));
        let mode = c.find("mode").unwrap();
        assert!(mode.is_legacy_mode);
        assert!(c.is_legacy_mode("mode"));
        assert_eq!(mode.current_name.as_deref(), Some("Ask"));
        let (_, next) = c.next_value("mode").unwrap();
        assert_eq!(next.value, "code");
    }

    #[test]
    fn synthesizes_legacy_models_when_config_options_omits_model() {
        let mut c = ConfigOptions::default();
        c.replace_from_result(&json!({
            "models": {
                "currentModelId": "claude-sonnet-4",
                "availableModels": [
                    {"modelId": "claude-sonnet-4", "name": "Claude Sonnet 4"},
                    {"modelId": "claude-opus-4", "name": "Claude Opus 4"}
                ]
            }
        }));
        let model = c.find("model").unwrap();
        assert!(c.is_legacy_model("model"));
        assert_eq!(model.current_name.as_deref(), Some("Claude Sonnet 4"));
        let (_, matched) = c.match_value("model", "Claude Opus 4").unwrap();
        assert_eq!(matched.value, "claude-opus-4");
    }
}
