use super::{closed, failure, invalid, permitted, source::authorize, ActionResult, Searches};
use crate::api::{Config, Host, OccurrenceRef, Reply, RunRef};
use serde_json::{json, Value};
use std::{
    sync::Arc,
    task::Waker,
    time::{Duration, Instant},
};
use th::search::{EditIssue, Page, Watch};

pub(crate) struct Read {
    id: String,
    watch: Watch,
    generation: u64,
    reference: RunRef,
    config: Config,
    vault_revision: crate::api::masking::VaultRevision,
    cursor: u64,
    wait: Duration,
    complete: bool,
    response: Reply,
    query: String,
}

impl Searches {
    pub(crate) fn prepare(&self, host: &Host, x: &Value) -> ActionResult<Read> {
        let id = x["id"].as_str().unwrap_or("");
        let live = self.entries.get(id).ok_or_else(closed)?;
        permitted(&host.config, &live.run.reference.process)?;
        live.vault_revision.check(&host.config)?;
        let cursor = x["cursor"]
            .as_str()
            .unwrap_or("0")
            .parse()
            .map_err(|_| invalid("Invalid page cursor."))?;
        Ok(Read {
            id: id.into(),
            watch: live.search.watch(),
            generation: live.generation,
            reference: live.run.reference.clone(),
            config: host.config.clone(),
            vault_revision: live.vault_revision,
            cursor,
            wait: Duration::from_millis(x["wait_ms"].as_u64().unwrap_or(0)),
            complete: x["until"] == "complete",
            response: live.settings.response(id, &live.run, live.generation),
            query: host.masker.mask_str(&live.settings.query),
        })
    }
}

impl Read {
    pub(in crate::api) fn listen(&self, listener: &Arc<Waker>) {
        self.watch.listen(listener);
        // A page or closure may have preceded registration.
        listener.wake_by_ref();
    }

    pub(in crate::api) fn next(&mut self) -> Option<Reply> {
        let page = self.watch.wait(self.cursor, Duration::ZERO);
        let (seq, page) = match page {
            Err(th::Error::InvalidArg) => {
                return Some(invalid("The cursor exceeds the latest page number."))
            }
            Err(_) => return Some(closed()),
            Ok(Some(newer)) => newer,
            Ok(None) => {
                let (seq, page) = self.watch.latest()?;
                if seq == self.cursor && !page.info.done {
                    return None;
                }
                (seq, page)
            }
        };
        self.cursor = seq;
        self.matching_page(seq, &page)
    }

    fn matching_page(&self, seq: u64, page: &Page) -> Option<Reply> {
        if page.info.generation > self.generation {
            return Some(self.changed());
        }
        (page.info.generation == self.generation && (!self.complete || page.info.done))
            .then(|| self.output(seq, page))
    }

    pub(in crate::api) fn timeout(&self) -> Duration {
        self.wait
    }

    pub(in crate::api) fn snapshot(mut self) -> Reply {
        self.wait = Duration::ZERO;
        self.wait()
    }

    pub(crate) fn wait(self) -> Reply {
        if let Some((seq, page)) = self.watch.latest() {
            if seq == self.cursor && page.info.generation == self.generation && page.info.done {
                return self.output(seq, &page);
            }
        }
        let deadline = Instant::now() + self.wait;
        let mut after = self.cursor;
        loop {
            match self
                .watch
                .wait(after, deadline.saturating_duration_since(Instant::now()))
            {
                Err(th::Error::InvalidArg) => {
                    return invalid("The cursor exceeds the latest page number.")
                }
                Err(_) => return closed(),
                Ok(Some((seq, page))) => {
                    if let Some(reply) = self.matching_page(seq, &page) {
                        return reply;
                    }
                    after = seq;
                }
                Ok(None) => break,
            }
            if Instant::now() >= deadline {
                break;
            }
        }
        if let Some((seq, page)) = self.watch.latest() {
            if page.info.generation > self.generation {
                return self.changed();
            }
            if page.info.generation == self.generation {
                return self.output(seq, &page);
            }
        }
        self.response
    }

    fn changed(&self) -> Reply {
        let mut r = failure(
            "search_changed",
            "The query changed during this read. Read the current page.",
        );
        r.body["next"] = json!({"action":"recording.search.read","arguments":{"id":self.id}});
        r
    }

    fn output(&self, seq: u64, page: &Page) -> Reply {
        if let Err(reply) =
            authorize(&self.config).and_then(|_| self.vault_revision.check(&self.config))
        {
            return reply;
        }
        let info = page.info;
        let mut reply = self.response.clone();
        let data = &mut reply.body["data"];
        let [top, left, bottom, right] = info.bounds;
        let missing = top == u16::MAX;
        let state = if info.failed {
            "incomplete"
        } else if !info.done {
            "searching"
        } else if missing {
            "no_region"
        } else if info.count == 0 {
            "no_matches"
        } else {
            "ready"
        };
        data["state"] = json!(state);
        data["done"] = json!(info.done);
        data["failed"] = json!(info.failed);
        data["query"] = json!(self.query);
        data["matches"] = json!(info.count);
        data["exclusions"] = json!(info.examples);
        let occurrence = |hit| OccurrenceRef {
            recording: self.reference.clone(),
            hit,
        };
        data["examples"] = json!(page
            .examples
            .iter()
            .map(|e| occurrence(e.hit))
            .collect::<Vec<_>>());
        if let Some(issue) = page.issue {
            let (code, message) = match issue {
                EditIssue::Missing => ("not_visible", "Select a result from the current search."),
                EditIssue::NoTerms => (
                    "no_terms",
                    "Choose a row with at least one word of two or more ASCII letters or digits.",
                ),
                EditIssue::ExampleLimit => (
                    "example_limit",
                    "Undo an exclusion before adding another. A search accepts eight examples.",
                ),
                EditIssue::NoExamples => ("no_examples", "This search has no exclusions to undo."),
            };
            data["edit_error"] = json!({"code":code,"message":message});
        }
        data["selected"] = if page.rows.is_empty() {
            Value::Null
        } else {
            json!(info.selected)
        };
        data["cache"] =
            json!({"retained":page.retained,"prefix_chars":page.prefix_chars,"scans":page.scans});
        if !missing && bottom != u16::MAX {
            data["bounds"] = json!({"top":top,"left":left,"bottom":bottom,"right":right});
        }
        let mut rows = vec![];
        for (hit, line) in &page.rows {
            let text = line.to_string_lossy();
            let end = text.floor_char_boundary(16384.min(text.len()));
            rows.push(json!({
                "occurrence":occurrence(*hit),"line":hit.line.to_string(),
                "kind":if hit.logical{"logical"}else{"screen"},
                "at_ns":hit.at.to_string(),"elapsed_ms":hit.at.saturating_sub(self.reference.start_ns)/1_000_000,
                "text":&text[..end],"truncated":end!=text.len()
            }));
        }
        data["rows"] = Value::Array(rows);
        reply.body["cursor"] = json!(seq.to_string());
        if info.done {
            reply.body.as_object_mut().unwrap().remove("next");
        } else {
            reply.body["next"]["arguments"]["cursor"] = json!(seq.to_string());
        }
        if info.failed {
            reply.body["status"] = json!("error");
            reply.body["error"] = json!({"code":"recording_incomplete","phase":"recording","message":"The recording could not be read completely. Results may be partial."});
        }
        reply
    }
}
