//! Opt-in `Scene` behavioral sidecar lifecycle & FFI attachment hooks (`TIMING.md` §T2/§T3).
use super::*;
use crate::fluitty::behavior_sidecar::{
    decode_sidecar_chunks, open_sidecar_for_playback, BehaviorAttachment, MultiplexPacket,
    SidecarPlaybackStatus, SidecarRecord, SidecarRecorder, WireClock, WireSourceRevision,
    SIDECAR_BEAT_NS,
};
use crate::fluitty::behavior_sync::{LiveBehaviorSync, LiveSyncStatus};
use std::collections::BTreeMap;
use std::ffi::CStr;
use std::os::raw::c_char;
use std::path::{Path, PathBuf};

fn digest_hex_32(payload: &[u8]) -> String {
    const SEEDS: [u64; 4] = [
        0xcbf2_9ce4_8422_2325,
        0xaf63_dc4c_8601_ec8c,
        0x9e37_79b9_7f4a_7c15,
        0x517c_c1b7_2722_0a95,
    ];
    let mut out = String::with_capacity(64);
    for (lane, &seed) in SEEDS.iter().enumerate() {
        let mut h = seed ^ (lane as u64).wrapping_mul(0x1000_0000_01b3);
        for &b in payload {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
        use std::fmt::Write;
        let _ = write!(&mut out, "{h:016x}");
    }
    out
}

struct BehaviorPlayer {
    sync: LiveBehaviorSync,
}

impl Scene {
    /// Opt into sparse behavioral sidecar (`<id>.fbeh`) + live multiplexed channel recording.
    /// Emits `StreamStart` immediately on attach; ordinary detached scenes emit 0 bytes.
    pub(super) fn attach_behavior_sidecar(
        &mut self,
        pinot_path: Option<&Path>,
        session_id: u64,
        stream_epoch: u64,
        channel_id: u16,
    ) -> Result<Option<MultiplexPacket>, String> {
        self.sidecar = SidecarRecorder::new(
            BehaviorAttachment::Attached,
            pinot_path,
            session_id,
            stream_epoch,
            channel_id,
        );
        self.behavior_sync = Some(LiveBehaviorSync::new(session_id, stream_epoch, 256, 8));
        let (rows, cols) = if self.shape.0 > 0 && self.shape.1 > 0 {
            self.shape
        } else {
            let (c, r) = self.engine.world().viewport();
            (r, c)
        };
        let sim_ns = self.engine.world().primary_clock().sim_time_ns();
        self.sidecar.record(
            sim_ns,
            SidecarRecord::stream_start_default(
                session_id,
                1,
                stream_epoch,
                cols,
                rows,
                self.engine.world().config().world_seed,
                BTreeMap::new(),
            ),
        );
        self.sidecar.flush()
    }

    pub(super) fn detach_behavior_sidecar(&mut self) {
        let _ = self.sidecar.flush();
        self.sidecar = SidecarRecorder::new(
            BehaviorAttachment::Detached,
            None,
            self.sidecar.session_id(),
            self.sidecar.stream_epoch(),
            1,
        );
        self.behavior_sync = None;
    }

    pub(super) fn record_behavior_checkpoint(
        &mut self,
        pre_boundary_input: bool,
    ) -> Result<Option<MultiplexPacket>, String> {
        if !self.sidecar.is_attached() {
            return Ok(None);
        }
        let clk = self.engine.world().primary_clock();
        let sim_ns = clk.sim_time_ns();
        let tick = clk.current_tick.0;
        let paused = clk.paused;
        let rev = self.wire_revision();
        let payload = serde_json::json!({
            "shape": [self.shape.0, self.shape.1],
            "ambient_c": self.current.ambient_c,
            "wind_x": self.current.wind_x,
            "precip_rate_scale": self.current.precip_rate_scale,
            "active_particles": self.engine.world().pool().active_count(),
            "dormant_particles": self.engine.world().pool().dormant_count(),
            "snowmen": self.engine.snowman_count(),
            "sim_ns": sim_ns,
            "tick": tick,
        })
        .to_string()
        .into_bytes();
        let digest = digest_hex_32(&payload);
        let cut_sequence = self.sidecar.next_sequence().saturating_sub(1);
        self.sidecar.record(
            sim_ns,
            SidecarRecord::Checkpoint {
                cut_ns: sim_ns,
                cut_tick: tick,
                cut_sequence,
                pre_boundary_input,
                source_refs: vec![rev],
                clock_phase: WireClock {
                    paused,
                    total_steps: tick,
                    elapsed_sim_ns: sim_ns,
                    ..WireClock::default()
                },
                rng_state: BTreeMap::new(),
                simulation_digest: digest,
                payload_bytes: payload,
            },
        );
        self.sidecar.flush()
    }

    #[cfg(test)]
    pub(super) fn drain_behavior_packet(&mut self) -> Option<MultiplexPacket> {
        self.sidecar.drain_packet()
    }

    fn wire_revision(&self) -> WireSourceRevision {
        WireSourceRevision {
            pane_id: self.revision.pane_id,
            buffer_epoch: self.revision.buffer_epoch,
            alt_screen: self.revision.alt_screen,
            commit_seq: self.revision.commit_seq,
            output_seq: self.revision.output_seq,
        }
    }

    pub(super) fn record_env_update(
        &mut self,
        next: &EnvironmentReport,
        severity_code: u8,
        liquid_flux: f32,
    ) {
        if !self.sidecar.is_attached() {
            return;
        }
        let sim_ns = self.engine.world().primary_clock().sim_time_ns();
        let seq = self.sidecar.next_sequence();
        let payload = serde_json::json!({
            "EnvironmentValue": {
                "ambient_c": next.ambient_c,
                "wind_x": next.wind_x,
                "precip_rate_scale": next.precip_rate_scale,
                "severity_code": severity_code,
                "liquid_flux": liquid_flux,
                "storm_pulse": false,
            }
        })
        .to_string();
        let rev = self.wire_revision();
        let tick = self.engine.world().primary_clock().current_tick.0;
        self.sidecar.record(
            sim_ns,
            SidecarRecord::ActiveInput {
                sequence: seq,
                beat: sim_ns / SIDECAR_BEAT_NS,
                offset_ns: sim_ns % SIDECAR_BEAT_NS,
                precision: "Nanoseconds".into(),
                target_json: "\"Global\"".into(),
                effective_step: tick,
                phase_remainder: "0".into(),
                payload_json: payload,
                source_revision: Some(rev),
                atomic_group: None,
            },
        );
        // Packet is retained in `self.sidecar`'s bounded live queue for `bm_scene_behavior_drain_packet`.
        let _ = self.sidecar.flush();
    }

    pub(super) fn record_pointer_input(
        &mut self,
        stamp_ms: u64,
        phase: PointerPhase,
        is_secondary: bool,
        col: i32,
        row: i32,
    ) {
        if !self.sidecar.is_attached() {
            return;
        }
        let ev_ns = stamp_ms.saturating_mul(1_000_000);
        let seq = self.sidecar.next_sequence();
        let phase_str = match phase {
            PointerPhase::Down => "Down",
            PointerPhase::Drag => "Drag",
            PointerPhase::Up => "Up",
            PointerPhase::Move => "Move",
        };
        let beat = ev_ns / SIDECAR_BEAT_NS;
        let offset_ns = ev_ns % SIDECAR_BEAT_NS;
        let payload = serde_json::json!({
            "PointerPath": {
                "coord_space": "TerminalCell",
                "source_id": 1,
                "view_id": 1,
                "precision": "Milliseconds",
                "waypoints": [{
                    "seq": seq,
                    "offset_ns": offset_ns,
                    "col": col as f32,
                    "row": row as f32,
                    "button": if is_secondary { 2 } else { 0 },
                    "is_secondary": is_secondary,
                    "phase": phase_str,
                }]
            }
        })
        .to_string();
        let rev = self.wire_revision();
        let tick = self.engine.world().primary_clock().current_tick.0;
        self.sidecar.record(
            ev_ns,
            SidecarRecord::ActiveInput {
                sequence: seq,
                beat,
                offset_ns,
                precision: "Milliseconds".into(),
                target_json: "{\"View\":1}".into(),
                effective_step: tick,
                phase_remainder: "0".into(),
                payload_json: payload,
                source_revision: Some(rev),
                atomic_group: None,
            },
        );
        let _ = self.sidecar.flush();
    }

    pub(super) fn record_behavior_progress(&mut self) {
        if !self.sidecar.is_attached() {
            return;
        }
        let sim_ns = self.engine.world().primary_clock().sim_time_ns();
        let last_contiguous_seq = self.sidecar.next_sequence().saturating_sub(1);
        let rev = self.wire_revision();
        self.sidecar.record(
            sim_ns,
            SidecarRecord::Progress {
                last_contiguous_seq,
                committed_ns: sim_ns,
                required_sources: vec![rev],
            },
        );
        let _ = self.sidecar.flush();
    }
}

/// Opt-in C FFI hook declared in `include/backmux/app_fluitty.h`.
#[no_mangle]
pub(super) unsafe extern "C" fn bm_scene_behavior_attach(
    handle: *mut c_void,
    pinot_path_utf8: *const c_char,
    session_id: u64,
    stream_epoch: u64,
    channel_id: u16,
) -> bool {
    let Some(scene) = (unsafe { handle.cast::<Sink>().as_mut() }).and_then(|s| s.scene.as_mut())
    else {
        return false;
    };
    let path_buf = if pinot_path_utf8.is_null() {
        None
    } else {
        unsafe { CStr::from_ptr(pinot_path_utf8) }
            .to_str()
            .ok()
            .map(PathBuf::from)
    };
    scene
        .attach_behavior_sidecar(path_buf.as_deref(), session_id, stream_epoch, channel_id)
        .is_ok()
}

/// Detach behavioral sidecar recording so subsequent ticks emit 0 behavioral bytes.
#[no_mangle]
pub(super) unsafe extern "C" fn bm_scene_behavior_detach(handle: *mut c_void) {
    if let Some(scene) = (unsafe { handle.cast::<Sink>().as_mut() }).and_then(|s| s.scene.as_mut())
    {
        scene.detach_behavior_sidecar();
    }
}

/// Drain the oldest queued live `FBEH v1` multiplexed packet into caller-provided `dst`.
/// If `dst` is null or `dst_cap < packet_len`, returns `packet_len` WITHOUT popping so
/// committed packets are never silently truncated.
#[no_mangle]
pub(super) unsafe extern "C" fn bm_scene_behavior_drain_packet(
    handle: *mut c_void,
    dst: *mut u8,
    dst_cap: usize,
) -> usize {
    let Some(scene) = (unsafe { handle.cast::<Sink>().as_mut() }).and_then(|s| s.scene.as_mut())
    else {
        return 0;
    };
    let Some(len) = scene.sidecar.peek_packet_len() else {
        return 0;
    };
    if dst.is_null() || dst_cap < len {
        return len;
    }
    let Some(pkt) = scene.sidecar.drain_packet() else {
        return 0;
    };
    unsafe { std::ptr::copy_nonoverlapping(pkt.body.as_ptr(), dst, len) };
    len
}

/// Feed a drained live `FBEH v1` packet into the attached `LiveBehaviorSync` receiver.
/// Passing `u64::MAX` for `terminal_ns` uses the scene's monotonic simulation clock.
#[no_mangle]
pub(super) unsafe extern "C" fn bm_scene_behavior_ingest_live(
    handle: *mut c_void,
    data: *const u8,
    len: usize,
    terminal_ns: u64,
) -> bool {
    if data.is_null() || len == 0 {
        return false;
    }
    let Some(scene) = (unsafe { handle.cast::<Sink>().as_mut() }).and_then(|s| s.scene.as_mut())
    else {
        return false;
    };
    let sim_ns = scene.engine.world().primary_clock().sim_time_ns();
    let Some(sync) = scene.behavior_sync.as_mut() else {
        return false;
    };
    // SAFETY: caller borrows `data[..len]` for the duration of this synchronous FFI call.
    let bytes = unsafe { std::slice::from_raw_parts(data, len) };
    let Ok(decoded) = decode_sidecar_chunks(bytes) else {
        return false;
    };
    let Some(first) = decoded.first() else {
        return false;
    };
    let pkt = MultiplexPacket {
        channel_id: 1,
        session_id: first.key.session_id,
        stream_epoch: first.key.stream_epoch,
        body: bytes.to_vec(),
    };
    if sync.ingest_packet(&pkt).is_err() {
        return false;
    }
    let eff_ns = if terminal_ns == u64::MAX {
        sim_ns
    } else {
        terminal_ns
    };
    sync.advance_terminal_ns(eff_ns);
    let _ = sync.consume_contiguous_through(eff_ns);
    true
}

/// Record and flush a seekable `SidecarRecord::Checkpoint` on an attached live scene.
#[no_mangle]
pub(super) unsafe extern "C" fn bm_scene_behavior_checkpoint(
    handle: *mut c_void,
    pre_boundary_input: bool,
) -> bool {
    let Some(scene) = (unsafe { handle.cast::<Sink>().as_mut() }).and_then(|s| s.scene.as_mut())
    else {
        return false;
    };
    scene
        .record_behavior_checkpoint(pre_boundary_input)
        .is_ok_and(|opt| opt.is_some())
}

/// Plan a forward or reverse checkpoint seek cut on the attached `LiveBehaviorSync`.
#[no_mangle]
pub(super) unsafe extern "C" fn bm_scene_behavior_seek(
    handle: *mut c_void,
    target_ns: u64,
    out_checkpoint_ns: *mut u64,
    out_suffix_count: *mut usize,
) -> bool {
    let Some(sync) = (unsafe { handle.cast::<Sink>().as_mut() })
        .and_then(|s| s.scene.as_mut())
        .and_then(|sc| sc.behavior_sync.as_ref())
    else {
        return false;
    };
    let Ok(cut) = sync.plan_seek_cut(target_ns) else {
        return false;
    };
    if !out_checkpoint_ns.is_null() {
        unsafe { *out_checkpoint_ns = cut.checkpoint_cut_ns };
    }
    if !out_suffix_count.is_null() {
        unsafe { *out_suffix_count = cut.suffix_sequences.len() };
    }
    true
}

/// Query attached `LiveBehaviorSync` status: `-1` detached, `0` Synced, `1` Lagging, `2` Gap.
#[no_mangle]
pub(super) unsafe extern "C" fn bm_scene_behavior_status(
    handle: *const c_void,
    out_behavior_ns: *mut u64,
    out_missing_start: *mut u64,
    out_missing_end: *mut u64,
) -> i32 {
    let Some(sync) = (unsafe { handle.cast::<Sink>().as_ref() })
        .and_then(|s| s.scene.as_ref())
        .and_then(|sc| sc.behavior_sync.as_ref())
    else {
        return -1;
    };
    if !out_behavior_ns.is_null() {
        unsafe { *out_behavior_ns = sync.contiguous_behavior_ns() };
    }
    match sync.sync_status() {
        LiveSyncStatus::Synced { .. } => 0,
        LiveSyncStatus::Lagging { .. } => 1,
        LiveSyncStatus::GapDetected {
            missing_start,
            missing_end,
            ..
        } => {
            if !out_missing_start.is_null() {
                unsafe { *out_missing_start = missing_start };
            }
            if !out_missing_end.is_null() {
                unsafe { *out_missing_end = missing_end };
            }
            2
        }
    }
}

/// Open an optional `<stem>.fbeh` behavioral track for playback seek/reverse via `LiveBehaviorSync`.
#[no_mangle]
pub(super) unsafe extern "C" fn bm_behavior_player_open(
    pinot_path_utf8: *const c_char,
    enabled: bool,
) -> *mut c_void {
    if !enabled || pinot_path_utf8.is_null() {
        return std::ptr::null_mut();
    }
    let Ok(path_str) = unsafe { CStr::from_ptr(pinot_path_utf8) }.to_str() else {
        return std::ptr::null_mut();
    };
    let (records, status) = open_sidecar_for_playback(Path::new(path_str), true, &BTreeMap::new());
    if !matches!(status, SidecarPlaybackStatus::Active { .. }) || records.is_empty() {
        return std::ptr::null_mut();
    }
    let first = records[0].key;
    let mut sync = LiveBehaviorSync::new(
        first.session_id,
        first.stream_epoch,
        records.len().max(64),
        16,
    );
    for rec in records {
        let _ = sync.ingest_record(rec);
    }
    let _ = sync.consume_contiguous_through(u64::MAX);
    Box::into_raw(Box::new(BehaviorPlayer { sync })).cast()
}

/// Plan a forward or reverse seek cut on an opened `BehaviorPlayer`.
#[no_mangle]
pub(super) unsafe extern "C" fn bm_behavior_player_seek(
    player: *mut c_void,
    target_ns: u64,
    out_checkpoint_ns: *mut u64,
    out_suffix_count: *mut usize,
) -> bool {
    let Some(player) = (unsafe { player.cast::<BehaviorPlayer>().as_mut() }) else {
        return false;
    };
    let Ok(cut) = player.sync.plan_seek_cut(target_ns) else {
        return false;
    };
    if !out_checkpoint_ns.is_null() {
        unsafe { *out_checkpoint_ns = cut.checkpoint_cut_ns };
    }
    if !out_suffix_count.is_null() {
        unsafe { *out_suffix_count = cut.suffix_sequences.len() };
    }
    true
}

/// Release a handle returned by `bm_behavior_player_open`.
#[no_mangle]
pub(super) unsafe extern "C" fn bm_behavior_player_drop(player: *mut c_void) {
    if !player.is_null() {
        // SAFETY: caller relinquishes unique ownership of the `Box<BehaviorPlayer>` handle.
        drop(unsafe { Box::from_raw(player.cast::<BehaviorPlayer>()) });
    }
}
