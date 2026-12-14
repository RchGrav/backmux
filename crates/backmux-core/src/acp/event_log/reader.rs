//! A segment stays open for the whole request. Reading a session marker
//! and its events must refer to the same file even across a path replacement.
use super::{open_read, AcpError, EventRecord};
use std::{
    fs::File,
    io::{self, BufRead, BufReader, Seek, SeekFrom},
    os::unix::fs::FileExt,
    path::Path,
};

pub(crate) struct Segment<'p> {
    path: &'p Path,
    file: File,
}

impl<'p> Segment<'p> {
    pub(crate) fn open(path: &'p Path) -> Result<Option<Self>, AcpError> {
        match open_read(path) {
            Ok(file) => Ok(Some(Self { path, file })),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(AcpError::Io(format!(
                "failed to read event log {}: {e}",
                path.display()
            ))),
        }
    }

    pub(crate) fn session_id(&mut self) -> Result<Option<String>, AcpError> {
        let mut id = None;
        self.stream(0, |record| {
            id = record.session_marker().map(str::to_owned);
            id.is_none()
        })?;
        Ok(id)
    }

    pub(crate) fn stream(
        &mut self,
        after: u64,
        mut visit: impl FnMut(EventRecord) -> bool,
    ) -> Result<(), AcpError> {
        let error = |e| {
            AcpError::Io(format!(
                "failed reading event log {}: {e}",
                self.path.display()
            ))
        };
        let offset = if after == 0 {
            0
        } else {
            lower_bound(&self.file, after)
        };
        let mut reader = BufReader::new(&self.file);
        reader.seek(SeekFrom::Start(offset)).map_err(error)?;
        // A crash can interrupt a multibyte character. A damaged line does
        // not hide complete records before it or after the next restart.
        let mut line = Vec::new();
        loop {
            line.clear();
            if reader.read_until(b'\n', &mut line).map_err(error)? == 0 {
                break;
            }
            if let Ok(record) = serde_json::from_slice::<EventRecord>(&line) {
                if record.seq > after && !visit(record) {
                    break;
                }
            }
        }
        Ok(())
    }
}

// The segment writer assigns increasing sequence numbers, including after
// recovery. A cursor need not name an existing record. Only skip past a
// complete record at or before the cursor. The final scan runs to the live
// end of the file, independently of the upper bound used for seeking.
fn lower_bound(file: &File, after: u64) -> u64 {
    let Ok(metadata) = file.metadata() else {
        return 0;
    };
    let (mut low, mut high) = (0, metadata.len());
    let mut buf = [0; 8192];
    while high - low > 2 * buf.len() as u64 {
        let mid = low + (high - low) / 2;
        let Ok(n) = file.read_at(&mut buf, mid) else {
            break;
        };
        match sample(&buf[..n]) {
            Some((seq, len)) if seq <= after => low = mid + len as u64,
            // A large tool result or damaged record can span the entire
            // sample. Narrow the search to the earlier part in that case.
            _ => high = mid,
        }
    }
    low
}

fn sample(bytes: &[u8]) -> Option<(u64, usize)> {
    // The first line may start before the sample. The last may be incomplete.
    let mut lines = bytes.split_inclusive(|&b| b == b'\n');
    let mut end = lines.next()?.len();
    for line in lines {
        end += line.len();
        if !line.ends_with(b"\n") {
            break;
        }
        if let Ok(record) = serde_json::from_slice::<EventRecord>(line) {
            if record.seq > 0 {
                return Some((record.seq, end));
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::acp::event_log::EventDir;
    use serde_json::json;
    use std::{fs, io::Write};

    fn record(seq: u64) -> EventRecord {
        EventRecord {
            seq,
            ts_ms: seq,
            dir: EventDir::A2c,
            msg: json!({"text":"x".repeat(if seq==3001 {50000} else {65})}),
        }
    }

    #[test]
    fn seek_matches_a_full_scan_across_gaps_corrupt_lines_and_a_large_event() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("events.1");
        let mut file = File::create(&path).unwrap();
        let mut expected = vec![];
        for seq in (1..7000).step_by(3) {
            if seq % 31 == 0 {
                file.write_all(b"{bad}\n").unwrap();
            }
            let r = record(seq);
            writeln!(file, "{}", json!(r)).unwrap();
            expected.push(r);
        }
        file.write_all(b"{\"seq\":7001,\"msg\":\"\xe2").unwrap();
        let mut reader = Segment::open(&path).unwrap().unwrap();
        assert!(lower_bound(&reader.file, 6900) > reader.file.metadata().unwrap().len() / 2);
        for after in [
            0,
            1,
            4,
            600,
            2999,
            3000,
            3001,
            3002,
            4273,
            6520,
            6997,
            6998,
            7000,
            u64::MAX,
        ] {
            let mut found = vec![];
            reader
                .stream(after, |r| {
                    found.push(r);
                    found.len() < 75
                })
                .unwrap();
            let want = expected.iter().filter(|r| r.seq > after).take(75);
            assert!(found.iter().eq(want), "cursor {after}");
        }
    }

    #[test]
    fn marker_and_page_share_one_file_but_a_new_request_sees_the_replacement() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("events.1");
        let write = |sid: &str, seq| {
            let marker = EventRecord {
                dir: EventDir::Broker,
                msg: json!({"type":"session_started","sessionId":sid}),
                ..record(1)
            };
            fs::write(
                &path,
                format!("{}\n{}\n", json!(marker), json!(record(seq))),
            )
            .unwrap();
        };
        write("first", 2);
        let mut reader = Segment::open(&path).unwrap().unwrap();
        assert_eq!(reader.session_id().unwrap().as_deref(), Some("first"));
        fs::rename(&path, dir.path().join("old")).unwrap();
        write("other", 3);
        let mut seen = vec![];
        reader
            .stream(1, |r| {
                seen.push(r.seq);
                true
            })
            .unwrap();
        assert_eq!(seen, [2]);
        let mut current = Segment::open(&path).unwrap().unwrap();
        assert_eq!(current.session_id().unwrap().as_deref(), Some("other"));
    }
}
