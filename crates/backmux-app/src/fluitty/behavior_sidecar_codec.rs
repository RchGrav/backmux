//! Beat-grouped, delta-coded binary codec for Backmux's `<id>.fbeh` behavioral sidecar
//! and live multiplexed channel (`TIMING.md` §T2, `#189`).
//!
//! Wire-identical to `fluitty_scene_api::behavior_codec` (`FBEH v1`): sequence-ordered beat
//! frames with lossless signed zigzag varints for `beat_delta`, `seq_delta`, and `offset_delta`
//! (never clamping negative deltas when offset order differs from committed sequence order).
use super::{OrderedSidecarRecord, SidecarKey, SidecarRecord, SIDECAR_MAGIC, SIDECAR_VERSION};
use std::collections::{BTreeMap, HashMap};

pub fn encode_sidecar_chunk(
    session_id: u64,
    stream_epoch: u64,
    records: &[OrderedSidecarRecord],
) -> Result<Vec<u8>, String> {
    if records.is_empty() {
        return Ok(Vec::new());
    }
    let mut by_beat: BTreeMap<u64, Vec<&OrderedSidecarRecord>> = BTreeMap::new();
    for r in records {
        by_beat.entry(r.beat).or_default().push(r);
    }
    let mut out = Vec::new();
    out.extend_from_slice(&SIDECAR_MAGIC);
    out.extend_from_slice(&SIDECAR_VERSION.to_le_bytes());
    put_varint(&mut out, session_id);
    put_varint(&mut out, stream_epoch);
    let mut last_beat = 0u64;
    let mut last_seq = 0u64;
    let mut dict: HashMap<Vec<u8>, u32> = HashMap::new();
    let mut next_pid = 1u32;

    for (beat, mut list) in by_beat {
        list.sort_by_key(|r| r.key.sequence);
        let mut frame = Vec::new();
        let beat_delta = (beat as i128 - last_beat as i128) as i64;
        put_svarint(&mut frame, beat_delta);
        last_beat = beat;
        put_varint(&mut frame, list.len() as u64);
        let mut prev_off = 0u64;
        for r in list {
            let seq_delta = (r.key.sequence as i128 - last_seq as i128) as i64;
            put_svarint(&mut frame, seq_delta);
            last_seq = r.key.sequence;
            let off_delta = (r.offset_ns as i128 - prev_off as i128) as i64;
            put_svarint(&mut frame, off_delta);
            prev_off = r.offset_ns;
            frame.push(r.record.tag());
            let raw = r.record.to_json_bytes()?;
            if let Some(&pid) = dict.get(&raw) {
                frame.push(1);
                put_varint(&mut frame, u64::from(pid));
            } else {
                let pid = next_pid;
                next_pid = next_pid.saturating_add(1);
                frame.push(0);
                put_varint(&mut frame, u64::from(pid));
                put_varint(&mut frame, raw.len() as u64);
                frame.extend_from_slice(&raw);
                if records.len() > 1 {
                    dict.insert(raw, pid);
                }
            }
        }
        let crc = crc32_ieee(&frame);
        put_varint(&mut out, frame.len() as u64);
        out.extend_from_slice(&frame);
        out.extend_from_slice(&crc.to_le_bytes());
    }
    Ok(out)
}

#[cfg(all(test, feature = "web"))]
thread_local! {
    pub(crate) static DECODED: std::cell::Cell<(usize, usize)> = const { std::cell::Cell::new((0, 0)) };
}

