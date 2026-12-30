//! Opt-in `Scene` behavioral sidecar lifecycle & FFI attachment hooks (`TIMING.md` §T2/§T3).
use super::*;
use crate::fluitty::behavior_sidecar::{
    BehaviorAttachment, MultiplexPacket, SidecarRecord, SidecarRecorder, WireSourceRevision,
    SIDECAR_BEAT_NS,
};
use std::collections::BTreeMap;
use std::ffi::CStr;
use std::os::raw::c_char;
use std::path::{Path, PathBuf};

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
}

/// Opt-in C FFI hook declared in `include/backmux/app_fluitty.h`.
#[no_mangle]
unsafe extern "C" fn bm_scene_behavior_attach(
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
unsafe extern "C" fn bm_scene_behavior_detach(handle: *mut c_void) {
    if let Some(scene) = (unsafe { handle.cast::<Sink>().as_mut() }).and_then(|s| s.scene.as_mut())
    {
        scene.detach_behavior_sidecar();
    }
}

/// Drain the oldest queued live `FBEH v1` multiplexed packet into caller-provided `dst`.
#[no_mangle]
unsafe extern "C" fn bm_scene_behavior_drain_packet(
    handle: *mut c_void,
    dst: *mut u8,
    dst_cap: usize,
) -> usize {
    let Some(scene) = (unsafe { handle.cast::<Sink>().as_mut() }).and_then(|s| s.scene.as_mut())
    else {
        return 0;
    };
    let Some(pkt) = scene.sidecar.drain_packet() else {
        return 0;
    };
    let len = pkt.body.len();
    if !dst.is_null() && dst_cap > 0 {
        let copy_len = len.min(dst_cap);
        unsafe { std::ptr::copy_nonoverlapping(pkt.body.as_ptr(), dst, copy_len) };
    }
    len
}
