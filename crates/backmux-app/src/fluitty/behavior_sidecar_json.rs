//! Lossless `FBEH v1` JSON wire encoder/decoder matching `fluitty_scene_api::BehaviorRecord`
//! (`#[serde(tag = "kind")]`) across all 4 record kinds (`TIMING.md` §T2, `#189 c1423`).
use super::{
    SidecarRecord, WireArithmeticPolicy, WireAssetDigest, WireClock, WirePackageDigest,
    WireSourceRevision, WireTimeDomain, WireWorldDims,
};
use serde_json::{json, Value};
use std::collections::BTreeMap;

fn hex_to_bytes32(hex: &str) -> [u8; 32] {
    let mut out = [0u8; 32];
    let b = hex.as_bytes();
    if b.len() == 64 {
        for (i, slot) in out.iter_mut().enumerate() {
            let hi = (b[i * 2] as char).to_digit(16).unwrap_or(0) as u8;
            let lo = (b[i * 2 + 1] as char).to_digit(16).unwrap_or(0) as u8;
            *slot = (hi << 4) | lo;
        }
    } else {
        for (slot, &ch) in out.iter_mut().zip(b.iter()) {
            *slot = ch;
        }
    }
    out
}

fn bytes32_to_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        s.push(HEX[(b >> 4) as usize] as char);
        s.push(HEX[(b & 0x0F) as usize] as char);
    }
    s
}

fn parse_digest_field(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(arr)) => {
            let bytes: Vec<u8> = arr
                .iter()
                .filter_map(|x| x.as_u64().map(|n| n as u8))
                .collect();
            bytes32_to_hex(&bytes)
        }
        _ => String::new(),
    }
}

fn parse_u128_str(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        _ => "0".into(),
    }
}

fn parse_rng_map(v: Option<&Value>) -> BTreeMap<String, [u64; 4]> {
    let mut out = BTreeMap::new();
    let Some(map) = v.and_then(Value::as_object) else {
        return out;
    };
    for (k, val) in map {
        if let Some(arr) = val.as_array() {
            if arr.len() == 4 {
                let mut words = [0u64; 4];
                if arr
                    .iter()
                    .enumerate()
                    .all(|(i, x)| x.as_u64().map(|n| words[i] = n).is_some())
                {
                    out.insert(k.clone(), words);
                }
            }
        }
    }
    out
}

impl WireSourceRevision {
    pub(super) fn to_json(self) -> Value {
        json!({
            "pane_id": self.pane_id,
            "buffer_epoch": self.buffer_epoch,
            "alt_screen": self.alt_screen,
            "commit_seq": self.commit_seq,
            "output_seq": self.output_seq,
        })
    }

    pub(super) fn from_json(v: &Value) -> Option<Self> {
        let o = v.as_object()?;
        Some(Self {
            pane_id: o.get("pane_id").and_then(Value::as_u64).unwrap_or(0),
            buffer_epoch: o.get("buffer_epoch").and_then(Value::as_u64).unwrap_or(0),
            alt_screen: o
                .get("alt_screen")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            commit_seq: o.get("commit_seq").and_then(Value::as_u64).unwrap_or(0),
            output_seq: o.get("output_seq").and_then(Value::as_u64).unwrap_or(0),
        })
    }
}

impl WireClock {
    fn to_json(&self) -> Value {
        json!({
            "rate_num": self.rate_num,
            "rate_den": self.rate_den,
            "paused": self.paused,
            "total_steps": self.total_steps,
            "elapsed_sim_ns": self.elapsed_sim_ns,
            "remainder": self.remainder,
        })
    }

    fn from_json(v: Option<&Value>) -> Self {
        let Some(o) = v.and_then(Value::as_object) else {
            return Self::default();
        };
        Self {
            rate_num: o.get("rate_num").and_then(Value::as_u64).unwrap_or(240),
            rate_den: o.get("rate_den").and_then(Value::as_u64).unwrap_or(1),
            paused: o.get("paused").and_then(Value::as_bool).unwrap_or(false),
            total_steps: o.get("total_steps").and_then(Value::as_u64).unwrap_or(0),
            elapsed_sim_ns: o.get("elapsed_sim_ns").and_then(Value::as_u64).unwrap_or(0),
            remainder: parse_u128_str(o.get("remainder")),
        }
    }
}

impl WireWorldDims {
    fn to_json(&self) -> Value {
        json!({
            "cols": self.cols,
            "rows": self.rows,
            "playable_bounds": {
                "row_start": self.row_start,
                "row_end": self.row_end,
                "col_start": self.col_start,
                "col_end": self.col_end,
            },
            "cell_px_w": self.cell_px_w,
            "cell_px_h": self.cell_px_h,
            "units": self.units,
        })
    }

