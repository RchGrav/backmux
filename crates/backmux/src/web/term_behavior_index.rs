//! The index reads FBEH framing only. Skip payloads by length while locating
//! checkpoints. The engine validates CRCs, metadata and state for each replay.
use std::collections::VecDeque;
use std::fs::Metadata;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::ops::Range;
use std::os::unix::fs::MetadataExt;
use std::sync::Mutex;

const BEAT_NS: u64 = 62_500_000;
const PAGE: u64 = 8 << 20;
const MAX_WINDOW: u64 = 64 << 20;
const CHECKPOINTS: usize = 4096;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Invalid,
    Lagging,
    Conflict,
    TooLarge,
}

use Error::Invalid;
type Result<T> = std::result::Result<T, Error>;

struct Reader<'a, T> {
    file: BufReader<&'a mut T>,
    pos: u64,
    end: u64,
}

impl<'a, T: Read + Seek> Reader<'a, T> {
    fn new(file: &'a mut T, start: u64, end: u64) -> Result<Self> {
        file.seek(SeekFrom::Start(start))
            .map_err(|_| Error::Conflict)?;
        Ok(Self {
            file: BufReader::with_capacity(128, file),
            pos: start,
            end,
        })
    }

    fn take<const N: usize>(&mut self) -> Result<[u8; N]> {
        if N as u64 > self.end - self.pos {
            return Err(Error::Conflict);
        }
        let mut bytes = [0; N];
        self.file
            .read_exact(&mut bytes)
            .map_err(|_| Error::Conflict)?;
        self.pos += N as u64;
        Ok(bytes)
    }

    fn skip(&mut self, count: u64) -> Result<()> {
        if count > self.end - self.pos {
            return Err(Error::Conflict);
        }
        self.file
            .seek_relative(count.try_into().map_err(|_| Invalid)?)
            .map_err(|_| Invalid)?;
        self.pos += count;
        Ok(())
    }

    fn varint(&mut self) -> Result<u64> {
        let mut n = 0;
        for shift in (0..64).step_by(7) {
            let [byte] = self.take()?;
            if shift == 63 && byte > 1 {
                return Err(Invalid);
            }
            n |= u64::from(byte & 127) << shift;
            if byte < 128 {
                return Ok(n);
            }
        }
        Err(Invalid)
    }

    fn delta(&mut self, base: u64) -> Result<u64> {
        let n = self.varint()?;
        base.checked_add_signed((n >> 1) as i64 ^ -((n & 1) as i64))
            .ok_or(Invalid)
    }

    // Several beats can share one dictionary. Never split them across pages.
    fn chunk(&mut self) -> Result<Chunk> {
        self.chunk_through(None)?.ok_or(Invalid)
    }

    // A covering progress record may be followed by co-timed inputs.
    // Peek only the next record header before stopping at a later instant.
    fn chunk_through(&mut self, target: Option<u64>) -> Result<Option<Chunk>> {
        let start = self.pos;
        if self.take::<6>()? != *b"FBEH\x01\x00" {
            return Err(Invalid);
        }
        let stream = (self.varint()?, self.varint()?);
        let (mut beat, mut seq) = (0, 0);
        let mut first = None;
        let mut contiguous = true;
        loop {
            let len = self.varint()?;
            let frame_end = self.pos.checked_add(len).ok_or(Invalid)?;
            if frame_end > self.end || self.end - frame_end < 4 {
                return Err(Error::Conflict);
            }
            beat = self.delta(beat)?;
            let mut offset = 0;
            for _ in 0..self.varint()? {
                let next = self.delta(seq)?;
                offset = self.delta(offset)?;
                let [tag, mode] = self.take()?;
                if first.is_none() {
                    let ns = beat
                        .checked_mul(BEAT_NS)
                        .and_then(|n| n.checked_add(offset))
                        .ok_or(Invalid)?;
                    if target.is_some_and(|target| ns > target) {
                        return Ok(None);
                    }
                    first = Some((next, tag, ns));
                } else if seq.checked_add(1) != Some(next) {
                    contiguous = false;
                }
                seq = next;
                self.varint()?; // payload dictionary ID
                match mode {
                    0 => {
                        let len = self.varint()?;
                        self.skip(len)?;
                    }
                    1 => {}
                    _ => return Err(Invalid),
                }
            }
            if self.pos != frame_end {
                return Err(Invalid);
            }
            self.skip(4)?; // CRC
            if self.pos == self.end {
                break;
            }
            let magic = self.take::<4>()?;
            self.file.seek_relative(-4).map_err(|_| Invalid)?;
            self.pos -= 4;
            if magic == *b"FBEH" {
                break;
            }
        }
        let (first, tag, ns) = first.ok_or(Invalid)?;
        Ok(Some(Chunk {
            span: start..self.pos,
            stream,
            first,
            last: seq,
            contiguous,
            tag,
            ns,
        }))
    }
}

struct Chunk {
    span: Range<u64>,
    stream: (u64, u64),
    first: u64,
    last: u64,
    contiguous: bool,
    tag: u8,
    ns: u64,
}

