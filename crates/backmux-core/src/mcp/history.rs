//! History queries are bound to the broker's working directory. Never accept
//! a filesystem path, executable or registry override from an MCP request.
use super::{native::Runner, reply::Reply};
use crate::{
    acp::policy::{PermissionDecision, ToolKind},
    history::{snippet, Catalog},
    vault::mask::mask_json_value,
};
use serde_json::{json, Value};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

impl Runner<'_> {
    pub(super) fn history(&self, name: &str, x: &Value) -> Result<Reply, Reply> {
        let err = |s: &str| Reply::fail("history_unavailable", s, "history");
        let scope = &self.config.caller_sandbox;
        let permitted = || {
            scope.live_policy.as_ref().is_none_or(|p| {
                let policy = p.lock().unwrap_or_else(|e| e.into_inner());
                [ToolKind::Read, ToolKind::Search]
                    .iter()
                    .all(|k| policy.evaluate(*k) == PermissionDecision::Allow)
            })
        };
        if !permitted() {
            return Err(err("The current policy does not allow project history."));
        }
        let cwd = scope
            .cwd
            .clone()
            .or_else(|| std::env::current_dir().ok())
            .ok_or_else(|| err("Cannot resolve the working directory."))?;
        let cancel = Arc::new(AtomicBool::new(false));
        if let Some(op) = self.operation {
            let flag = cancel.clone();
            op.on_cancel(move || flag.store(true, Ordering::Relaxed));
        }
        let mut history = Catalog::open(&self.config.store_dir, &cwd, &cancel, scope.sandboxed)
            .map_err(|s| err(&s))?;
        let id = x["session"].as_str();
        history.scan(&self.config.store_dir, x["harness"].as_str(), id);
        let offset = x["offset"].as_u64().unwrap_or(0) as usize;
        let limit = x["limit"].as_u64().unwrap_or(20) as usize;
        let mut data = match name {
            "history.list" => {
                let count = history.sessions.len();
                let sessions = history
                    .sessions
                    .iter()
                    .skip(offset)
                    .take(limit)
                    .collect::<Vec<_>>();
                json!({"sessions":sessions,"total":count,"next":(count.saturating_sub(offset)>limit).then(||offset+limit)})
            }
            "history.search" => {
                let q = x["query"].as_str().unwrap_or("").trim();
                if q.is_empty() {
                    return Err(err("Provide a search phrase."));
                }
                let mut hits = vec![];
                let mut skipped = 0;
                let mut more = false;
                'sessions: for s in &history.sessions {
                    if cancel.load(Ordering::Relaxed) {
                        break;
                    }
                    let turns = match history.read(s) {
                        Ok(t) => t,
                        Err(e) => {
                            history.warnings.push(format!("{}: {e}", s.id));
                            continue;
                        }
                    };
                    for (index, t) in turns.iter().enumerate().rev() {
                        if let Some(text) = snippet(&t.text, q) {
                            if skipped < offset {
                                skipped += 1;
                                continue;
                            }
                            if hits.len() == limit {
                                more = true;
                                break 'sessions;
                            }
                            hits.push(json!({"session":s.id,"harness":s.harness,"title":s.title,"message":index,"role":t.role,"snippet":text}));
                        }
                    }
                }
                json!({"matches":hits,"next":more.then(||offset+limit)})
            }
            _ => {
                let s = history
                    .sessions
                    .first()
                    .ok_or_else(|| err("No matching session in this project."))?;
                let turns = history.read(s).map_err(|e| err(&e))?;
                let mut messages = vec![];
                let start = if name == "history.context" {
                    turns.len().saturating_sub(limit)
                } else {
                    offset
                };
                let mut next = None;
                let mut budget = 32000;
                for (n, t) in turns.iter().enumerate().skip(start).take(limit) {
                    let skip = if n == start {
                        x["character"].as_u64().unwrap_or(0) as usize
                    } else {
                        0
                    };
                    let mut chars = t.text.chars().skip(skip);
                    let text: String = chars.by_ref().take(budget).collect();
                    let count = text.chars().count();
                    budget -= count;
                    messages.push(json!({"message":n,"role":t.role,"text":text}));
                    if chars.next().is_some() {
                        next = Some(json!({"offset":n,"character":skip+count}));
                        break;
                    }
                    if budget == 0 {
                        break;
                    }
                }
                let end = start.saturating_add(messages.len());
                if end < turns.len() && next.is_none() {
                    next = Some(json!({"offset":end}))
                }
                json!({"session":s,"messages":messages,"total":turns.len(),"next":next})
            }
        };
        if cancel.load(Ordering::Relaxed) {
            return Err(err("History request cancelled."));
        }
        if !permitted() {
            return Err(err("Project history access changed."));
        }
        data["warnings"] = json!(history.warnings.into_iter().take(20).collect::<Vec<_>>());
        if let Some(masker) = self.masker {
            mask_json_value(&mut data, masker)
        }
        Ok(Reply::ok(data))
    }
}