    fn from_json(v: Option<&Value>) -> Result<Self, String> {
        let d = v
            .and_then(Value::as_object)
            .ok_or_else(|| "missing world_dims".to_string())?;
        let cols = d
            .get("cols")
            .and_then(Value::as_u64)
            .ok_or_else(|| "missing world_dims.cols".to_string())? as u16;
        let rows = d
            .get("rows")
            .and_then(Value::as_u64)
            .ok_or_else(|| "missing world_dims.rows".to_string())? as u16;
        let pb = d.get("playable_bounds").and_then(Value::as_object);
        Ok(Self {
            cols,
            rows,
            row_start: pb
                .and_then(|p| p.get("row_start").and_then(Value::as_u64))
                .unwrap_or(0) as u16,
            row_end: pb
                .and_then(|p| p.get("row_end").and_then(Value::as_u64))
                .unwrap_or(u64::from(rows)) as u16,
            col_start: pb
                .and_then(|p| p.get("col_start").and_then(Value::as_u64))
                .unwrap_or(0) as u16,
            col_end: pb
                .and_then(|p| p.get("col_end").and_then(Value::as_u64))
                .unwrap_or(u64::from(cols)) as u16,
            cell_px_w: d.get("cell_px_w").and_then(Value::as_u64).unwrap_or(8) as u16,
            cell_px_h: d.get("cell_px_h").and_then(Value::as_u64).unwrap_or(16) as u16,
            units: d
                .get("units")
                .and_then(Value::as_str)
                .unwrap_or("terminal-cells-and-2x4-subpixels")
                .to_string(),
        })
    }
}

impl WireArithmeticPolicy {
    fn to_json(&self) -> Value {
        json!({
            "float_format": self.float_format,
            "rounding_mode": self.rounding_mode,
            "fma_contraction": self.fma_contraction,
            "int_overflow": self.int_overflow,
            "transcendentals": self.transcendentals,
            "worker_merge_order": self.worker_merge_order,
        })
    }

    fn from_json(v: Option<&Value>) -> Self {
        let def = Self::default();
        let Some(o) = v.and_then(Value::as_object) else {
            return def;
        };
        let s = |k: &str, d: String| {
            o.get(k)
                .and_then(Value::as_str)
                .map(str::to_string)
                .unwrap_or(d)
        };
        Self {
            float_format: s("float_format", def.float_format),
            rounding_mode: s("rounding_mode", def.rounding_mode),
            fma_contraction: o
                .get("fma_contraction")
                .and_then(Value::as_bool)
                .unwrap_or(def.fma_contraction),
            int_overflow: s("int_overflow", def.int_overflow),
            transcendentals: s("transcendentals", def.transcendentals),
            worker_merge_order: s("worker_merge_order", def.worker_merge_order),
        }
    }
}

