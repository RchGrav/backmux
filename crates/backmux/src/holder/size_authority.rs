//! FluiTTY 1.0 RC2 §6: Pure-core deterministic session-broker `SizeAuthority` (`V07`).

pub use super::size_types::*;
use std::collections::{HashMap, HashSet};
use th::pinot::valid_terminal_size;

pub struct SizeAuthority {
    state: SizeState,
    is_pty: bool,
    live_views: HashSet<String>,
    last_req_by_view: HashMap<String, u64>,
    ever_controlled: HashSet<String>,
    last_fit_controller: Option<String>,
    next_ticket_id: u64,
    pending: Option<PendingResizeTicket>,
}

/// Keep JSON `generation` within IEEE-754 `Number.MAX_SAFE_INTEGER` (`2^53 - 1`)
/// so browser `JSON.parse` / `JSON.stringify` round-trips exact `u64` values.
const JS_MAX_SAFE_U64: u64 = (1u64 << 53) - 1;

impl SizeAuthority {
    pub fn new(generation: u64, init_cols: u16, init_rows: u16, is_pty: bool) -> Self {
        let safe_gen = (generation & JS_MAX_SAFE_U64).max(1);
        Self {
            state: SizeState {
                generation: safe_gen,
                policy: SizePolicy::Fit { controller: None },
                control_epoch: 0,
                size_revision: 0,
                committed_cols: init_cols.max(1),
                committed_rows: init_rows.max(1),
                pixel_width: None,
                pixel_height: None,
                source_seq: 0,
            },
            is_pty,
            live_views: HashSet::new(),
            last_req_by_view: HashMap::new(),
            ever_controlled: HashSet::new(),
            last_fit_controller: None,
            next_ticket_id: 1,
            pending: None,
        }
    }

    pub fn state(&self) -> &SizeState {
        &self.state
    }

    pub fn is_live_view(&self, view_id: &str) -> bool {
        self.live_views.contains(view_id)
    }

    /// Allocate a unique view handle; never allows impersonating an existing live view.
    pub fn bind_unique_view(&mut self, current_id: &str, requested_id: &str, fallback_seq: u64) -> String {
        let trimmed = requested_id.trim();
        if trimmed.is_empty() || trimmed == CONSOLE_VIEW_ID || trimmed == current_id {
            return current_id.to_owned();
        }
        let chosen = if self.live_views.contains(trimmed) {
            format!("{trimmed}#{fallback_seq}")
        } else {
            trimmed.to_owned()
        };
        self.live_views.remove(current_id);
        if let Some(r) = self.last_req_by_view.remove(current_id) {
            self.last_req_by_view.insert(chosen.clone(), r);
        }
        if self.ever_controlled.remove(current_id) {
            self.ever_controlled.insert(chosen.clone());
        }
        if self.last_fit_controller.as_deref() == Some(current_id) {
            self.last_fit_controller = Some(chosen.clone());
        }
        if let SizePolicy::Fit { controller: Some(c) } = &mut self.state.policy {
            if c == current_id {
                *c = chosen.clone();
            }
        }
        if let Some(p) = &mut self.pending {
            if p.view_id == current_id {
                p.view_id = chosen.clone();
            }
        }
        self.live_views.insert(chosen.clone());
        chosen
    }

    /// Register a newly attached live view.
    /// Opening an additional viewer NEVER silently steals sizing (`control_epoch > 0`, §6.1).
    /// Native `console` socket handoffs (`attach` <-> `mux`) resume `console` Fit authority ONLY
    /// when `policy == Fit { controller: None }` and `console` itself was the last Fit controller.
    pub fn register_view(&mut self, view_id: &str, auto_claim_initial: bool) -> (SizeState, bool) {
        self.live_views.insert(view_id.to_owned());
        let mut changed = false;
        let console_self_handoff = view_id == CONSOLE_VIEW_ID
            && matches!(self.state.policy, SizePolicy::Fit { controller: None })
            && self.last_fit_controller.as_deref() == Some(CONSOLE_VIEW_ID);
        if auto_claim_initial && (self.state.control_epoch == 0 || console_self_handoff) {
            self.state.control_epoch += 1;
            self.state.policy = SizePolicy::Fit {
                controller: Some(view_id.to_owned()),
            };
            self.ever_controlled.insert(view_id.to_owned());
            self.last_fit_controller = Some(view_id.to_owned());
            changed = true;
        }
        (self.state.clone(), changed)
    }

