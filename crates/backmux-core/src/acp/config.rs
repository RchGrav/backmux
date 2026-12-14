//! Session options shared by interactive, print and API clients.
//! V1 uses `id` and may supply legacy modes or models. V2 uses `configId`.

use crate::agent_text::sanitize_agent_text;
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

impl ConfigOptionSummary {
    fn lookup(&self, query: &str) -> Option<&OptionValue> {
        self.values
            .iter()
            .find(|v| v.value == query)
            .or_else(|| {
                self.values
                    .iter()
                    .find(|v| v.value.eq_ignore_ascii_case(query))
            })
            .or_else(|| {
                self.values
                    .iter()
                    .find(|v| v.name.eq_ignore_ascii_case(query))
            })
    }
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
        *self = Self::default();
        if let Some(arr) = result.get("configOptions").and_then(Value::as_array) {
            self.items = arr.clone();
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
        if let Some(opt) = self
            .items
            .iter_mut()
            .find(|o| category_of(o) == Some(category))
        {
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
            .map(|s| sanitize_agent_text(&s))
    }

    /// The name of the current value of the option with ID `id`.
    pub fn current_name_of(&self, id: &str) -> Option<String> {
        self.by_id(id)
            .and_then(current_name)
            .map(|s| sanitize_agent_text(&s))
    }

    /// The name of the option with ID `id`, or the ID itself.
    pub fn option_name(&self, id: &str) -> String {
        sanitize_agent_text(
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
    pub fn match_value(
        &self,
        key: &str,
        query: &str,
    ) -> Option<(ConfigOptionSummary, OptionValue)> {
        let opt = self.find(key)?;
        let matched = opt.lookup(query)?.clone();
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
            name: sanitize_agent_text(&name),
            category,
            current_value: current_value(opt),
            current_name: current_name(opt),
            values: values(opt),
            is_legacy_mode: is_legacy,
        })
    }

    /// Build a request from a raw option ID or display category. Preserve
    /// adapter-specific payloads for options with no declared value list.
    pub(crate) fn request(
        &self,
        session: &str,
        version: u32,
        key: &str,
        value: &Value,
    ) -> Result<(&'static str, Value), String> {
        let option = self.find(key);
        let id = option.as_ref().map_or(key, |opt| opt.id.as_str());
        let raw = self.by_id(id);
        let is_bool = raw.is_some_and(|o| o["type"] == "boolean");
        let selected = if let Some(option) = option.as_ref().filter(|o| !o.values.is_empty()) {
            let query = match value {
                Value::String(text) => text.as_str(),
                Value::Bool(true) if is_bool => "true",
                Value::Bool(false) if is_bool => "false",
                _ => return Err(format!("Choose a listed value for {}.", option.name)),
            };
            let choice = option
                .lookup(query)
                .ok_or_else(|| format!("Choose a listed value for {}.", option.name))?;
            if is_bool {
                json!(choice.value == "true")
            } else {
                json!(choice.value)
            }
        } else {
            value.clone()
        };
        if self.is_legacy_mode(id) {
            return Ok((
                "session/set_mode",
                json!({"sessionId":session,"modeId":selected}),
            ));
        }
        if self.is_legacy_model(id) {
            return Ok((
                "session/set_model",
                json!({"sessionId":session,"modelId":selected}),
            ));
        }
        let mut params = json!({"sessionId":session,"configId":id,"value":selected});
        if is_bool || (version == 2 && selected.is_boolean()) {
            params["type"] = json!("boolean");
        } else if version == 2 {
            params["type"] = json!("id");
        }
        Ok(("session/set_config_option", params))
    }

    pub(crate) fn apply(&mut self, update: &Value) {
        match update["sessionUpdate"].as_str() {
            Some("config_option_update") => self.replace(update.get("configOptions")),
            Some("current_mode_update") => {
                if let Some(mode) = update["currentModeId"].as_str() {
                    self.set_current("mode", mode);
                }
            }
            Some("current_model_update") => {
                if let Some(model) = update["currentModelId"]
                    .as_str()
                    .or_else(|| update["modelId"].as_str())
                {
                    self.set_current("model", model);
                }
            }
            _ => {}
        }
    }

    fn by_id(&self, id: &str) -> Option<&Value> {
        self.items.iter().find(|o| id_of(o) == Some(id))
    }

    /// The option of `category`: its ID and the value after the current one,
    /// wrapping to the first.
    pub fn next_value(&self, category: &str) -> Option<(String, OptionValue)> {
        let opt = self
            .items
            .iter()
            .find(|o| category_of(o) == Some(category))?;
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
    opt["configId"].as_str().or_else(|| opt["id"].as_str())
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
    if opt["type"] == "boolean" {
        return [("true", "On"), ("false", "Off")]
            .into_iter()
            .map(|(value, name)| OptionValue {
                value: value.into(),
                name: name.into(),
            })
            .collect();
    }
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
                name: sanitize_agent_text(name),
            });
        } else {
            collect(item.get("options"), out);
        }
    }
}

#[cfg(test)]
#[path = "config_tests.rs"]
mod tests;