impl SidecarRecord {
    pub(crate) fn to_json_bytes(&self) -> Result<Vec<u8>, String> {
        let v = match self {
            Self::StreamStart {
                session_id,
                timeline_id,
                stream_epoch,
                semantics_version,
                package_digests,
                asset_digests,
                world_dims,
                arithmetic_policy,
                time_domains,
                rng_algorithm,
                rng_seed,
                rng_streams,
            } => {
                let pkgs: Vec<Value> = package_digests
                    .iter()
                    .map(|p| {
                        json!({
                            "name": p.name,
                            "schema_version": p.schema_version,
                            "digest": hex_to_bytes32(&p.digest_hex).to_vec(),
                        })
                    })
                    .collect();
                let assets: Vec<Value> = asset_digests
                    .iter()
                    .map(|a| {
                        json!({
                            "asset_id": a.asset_id,
                            "kind": a.kind,
                            "version": a.version,
                            "digest": hex_to_bytes32(&a.digest_hex).to_vec(),
                        })
                    })
                    .collect();
                let domains: Vec<Value> = time_domains
                    .iter()
                    .map(|td| {
                        json!({
                            "domain_id": td.domain_id,
                            "name": td.name,
                            "clock": td.clock.to_json(),
                        })
                    })
                    .collect();
                json!({
                    "kind": "StreamStart",
                    "session_id": session_id,
                    "timeline_id": timeline_id,
                    "stream_epoch": stream_epoch,
                    "engine_semantics_version": semantics_version,
                    "package_digests": pkgs,
                    "asset_digests": assets,
                    "world_dims": world_dims.to_json(),
                    "arithmetic_policy": arithmetic_policy.to_json(),
                    "time_domains": domains,
                    "rng_algorithm": rng_algorithm,
                    "rng_seed": rng_seed,
                    "rng_streams": rng_streams,
                })
            }
            Self::ActiveInput {
                sequence,
                beat,
                offset_ns,
                precision,
                target_json,
                effective_step,
                phase_remainder,
                payload_json,
                source_revision,
                atomic_group,
            } => {
                let payload: Value = serde_json::from_str(payload_json)
                    .unwrap_or_else(|_| Value::String(payload_json.clone()));
                let target: Value = serde_json::from_str(target_json)
                    .unwrap_or_else(|_| Value::String(target_json.clone()));
                json!({
                    "kind": "ActiveInput",
                    "sequence": sequence,
                    "beat": beat,
                    "offset_ns": offset_ns,
                    "precision": precision,
                    "target": target,
                    "effective_step": effective_step,
                    "phase_remainder": phase_remainder,
                    "payload": payload,
                    "source_revision": source_revision.map(WireSourceRevision::to_json),
                    "atomic_group": atomic_group,
                })
            }
            Self::Progress {
                simulation_digest,
                last_contiguous_seq,
                committed_ns,
                required_sources,
            } => {
                let mut progress = json!({
                    "kind": "Progress",
                    "last_contiguous_seq": last_contiguous_seq,
                    "committed_ns": committed_ns,
                    "required_sources": required_sources
                        .iter()
                        .copied()
                        .map(WireSourceRevision::to_json)
                        .collect::<Vec<_>>(),
                });
                if let Some(hash) = simulation_digest {
                    progress["simulation_digest"] = json!(hex_to_bytes32(hash));
                }
                progress
            }
            Self::Checkpoint {
                cut_ns,
                cut_tick,
                cut_sequence,
                pre_boundary_input,
                source_refs,
                clock_phase,
                rng_state,
                simulation_digest,
                ..
            } => json!({
                "kind": "Checkpoint",
                "cut_ns": cut_ns,
                "cut_tick": cut_tick,
                "cut_sequence": cut_sequence,
                "boundary_phase": if *pre_boundary_input {
                    "PreBoundaryInput"
                } else {
                    "PostBoundaryInput"
                },
                "source_refs": source_refs
                    .iter()
                    .copied()
                    .map(WireSourceRevision::to_json)
                    .collect::<Vec<_>>(),
                "clock_phase": clock_phase.to_json(),
                "rng_state": rng_state,
                "simulation_digest": hex_to_bytes32(simulation_digest).to_vec(),
            }),
        };
        let mut bytes = serde_json::to_vec(&v).map_err(|e| e.to_string())?;
        if let Self::Checkpoint { payload_bytes, .. } = self {
            // Avoid allocating a JSON Value for each byte of a world snapshot.
            bytes.pop();
            bytes.extend_from_slice(br#","snapshot_payload":"#);
            serde_json::to_writer(&mut bytes, payload_bytes).map_err(|e| e.to_string())?;
            bytes.push(b'}');
        }
        Ok(bytes)
    }

    pub(crate) fn from_json_bytes(raw: &[u8]) -> Result<Self, String> {
        // Decode host checkpoints directly into Vec<u8>. Preserve the
        // generic FBEH reader for other JSON layouts.
        #[cfg(feature = "fx")]
        if raw.starts_with(br#"{"boundary_phase":"#)
            && raw[..raw.len().min(4096)]
                .windows(br#""kind":"Checkpoint""#.len())
                .any(|s| s == br#""kind":"Checkpoint""#)
        {
            return serde_json::from_slice::<fluitty_scene_api::CheckpointRecord>(raw)
                .map(Into::into)
                .map_err(|e| e.to_string());
        }
        let v: Value = serde_json::from_slice(raw).map_err(|e| e.to_string())?;
        let obj = v
            .as_object()
            .ok_or_else(|| "expected JSON object".to_string())?;
        let kind = obj
            .get("kind")
            .and_then(Value::as_str)
            .ok_or_else(|| "missing record kind".to_string())?;
        let req_u64 = |k: &str| {
            obj.get(k)
                .and_then(Value::as_u64)
                .ok_or_else(|| format!("missing u64 {k}"))
        };
        match kind {
            "StreamStart" => {
                let package_digests = obj
                    .get("package_digests")
                    .and_then(Value::as_array)
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|p| {
                                Some(WirePackageDigest {
                                    name: p.get("name")?.as_str()?.to_string(),
                                    schema_version: p
                                        .get("schema_version")
                                        .and_then(Value::as_u64)
                                        .unwrap_or(1)
                                        as u32,
                                    digest_hex: parse_digest_field(p.get("digest")),
                                })
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                let asset_digests = obj
                    .get("asset_digests")
                    .and_then(Value::as_array)
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|a| {
                                Some(WireAssetDigest {
                                    asset_id: a.get("asset_id")?.as_str()?.to_string(),
                                    kind: a
                                        .get("kind")
                                        .and_then(Value::as_str)
                                        .unwrap_or("Custom")
                                        .to_string(),
                                    version: a.get("version").and_then(Value::as_u64).unwrap_or(1)
                                        as u32,
                                    digest_hex: parse_digest_field(a.get("digest")),
                                })
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                let time_domains = obj
                    .get("time_domains")
                    .and_then(Value::as_array)
                    .map(|arr| {
                        arr.iter()
                            .map(|td| WireTimeDomain {
                                domain_id: td.get("domain_id").and_then(Value::as_u64).unwrap_or(0)
                                    as u32,
                                name: td
                                    .get("name")
                                    .and_then(Value::as_str)
                                    .unwrap_or("primary")
                                    .to_string(),
                                clock: WireClock::from_json(td.get("clock")),
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                Ok(Self::StreamStart {
                    session_id: req_u64("session_id")?,
                    timeline_id: req_u64("timeline_id")?,
                    stream_epoch: req_u64("stream_epoch")?,
                    semantics_version: u32::try_from(req_u64("engine_semantics_version")?)
                        .map_err(|_| "out-of-range engine semantics version")?,
                    package_digests,
                    asset_digests,
                    world_dims: WireWorldDims::from_json(obj.get("world_dims"))?,
                    arithmetic_policy: WireArithmeticPolicy::from_json(
                        obj.get("arithmetic_policy"),
                    ),
                    time_domains,
                    rng_algorithm: obj
                        .get("rng_algorithm")
                        .and_then(Value::as_str)
                        .unwrap_or("xoshiro256ss-splitmix64-v1")
                        .to_string(),
                    rng_seed: req_u64("rng_seed")?,
                    rng_streams: parse_rng_map(obj.get("rng_streams")),
                })
            }
            "ActiveInput" => Ok(Self::ActiveInput {
                sequence: req_u64("sequence")?,
                beat: req_u64("beat")?,
                offset_ns: req_u64("offset_ns")?,
                precision: obj
                    .get("precision")
                    .and_then(Value::as_str)
                    .unwrap_or("Nanoseconds")
                    .to_string(),
                target_json: obj
                    .get("target")
                    .map(|t| t.to_string())
                    .unwrap_or_else(|| "\"Global\"".into()),
                effective_step: req_u64("effective_step")?,
                phase_remainder: parse_u128_str(obj.get("phase_remainder")),
                payload_json: obj
                    .get("payload")
                    .map(|p| p.to_string())
                    .unwrap_or_default(),
                source_revision: obj
                    .get("source_revision")
                    .and_then(WireSourceRevision::from_json),
                atomic_group: obj.get("atomic_group").and_then(Value::as_u64),
            }),
            "Progress" => Ok(Self::Progress {
                simulation_digest: obj
                    .get("simulation_digest")
                    .map(|v| parse_digest_field(Some(v))),
                last_contiguous_seq: req_u64("last_contiguous_seq")?,
                committed_ns: req_u64("committed_ns")?,
                required_sources: obj
                    .get("required_sources")
                    .and_then(Value::as_array)
                    .map(|a| a.iter().filter_map(WireSourceRevision::from_json).collect())
                    .unwrap_or_default(),
            }),
            "Checkpoint" => Ok(Self::Checkpoint {
                cut_ns: req_u64("cut_ns")?,
                cut_tick: req_u64("cut_tick")?,
                cut_sequence: req_u64("cut_sequence")?,
                pre_boundary_input: obj
                    .get("boundary_phase")
                    .and_then(Value::as_str)
                    .is_some_and(|s| s == "PreBoundaryInput"),
                source_refs: obj
                    .get("source_refs")
                    .and_then(Value::as_array)
                    .map(|a| a.iter().filter_map(WireSourceRevision::from_json).collect())
                    .unwrap_or_default(),
                clock_phase: WireClock::from_json(obj.get("clock_phase")),
                rng_state: parse_rng_map(obj.get("rng_state")),
                simulation_digest: parse_digest_field(obj.get("simulation_digest")),
                payload_bytes: obj
                    .get("snapshot_payload")
                    .and_then(Value::as_array)
                    .map(|a| {
                        a.iter()
                            .filter_map(|x| x.as_u64().map(|n| n as u8))
                            .collect()
                    })
                    .unwrap_or_default(),
            }),
            other => Err(format!("unknown record kind {other}")),
        }
    }
}