    /// Unregister a disconnected view, keeping last committed size until explicit election (§6.1).
    pub fn unregister_view(&mut self, view_id: &str) -> Option<SizeState> {
        self.live_views.remove(view_id);
        self.last_req_by_view.remove(view_id);
        if let SizePolicy::Fit { controller: Some(c) } = &self.state.policy {
            if c == view_id {
                self.state.policy = SizePolicy::Fit { controller: None };
                return Some(self.state.clone());
            }
        }
        None
    }

    fn make_result(
        &self,
        view_id: &str,
        request_id: u64,
        status: SizeResultStatus,
        diagnostic: Option<String>,
    ) -> SizeResult {
        SizeResult {
            view_id: view_id.to_owned(),
            request_id,
            status,
            control_epoch: self.state.control_epoch,
            effective_cols: self.state.committed_cols,
            effective_rows: self.state.committed_rows,
            size_revision: self.state.size_revision,
            is_pty: self.is_pty,
            diagnostic,
        }
    }

    fn enqueue_ticket(
        &mut self,
        view_id: String,
        request_id: u64,
        (cols, rows): (u16, u16),
        (pixel_width, pixel_height): (Option<u32>, Option<u32>),
        by_agent: bool,
    ) -> (Option<SizeResult>, PendingResizeTicket) {
        let superseded = self.pending.take().map(|old| {
            self.make_result(
                &old.view_id,
                old.request_id,
                SizeResultStatus::Superseded,
                Some("superseded before broker commit".into()),
            )
        });
        let ticket_id = self.next_ticket_id;
        self.next_ticket_id += 1;
        let ticket = PendingResizeTicket {
            ticket_id,
            view_id,
            request_id,
            control_epoch: self.state.control_epoch,
            cols,
            rows,
            pixel_width,
            pixel_height,
            by_agent,
        };
        self.pending = Some(ticket.clone());
        (superseded, ticket)
    }

    pub fn set_resolution(&mut self, caller_view: &str, cmd: SetResolution) -> AuthorityStep {
        self.set_resolution_for_client(caller_view, None, cmd)
    }

