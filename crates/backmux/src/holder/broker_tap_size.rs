//! `BrokerTap` wire & C-broker bridge for `SizeAuthority` (FluiTTY RC2 §6).

use super::broker_tap::TapClient;
use super::broker_tap_queue::{TapAction, TapEvent, TapShared};
use super::size_authority::{
    AuthorityStep, ProposeSize, SetResolution, SetResolutionTarget, SizeCommitted, SizeControlCmd,
    SizeResult, SizeResultStatus, SizeState, SizeStreamMsg, CAPS_WANT_SIZE_MSG, CONSOLE_VIEW_ID,
    TAG_UP_SIZE_CTRL,
};
use th::pinot::holder::HolderCore;
use th::pinot::wire::{caps, DnEvent, WireFrame};

#[derive(Clone, Debug)]
pub(crate) struct TapClientSizeMeta {
    pub(crate) tap_seq: u64,
    pub(crate) view_id: String,
    pub(crate) requested_id: Option<String>,
    pub(crate) known_epoch: u64,
    pub(crate) legacy_req_id: u64,
    pub(crate) sent_owner: Option<bool>,
    pub(crate) auto_claimed_on_handshake: bool,
}

#[derive(Default)]
pub(crate) struct TapSizeTracker {
    next_seq: u64,
    pub(crate) meta: Vec<TapClientSizeMeta>,
}

impl TapSizeTracker {
    pub(crate) fn on_accept(&mut self) {
        self.next_seq += 1;
        let seq = self.next_seq;
        self.meta.push(TapClientSizeMeta {
            tap_seq: seq,
            view_id: format!("tap:{seq}"),
            requested_id: None,
            known_epoch: 0,
            legacy_req_id: 0,
            sent_owner: None,
            auto_claimed_on_handshake: false,
        });
    }

    pub(crate) fn retain_open(&mut self, shared: &TapShared, clients: &[TapClient]) -> Option<SizeState> {
        let mut last_state = None;
        let mut idx = 0usize;
        let mut auth = shared.size_auth.lock().unwrap_or_else(|p| p.into_inner());
        self.meta.retain(|m| {
            let keep = clients.get(idx).is_some_and(|c| !c.closed);
            idx += 1;
            if !keep {
                if let Some(st) = auth.unregister_view(&m.view_id) {
                    last_state = Some(st);
                }
            }
            keep
        });
        last_state
    }
}

pub(crate) fn decode_varint_header(src: &[u8]) -> Option<(usize, usize)> {
    if src.len() < 2 {
        return None;
    }
    let mut val = 0u64;
    let mut shift = 0u32;
    for (i, &b) in src[1..].iter().enumerate() {
        if i >= 10 {
            return None;
        }
        val |= u64::from(b & 0x7f) << shift;
        if (b & 0x80) == 0 {
            let hdr = 2 + i;
            let len = usize::try_from(val).ok()?;
            let total = hdr.checked_add(len)?;
            return (src.len() >= total).then_some((hdr, total));
        }
        shift += 7;
    }
    None
}

fn send_raw_packet(cl: &mut TapClient, pkt: &[u8]) {
    cl.tx.extend_from_slice(pkt);
}

pub(crate) fn sync_client_owner(cl: &mut TapClient, meta: &mut TapClientSizeMeta, state: &SizeState) {
    let controls = state.is_controller(&meta.view_id);
    if controls {
        meta.known_epoch = state.control_epoch;
    }
    if meta.sent_owner != Some(controls) {
        meta.sent_owner = Some(controls);
        cl.queue_frame(&WireFrame::Event(DnEvent::ResizeOwner(controls)));
    }
}

pub(crate) fn on_client_handshake(
    shared: &TapShared,
    cl: &mut TapClient,
    meta: &mut TapClientSizeMeta,
    c_caps: u8,
) -> Option<SizeState> {
    let can_ctrl = (c_caps & caps::ROLE_CONTROL) != 0;
    // If client speaks TAG_UP_SIZE_CTRL (`CAPS_WANT_SIZE_MSG`), wait for its explicit
    // `BindView { claim_fit }` or auto-claim if initial; either way register live view now.
    let (state, changed) = {
        let mut auth = shared.size_auth.lock().unwrap_or_else(|p| p.into_inner());
        auth.register_view(&meta.view_id, can_ctrl)
    };
    meta.auto_claimed_on_handshake = changed && state.is_controller(&meta.view_id);
    if (c_caps & CAPS_WANT_SIZE_MSG) != 0 {
        send_raw_packet(
            cl,
            &SizeStreamMsg::ViewBound {
                view_id: meta.view_id.clone(),
            }
            .encode_wire_packet(),
        );
        send_raw_packet(cl, &SizeStreamMsg::SizeState(state.clone()).encode_wire_packet());
    }
    sync_client_owner(cl, meta, &state);
    changed.then_some(state)
}