struct Checkpoint {
    ns: u64,
    start: u64,
    sequence: u64,
}

#[derive(Default)]
struct Index {
    scanned: u64,
    sealed: bool,
    file_len: u64,
    modified: (i64, i64),
    stream: (u64, u64),
    header: Range<u64>,
    last: u64,
    checkpoints: VecDeque<Checkpoint>,
    // Recent progress positions avoid even a header walk for live playback.
    progress: VecDeque<(u64, u64)>,
    contiguous: bool,
}

impl Index {
    fn extend(
        &mut self,
        file: &mut (impl Read + Seek),
        end: u64,
        target: u64,
        stream: Option<Key>,
    ) -> Result<()> {
        let mut reader = Reader::new(file, self.scanned, end)?;
        while reader.pos < end {
            let horizon = self
                .progress
                .back()
                .map(|&(ns, _)| ns)
                .filter(|_| stream.is_none_or(|key| key == self.stream));
            if horizon.is_some_and(|ns| ns > target || (ns == target && self.sealed)) {
                break;
            }
            let Some(c) = reader.chunk_through(horizon.filter(|&ns| ns == target))? else {
                self.sealed = true;
                break;
            };
            self.sealed = false;
            if c.tag == 0 && c.first == 1 {
                // A new recording can restart its clock at zero. It does
                // not extend the previous session's exact final cut.
                if stream == Some(self.stream) && !self.header.is_empty() {
                    self.sealed = true;
                    break;
                }
                self.stream = c.stream;
                self.header = c.span.clone();
                self.last = 0;
                self.contiguous = true;
                self.checkpoints.clear();
                self.progress.clear();
            }
            self.contiguous &= c.contiguous
                && self.stream == c.stream
                && self.last.checked_add(1) == Some(c.first);
            if self.contiguous && c.tag == 3 {
                if self.checkpoints.back().is_some_and(|cp| cp.ns > c.ns) {
                    return Err(Invalid);
                }
                if self.checkpoints.len() == CHECKPOINTS {
                    self.checkpoints.pop_front();
                }
                self.checkpoints.push_back(Checkpoint {
                    ns: c.ns,
                    start: c.span.start,
                    sequence: c.first,
                });
            }
            if self.contiguous && matches!(c.tag, 2 | 3) {
                if self.progress.back().is_some_and(|&(ns, _)| ns == c.ns) {
                    self.progress.pop_back();
                }
                if self.progress.len() == 8192 {
                    self.progress.pop_front();
                }
                self.progress.push_back((c.ns, c.span.end));
            } else if let Some((ns, end)) = self.progress.back_mut() {
                // Co-timed inputs can follow an explicit progress marker.
                if self.contiguous && c.ns == *ns && c.span.start == *end {
                    *end = c.span.end;
                }
            }
            self.last = c.last;
            self.scanned = c.span.end;
        }
        if stream.is_some_and(|key| key != self.stream) {
            return Err(Invalid);
        }
        Ok(())
    }

    fn window(
        &self,
        file: &mut (impl Read + Seek),
        target: u64,
        end: u64,
    ) -> Result<(Range<u64>, u64)> {
        let next = self
            .checkpoints
            .partition_point(|cp| cp.ns <= target && cp.start < end);
        let cp = self
            .checkpoints
            .get(next.checked_sub(1).ok_or(Invalid)?)
            .ok_or(Invalid)?;
        let end = self
            .checkpoints
            .get(next)
            .map_or(end, |next| next.start.min(end));
        // Bound the suffix through its first covering progress, including
        // a later input at that exact timestamp. Older cuts need only the
        // headers of the selected checkpoint interval.
        let through = if self.progress.front().is_some_and(|&(ns, _)| ns <= target) {
            let i = self.progress.partition_point(|&(ns, _)| ns < target);
            self.progress
                .range(i..)
                .find_map(|&(_, pos)| (pos > cp.start).then_some(pos.min(end)))
                .unwrap_or(end)
        } else {
            let mut reader = Reader::new(file, cp.start, end)?;
            let mut through = None;
            while reader.pos < end {
                let c = reader.chunk()?;
                if through.is_some() && c.ns > target {
                    break;
                }
                if matches!(c.tag, 2 | 3) && c.ns >= target || through.is_some() {
                    through = Some(reader.pos);
                }
            }
            through.unwrap_or(end)
        };
        Ok((cp.start..through, cp.sequence))
    }
}

// Retain offsets only. Move the index out of the cache while extending it so
// readers cannot wait on another track's disk I/O under a lock.
type Key = (u64, u64);
type FileKey = (u64, u64, Option<std::time::SystemTime>, Option<Key>);
static INDEXES: Mutex<VecDeque<(FileKey, Index)>> = Mutex::new(VecDeque::new());

fn append_range(
    file: &mut (impl Read + Seek),
    span: Range<u64>,
    bytes: &mut Vec<u8>,
) -> Result<()> {
    let len = span.end.checked_sub(span.start).ok_or(Invalid)?;
    if len > MAX_WINDOW - bytes.len() as u64 {
        return Err(Error::TooLarge);
    }
    let offset = bytes.len();
    bytes.resize(offset + len as usize, 0);
    file.seek(SeekFrom::Start(span.start))
        .and_then(|_| file.read_exact(&mut bytes[offset..]))
        .map_err(|_| Error::Conflict)
}

