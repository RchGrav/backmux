//! Opt-in `Scene` behavioral sidecar lifecycle & FFI attachment hooks (`TIMING.md` §T2/§T3).
use super::*;
use crate::fluitty::behavior_sidecar::{
    decode_sidecar_chunks, BehaviorAttachment, MultiplexPacket, SidecarRecord, SidecarRecorder,
    SIDECAR_BEAT_NS,
};
use crate::fluitty::behavior_sync::{LiveBehaviorSync, LiveSyncStatus};
use std::collections::BTreeMap;
use std::ffi::CStr;
use std::os::raw::c_char;
use std::path::{Path, PathBuf};

use super::archive::Archive;
use super::replay::Receiver;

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
        self.follower = None;
        let (rows, cols) = if self.shape.0 > 0 && self.shape.1 > 0 {
            self.shape
        } else {
            let (c, r) = self.engine.world().viewport();
            (r, c)
        };
        let sim_ns = self.engine.world().primary_clock().sim_time_ns();
        let world = self.engine.world();
        let mut start = SidecarRecord::stream_start_default(
            session_id,
            session_id,
            stream_epoch,
            cols,
            rows,
            world.config().world_seed,
            BTreeMap::new(),
        );
        if let SidecarRecord::StreamStart {
            time_domains,
            world_dims,
            rng_streams,
            ..
        } = &mut start
        {
            time_domains[0].clock = world.primary_clock().to_phase_clock().into();
            let bounds = world.ground_bounds();
            world_dims.row_start = bounds.row_start;
            world_dims.row_end = bounds.row_end;
            world_dims.col_start = bounds.col_start;
            world_dims.col_end = bounds.col_end;
            *rng_streams = world.rng_streams_snapshot();
        }
        self.sidecar.record(sim_ns, start);
        let packet = self.sidecar.flush()?;
        self.record_behavior_checkpoint(false)?;
        Ok(packet)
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
        self.follower = None;
    }

    pub(super) fn record_behavior_checkpoint(
        &mut self,
        pre_boundary_input: bool,
    ) -> Result<Option<MultiplexPacket>, String> {
        if !self.sidecar.is_attached() {
            return Ok(None);
        }
        let phase = if pre_boundary_input {
            BoundaryCutPhase::PreBoundaryInput
        } else {
            BoundaryCutPhase::PostBoundaryInput
        };
        let mut cp = self.engine.capture_checkpoint(
            self.sidecar.next_sequence() - 1,
            phase,
            vec![self.revision],
        );
        if cp.snapshot_payload.is_empty() {
            return Err("empty engine checkpoint".into());
        }
        behavior_source::capture(self, &mut cp)?;
        self.checkpoint_ns = cp.cut_ns;
        self.sidecar.record(cp.cut_ns, cp.into());
        self.sidecar.flush()
    }

    #[cfg(test)]
    pub(super) fn drain_behavior_packet(&mut self) -> Option<MultiplexPacket> {
        self.sidecar.drain_packet()
    }

    pub(super) fn record_env_update(
        &mut self,
        next: &EnvironmentReport,
        severity_code: u8,
        liquid_flux: f32,
        elapsed_ms: u64,
    ) {
        if !self.sidecar.is_attached() {
            return;
        }
        // Record acquisition at this frame and the exact pre-integration instant
        // separately. Replaying the preceding frame must not see the next report.
        let applied_ns = self.engine.world().primary_clock().sim_time_ns();
        let sim_ns = applied_ns.saturating_add(elapsed_ms * 1_000_000);
        let mut payload = serde_json::json!({
            "EnvironmentValue": {
                "applied_ns": applied_ns,
                "report": next,
                "ambient_c": next.ambient_c,
                "wind_x": next.wind_x,
                "precip_rate_scale": next.precip_rate_scale,
                "severity_code": severity_code,
                "liquid_flux": liquid_flux,
                "storm_pulse": false,
            }
        });
        // 7d4856a1 understands drain_open. Preserve the other #227
        // choices in the nested report for readers with the new schema.
        let report = &mut payload["EnvironmentValue"]["report"];
        let (water_flow, drainage, inhabitants) = self.weather_settings;
        report["water_flow"] = water_flow.into();
        report["drainage"] = drainage.into();
        report["inhabitants"] = inhabitants.into();
        self.record_global(sim_ns, payload.to_string());
    }

    pub(super) fn record_global(&mut self, sim_ns: u64, payload: String) {
        let seq = self.sidecar.next_sequence();
        let rev = self.revision.into();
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
                phase_remainder: self
                    .engine
                    .world()
                    .primary_clock()
                    .to_phase_clock()
                    .remainder()
                    .to_string(),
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
                "applied_ns": self.engine.world().primary_clock().sim_time_ns(),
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
        let rev = self.revision.into();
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
                phase_remainder: self
                    .engine
                    .world()
                    .primary_clock()
                    .to_phase_clock()
                    .remainder()
                    .to_string(),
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
        let rev = self.revision.into();
        self.sidecar.record(
            sim_ns,
            SidecarRecord::Progress {
                simulation_digest: Some(self.engine.simulation_digest().to_hex()),
                last_contiguous_seq,
                committed_ns: sim_ns,
                required_sources: vec![rev],
            },
        );
        let _ = self.sidecar.flush();
        // Bound replay work at 30 s of simulation since the last real cut.
        if sim_ns.saturating_sub(self.checkpoint_ns) >= 480 * SIDECAR_BEAT_NS {
            let _ = self.record_behavior_checkpoint(false);
        }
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

#[path = "behavior_live.rs"]
mod live;
#[cfg(test)]
pub(super) use live::*;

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
    Archive::open(Path::new(path_str)).map_or(std::ptr::null_mut(), |player| {
        Box::into_raw(Box::new(player)).cast()
    })
}

