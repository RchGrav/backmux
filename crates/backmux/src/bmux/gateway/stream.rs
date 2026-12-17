//! Preserve native server-sent events or translate Chat Completions deltas.
mod decode;
use super::*;
use axum::body::{Body, Bytes};
use futures_util::stream::BoxStream;
use serde_json::Value;
use std::io;

pub fn event(v: &Value) -> String {
    let name = v["type"].as_str().filter(|s| {
        s.starts_with("response.") || s.starts_with("content_block_") || s.starts_with("message_")
    });
    format!(
        "{}data: {v}\n\n",
        name.map(|s| format!("event: {s}\n")).unwrap_or_default()
    )
}
pub fn sse(body: Body) -> Response {
    (
        [
            ("content-type", "text/event-stream"),
            ("cache-control", "no-cache"),
        ],
        body,
    )
        .into_response()
}
#[derive(Default)]
struct Convert {
    started: bool,
    text: String,
    calls: std::collections::BTreeMap<u64, Value>,
    id: String,
    model: String,
    reason: String,
}
impl Convert {
    fn push(&mut self, d: Dialect, v: &Value) -> String {
        let mut out = String::new();
        let c = &v["choices"][0];
        let delta = &c["delta"];
        if !self.started {
            self.started = true;
            self.id = v["id"].as_str().unwrap_or("msg_backmux").to_string();
            self.model = v["model"].as_str().unwrap_or_default().into();
            match d {
                Dialect::Messages => {
                    out += &event(
                        &json!({"type":"message_start","message":{"id":self.id,"role":"assistant","type":"message","model":self.model,"content":[],"stop_reason":null,"usage":{"input_tokens":0,"output_tokens":0}}}),
                    )
                }
                Dialect::Responses => {
                    out += &event(
                        &json!({"type":"response.created","response":{"id":self.id,"model":self.model,"object":"response","status":"in_progress","output":[]}}),
                    )
                }
                _ => {}
            }
        }
        if let Some(t) = delta["content"].as_str().filter(|s| !s.is_empty()) {
            match d {
                Dialect::Messages => {
                    if self.text.is_empty() {
                        out += &event(
                            &json!({"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}),
                        )
                    }
                    out += &event(
                        &json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":t}}),
                    )
                }
                Dialect::Gemini => {
                    out += &event(
                        &json!({"candidates":[{"index":0,"content":{"role":"model","parts":[{"text":t}]}}]}),
                    )
                }
                Dialect::Responses => {
                    if self.text.is_empty() {
                        out += &event(
                            &json!({"type":"response.output_item.added","output_index":0,"item":{"type":"message","id":protocol::message_id(&self.id),"role":"assistant","status":"in_progress","content":[]}}),
                        );
                        out += &event(
                            &json!({"type":"response.content_part.added","output_index":0,"content_index":0,"item_id":protocol::message_id(&self.id),"part":{"type":"output_text","text":"","annotations":[]}}),
                        )
                    }
                    out += &event(
                        &json!({"type":"response.output_text.delta","output_index":0,"content_index":0,"item_id":protocol::message_id(&self.id),"delta":t}),
                    )
                }
                _ => {}
            }
            self.text.push_str(t);
        }
        for tool in delta["tool_calls"].as_array().into_iter().flatten() {
            let i = tool["index"].as_u64().unwrap_or_default();
            let a = self.calls.entry(i).or_insert_with(
                || json!({"id":"","type":"function","function":{"name":"","arguments":""}}),
            );
            if let Some(id) = tool["id"].as_str() {
                a["id"] = json!(id)
            }
            for key in ["name", "arguments"] {
                if let Some(val) = tool["function"][key].as_str() {
                    if let Value::String(field) = &mut a["function"][key] {
                        field.push_str(val);
                    }
                }
            }
        }
        if let Some(r) = c["finish_reason"].as_str() {
            self.reason = r.into()
        }
        out
    }
    fn finish(&self, d: Dialect, usage: &Value, names: &ToolMap) -> String {
        let mut m = json!({"role":"assistant","content":self.text});
        if !self.calls.is_empty() {
            m["tool_calls"] = json!(self.calls.values().collect::<Vec<_>>())
        }
        let full = protocol::reply(
            d,
            &json!({"id":self.id,"model":self.model,"created":providers::now(),"choices":[{"message":m,"finish_reason":self.reason}],"usage":usage}),
            names,
        );
        let mut out = String::new();
        match d {
            Dialect::Messages => {
                if !self.text.is_empty() {
                    out += &event(&json!({"type":"content_block_stop","index":0}))
                }
                for (index, t) in full["content"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .enumerate()
                    .filter(|(_, b)| b["type"] == "tool_use")
                {
                    out += &event(
                        &json!({"type":"content_block_start","index":index,"content_block":{"type":"tool_use","id":t["id"],"name":t["name"],"input":{}}}),
                    );
                    out += &event(
                        &json!({"type":"content_block_delta","index":index,"delta":{"type":"input_json_delta","partial_json":t["input"].to_string()}}),
                    );
                    out += &event(&json!({"type":"content_block_stop","index":index}))
                }
                out += &event(
                    &json!({"type":"message_delta","delta":{"stop_reason":full["stop_reason"],"stop_sequence":null},"usage":full["usage"]}),
                );
                out += &event(&json!({"type":"message_stop"}))
            }
            Dialect::Gemini => {
                let mut v = full;
                if let Some(a) = v["candidates"][0]["content"]["parts"].as_array_mut() {
                    a.retain(|p| p.get("text").is_none())
                }
                out += &event(&v)
            }
            Dialect::Responses => {
                for (i, item) in full["output"].as_array().into_iter().flatten().enumerate() {
                    if item["type"] == "function_call" {
                        let mut start = item.clone();
                        start["arguments"] = json!("");
                        start["status"] = json!("in_progress");
                        out += &event(
                            &json!({"type":"response.output_item.added","output_index":i,"item":start}),
                        );
                        out += &event(
                            &json!({"type":"response.function_call_arguments.delta","output_index":i,"item_id":item["id"],"delta":item["arguments"]}),
                        );
                        out += &event(
                            &json!({"type":"response.function_call_arguments.done","output_index":i,"item_id":item["id"],"arguments":item["arguments"]}),
                        );
                    } else {
                        out += &event(
                            &json!({"type":"response.output_text.done","output_index":i,"item_id":protocol::message_id(&self.id),"content_index":0,"text":self.text}),
                        );
                        out += &event(
                            &json!({"type":"response.content_part.done","output_index":i,"item_id":protocol::message_id(&self.id),"content_index":0,"part":item["content"][0]}),
                        )
                    }
                    out += &event(
                        &json!({"type":"response.output_item.done","output_index":i,"item":item}),
                    )
                }
                out += &event(
                    &json!({"type":if full["status"]=="incomplete"{"response.incomplete"}else{"response.completed"},"response":full}),
                )
            }
            _ => {}
        }
        out
    }
}

pub(super) fn forward(
    s: Arc<Session>,
    source: Dialect,
    target: Dialect,
    mut incoming: BoxStream<'static, std::result::Result<Bytes, reqwest::Error>>,
    names: ToolMap,
) -> Response {
    let output = async_stream::stream! {
        let mut decoder = decode::Decoder::default();
        let glm_usage = s.glm_usage && source == Dialect::Chat && target == Dialect::Chat;
        let mut stream = decode::Stream::new(source,target,glm_usage);
        while !stream.done {
            let (chunk, result) = match incoming.next().await {
                Some(Ok(bytes)) => {
                    let result = decoder.push(&bytes, &mut stream);
                    (Some(bytes), result)
                }
                Some(Err(_)) => (None, Err("Interrupted provider stream.")),
                None => (None, decoder.eof(&mut stream)),
            };
            if let Err(message) = result {
                s.stats.lock().unwrap().failure(message);
                yield Err(io::Error::other(message));
                return;
            }
            if stream.done {
                // The peer can drop the body immediately after its last event.
                // Account for it before yielding that event.
                s.record(&stream.usage,stream.model.as_deref(),true);
                if source!=target {
                    stream.translated+=&stream.state.finish(source,&stream.usage,&names);
                }
            }
            if source==target && !glm_usage {
                if let Some(bytes)=chunk { yield Ok(bytes); }
            } else if !stream.translated.is_empty() {
                yield Ok(Bytes::from(std::mem::take(&mut stream.translated)));
            }
        }
    };
    sse(Body::from_stream(output))
}