pub(crate) fn broadcast_size_state(
    clients: &mut [TapClient],
    tracker: &mut TapSizeTracker,
    core: &HolderCore<()>,
    state: &SizeState,
) {
    let pkt = SizeStreamMsg::SizeState(state.clone()).encode_wire_packet();
    for (cl, meta) in clients.iter_mut().zip(tracker.meta.iter_mut()) {
        let Some(c_caps) = cl.client_caps else { continue };
        if (c_caps & CAPS_WANT_SIZE_MSG) != 0 {
            send_raw_packet(cl, &pkt);
        }
        sync_client_owner(cl, meta, state);
        cl.flush_tx(core);
    }
}

pub(crate) fn broadcast_size_committed(
    clients: &mut [TapClient],
    tracker: &mut TapSizeTracker,
    core: &HolderCore<()>,
    committed: &SizeCommitted,
    state: &SizeState,
    result: Option<&SizeResult>,
) {
    let comm_pkt = SizeStreamMsg::SizeCommitted(committed.clone()).encode_wire_packet();
    let st_pkt = SizeStreamMsg::SizeState(state.clone()).encode_wire_packet();
    let res_pkt = result.map(|r| (r.view_id.as_str(), SizeStreamMsg::SizeResult(r.clone()).encode_wire_packet()));
    for (cl, meta) in clients.iter_mut().zip(tracker.meta.iter_mut()) {
        let Some(c_caps) = cl.client_caps else { continue };
        if (c_caps & CAPS_WANT_SIZE_MSG) != 0 {
            send_raw_packet(cl, &comm_pkt);
            send_raw_packet(cl, &st_pkt);
            if let Some((vid, ref rp)) = res_pkt {
                if vid == meta.view_id {
                    send_raw_packet(cl, rp);
                }
            }
        }
        sync_client_owner(cl, meta, state);
        cl.flush_tx(core);
    }
}

pub(crate) fn deliver_result(
    clients: &mut [TapClient],
    tracker: &TapSizeTracker,
    core: &HolderCore<()>,
    res: &SizeResult,
) {
    let pkt = SizeStreamMsg::SizeResult(res.clone()).encode_wire_packet();
    for (cl, meta) in clients.iter_mut().zip(tracker.meta.iter()) {
        let Some(c_caps) = cl.client_caps else { continue };
        if (c_caps & CAPS_WANT_SIZE_MSG) != 0 && meta.view_id == res.view_id {
            send_raw_packet(cl, &pkt);
            cl.flush_tx(core);
        }
    }
}

fn dispatch_step(
    shared: &TapShared,
    clients: &mut [TapClient],
    tracker: &mut TapSizeTracker,
    core: &HolderCore<()>,
    step: AuthorityStep,
) {
    if let Some(sup) = step.superseded {
        deliver_result(clients, tracker, core, &sup);
    }
    if let Some(st) = step.broadcast_state {
        broadcast_size_state(clients, tracker, core, &st);
        let _ = shared.push_action(TapAction::SyncState);
    }
    if let Some(imm) = step.immediate_result {
        deliver_result(clients, tracker, core, &imm);
    }
    if let Some(tk) = step.pending_ticket {
        let _ = shared.push_action(TapAction::Resize {
            ticket_id: tk.ticket_id,
            rows: tk.rows,
            cols: tk.cols,
            by_agent: tk.by_agent,
        });
    }
}

