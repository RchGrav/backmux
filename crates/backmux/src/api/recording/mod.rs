//! Each handle has one incremental worker. A page is a snapshot, so a reader
//! may skip provisional pages without losing any matches from the final set.
mod bookmark;
mod display;
pub use display::{install_renderer, RenderFormat, Renderer, ScreenHandle};
mod frame;
mod history;
mod playback;
pub use bookmark::SearchBookmark;
pub use playback::{RecordedRun, RecordedRuns};
#[cfg(feature = "ai")]
pub(crate) use playback::render_target_at;
mod pages;
mod source;
mod view;
pub use view::{RecordingView, ViewLease, ViewRequest};

use super::{native::Runner, Host, OccurrenceRef, Reply, RunRef};
use serde_json::{json, Value};
use source::{permitted, Archive, Run};
use std::collections::HashMap;
use th::search::{Action, Example, Position, Query, Scope, Search};

pub(super) use pages::Read;
type ActionResult<T> = Result<T, Reply>;

fn failure(code: &str, message: &str) -> Reply {
    Reply::fail(code, message, "recording")
}
fn invalid(message: &str) -> Reply {
    failure("invalid_operand", message)
}
fn stale() -> Reply {
    failure(
        "stale_reference",
        "The occurrence does not belong to this recorded run.",
    )
}
fn closed() -> Reply {
    failure(
        "search_closed",
        "The search closed. Open a new search on this connection.",
    )
}

#[derive(Default)]
pub(super) struct Searches {
    entries: HashMap<String, Investigation>,
    ids: super::HandleIds,
}
struct Investigation {
    search: Search,
    vault_revision: super::masking::VaultRevision,
    run: Run,
    settings: Settings,
    generation: u64,
}

#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Settings {
    query: String,
    height: usize,
    start_ms: Option<u64>,
    end_ms: Option<u64>,
    at_ms: Option<u64>,
    region: Option<(i32, i32)>,
}

impl Settings {
    fn update(&mut self, x: &Value) {
        if let Some(query) = x["query"].as_str() {
            self.query = query.to_owned();
        }
        if x["command"] == "clear" {
            self.query.clear();
        }
        self.height = x["height"]
            .as_u64()
            .map_or(self.height.max(1), |v| v as usize);
        self.start_ms = x["start_ms"].as_u64().or(self.start_ms);
        self.end_ms = x["end_ms"].as_u64().or(self.end_ms);
        self.at_ms = x["at_ms"].as_u64().or(self.at_ms);
        if let Some(r) = x.get("region") {
            self.region = r["row"]
                .as_i64()
                .zip(r["col"].as_i64())
                .map(|(y, x)| (y as i32, x as i32));
        }
    }

    fn scope(&self, run: &Run) -> ActionResult<Scope> {
        let base = run.reference.start_ns;
        let offset = |ms: u64| run.at_ms(ms);
        let start = self.start_ms.map(offset).transpose()?.unwrap_or(base);
        let end = self
            .end_ms
            .map(offset)
            .transpose()?
            .map_or(run.end, |n| n.saturating_add(999_999).min(run.end));
        let center = self
            .at_ms
            .map(offset)
            .transpose()?
            .unwrap_or(if self.region.is_some() { end } else { start });
        if !(start..=end).contains(&center) {
            return Err(invalid(
                "Choose a playback position within the search range.",
            ));
        }
        let (row, col) = self.region.unwrap_or((-1, -1));
        Ok(Scope {
            start,
            end,
            center,
            row,
            col,
        })
    }

    fn response(&self, id: &str, run: &Run, generation: u64) -> Reply {
        let mut reply = Reply::ok(
            json!({"id":id,"generation":generation,"recording":run.reference,
            "running":run.running,"duration_ms":(run.end-run.reference.start_ns)/1_000_000,
            "state":"searching","done":false,"failed":false}),
        );
        reply.body["cursor"] = json!("0");
        reply.body["next"] =
            json!({"action":"recording.search.read","arguments":{"id":id,"wait_ms":3000}});
        reply
    }
}