    pub fn set_resolution_for_client(
        &mut self,
        caller_view: &str,
        requested_alias: Option<&str>,
        mut cmd: SetResolution,
    ) -> AuthorityStep {
        if let SetResolutionTarget::Fit { ref mut view_id } = cmd.target {
            if view_id.is_empty()
                || view_id == caller_view
                || requested_alias.is_some_and(|alias| alias == view_id)
            {
                *view_id = caller_view.to_owned();
            }
        }
        if cmd
            .session_generation
            .is_some_and(|g| g != 0 && g != self.state.generation)
        {
            return AuthorityStep {
                immediate_result: Some(self.make_result(
                    caller_view,
                    cmd.request_id,
                    SizeResultStatus::Stale,
                    Some("session generation mismatch".into()),
                )),
                ..Default::default()
            };
        }
        match cmd.target {
            SetResolutionTarget::Fit { view_id } => {
                let target_view = if view_id.is_empty() { caller_view } else { view_id.as_str() };
                if target_view.is_empty() || !self.live_views.contains(target_view) {
                    return AuthorityStep {
                        immediate_result: Some(self.make_result(
                            caller_view,
                            cmd.request_id,
                            SizeResultStatus::Failed,
                            Some(format!("view '{target_view}' is not attached")),
                        )),
                        ..Default::default()
                    };
                }
                self.state.control_epoch += 1;
                self.state.policy = SizePolicy::Fit {
                    controller: Some(target_view.to_owned()),
                };
                self.ever_controlled.insert(target_view.to_owned());
                self.last_fit_controller = Some(target_view.to_owned());
                self.last_req_by_view.remove(target_view);
                AuthorityStep {
                    immediate_result: Some(self.make_result(
                        caller_view,
                        cmd.request_id,
                        SizeResultStatus::Applied,
                        Some("assigned Fit authority".into()),
                    )),
                    broadcast_state: Some(self.state.clone()),
                    ..Default::default()
                }
            }
            SetResolutionTarget::Fixed {
                cols,
                rows,
                pixel_width,
                pixel_height,
            } => {
                if !valid_terminal_size(rows, cols) {
                    return AuthorityStep {
                        immediate_result: Some(self.make_result(
                            caller_view,
                            cmd.request_id,
                            SizeResultStatus::Failed,
                            Some("invalid fixed terminal dimensions".into()),
                        )),
                        ..Default::default()
                    };
                }
                self.state.control_epoch += 1;
                self.state.policy = SizePolicy::Fixed { cols, rows };
                self.last_fit_controller = None;
                if cols == self.state.committed_cols && rows == self.state.committed_rows {
                    self.state.pixel_width = pixel_width;
                    self.state.pixel_height = pixel_height;
                    return AuthorityStep {
                        immediate_result: Some(self.make_result(
                            caller_view,
                            cmd.request_id,
                            SizeResultStatus::Unchanged,
                            Some("fixed resolution matches committed grid".into()),
                        )),
                        broadcast_state: Some(self.state.clone()),
                        ..Default::default()
                    };
                }
                let (superseded, ticket) = self.enqueue_ticket(
                    caller_view.to_owned(),
                    cmd.request_id,
                    (cols, rows),
                    (pixel_width, pixel_height),
                    true,
                );
                AuthorityStep {
                    superseded,
                    broadcast_state: Some(self.state.clone()),
                    pending_ticket: Some(ticket),
                    immediate_result: None,
                }
            }
        }
    }

    pub fn propose_size(&mut self, caller_view: &str, prop: ProposeSize) -> AuthorityStep {
        let view_id = if prop.view_id.is_empty() {
            caller_view
        } else {
            prop.view_id.as_str()
        };
        if prop
            .session_generation
            .is_some_and(|g| g != 0 && g != self.state.generation)
        {
            return AuthorityStep {
                immediate_result: Some(self.make_result(
                    view_id,
                    prop.request_id,
                    SizeResultStatus::Stale,
                    Some("session generation mismatch".into()),
                )),
                ..Default::default()
            };
        }
        if !self.state.is_controller(view_id) {
            let is_stale_epoch = (prop.epoch > 0
                && prop.epoch < self.state.control_epoch
                && self.ever_controlled.contains(view_id))
                || prop.epoch > self.state.control_epoch;
            let (status, why) = if is_stale_epoch {
                (SizeResultStatus::Stale, "stale control epoch")
            } else if self.state.is_fixed() {
                (SizeResultStatus::Observer, "session resolution is fixed")
            } else {
                (SizeResultStatus::Observer, "view is not the active Fit controller")
            };
            return AuthorityStep {
                immediate_result: Some(self.make_result(
                    view_id,
                    prop.request_id,
                    status,
                    Some(why.into()),
                )),
                ..Default::default()
            };
        }
        if prop.epoch != self.state.control_epoch {
            return AuthorityStep {
                immediate_result: Some(self.make_result(
                    view_id,
                    prop.request_id,
                    SizeResultStatus::Stale,
                    Some(format!(
                        "proposal epoch {} does not match active epoch {}",
                        prop.epoch, self.state.control_epoch
                    )),
                )),
                ..Default::default()
            };
        }
        if let Some(&last_req) = self.last_req_by_view.get(view_id) {
            if prop.request_id <= last_req {
                return AuthorityStep {
                    immediate_result: Some(self.make_result(
                        view_id,
                        prop.request_id,
                        SizeResultStatus::Superseded,
                        Some("request_id superseded by newer proposal".into()),
                    )),
                    ..Default::default()
                };
            }
        }
        self.last_req_by_view.insert(view_id.to_owned(), prop.request_id);

        if !valid_terminal_size(prop.rows, prop.cols) {
            return AuthorityStep {
                immediate_result: Some(self.make_result(
                    view_id,
                    prop.request_id,
                    SizeResultStatus::Failed,
                    Some("invalid terminal dimensions".into()),
                )),
                ..Default::default()
            };
        }
        if prop.cols == self.state.committed_cols && prop.rows == self.state.committed_rows {
            self.state.pixel_width = prop.pixel_width;
            self.state.pixel_height = prop.pixel_height;
            let superseded = self.pending.take().map(|old| {
                self.make_result(
                    &old.view_id,
                    old.request_id,
                    SizeResultStatus::Superseded,
                    Some("superseded by proposal matching committed size".into()),
                )
            });
            return AuthorityStep {
                superseded,
                immediate_result: Some(self.make_result(
                    view_id,
                    prop.request_id,
                    SizeResultStatus::Unchanged,
                    None,
                )),
                ..Default::default()
            };
        }

        let (superseded, ticket) = self.enqueue_ticket(
            view_id.to_owned(),
            prop.request_id,
            (prop.cols, prop.rows),
            (prop.pixel_width, prop.pixel_height),
            false,
        );
        AuthorityStep {
            superseded,
            pending_ticket: Some(ticket),
            ..Default::default()
        }
    }

