//! History loads run off the input thread. Only a selected source can seed a
//! new session. Never send its continuation to the currently attached broker.
use super::{
    agent_pane::AgentPane,
    agent_tasks::PendingTask,
    commands::TranscriptEntry,
    resume_picker::ResumePicker,
    session_mgr::{self, FolderSession},
    wakeup::WakeSender,
};
use crate::acp::probe::CancelPipe;
use crate::history::{self, Catalog};
use std::{
    path::{Path, PathBuf},
    sync::{mpsc, Arc},
    thread,
};

pub(crate) enum ResultPage {
    Picker(Vec<FolderSession>, Vec<String>, Option<String>),
    Start(String, String),
}

pub(super) fn prepare(
    store: &Path,
    cwd: &Path,
    id: &str,
    cancel: &Arc<CancelPipe>,
) -> Result<(String, String), String> {
    let mut cat = Catalog::open(store, cwd, cancel)?;
    cat.scan(store, None, Some(id));
    let source = cat.sessions.first().ok_or_else(|| {
        cat.warnings
            .first()
            .cloned()
            .unwrap_or_else(|| "No session found with that ID in this project.".into())
    })?;
    let turns = cat.recent(source, 8)?;
    if cancel.is_cancelled() {
        return Err("History request cancelled.".into());
    }
    Ok((
        source.harness.clone(),
        history::continuation(source, &turns),
    ))
}

fn rows(
    store: &Path,
    cwd: &Path,
    query: Option<&str>,
    cancel: &Arc<CancelPipe>,
) -> Result<ResultPage, String> {
    let query = query.map(str::trim);
    if query.is_some_and(|q| q.chars().count() > 1024) {
        return Err("Use at most 1,024 characters for a history search.".into());
    }
    let mut cat = Catalog::open(store, cwd, cancel)?;
    let source = query.is_none().then_some("conversation");
    cat.scan_source(store, None, None, source);
    let mut rows = if query.is_none() {
        session_mgr::list_folder_sessions(store, cwd)
    } else {
        Vec::new()
    };
    let mut skipped = 0;
    for s in &cat.sessions {
        if cancel.is_cancelled() {
            return Err("History search cancelled.".into());
        }
        if query.is_none()
            && s.id.starts_with("backmux:")
            && rows
                .iter()
                .any(|r| s.id.split(':').nth(1) == Some(&r.broker_id))
        {
            continue;
        }
        let mut title = s.title.clone();
        if let Some(q) = query.filter(|q| !q.is_empty()) {
            let hit = match cat.first_match(store, s, q) {
                Ok(hit) => hit,
                Err(reason) => {
                    skipped += 1;
                    if skipped == 1 {
                        cat.warnings.push(format!("{}: {reason}", s.id));
                    }
                    None
                }
            };
            if let Some(text) = hit {
                title = text
            } else {
                continue;
            }
        }
        rows.push(FolderSession {
            broker_id: s.id.clone(),
            harness: s.harness.clone(),
            record_name: Some(s.title.clone()),
            explicit_name: None,
            host: None,
            cwd: s.cwd.to_string_lossy().into_owned(),
            running: false,
            first_prompt: Some(title),
            last_ts_ms: s.updated_ms,
        });
    }
    if cancel.is_cancelled() {
        return Err("History search cancelled.".into());
    }
    if skipped > 1 {
        cat.warnings
            .push(format!("Could not search {skipped} sessions."))
    }
    rows.sort_by_key(|s| std::cmp::Reverse(s.last_ts_ms));
    Ok(ResultPage::Picker(
        rows,
        cat.warnings,
        query.map(str::to_owned),
    ))
}

impl PendingTask {
    fn history(
        store: PathBuf,
        cwd: PathBuf,
        query: Option<String>,
        source: Option<String>,
        agent: Option<String>,
        wake: Option<WakeSender>,
    ) -> Result<Self, String> {
        let (tx, rx) = mpsc::channel();
        let cancel =
            CancelPipe::new().map_err(|e| format!("Cannot start the history search. {e}"))?;
        let flag = cancel.clone();
        thread::spawn(move || {
            let result = match source {
                Some(id) => prepare(&store, &cwd, &id, &flag)
                    .map(|(h, p)| ResultPage::Start(agent.unwrap_or(h), p)),
                None => rows(&store, &cwd, query.as_deref(), &flag),
            };
            let _ = tx.send(result);
            if let Some(w) = wake {
                w.wake()
            }
        });
        Ok(Self::History { rx, cancel })
    }
}

impl AgentPane {
    pub(super) fn read_history(&mut self, session: String, query: String) -> Vec<TranscriptEntry> {
        let (action, args) = if query.is_empty() {
            ("history.context", serde_json::json!({"session":session}))
        } else {
            (
                "history.search",
                serde_json::json!({"session":session,"query":query}),
            )
        };
        match self.run_application(vec!["bmux".into(), action.into(), args.to_string()]) {
            Ok(()) => Vec::new(),
            Err(e) => vec![TranscriptEntry::Notice(e)],
        }
    }

    pub(super) fn history_task(
        &mut self,
        query: Option<String>,
        source: Option<String>,
        agent: Option<String>,
    ) -> Vec<TranscriptEntry> {
        let Some(store) = self.store.clone() else {
            return vec![TranscriptEntry::Notice(
                "Cannot find the Backmux store.".into(),
            )];
        };
        if self.pending.is_some() || self.turn_running() {
            return vec![TranscriptEntry::Notice(
                "Finish or cancel the current task before opening history.".into(),
            )];
        }
        let task = PendingTask::history(
            store,
            self.cwd.clone(),
            query,
            source,
            agent,
            self.wake.clone(),
        );
        match task {
            Ok(task) => self.pending = Some(task),
            Err(error) => return vec![TranscriptEntry::Notice(error)],
        }
        Vec::new()
    }
    pub(super) fn history_ready(
        &mut self,
        page: Result<ResultPage, String>,
    ) -> Vec<TranscriptEntry> {
        match page {
            Err(e) => vec![TranscriptEntry::Notice(e)],
            Ok(ResultPage::Picker(rows, warnings, query)) => {
                let mut out = warnings
                    .into_iter()
                    .take(4)
                    .map(TranscriptEntry::Notice)
                    .collect::<Vec<_>>();
                if rows.is_empty() {
                    out.push(TranscriptEntry::Notice(
                        "No matching sessions in this project.".into(),
                    ))
                } else {
                    self.resume_picker = Some(
                        ResumePicker::new(rows)
                            .with_history(query)
                            .with_wake(self.wake.clone()),
                    )
                }
                out
            }
            Ok(ResultPage::Start(agent, prompt)) => {
                if self.turn_running() {
                    return vec![TranscriptEntry::Notice(
                        "Finish the running turn before continuing another session.".into(),
                    )];
                }
                self.session_name = None;
                self.source_prompt = Some(prompt);
                self.start_or_ask_access(&agent)
            }
        }
    }
}
