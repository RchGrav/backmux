//! The session's config options (ACP Session Config Options): the values
//! the status line shows by category, and the next value of the `mode`
//! option for Shift-Tab.
//!
//! Each option has an `id`, a `name`, an optional `category` (`mode`,
//! `model`, `thought_level`, ...), a `currentValue`, and `options`: values
//! with a `value` and a `name`, or groups whose own `options` hold them.

use serde_json::Value;

/// The session's config options, as the agent last reported them.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ConfigOptions(Vec<Value>);

/// One selectable value of an option.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OptionValue {
    pub value: String,
    pub name: String,
}

impl ConfigOptions {
    /// Replaces the options with `list` when it is an array.
    pub fn replace(&mut self, list: Option<&Value>) {
        if let Some(arr) = list.and_then(Value::as_array) {
            self.0 = arr.clone();
        }
    }

    /// Sets the current value of the option of `category` (the v1
    /// `current_mode_update` names the mode this way).
    pub fn set_current(&mut self, category: &str, value: &str) {
        if let Some(opt) = self.0.iter_mut().find(|o| category_of(o) == Some(category)) {
            opt["currentValue"] = Value::String(value.to_string());
        }
    }

    /// The name of the current value of the option of `category`, or the
    /// value itself when no value of that name is listed.
    pub fn current_name(&self, category: &str) -> Option<String> {
        self.0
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

    fn by_id(&self, id: &str) -> Option<&Value> {
        self.0.iter().find(|o| o.get("id").and_then(Value::as_str) == Some(id))
    }

    /// The option of `category`: its ID and the value after the current one,
    /// wrapping to the first.
    pub fn next_value(&self, category: &str) -> Option<(String, OptionValue)> {
        let opt = self.0.iter().find(|o| category_of(o) == Some(category))?;
        let id = opt.get("id").and_then(Value::as_str)?.to_string();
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

fn category_of(opt: &Value) -> Option<&str> {
    opt.get("category").and_then(Value::as_str)
}

fn current_name(opt: &Value) -> Option<String> {
    let current = current_value(opt)?;
    Some(values(opt).into_iter().find(|v| v.value == current).map_or(current, |v| v.name))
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
            out.push(OptionValue { value: value.to_string(), name: name.to_string() });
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
}
