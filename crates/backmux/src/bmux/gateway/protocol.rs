use super::{tools::ToolMap, Result};
use serde_json::{json, Value};

#[derive(Debug, PartialEq, Eq, Copy, Clone)]
pub enum Dialect {
    Chat,
    Responses,
    Messages,
    Gemini,
}
impl Dialect {
    pub fn detect(path: &str) -> Option<Self> {
        if path.ends_with("/chat/completions") {
            Some(Self::Chat)
        } else if path.ends_with("/responses") {
            Some(Self::Responses)
        } else if path.ends_with("/messages") {
            Some(Self::Messages)
        } else if path.ends_with(":generateContent") || path.ends_with(":streamGenerateContent") {
            Some(Self::Gemini)
        } else {
            None
        }
    }
    pub fn path(self) -> &'static str {
        match self {
            Self::Responses => "responses",
            Self::Messages => "messages",
            _ => "chat/completions",
        }
    }
}
fn list(v: &Value) -> &[Value] {
    v.as_array().map(Vec::as_slice).unwrap_or_default()
}
fn text(v: &Value) -> String {
    if let Some(s) = v.as_str() {
        return s.to_string();
    }
    if v.is_array() {
        return list(v)
            .iter()
            .filter_map(|b| {
                if b["type"] == "tool_reference" {
                    b["tool_name"].as_str()
                } else {
                    b["text"].as_str()
                }
            })
            .collect::<Vec<_>>()
            .join("\n");
    }
    v.to_string()
}
fn parts(v: &Value) -> &Value {
    v.get("parts").or_else(|| v.get("content")).unwrap_or(v)
}
pub(super) fn convert(src: Dialect, v: &Value, names: &mut ToolMap) -> Result<Value> {
    if v["previous_response_id"].is_string() {
        return Err(
            "This endpoint cannot resolve an earlier Responses ID. Use a Responses provider."
                .into(),
        );
    }
    let mut messages = vec![];
    let tools = names.definitions(src, v)?;
    for key in [
        "system",
        "instructions",
        "systemInstruction",
        "system_instruction",
    ] {
        if let Some(s) = v.get(key) {
            messages.push(json!({"role":"system","content":text(parts(s))}))
        }
    }
    let mut call_ids =
        std::collections::HashMap::<String, std::collections::VecDeque<String>>::new();
    let items = v
        .get("messages")
        .or_else(|| v.get("input"))
        .unwrap_or(&v["contents"]);
    if let Some(s) = items.as_str() {
        messages.push(json!({"role":"user","content":s}))
    }
    let mut previous_call = false;
    for m in list(items) {
        let parallel = previous_call && m["type"] == "function_call";
        previous_call = m["type"] == "function_call";
        let role = match m["role"].as_str().unwrap_or("user") {
            "model" => "assistant",
            "developer" => "system",
            x => x,
        };
        let content = parts(m);
        if content.is_string() {
            messages.push(json!({"role":role,"content":content}));
            continue;
        }
        let mut calls = vec![];
        let mut blocks = vec![];
        let blocks_in = if content.is_array() {
            list(content)
        } else {
            std::slice::from_ref(content)
        };
        for b in blocks_in {
            let kind = b["type"].as_str().unwrap_or("");
            if let Some(t) = b["text"].as_str() {
                blocks.push(json!({"type":"text","text":t}))
            } else if kind == "tool_use"
                || kind == "function_call"
                || b.get("functionCall").is_some()
            {
                let f = b.get("functionCall").unwrap_or(b);
                let name = names.call_name(f)?;
                let id = f["call_id"]
                    .as_str()
                    .or_else(|| f["id"].as_str())
                    .map(str::to_string)
                    .unwrap_or_else(|| format!("call_{}_{}", messages.len(), calls.len()));
                let args = f
                    .get("input")
                    .or_else(|| f.get("args"))
                    .map(Value::to_string)
                    .unwrap_or_else(|| text(&f["arguments"]));
                calls.push(
                    json!({"id":id,"type":"function","function":{"name":name,"arguments":args}}),
                );
                call_ids.entry(name).or_default().push_back(id);
            } else if kind == "tool_result"
                || kind == "function_call_output"
                || b.get("functionResponse").is_some()
            {
                let f = b.get("functionResponse").unwrap_or(b);
                let id = f["tool_use_id"]
                    .as_str()
                    .or_else(|| f["call_id"].as_str())
                    .or_else(|| f["id"].as_str())
                    .map(str::to_owned)
                    .or_else(|| call_ids.get_mut(f["name"].as_str()?)?.pop_front())
                    .ok_or("Missing tool call ID.")?;
                let result = f
                    .get("content")
                    .or_else(|| f.get("output"))
                    .unwrap_or(&f["response"]);
                messages.push(json!({"role":"tool","tool_call_id":id,"content":text(result)}))
            } else if kind == "image" || kind == "input_image" || b.get("inlineData").is_some() {
                let i = b.get("inlineData").unwrap_or(&b["source"]);
                let url = if let Some(url) = b["image_url"].as_str().or_else(|| i["url"].as_str()) {
                    url.into()
                } else {
                    format!(
                        "data:{};base64,{}",
                        i["mimeType"]
                            .as_str()
                            .or_else(|| i["media_type"].as_str())
                            .ok_or("Missing image type.")?,
                        i["data"].as_str().ok_or("Missing image data.")?
                    )
                };
                blocks.push(json!({"type":"image_url","image_url":{"url":url}}))
            } else if !matches!(kind, "reasoning" | "thinking" | "redacted_thinking") {
                return Err("Unsupported content block for Chat Completions.".into());
            }
        }
        if !blocks.is_empty() || !calls.is_empty() {
            let content = if blocks.is_empty() {
                Value::Null
            } else if blocks.iter().all(|b| b["type"] == "text") {
                json!(text(&Value::Array(blocks)))
            } else {
                Value::Array(blocks)
            };
            if parallel && !calls.is_empty() {
                if let Some(previous) = messages
                    .last_mut()
                    .and_then(|m| m["tool_calls"].as_array_mut())
                {
                    previous.extend(calls);
                    continue;
                }
            }
            let role = if calls.is_empty() { role } else { "assistant" };
            let mut msg = json!({"role":role,"content":content});
            if !calls.is_empty() {
                msg["tool_calls"] = Value::Array(calls)
            }
            messages.push(msg)
        }
    }
    let mut out = json!({"messages":messages});
    if !tools.is_empty() {
        out["tools"] = json!(tools)
    }
    let config = v.get("generationConfig").unwrap_or(v);
    for (from, to) in [
        ("temperature", "temperature"),
        ("max_tokens", "max_tokens"),
        ("max_output_tokens", "max_tokens"),
        ("maxOutputTokens", "max_tokens"),
        ("topP", "top_p"),
        ("top_p", "top_p"),
        ("stop_sequences", "stop"),
        ("stopSequences", "stop"),
        ("parallel_tool_calls", "parallel_tool_calls"),
    ] {
        if let Some(val) = config.get(from) {
            out[to] = val.clone()
        }
    }
    if let Some(t) = v.get("tool_choice") {
        out["tool_choice"] = match t["type"].as_str() {
            Some("tool" | "function") => {
                json!({"type":"function","function":{"name":names.call_name(t)?}})
            }
            Some("any") => json!("required"),
            Some("auto" | "none") => t["type"].clone(),
            _ => t.clone(),
        }
    }
    if config["responseMimeType"] == "application/json" {
        out["response_format"] = json!({"type":"json_object"})
    }
    Ok(out)
}
pub(super) fn reply(d: Dialect, v: &Value, names: &ToolMap) -> Value {
    if d == Dialect::Chat {
        return v.clone();
    }
    let c = &v["choices"][0];
    let m = &c["message"];
    let u = &v["usage"];
    let mut parts = vec![];
    let id = &v["id"];
    if let Some(t) = m["content"].as_str().filter(|s| !s.is_empty()) {
        parts.push(match d{
 Dialect::Responses=>json!({"type":"message","role":"assistant","id":message_id(id.as_str().unwrap_or_default()),"status":"completed","content":[{"type":"output_text","text":t,"annotations":[]}]}),
 Dialect::Gemini=>json!({"text":t}),_=>json!({"type":"text","text":t})})
    }
    for f in list(&m["tool_calls"]) {
        let a = &f["function"];
        let args: Value =
            serde_json::from_str(a["arguments"].as_str().unwrap_or("{}")).unwrap_or_default();
        parts.push(match d{
 Dialect::Gemini=>json!({"functionCall":{"id":f["id"],"name":a["name"],"args":args}}),
 Dialect::Responses => {
     let mut item = json!({"type":"function_call","id":f["id"],"call_id":f["id"],"name":a["name"],"arguments":a["arguments"],"status":"completed"});
     names.restore(&mut item);
     item
 },
 _=>json!({"type":"tool_use","id":f["id"],"name":a["name"],"input":args})})
    }
    let usage = json!({"input_tokens":u["prompt_tokens"],"output_tokens":u["completion_tokens"],"total_tokens":u["total_tokens"]});
    let limit = c["finish_reason"] == "length";
    match d {
        Dialect::Gemini => {
            json!({"candidates":[{"index":0,"content":{"role":"model","parts":parts},"finishReason":if limit{"MAX_TOKENS"}else{"STOP"}}],"usageMetadata":{"promptTokenCount":u["prompt_tokens"],"candidatesTokenCount":u["completion_tokens"],"totalTokenCount":u["total_tokens"]}})
        }
        Dialect::Responses => {
            json!({"type":"response","object":"response","id":id,"model":v["model"],"created_at":v["created"],"status":if limit{"incomplete"}else{"completed"},"output":parts,"usage":usage})
        }
        _ => {
            json!({"type":"message","role":"assistant","id":id,"model":v["model"],"content":parts,"stop_reason":if limit{"max_tokens"}else if m["tool_calls"].is_array(){"tool_use"}else{"end_turn"},"stop_sequence":null,"usage":usage})
        }
    }
}

pub(super) fn message_id(id: &str) -> String {
    format!("msg_{id}")
}
