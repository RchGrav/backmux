//! Beat-grouped, delta-coded binary codec for Backmux's `<id>.fbeh` behavioral sidecar
//! and live multiplexed channel (`TIMING.md` §T2, `#189`).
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
        list.sort_by_key(|r| (r.offset_ns, r.key.sequence));
        let mut frame = Vec::new();
        put_varint(&mut frame, beat.saturating_sub(last_beat));
        last_beat = beat;
        put_varint(&mut frame, list.len() as u64);
        let mut prev_off = 0u64;
        for r in list {
            put_varint(&mut frame, r.key.sequence.saturating_sub(last_seq));
            last_seq = r.key.sequence;
            put_varint(&mut frame, r.offset_ns.saturating_sub(prev_off));
            prev_off = r.offset_ns;
            frame.push(r.record.tag());
            let raw = r.record.to_json_bytes()?;
            if let Some(&pid) = dict.get(&raw) {
                frame.push(1);
                put_varint(&mut frame, u64::from(pid));
            } else {
                let pid = next_pid;
                next_pid = next_pid.saturating_add(1);
                dict.insert(raw.clone(), pid);
                frame.push(0);
                put_varint(&mut frame, u64::from(pid));
                put_varint(&mut frame, raw.len() as u64);
                frame.extend_from_slice(&raw);
            }
        }
        let crc = crc32_ieee(&frame);
        put_varint(&mut out, frame.len() as u64);
        out.extend_from_slice(&frame);
        out.extend_from_slice(&crc.to_le_bytes());
    }
    Ok(out)
}

/// Decode one or more concatenated sidecar chunks/packets into deduplicated ordered records.
pub fn decode_sidecar_chunks(bytes: &[u8]) -> Result<Vec<OrderedSidecarRecord>, String> {
    let mut map: BTreeMap<SidecarKey, OrderedSidecarRecord> = BTreeMap::new();
    let mut pos = 0usize;
    while pos < bytes.len() {
        if pos + 6 > bytes.len() || bytes[pos..pos + 4] != SIDECAR_MAGIC {
            return Err("invalid sidecar magic".into());
        }
        let ver = u16::from_le_bytes([bytes[pos + 4], bytes[pos + 5]]);
        if ver != SIDECAR_VERSION {
            return Err(format!("unsupported sidecar version {ver}"));
        }
        pos += 6;
        let session_id = get_varint(bytes, &mut pos)?;
        let stream_epoch = get_varint(bytes, &mut pos)?;
        let mut last_beat = 0u64;
        let mut last_seq = 0u64;
        let mut dict: HashMap<u32, Vec<u8>> = HashMap::new();
        while pos < bytes.len() && !(pos + 4 <= bytes.len() && bytes[pos..pos + 4] == SIDECAR_MAGIC)
        {
            let flen = get_varint(bytes, &mut pos)? as usize;
            if pos + flen + 4 > bytes.len() {
                return Err("truncated sidecar frame".into());
            }
            let frame = &bytes[pos..pos + flen];
            let crc = u32::from_le_bytes(bytes[pos + flen..pos + flen + 4].try_into().unwrap());
            if crc32_ieee(frame) != crc {
                return Err("sidecar frame checksum mismatch".into());
            }
            pos += flen + 4;
            let mut fp = 0usize;
            last_beat = last_beat.saturating_add(get_varint(frame, &mut fp)?);
            let count = get_varint(frame, &mut fp)? as usize;
            let mut prev_off = 0u64;
            for _ in 0..count {
                last_seq = last_seq.saturating_add(get_varint(frame, &mut fp)?);
                let offset_ns = prev_off.saturating_add(get_varint(frame, &mut fp)?);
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
                        if fp + plen > frame.len() {
                            return Err("truncated sidecar payload".into());
                        }
                        let raw = frame[fp..fp + plen].to_vec();
                        fp += plen;
                        dict.insert(pid, raw.clone());
                        raw
                    }
                    1 => {
                        let pid = get_varint(frame, &mut fp)? as u32;
                        dict.get(&pid)
                            .ok_or_else(|| format!("unknown payload ref {pid}"))?
                            .clone()
                    }
                    _ => return Err("invalid payload encoding mode".into()),
                };
                let record = SidecarRecord::from_json_bytes(&payload)?;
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
