//! History queries are bound to the broker's working directory. Never accept
//! a filesystem path, executable or registry override from an MCP request.
use super::{native::Runner, reply::Reply, OccurrenceRef};
#[cfg(test)]
use super::Config;
use crate::util::cancel::CancelPipe;
use crate::{
    history::{short, snippet, Catalog, Session},
    vault::mask::mask_json_value,
};
use serde_json::{json, Value};
#[cfg(test)]
use std::path::Path;
use std::time::Instant;

#[cfg(test)]
impl Catalog<'_> {
    /// The history picker needs one preview from the same search as history.search.
    pub(crate) fn first_match(
        &self,
        store: &Path,
        session: &Session,
        query: &str,
    ) -> Result<Option<String>, String> {
        let config = Config {
            store_dir: store.to_owned(),
            control: false,
            ..Config::default()
        };
        let masker = self.masker();
        let mut runner = Runner::new(&config, Some(&masker));
        runner.stream_masker = Some(&masker);
        let mut preview = None;
        runner
            .search_session(self, session, query, None, |hit| {
                preview = Some(hit.preview(query));
                false
            })
            .map_err(|reply| diagnostic(&reply).to_owned())?;
        Ok(preview)
    }
}

fn diagnostic(reply: &Reply) -> &str {
    reply.body["error"]["message"]
        .as_str()
        .unwrap_or("Cannot search this session.")
}

impl Runner<'_> {
    pub(super) fn history(&self, name: &str, x: &Value) -> Result<Reply, Reply> {
        let err = |s: &str| Reply::fail("history_unavailable", s, "history");
        let cwd = self
            .config
            .caller
            .cwd
            .clone()
            .or_else(|| std::env::current_dir().ok())
            .ok_or_else(|| err("Cannot resolve the working directory."))?;
        if name == "project.current" {
            let project = crate::project::Project::resolve(&cwd)
                .ok_or_else(|| err("Cannot resolve the project folder."))?;
            let info = project
                .describe()
                .map_err(|s| Reply::fail("invalid_project", s, "project"))?;
            let mut data = json!(info);
            data["project_id"] = json!(crate::api::projects::derive_project_id(&project.root));
            data["display_name"] = json!(project.display_name());
            data["integration_branch"] = json!(
                crate::project::Project::integration_branch(&project.root)
                    .ok()
                    .flatten()
                    .unwrap_or_else(|| "dev".into())
            );
            if let Some(masker) = self.masker {
                mask_json_value(&mut data, masker);
            }
            return Ok(Reply::ok(data));
        }
        let cancel = CancelPipe::new().map_err(|_| err("Cannot create a history request."))?;
        if let Some(op) = self.operation {
            let flag = cancel.clone();
            op.on_cancel(move || flag.cancel());
        }
        let mut history =
            Catalog::open(&self.config.store_dir, &cwd, &cancel).map_err(|s| err(&s))?;
        let id = x["session"].as_str();
        let selected = if let Some(task) = x["task"].as_str() {
            if matches!(x["source"].as_str(), Some("acp" | "all")) || id.is_some_and(|s|s.starts_with("acp:")) {
                return Err(err("Task history uses local recordings and saved conversations."));
            }
            Some(self.task_sources(task)?)
        } else {None};
        history.scan_source(
            &self.config.store_dir,
            x["harness"].as_str(),
            id,
            x["source"].as_str(),
        );
        if let Some(sources) = selected {
            history.sessions.retain(|s| sources.contains(&s.id) ||
                s.process.as_ref().is_some_and(|p|sources.contains(&format!("process:{p}"))));
        }
        let offset = x["offset"].as_u64().unwrap_or(0) as usize;
        let limit = x["limit"].as_u64().unwrap_or(20) as usize;
        let character = x["character"].as_u64().unwrap_or(0) as usize;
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
                let mut hits = Vec::new();
                let mut skip = offset;
                let mut more = false;
                let deadline = Instant::now() + self.timeout;
                for session in &history.sessions {
                    if cancel.is_cancelled() || more {
                        break;
                    }
                    let result = self.search_session(&history, session, q, Some(deadline), |hit| {
                        if skip > 0 {
                            skip -= 1;
                        } else if hits.len() == limit {
                            more = true;
                        } else {
                            hits.push(hit.row(session, q));
                        }
                        !more && !cancel.is_cancelled() && Instant::now() < deadline
                    });
                    if Instant::now() >= deadline {
                        return Err(search_timeout());
                    }
                    if let Err(reply) = result {
                        if reply.body["status"] == "timeout" {
                            return Err(reply);
                        }
                        history
                            .warnings
                            .push(format!("{}: {}", session.id, diagnostic(&reply)));
                    }
                }
                json!({"matches":hits,"next":more.then(||offset+limit)})
            }
            _ => {
                let s = history
                    .sessions
                    .first()
                    .ok_or_else(|| err("No matching session in this project."))?;
                history
                    .page(s, name == "history.context", offset, character, limit)
                    .map_err(|e| err(&e))?
            }
        };
        if cancel.is_cancelled() {
            return Err(err("History request cancelled."));
        }
        data["warnings"] = json!(history.warnings.into_iter().take(20).collect::<Vec<_>>());
        if let Some(masker) = self.masker {
            mask_json_value(&mut data, masker)
        }
        Ok(Reply::ok(data))
    }

    fn search_session(
        &self,
        history: &Catalog<'_>,
        session: &Session,
        q: &str,
        deadline: Option<Instant>,
        mut add: impl FnMut(Match<'_>) -> bool,
    ) -> Result<(), Reply> {
        if session
            .recording_path()
            .is_some_and(|path| path.extension().is_some_and(|e| e == "runs"))
        {
            self.search_recording(
                session.key(),
                q,
                history.cancel(),
                deadline,
                |reference, index, text| {
                    add(Match {
                        index,
                        role: "terminal",
                        text,
                        occurrence: Some(reference),
                    })
                },
            )
        } else {
            history
                .search_text(session, q, |index, role, text| {
                    add(Match {
                        index: Some(index as u64),
                        role,
                        text: &text,
                        occurrence: None,
                    })
                })
                .map_err(|s| Reply::fail("history_unavailable", &s, "history"))
        }
    }
}

