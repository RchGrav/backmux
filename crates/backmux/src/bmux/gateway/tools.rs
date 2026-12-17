//! Translate the tools for one request. An alias is meaningful only in the
//! request that supplied the namespace and the corresponding tool definition.
use super::{protocol::Dialect, Result};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};

#[derive(Default)]
pub(super) struct ToolMap {
    aliases: HashMap<String, (String, String)>,
    plain: HashSet<String>,
    pub omitted_web_search: bool,
}

impl ToolMap {
    fn name(&mut self, namespace: Option<&str>, f: &Value) -> Result<String> {
        let name = f["name"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or("Missing tool name.")?;
        let Some(group) = namespace else {
            if self.aliases.contains_key(name) {
                return Err("A tool name conflicts with a translated namespace.".into());
            }
            self.plain.insert(name.into());
            return Ok(name.into());
        };
        let mut key = format!("{group}__{name}");
        if key.len() > 64
            || !key
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
        {
            // Preserve enough of the action name for models that use it to
            // identify the tool. Keep distinct long names distinguishable.
            let digest = format!("{:x}", Sha256::digest(key.as_bytes()));
            let label: String = name
                .chars()
                .filter(char::is_ascii_alphanumeric)
                .take(40)
                .collect();
            key = format!("bmx_{}_{label}", &digest[..16]);
        }
        let original = (group.to_owned(), name.to_owned());
        if self.plain.contains(&key) || self.aliases.get(&key).is_some_and(|old| old != &original) {
            return Err("Ambiguous translated tool name.".into());
        }
        self.aliases.insert(key.clone(), original);
        Ok(key)
    }

    pub fn call_name(&mut self, f: &Value) -> Result<String> {
        self.name(f["namespace"].as_str(), f)
    }

    pub fn restore(&self, item: &mut Value) {
        if let Some((group, name)) = item["name"].as_str().and_then(|key| self.aliases.get(key)) {
            item["namespace"] = json!(group);
            item["name"] = json!(name);
        }
    }

    fn function(&mut self, group: Option<&str>, f: &Value) -> Result<Value> {
        let name = self.name(group, f)?;
        let schema = f
            .get("input_schema")
            .or_else(|| f.get("parameters"))
            .or_else(|| f.get("parametersJsonSchema"))
            .cloned()
            .unwrap_or_else(|| json!({"type":"object","properties":{}}));
        let mut def = json!({"name":name,"description":f["description"].as_str().unwrap_or(""),"parameters":schema});
        if let Some(strict) = f["strict"].as_bool() {
            def["strict"] = json!(strict);
        }
        Ok(json!({"type":"function","function":def}))
    }

    pub fn definitions(&mut self, src: Dialect, v: &Value) -> Result<Vec<Value>> {
        let mut out = vec![];
        for tool in v["tools"].as_array().into_iter().flatten() {
            if src == Dialect::Gemini {
                for f in tool["functionDeclarations"]
                    .as_array()
                    .into_iter()
                    .flatten()
                {
                    out.push(self.function(None, f)?);
                }
                continue;
            }
            match tool["type"].as_str() {
                Some("namespace") if src == Dialect::Responses => {
                    let group = tool["name"].as_str().ok_or("Missing tool namespace.")?;
                    for f in tool["tools"]
                        .as_array()
                        .ok_or("Missing tools in namespace.")?
                    {
                        if f["type"] != "function" {
                            return Err(
                                "Only function tools can be translated in a namespace.".into()
                            );
                        }
                        out.push(self.function(Some(group), f)?);
                    }
                }
                Some("web_search" | "web_search_preview") if src == Dialect::Responses => {
                    // A Chat endpoint cannot supply a Responses hosted search.
                    // Never replace a required or selected search with a local tool.
                    if v["tool_choice"] == "required"
                        || v["tool_choice"].is_object()
                            && !matches!(
                                v["tool_choice"]["type"].as_str(),
                                Some("function" | "none" | "auto")
                            )
                    {
                        return Err("Hosted web search requires a Responses provider.".into());
                    }
                    self.omitted_web_search = true;
                }
                None | Some("function" | "custom")
                    if src == Dialect::Messages || tool["type"] == "function" =>
                {
                    out.push(self.function(None, tool)?)
                }
                _ => return Err("This provider cannot execute the requested tool type.".into()),
            }
        }
        Ok(out)
    }
}