pub(crate) fn try_consume_size_ctrl(
    shared: &TapShared,
    clients: &mut [TapClient],
    tracker: &mut TapSizeTracker,
    idx: usize,
    core: &HolderCore<()>,
) -> Result<bool, ()> {
    if clients[idx].rx.first().copied() != Some(TAG_UP_SIZE_CTRL) {
        return Ok(false);
    }
    let Some((hdr, total)) = decode_varint_header(&clients[idx].rx) else {
        return if clients[idx].rx.len() > 12 { Err(()) } else { Ok(false) };
    };
    let payload = clients[idx].rx[hdr..total].to_vec();
    clients[idx].rx.drain(..total);
    let Ok(cmd) = serde_json::from_slice::<SizeControlCmd>(&payload) else {
        return Err(());
    };
    let c_caps = clients[idx].client_caps.unwrap_or(0);
    let can_ctrl = (c_caps & caps::ROLE_CONTROL) != 0;

    match cmd {
        SizeControlCmd::BindView { view_id, claim_fit } => {
            let trimmed_req = view_id.trim().to_owned();
            tracker.meta[idx].requested_id = (!trimmed_req.is_empty()).then_some(trimmed_req);
            let (chosen, new_state) = {
                let mut auth = shared.size_auth.lock().unwrap_or_else(|p| p.into_inner());
                let cur = tracker.meta[idx].view_id.clone();
                let seq = tracker.meta[idx].tap_seq;
                let chosen = auth.bind_unique_view(&cur, &view_id, seq);
                tracker.meta[idx].view_id = chosen.clone();
                // If this view auto-claimed on initial handshake (`epoch == 1`), but explicitly
                // asked NOT to claim Fit (e.g. opening an existing session at its current resolution),
                // release initial controller status without altering committed size!
                if !claim_fit && tracker.meta[idx].auto_claimed_on_handshake && auth.state().is_controller(&chosen) {
                    let _ = auth.unregister_view(&chosen);
                    let _ = auth.register_view(&chosen, false);
                    tracker.meta[idx].auto_claimed_on_handshake = false;
                }
                (chosen, auth.state().clone())
            };
            if (c_caps & CAPS_WANT_SIZE_MSG) != 0 {
                send_raw_packet(
                    &mut clients[idx],
                    &SizeStreamMsg::ViewBound { view_id: chosen }.encode_wire_packet(),
                );
            }
            broadcast_size_state(clients, tracker, core, &new_state);
        }
        SizeControlCmd::SetResolution(req) => {
            let caller = tracker.meta[idx].view_id.clone();
            let req_alias = tracker.meta[idx].requested_id.clone();
            if !can_ctrl {
                let res = {
                    let auth = shared.size_auth.lock().unwrap_or_else(|p| p.into_inner());
                    SizeResult {
                        view_id: caller,
                        request_id: req.request_id,
                        status: SizeResultStatus::Observer,
                        control_epoch: auth.state().control_epoch,
                        effective_cols: auth.state().committed_cols,
                        effective_rows: auth.state().committed_rows,
                        size_revision: auth.state().size_revision,
                        is_pty: true,
                        diagnostic: Some("operator control role required".into()),
                    }
                };
                deliver_result(clients, tracker, core, &res);
                return Ok(true);
            }
            let step = {
                let mut auth = shared.size_auth.lock().unwrap_or_else(|p| p.into_inner());
                auth.set_resolution_for_client(&caller, req_alias.as_deref(), req)
            };
            dispatch_step(shared, clients, tracker, core, step);
        }
        SizeControlCmd::ProposeSize(mut prop) => {
            let caller = tracker.meta[idx].view_id.clone();
            prop.view_id = caller.clone();
            if !can_ctrl {
                let res = {
                    let auth = shared.size_auth.lock().unwrap_or_else(|p| p.into_inner());
                    SizeResult {
                        view_id: caller,
                        request_id: prop.request_id,
                        status: SizeResultStatus::Observer,
                        control_epoch: auth.state().control_epoch,
                        effective_cols: auth.state().committed_cols,
                        effective_rows: auth.state().committed_rows,
                        size_revision: auth.state().size_revision,
                        is_pty: true,
                        diagnostic: Some("operator control role required".into()),
                    }
                };
                deliver_result(clients, tracker, core, &res);
                return Ok(true);
            }
            let step = {
                let mut auth = shared.size_auth.lock().unwrap_or_else(|p| p.into_inner());
                auth.propose_size(&caller, prop)
            };
            dispatch_step(shared, clients, tracker, core, step);
        }
    }
    Ok(true)
}

pub(crate) fn handle_legacy_ctrl_resize(
    shared: &TapShared,
    clients: &mut [TapClient],
    tracker: &mut TapSizeTracker,
    idx: usize,
    core: &HolderCore<()>,
    (rows, cols): (u16, u16),
    (xpx, ypx): (u16, u16),
) {
    let c_caps = clients[idx].client_caps.unwrap_or(0);
    if (c_caps & caps::ROLE_CONTROL) == 0 {
        return;
    }
    tracker.meta[idx].legacy_req_id += 1;
    let req_id = tracker.meta[idx].legacy_req_id;
    let caller = tracker.meta[idx].view_id.clone();
    let epoch = tracker.meta[idx].known_epoch;
    let prop = ProposeSize {
        session_generation: None,
        view_id: caller.clone(),
        epoch,
        request_id: req_id,
        cols,
        rows,
        pixel_width: (xpx > 0).then_some(u32::from(xpx)),
        pixel_height: (ypx > 0).then_some(u32::from(ypx)),
    };
    let step = {
        let mut auth = shared.size_auth.lock().unwrap_or_else(|p| p.into_inner());
        auth.propose_size(&caller, prop)
    };
    dispatch_step(shared, clients, tracker, core, step);
}

/// Helper for `broker.c` synchronous operations (`console_attach`, `console_detach`, `set_fit`, `fixed`).
pub(crate) fn broker_push_step_events(shared: &TapShared, step: &AuthorityStep) {
    let mut results = Vec::new();
    if let Some(ref sup) = step.superseded {
        results.push(sup.clone());
    }
    if let Some(ref imm) = step.immediate_result {
        results.push(imm.clone());
    }
    if step.broadcast_state.is_some() || !results.is_empty() {
        shared.push_event(TapEvent::SizeNotify {
            state: step.broadcast_state.clone(),
            results,
        });
    }
}

pub fn state_flags_for_console(state: &SizeState) -> u8 {
    let mut f = 0u8;
    if state.is_controller(CONSOLE_VIEW_ID) {
        f |= 1;
    }
    if state.is_fixed() {
        f |= 2;
    }
    f
}

pub fn make_fixed_cmd(cols: u16, rows: u16, req_id: u64) -> SetResolution {
    SetResolution {
        session_generation: None,
        request_id: req_id,
        target: SetResolutionTarget::Fixed {
            cols,
            rows,
            pixel_width: None,
            pixel_height: None,
        },
    }
}