fn selection(x: &Value, run: &RunRef) -> ActionResult<Action> {
    let cmd = x["command"].as_str().unwrap_or("update");
    let hit = if let Some(token) = x["occurrence"].as_str() {
        if !matches!(cmd, "select" | "exclude") {
            return Err(invalid("Use occurrence with select or exclude."));
        }
        let r = token
            .parse::<OccurrenceRef>()
            .map_err(|e| invalid(&e.to_string()))?;
        if r.recording != *run {
            return Err(stale());
        }
        Some(r.hit)
    } else {
        None
    };
    if x.get("line").is_some() && cmd != "line" {
        return Err(invalid("Use a line number with the line command."));
    }
    Ok(match cmd {
        "update" | "refresh" => Action::Update,
        "first" => Action::First,
        "last" => Action::Last,
        "previous" | "next" | "page_up" | "page_down" => Action::Move {
            backwards: matches!(cmd, "previous" | "page_up"),
            page: cmd.starts_with("page_"),
        },
        "select" => Action::Select(hit.ok_or_else(|| invalid("Select a returned occurrence."))?),
        "line" => Action::Line(
            x["line"]
                .as_u64()
                .ok_or_else(|| invalid("Provide a line or row number."))?,
        ),
        "exclude" => Action::Exclude(hit),
        "undo" => Action::Undo,
        "clear" if x.get("query").is_none() => Action::Clear,
        "clear" => {
            return Err(invalid(
                "Clear resets the query and all exclusions. Omit query.",
            ))
        }
        _ => return Err(invalid("Unknown search command.")),
    })
}

impl Run {
    fn search(
        &self,
        masker: std::sync::Arc<crate::vault::mask::SecretMasker>,
        settings: &Settings,
        position: Position,
        examples: Vec<Example>,
    ) -> ActionResult<Search> {
        Search::start(
            source::SearchSource(self.archive.clone(), masker),
            settings.scope(self)?,
            Query {
                text: settings.query.clone(),
                height: settings.height,
                generation: 1,
                position,
                examples,
            },
        )
        .map_err(|_| failure("recording_unavailable", "Cannot start the search worker."))
    }
}

impl Host {
    fn start_search(
        &mut self,
        run: Run,
        settings: Settings,
        position: Position,
        examples: Vec<Example>,
    ) -> ActionResult<Reply> {
        let search = run.search(self.masker.clone(), &settings, position, examples)?;
        let id = format!("S{}", self.searches.ids.issue());
        let response = settings.response(&id, &run, 1);
        self.searches.entries.insert(
            id,
            Investigation {
                search,
                vault_revision: self.vault_revision,
                run,
                settings,
                generation: 1,
            },
        );
        Ok(response)
    }

    pub(super) fn search_action(&mut self, name: &str, x: &Value) -> ActionResult<Reply> {
        if matches!(name, "recording.search.open" | "recording.search.restore") {
            if self.searches.entries.len() >= 8 {
                return Err(failure(
                    "search_limit",
                    "Close a search before opening another. Each caller can keep eight open.",
                ));
            }
            if name == "recording.search.restore" {
                let bookmark = serde_json::from_value::<SearchBookmark>(x["bookmark"].clone())
                    .map_err(|_| invalid("Provide the bookmark from recording.search.save."))?;
                return self.restore_search(bookmark);
            }
            let run = Runner::new(&self.config, Some(&self.masker))
                .recording_archive(x["target"].as_str().unwrap_or(""))?
                .run(x["run"].as_u64())?;
            let mut settings = Settings {
                height: 20,
                ..Default::default()
            };
            settings.update(x);
            return self.start_search(run, settings, Position::Nearest, vec![]);
        }
        let id = x["id"].as_str().unwrap_or("");
        if name == "recording.search.save" {
            return self
                .save_search(id)
                .map(|v| Reply::ok(json!({"bookmark":v})));
        }
        if name == "recording.search.close" {
            self.searches.entries.remove(id).ok_or_else(closed)?;
            return Ok(Reply::ok(json!({"id":id,"state":"closed"})));
        }
        let live = self.searches.entries.get_mut(id).ok_or_else(closed)?;
        permitted(&self.config, &live.run.reference.process)?;
        live.vault_revision.check(&self.config)?;
        let mut next = live.settings.clone();
        next.update(x);
        let action = selection(x, &live.run.reference)?;
        let run = if x["command"] == "refresh" {
            let run = Archive::open(&self.config, live.run.reference.process.clone())?
                .run(Some(live.run.reference.run))?;
            if run.reference != live.run.reference || !live.run.archive.same_file(&run.archive) {
                return Err(stale());
            }
            run
        } else {
            live.run.clone()
        };
        let scope = next.scope(&run)?;
        if ["region", "at_ms", "start_ms", "end_ms"]
            .iter()
            .any(|k| x.get(*k).is_some())
            || x["command"] == "refresh"
        {
            live.search.source(scope).map_err(|_| closed())?;
        }
        live.generation += 1;
        live.search
            .edit(next.query.clone(), action, next.height, live.generation)
            .map_err(|_| closed())?;
        live.settings = next;
        live.run = run;
        Ok(live.settings.response(id, &live.run, live.generation))
    }
}

impl Searches {
    pub(super) fn close(&mut self) {
        self.entries.clear();
    }
}

#[cfg(test)]
mod tests;
