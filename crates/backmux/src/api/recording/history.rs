//! Run the recording player's search for each run of a project terminal.
//! Stable offsets require completed pages. Provisional counts can still
//! reach background callers as the worker discovers older occurrences.
use super::{closed, failure, ActionResult, Archive, OccurrenceRef, Runner, Settings};
use crate::{
    util::cancel::CancelPipe,
    api::{history::search_timeout, ProcessRef},
};
use serde_json::json;
use std::{
    collections::HashMap,
    io,
    os::fd::{AsFd, AsRawFd},
    time::Instant,
};
use th::search::{Action, Position, Search, Source};

const PAGE: usize = 128;

impl Runner<'_> {
    pub(in crate::api) fn search_recording(
        &self,
        id: &str,
        query: &str,
        cancel: &CancelPipe,
        deadline: Option<Instant>,
        mut visit: impl FnMut(OccurrenceRef, Option<u64>, &str) -> bool,
    ) -> ActionResult<()> {
        let process = ProcessRef::try_from(id.to_owned())
            .map_err(|_| super::invalid("Invalid terminal recording ID."))?;
        let mut index = Archive::open(self.config, process)?.index()?;
        let masker = self
            .stream_masker
            .ok_or_else(|| failure("mask_unavailable", "Cannot mask the recording for search."))?;
        // Only label a hit with a history.read offset when the exact text is
        // still present in that run's final Pinot screen/logical lines. Earlier
        // overwrites remain addressable by their occurrence token.
        let mut offsets: HashMap<(u64, u64), (u64, String)> = HashMap::new();
        let mut global_offset = 0u64;
        for number in 1..=index.count {
            if cancel.is_cancelled() {
                return Err(failure("cancelled", "History search cancelled."));
            }
            if deadline.is_some_and(|t| Instant::now() >= t) {
                return Err(search_timeout());
            }
            let Ok(run) = index.run(Some(number)) else {
                continue;
            };
            let Ok(Some((origin, pa))) = run.archive.pinot(run.reference.start_ns) else {
                continue;
            };
            if origin != run.reference.start_ns {
                continue;
            }
            match crate::history::visit_pinot_archive_lines(
                &pa,
                cancel.flag(),
                deadline,
                |hit_line, line| {
                    if !line.is_empty() {
                        offsets.insert(
                            (number, hit_line),
                            (global_offset, masker.mask_owned(line.to_owned())),
                        );
                    }
                    global_offset += 1;
                    true
                },
            ) {
                Ok(()) => {}
                Err("timeout") => return Err(search_timeout()),
                Err(_) if cancel.is_cancelled() => {
                    return Err(failure("cancelled", "History search cancelled."));
                }
                Err(_) => {
                    return Err(failure(
                        "recording_incomplete",
                        "Cannot read the recording's final screens.",
                    ));
                }
            }
        }
        let settings = Settings {
            query: query.into(),
            height: PAGE,
            ..Default::default()
        };
        let mut result = Ok(());
        for number in (1..=index.count).rev() {
            if cancel.is_cancelled() {
                return Err(failure("cancelled", "History search cancelled."));
            }
            let run = match index.run(Some(number)) {
                Ok(run) => run,
                Err(error) => {
                    result = Err(error);
                    continue;
                }
            };
            let mut worker = run.search(masker.clone(), &settings, Position::Last, vec![])?;
            let mut generation = 1;
            let mut selected_from_end = 0;
            let mut seen = 0;
            let mut progress = None;
            loop {
                wait_for_page(&worker, cancel, deadline)?;
                let page = worker.page();
                let info = page.info;
                if info.generation != generation {
                    continue;
                }
                if info.failed {
                    result = Err(failure(
                        "recording_incomplete",
                        &format!(
                            "Could not search recording run {number}. Results may be incomplete."
                        ),
                    ));
                    break;
                }
                if !info.done {
                    if let Some(op) = self.operation {
                        if progress != Some(info.count) {
                            op.update(json!({"phase":"recording.search","recording":run.reference,"matches":info.count}));
                            progress = Some(info.count);
                        }
                    }
                    continue;
                }
                // The player centers a page on its selection. Pages overlap
                // near either edge, so consume each result by its rank.
                let end = selected_from_end + info.selected + 1;
                for (hit, text) in page.rows.iter().take(end.saturating_sub(seen)).rev() {
                    let occurrence = OccurrenceRef {
                        recording: run.reference.clone(),
                        hit: *hit,
                    };
                    let text = text.to_string_lossy();
                    let message = offsets.get(&(number, hit.line))
                        .filter(|(_, value)| *value == text)
                        .map(|(offset, _)| *offset);
                    let next = visit(occurrence, message, &text);
                    if cancel.is_cancelled() {
                        return Err(failure("cancelled", "History search cancelled."));
                    }
                    if !next {
                        return result;
                    }
                    seen += 1;
                }
                if seen >= info.count {
                    break;
                }
                generation += 1;
                let action = if selected_from_end + PAGE >= info.count {
                    selected_from_end = info.count - 1;
                    Action::First
                } else {
                    selected_from_end += PAGE;
                    Action::Move {
                        backwards: true,
                        page: true,
                    }
                };
                worker
                    .edit(query.into(), action, PAGE, generation)
                    .map_err(|_| closed())?;
            }
        }
        result
    }
}

fn wait_for_page(
    worker: &Search,
    cancel: &CancelPipe,
    deadline: Option<Instant>,
) -> ActionResult<()> {
    let watch = |fd| libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    };
    let mut fds = [watch(worker.as_fd().as_raw_fd()), watch(cancel.read_fd())];
    loop {
        if cancel.is_cancelled() {
            return Err(failure("cancelled", "History search cancelled."));
        }
        let timeout = if let Some(deadline) = deadline {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(search_timeout());
            }
            left.as_nanos().div_ceil(1_000_000).min(i32::MAX as u128) as i32
        } else {
            -1
        };
        // SAFETY: both descriptors are borrowed for the whole call.
        let ready = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as _, timeout) };
        if ready < 0 && io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
            continue;
        }
        if cancel.is_cancelled() {
            return Err(failure("cancelled", "History search cancelled."));
        }
        if ready == 0 {
            return Err(search_timeout());
        }
        if ready < 0 || fds[0].revents & libc::POLLIN == 0 {
            return Err(closed());
        }
        return Ok(());
    }
}
