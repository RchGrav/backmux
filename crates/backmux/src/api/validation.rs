//! Validate the keywords used by the action catalog. Describe failures using
//! schema names and array indices only. Arguments can contain credentials.
use serde_json::Value;

enum Part<'a> {
    Field(&'a str),
    Index(usize),
}

enum Reason<'a> {
    Expected(&'static str),
    Pattern(&'a str),
    Required(&'a str),
    Unknown(&'a Value),
    Choices(&'a [Value], bool),
    Conflict(&'a Value),
    Enum(&'a Value),
    Minimum(u64, &'static str),
    Maximum(u64, &'static str),
}

struct Issue<'a> {
    path: Vec<Part<'a>>,
    reason: Reason<'a>,
}

impl<'a> Issue<'a> {
    fn new(reason: Reason<'a>) -> Self {
        Self {
            path: Vec::new(),
            reason,
        }
    }

    fn at(mut self, part: Part<'a>) -> Self {
        self.path.push(part);
        self
    }

    fn explain(self, action: &str) -> String {
        let mut path = String::new();
        for part in self.path.iter().rev() {
            match part {
                Part::Field(key) => {
                    if !path.is_empty() {
                        path.push('.');
                    }
                    path.push_str(key);
                }
                Part::Index(i) => path.push_str(&format!("[{i}]")),
            }
        }
        let detail = match self.reason {
            Reason::Expected(kind) => format!("must be {kind}"),
            Reason::Pattern(pattern) => format!("must match {pattern}"),
            Reason::Required(key) => format!("requires {key}"),
            Reason::Unknown(fields) => {
                let keys = fields
                    .as_object()
                    .into_iter()
                    .flat_map(|o| o.keys())
                    .map(String::as_str)
                    .collect::<Vec<_>>()
                    .join(", ");
                if keys.is_empty() {
                    "does not accept additional fields".into()
                } else {
                    format!("accepts only these fields ({keys})")
                }
            }
            Reason::Enum(allowed) => {
                let values = allowed
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(Value::to_string)
                    .collect::<Vec<_>>()
                    .join(", ");
                let mut detail = format!("must be one of {values}");
                if path.ends_with(".mouse") {
                    detail.push_str(". Pass col and row as separate integer fields");
                }
                detail
            }
            Reason::Conflict(names) => {
                let keys = names
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>();
                if keys.len() == 1 {
                    format!("cannot include {}", keys[0])
                } else {
                    format!("cannot include {} together", keys.join(" and "))
                }
            }
            Reason::Choices(options, exclusive) => {
                let choices = options
                    .iter()
                    .filter_map(|o| o["required"].as_array())
                    .filter_map(|keys| keys.first()?.as_str())
                    .collect::<Vec<_>>();
                if choices.len() == options.len() {
                    let n = if exclusive {
                        "exactly one"
                    } else {
                        "at least one"
                    };
                    format!("requires {n} of {}", choices.join(", "))
                } else {
                    "does not match an input form in the action description".into()
                }
            }
            Reason::Minimum(1, " items") => "must contain at least one item".into(),
            Reason::Minimum(1, " characters") => "must contain at least one character".into(),
            Reason::Minimum(n, "") => format!("must be at least {n}"),
            Reason::Maximum(n, "") => format!("must be at most {n}"),
            Reason::Minimum(n, unit) => format!("must contain at least {n}{unit}"),
            Reason::Maximum(n, unit) => format!("must contain at most {n}{unit}"),
        };
        if self.path.is_empty() {
            format!("{action} {detail}.")
        } else {
            format!("For {action}, {path} {detail}.")
        }
    }
}

type Check<'a> = Result<(), Issue<'a>>;

fn required<'a>(names: &'a Value, value: &Value) -> Check<'a> {
    if let Some(keys) = names.as_array() {
        for key in keys {
            let name = key.as_str().unwrap();
            if value.get(name).is_none() {
                return Err(Issue::new(Reason::Required(name)));
            }
        }
    }
    Ok(())
}

// Use the branch whose fields or discriminator match the request when it
// fails. For example a mouse event should not produce a missing text error.
fn relevance(schema: &Value, value: &Value) -> usize {
    let mut score = usize::from(matches!(
        (schema["type"].as_str(), value),
        (Some("object"), Value::Object(_)) | (Some("string"), Value::String(_))
    ));
    if let Some(fields) = schema["properties"].as_object() {
        for (key, field) in fields {
            if let Some(v) = value.get(key) {
                score += 1;
                if let Some(options) = field["enum"].as_array() {
                    if options.contains(v) {
                        score += 2;
                    }
                }
            }
        }
    }
    score
}

fn alternatives<'a>(options: &'a [Value], value: &Value, exclusive: bool) -> Check<'a> {
    let mut matched = false;
    let mut best = None;
    let mut highest = 0;
    for option in options {
        match check(option, value) {
            Ok(()) if !exclusive => return Ok(()),
            Ok(()) if matched => return Err(Issue::new(Reason::Choices(options, true))),
            Ok(()) => matched = true,
            Err(issue) if !matched => {
                let score = relevance(option, value);
                if score == highest {
                    best = None;
                } else if score > highest {
                    highest = score;
                    best = Some(issue);
                }
            }
            Err(_) => {}
        }
    }
    if matched {
        Ok(())
    } else {
        Err(best.unwrap_or_else(|| Issue::new(Reason::Choices(options, exclusive))))
    }
}

fn bounds<'a>(n: u64, min: &Value, max: &Value, unit: &'static str) -> Check<'a> {
    if let Some(lower) = min.as_u64().filter(|&lower| n < lower) {
        return Err(Issue::new(Reason::Minimum(lower, unit)));
    }
    if let Some(upper) = max.as_u64().filter(|&upper| n > upper) {
        return Err(Issue::new(Reason::Maximum(upper, unit)));
    }
    Ok(())
}

fn check<'a>(s: &'a Value, v: &Value) -> Check<'a> {
    let expected = |what| Issue::new(Reason::Expected(what));
    if let Some(allowed) = s["enum"].as_array() {
        if !allowed.contains(v) {
            return Err(Issue::new(Reason::Enum(&s["enum"])));
        }
    }
    match s["type"].as_str() {
        Some("object") => {
            let fields = v.as_object().ok_or_else(|| expected("an object"))?;
            for (key, value) in fields {
                if let Some((name, field)) = s["properties"]
                    .as_object()
                    .and_then(|o| o.get_key_value(key))
                {
                    check(field, value).map_err(|err| err.at(Part::Field(name)))?;
                } else if let Some(extra) = s.get("additionalProperties") {
                    if !extra.is_object() {
                        return Err(Issue::new(Reason::Unknown(&s["properties"])));
                    }
                    check(extra, value)?;
                }
            }
        }
        Some("array") => {
            let items = v.as_array().ok_or_else(|| expected("an array"))?;
            bounds(items.len() as u64, &s["minItems"], &s["maxItems"], " items")?;
            for (i, item) in items.iter().enumerate() {
                check(&s["items"], item).map_err(|err| err.at(Part::Index(i)))?;
            }
        }
        Some("string") => {
            let text = v.as_str().ok_or_else(|| expected("a string"))?;
            if let Some(pattern) = s["pattern"].as_str() {
                let matched = pattern == "^[a-z]{1,7}_[a-z]{1,7}$"
                    && text.split_once('_').is_some_and(|(a, b)| {
                        [a, b].into_iter().all(|word| {
                            (1..=7).contains(&word.len())
                                && word.bytes().all(|b| b.is_ascii_lowercase())
                        })
                    });
                if !matched {
                    return Err(Issue::new(Reason::Pattern(pattern)));
                }
            }
            if text.contains('\0') {
                return Err(expected("a string without a null character"));
            }
            if s.get("minLength").is_some() || s.get("maxLength").is_some() {
                bounds(
                    text.chars().count() as u64,
                    &s["minLength"],
                    &s["maxLength"],
                    " characters",
                )?;
            }
        }
        Some("integer") => {
            let n = v
                .as_u64()
                .ok_or_else(|| expected("a nonnegative integer"))?;
            bounds(n, &s["minimum"], &s["maximum"], "")?;
        }
        Some("number") if v.is_number() => {}
        Some("number") => return Err(expected("a number")),
        Some("null") if v.is_null() => {}
        Some("null") => return Err(expected("null")),
        Some("boolean") if v.is_boolean() => {}
        Some("boolean") => return Err(expected("true or false")),
        None => {
            if let Some(fields) = s["properties"].as_object() {
                for (key, field) in fields {
                    if let Some(value) = v.get(key) {
                        check(field, value).map_err(|err| err.at(Part::Field(key)))?;
                    }
                }
            }
        }
        _ => return Err(expected("a supported input type")),
    }
    required(&s["required"], v)?;
    for name in ["oneOf", "anyOf"] {
        if let Some(options) = s[name].as_array() {
            alternatives(options, v, name == "oneOf")?;
        }
    }
    if let Some(deny) = s.get("not") {
        if check(deny, v).is_ok() {
            return Err(Issue::new(Reason::Conflict(&deny["required"])));
        }
    }
    if let Some(deps) = s["dependentRequired"].as_object() {
        for (key, keys) in deps {
            if v.get(key).is_some() {
                required(keys, v)?;
            }
        }
    }
    Ok(())
}

pub(super) fn verify(action: &str, schema: &Value, args: &Value) -> Result<(), super::Error> {
    check(schema, args).map_err(|e| super::catalog::invalid(e.explain(action)))
}

pub(crate) fn valid(schema: &Value, args: &Value) -> bool {
    check(schema, args).is_ok()
}