pub(super) fn search_timeout() -> Reply {
    Reply::fail(
        "timeout",
        "The project history search timed out. Search in the background or narrow the selection.",
        "history",
    )
}

struct Match<'a> {
    index: Option<u64>,
    role: &'static str,
    text: &'a str,
    occurrence: Option<OccurrenceRef>,
}

impl Match<'_> {
    fn preview(&self, query: &str) -> String {
        if self.occurrence.is_some() {
            // The player also matches text with punctuation differences.
            snippet(self.text, query).unwrap_or_else(|| short(self.text, 260))
        } else {
            self.text.to_owned()
        }
    }

    fn row(self, session: &Session, query: &str) -> Value {
        let mut row = json!({
            "session":session.id, "harness":session.harness, "title":session.title,
            "role":self.role, "snippet":self.preview(query), "source":session.source
        });
        row["cwd"] = json!(session.cwd);
        if let Some(id) = &session.process {
            row["process"] = json!(id);
        }
        if let Some(program) = &session.program {
            row["program"] = json!(program);
        }
        if let Some(reference) = self.occurrence {
            let hit = reference.hit;
            let elapsed = hit.at.saturating_sub(reference.recording.start_ns);
            row["kind"] = json!(if hit.logical { "logical" } else { "screen" });
            row["line"] = json!(hit.line.to_string());
            row["recording"] = json!(reference.recording);
            row["occurrence"] = json!(reference);
            row["elapsed_ms"] = json!(elapsed / 1_000_000);
        }
        if let Some(n) = self.index {
            row["message"] = json!(n);
        }
        row
    }
}