#[no_mangle]
pub(super) unsafe extern "C" fn bm_behavior_player_origin_ns(player: *const c_void) -> u64 {
    unsafe { player.cast::<Archive>().as_ref() }.map_or(0, |p| p.origin_ns)
}

#[no_mangle]
pub(super) unsafe extern "C" fn bm_behavior_player_seek(
    player: *mut c_void,
    target_ns: u64,
    out_checkpoint_ns: *mut u64,
    out_suffix_count: *mut usize,
) -> bool {
    let Some(player) = (unsafe { player.cast::<Archive>().as_mut() }) else {
        return false;
    };
    let Some(cut) = player.seek(target_ns) else {
        return false;
    };
    unsafe { write_cut(cut, out_checkpoint_ns, out_suffix_count) };
    true
}

unsafe fn write_cut((ns, count): (u64, usize), checkpoint: *mut u64, suffix: *mut usize) {
    if let Some(dst) = unsafe { checkpoint.as_mut() } {
        *dst = ns;
    }
    if let Some(dst) = unsafe { suffix.as_mut() } {
        *dst = count;
    }
}

#[no_mangle]
pub(super) unsafe extern "C" fn bm_behavior_player_render(
    player: *mut c_void,
    cells: *mut BackmuxCell,
    rows: u16,
    cols: u16,
    digest: *mut u8,
    marks: GetMarks,
) -> bool {
    let Some(player) = (unsafe { player.cast::<Archive>().as_ref() }) else {
        return false;
    };
    if cells.is_null() || digest.is_null() || rows == 0 || cols == 0 {
        return false;
    }
    // SAFETY: caller owns the display copy and 32-byte digest through this call.
    let out =
        unsafe { std::slice::from_raw_parts_mut(cells, usize::from(rows) * usize::from(cols)) };
    let Some(hash) = player
        .player()
        .and_then(|p| p.render(out, rows, cols, marks))
    else {
        return false;
    };
    unsafe { std::ptr::copy_nonoverlapping(hash.0.as_ptr(), digest, 32) };
    true
}

/// Release a handle returned by `bm_behavior_player_open`.
#[no_mangle]
pub(super) unsafe extern "C" fn bm_behavior_player_drop(player: *mut c_void) {
    if !player.is_null() {
        // SAFETY: caller relinquishes unique ownership of the `Box<Archive>` handle.
        drop(unsafe { Box::from_raw(player.cast::<Archive>()) });
    }
}