    pub fn complete_ticket(
        &mut self,
        ticket_id: u64,
        ok: bool,
        actual_cols: u16,
        actual_rows: u16,
        source_seq: u64,
        error_msg: Option<String>,
    ) -> Option<TicketCompletion> {
        if self.pending.as_ref()?.ticket_id != ticket_id {
            return None;
        }
        let pending = self.pending.take().unwrap();
        self.state.source_seq = source_seq;
        if ok {
            let cols = actual_cols.max(1);
            let rows = actual_rows.max(1);
            self.state.committed_cols = cols;
            self.state.committed_rows = rows;
            self.state.pixel_width = pending.pixel_width;
            self.state.pixel_height = pending.pixel_height;
            self.state.size_revision += 1;
            if matches!(self.state.policy, SizePolicy::Fixed { .. }) {
                self.state.policy = SizePolicy::Fixed { cols, rows };
            }
            let diag = (!self.is_pty).then(|| "pipe session: updated emulated grid".into());
            let committed = SizeCommitted {
                generation: self.state.generation,
                size_revision: self.state.size_revision,
                control_epoch: self.state.control_epoch,
                cols,
                rows,
                pixel_width: self.state.pixel_width,
                pixel_height: self.state.pixel_height,
                source_seq,
                is_pty: self.is_pty,
            };
            let result =
                self.make_result(&pending.view_id, pending.request_id, SizeResultStatus::Applied, diag);
            Some(TicketCompletion {
                result,
                state: self.state.clone(),
                committed: Some(committed),
            })
        } else {
            let mut committed = None;
            if valid_terminal_size(actual_rows, actual_cols)
                && (actual_cols != self.state.committed_cols || actual_rows != self.state.committed_rows)
            {
                self.state.committed_cols = actual_cols;
                self.state.committed_rows = actual_rows;
                self.state.size_revision += 1;
                committed = Some(SizeCommitted {
                    generation: self.state.generation,
                    size_revision: self.state.size_revision,
                    control_epoch: self.state.control_epoch,
                    cols: actual_cols,
                    rows: actual_rows,
                    pixel_width: self.state.pixel_width,
                    pixel_height: self.state.pixel_height,
                    source_seq,
                    is_pty: self.is_pty,
                });
            } else if matches!(self.state.policy, SizePolicy::Fixed { .. }) {
                self.state.policy = SizePolicy::Fixed {
                    cols: self.state.committed_cols,
                    rows: self.state.committed_rows,
                };
            }
            let result = self.make_result(
                &pending.view_id,
                pending.request_id,
                SizeResultStatus::Failed,
                Some(error_msg.unwrap_or_else(|| "OS terminal resize failed".into())),
            );
            Some(TicketCompletion {
                result,
                state: self.state.clone(),
                committed,
            })
        }
    }
}

#[cfg(test)]
#[path = "size_authority_tests.rs"]
mod tests;