/// Decode one or more concatenated `FBEH v1` chunks/packets into deduplicated ordered records.
pub fn decode_sidecar_chunks(bytes: &[u8]) -> Result<Vec<OrderedSidecarRecord>, String> {
    #[cfg(all(test, feature = "web"))]
    DECODED.with(|c| c.set((c.get().0 + bytes.len(), c.get().1)));
    let mut map: BTreeMap<SidecarKey, OrderedSidecarRecord> = BTreeMap::new();
    let mut pos = 0usize;
    while pos < bytes.len() {
        if pos + 6 > bytes.len() || bytes[pos..pos + 4] != SIDECAR_MAGIC {
            return Err("invalid sidecar magic".into());
        }
        #[cfg(all(test, feature = "web"))]
        DECODED.with(|c| c.set((c.get().0, c.get().1 + 1)));
        let ver = u16::from_le_bytes([bytes[pos + 4], bytes[pos + 5]]);
        if ver != SIDECAR_VERSION {
            return Err(format!("unsupported sidecar version {ver}"));
        }
        pos += 6;
        let session_id = get_varint(bytes, &mut pos)?;
        let stream_epoch = get_varint(bytes, &mut pos)?;
        let mut last_beat = 0u64;
        let mut last_seq = 0u64;
        let mut dict: HashMap<u32, &[u8]> = HashMap::new();
        while pos < bytes.len() && !(pos + 4 <= bytes.len() && bytes[pos..pos + 4] == SIDECAR_MAGIC)
        {
            let flen = get_varint(bytes, &mut pos)? as usize;
            if bytes.len() - pos < 4 || flen > bytes.len() - pos - 4 {
                return Err("truncated sidecar frame".into());
            }
            let frame = &bytes[pos..pos + flen];
            let crc = u32::from_le_bytes(bytes[pos + flen..pos + flen + 4].try_into().unwrap());
            if crc32_ieee(frame) != crc {
                return Err("sidecar frame checksum mismatch".into());
            }
            pos += flen + 4;
            let mut fp = 0usize;
            last_beat = apply_signed_delta(last_beat, get_svarint(frame, &mut fp)?)?;
            let count = get_varint(frame, &mut fp)? as usize;
            let mut prev_off = 0u64;
            for _ in 0..count {
                last_seq = apply_signed_delta(last_seq, get_svarint(frame, &mut fp)?)?;
                let offset_ns = apply_signed_delta(prev_off, get_svarint(frame, &mut fp)?)?;
                prev_off = offset_ns;
                if fp + 2 > frame.len() {
                    return Err("truncated sidecar record header".into());
                }
                let tag = frame[fp];
                let mode = frame[fp + 1];
                fp += 2;
                let payload = match mode {
                    0 => {
                        let pid = get_varint(frame, &mut fp)? as u32;
                        let plen = get_varint(frame, &mut fp)? as usize;
                        if plen > frame.len() - fp {
                            return Err("truncated sidecar payload".into());
                        }
                        let raw = &frame[fp..fp + plen];
                        fp += plen;
                        dict.insert(pid, raw);
                        raw
                    }
                    1 => {
                        let pid = get_varint(frame, &mut fp)? as u32;
                        *dict
                            .get(&pid)
                            .ok_or_else(|| format!("unknown payload ref {pid}"))?
                    }
                    _ => return Err("invalid payload encoding mode".into()),
                };
                let record = SidecarRecord::from_json_bytes(payload)?;
                if record.tag() != tag {
                    return Err("record tag mismatch".into());
                }
                let key = SidecarKey {
                    session_id,
                    stream_epoch,
                    sequence: last_seq,
                };
                map.entry(key).or_insert(OrderedSidecarRecord {
                    key,
                    beat: last_beat,
                    offset_ns,
                    record,
                });
            }
        }
    }
    Ok(map.into_values().collect())
}

fn put_varint(out: &mut Vec<u8>, mut v: u64) {
    while v >= 0x80 {
        out.push(((v as u8) & 0x7F) | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

fn get_varint(data: &[u8], pos: &mut usize) -> Result<u64, String> {
    let mut out = 0u64;
    let mut shift = 0u32;
    loop {
        let b = *data.get(*pos).ok_or_else(|| "unexpected eof".to_string())?;
        *pos += 1;
        if shift == 63 && b > 1 {
            return Err("varint overflow".into());
        }
        out |= u64::from(b & 0x7F) << shift;
        if (b & 0x80) == 0 {
            return Ok(out);
        }
        shift += 7;
        if shift >= 64 {
            return Err("varint overflow".into());
        }
    }
}

fn put_svarint(out: &mut Vec<u8>, v: i64) {
    let zz = ((v << 1) ^ (v >> 63)) as u64;
    put_varint(out, zz);
}

fn get_svarint(data: &[u8], pos: &mut usize) -> Result<i64, String> {
    let zz = get_varint(data, pos)?;
    Ok(((zz >> 1) as i64) ^ -((zz & 1) as i64))
}

fn apply_signed_delta(base: u64, delta: i64) -> Result<u64, String> {
    let next = (base as i128) + (delta as i128);
    u64::try_from(next).map_err(|_| "negative signed delta underflow".to_string())
}

fn crc32_ieee(bytes: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in bytes {
        crc ^= u32::from(b);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}