/// Return the first StreamStart without touching the rest of the archive.
pub fn header(file: &mut (impl Read + Seek), end: u64) -> Result<Range<u64>> {
    let c = Reader::new(file, 0, end)?.chunk()?;
    if c.tag != 0 || c.first != 1 || !c.contiguous {
        return Err(Invalid);
    }
    Ok(c.span)
}

/// Browser bootstrap may only receive the isolated StreamStart. Never
/// expose a checkpoint or an unbounded packet as timeline metadata.
pub fn start_packet(file: &mut (impl Read + Seek), end: u64) -> Result<Range<u64>> {
    let c = Reader::new(file, 0, end)?.chunk()?;
    if c.tag != 0 || c.first != 1 || c.last != 1 || !c.contiguous {
        return Err(Invalid);
    }
    if c.span.end > 65536 {
        return Err(Error::TooLarge);
    }
    Ok(c.span)
}

/// Select the stream header, nearest verified checkpoint and covering suffix.
/// On subsequent seeks only newly relevant chunk headers extend the index.
pub fn ranges(
    file: &mut (impl Read + Seek),
    meta: &Metadata,
    end: u64,
    target: u64,
    stream: Option<Key>,
) -> Result<(Range<u64>, Range<u64>, u64)> {
    if end > meta.len() {
        return Err(Error::Conflict);
    }
    let key = (meta.dev(), meta.ino(), meta.created().ok(), stream);
    let modified = (meta.mtime(), meta.mtime_nsec());
    let mut cache = INDEXES.lock().map_err(|_| Invalid)?;
    let live = target == u64::MAX && stream.is_none();
    // After a live directory request the paired frame names its stream.
    // Reuse that index when the whole requested prefix is already covered.
    let (key, mut index) = cache
        .iter()
        .position(|(k, i)| {
            let matches_live = k.3.is_none()
                && (k.0, k.1, k.2) == (key.0, key.1, key.2)
                && stream == Some(i.stream)
                && i.scanned >= end;
            (*k == key || matches_live)
                && i.header.end <= end
                && (live
                    || i.checkpoints
                        .front()
                        .is_some_and(|cp| cp.ns <= target && cp.start < end))
                && (meta.len() > i.file_len || (meta.len() == i.file_len && modified == i.modified))
        })
        .and_then(|i| cache.remove(i))
        .unwrap_or_else(|| (key, Index::default()));
    drop(cache);
    let covered = index
        .progress
        .back()
        .is_some_and(|&(ns, _)| ns > target || (ns == target && index.sealed));
    if index.scanned < end && !covered {
        index.extend(file, end, target, stream)?;
    }
    index.file_len = meta.len();
    index.modified = modified;
    // Inputs may precede the progress record that commits them. Hold them
    // for the next append instead of preparing an uncommitted frame.
    let selected = if live {
        index
            .progress
            .back()
            .filter(|_| index.contiguous)
            .map(|&(ns, _)| ns)
            .ok_or(Error::Lagging)
    } else {
        Ok(target)
    };
    let window = selected.and_then(|ns| index.window(file, ns, end.min(index.scanned)));
    let header = index.header.clone();
    // Bound the cache to 16 active recordings with 4096 offsets each.
    {
        let mut cache = INDEXES.lock().map_err(|_| Invalid)?;
        cache.retain(|(k, _)| *k != key);
        if cache.len() == 16 {
            cache.pop_front();
        }
        cache.push_back((key, index));
    }
    let (span, sequence) = window?;
    Ok((header, span, sequence))
}

pub fn read_ranges(
    file: &mut (impl Read + Seek),
    header: Range<u64>,
    span: Range<u64>,
) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    append_range(file, header, &mut bytes)?;
    append_range(file, span, &mut bytes)?;
    Ok(bytes)
}

#[cfg(test)]
fn replay(
    file: &mut (impl Read + Seek),
    meta: &Metadata,
    end: u64,
    target: u64,
) -> Result<(Vec<u8>, Option<u64>)> {
    let (header, span, sequence) = ranges(file, meta, end, target, None)?;
    Ok((read_ranges(file, header, span)?, Some(sequence)))
}

pub fn page(file: &mut (impl Read + Seek), start: u64, end: u64) -> Result<Vec<u8>> {
    if start > end {
        return Err(Error::Conflict);
    }
    let mut through = end;
    if end - start > PAGE {
        let mut reader = Reader::new(file, start, end)?;
        through = start;
        while reader.pos < end {
            let chunk = reader.chunk()?;
            if through > start && chunk.span.end - start > PAGE {
                break;
            }
            through = chunk.span.end;
            if through - start >= PAGE {
                break;
            }
        }
    }
    let mut bytes = Vec::new();
    append_range(file, start..through, &mut bytes)?;
    Ok(bytes)
}

#[cfg(test)]
#[path = "term_behavior_tests.rs"]
mod tests;
