use crate::behavior_index as index;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};

/// Count data read from the underlying file, including buffered read-ahead.
struct Meter {
    file: File,
    bytes: usize,
}

impl Read for Meter {
    fn read(&mut self, dst: &mut [u8]) -> std::io::Result<usize> {
        let n = self.file.read(dst)?;
        self.bytes += n;
        Ok(n)
    }
}

impl Seek for Meter {
    fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
        self.file.seek(pos)
    }
}

fn varint(out: &mut Vec<u8>, mut n: u64) {
    while n >= 128 {
        out.push(n as u8 | 128);
        n >>= 7;
    }
    out.push(n as u8);
}

// Framing-only fixtures. Leave a sparse hole for skipped payloads. CRC and
// JSON checks belong to the engine decoder exercised by real replay probes.
fn chunk(file: &mut File, seq: u64, tag: u8, beat: u64, payload: u64) -> u64 {
    chunk_at(file, seq, tag, beat * 62_500_000, payload)
}

fn chunk_at(file: &mut File, seq: u64, tag: u8, ns: u64, payload: u64) -> u64 {
    let mut header = b"FBEH\x01\x00\x2a\x01".to_vec();
    let mut frame = Vec::new();
    varint(&mut frame, (ns / 62_500_000) * 2);
    frame.push(1);
    varint(&mut frame, seq * 2);
    varint(&mut frame, (ns % 62_500_000) * 2);
    frame.extend([tag, 0, 1]);
    varint(&mut frame, payload);
    varint(&mut header, frame.len() as u64 + payload);
    file.write_all(&header).unwrap();
    file.write_all(&frame).unwrap();
    file.seek(SeekFrom::Current(payload as i64)).unwrap();
    file.write_all(&[0; 4]).unwrap();
    file.stream_position().unwrap()
}

#[test]
fn behavior_tails_and_indexed_replay_skip_old_payloads_and_reuse_offsets() {
    const BEAT: u64 = 62_500_000;
    let mut file = tempfile::tempfile().unwrap();
    let header = chunk(&mut file, 1, 0, 0, 128);
    for seq in 2..20 {
        chunk(&mut file, seq, 3, seq, 4 << 20);
    }
    let checkpoint = file.stream_position().unwrap();
    assert!(checkpoint > 64 << 20);
    chunk(&mut file, 20, 3, 20, 100);
    let after = chunk(&mut file, 21, 2, 21, 10);
    let through = chunk(&mut file, 22, 1, 21, 5);
    let end = chunk(&mut file, 23, 2, 22, 512);
    let mut reader = Meter { file, bytes: 0 };
    let tail = index::page(&mut reader, after, end).unwrap();
    assert_eq!(reader.bytes as u64, end - after);
    assert_eq!(reader.bytes, tail.len());
    eprintln!("archive {end}, tail {} bytes", reader.bytes);

    reader.bytes = 0;
    let meta = reader.file.metadata().unwrap();
    let (bytes, sequence) = index::replay(&mut reader, &meta, end, 21 * BEAT).unwrap();
    assert_eq!(sequence, Some(20));
    assert_eq!(bytes.len() as u64, header + through - checkpoint);
    eprintln!("cold index and replay {} bytes", reader.bytes);
    assert!(reader.bytes < 256 * 1024);
    reader.bytes = 0;
    let (repeated, _) = index::replay(&mut reader, &meta, end, 21 * BEAT).unwrap();
    assert_eq!(repeated, bytes);
    eprintln!("warm replay {} bytes", reader.bytes);
    assert_eq!(reader.bytes, bytes.len());

    // Extend through the previous live edge before measuring append work.
    let (edge, _) = index::replay(&mut reader, &meta, end, 22 * BEAT).unwrap();
    assert_eq!(edge.len() as u64, header + end - checkpoint);
    reader.file.seek(SeekFrom::End(0)).unwrap();
    let grown = chunk(&mut reader.file, 24, 2, 23, 62);
    let meta = reader.file.metadata().unwrap();
    reader.bytes = 0;
    let (latest, _) = index::replay(&mut reader, &meta, grown, 23 * BEAT).unwrap();
    assert_eq!(latest.len() as u64, header + grown - checkpoint);
    eprintln!("extended index and replay {} bytes", reader.bytes);
    assert_eq!(reader.bytes as u64, latest.len() as u64 + grown - end);
    reader.bytes = 0;
    let (reverse, _) = index::replay(&mut reader, &meta, grown, 20 * BEAT).unwrap();
    assert!(reverse.len() < bytes.len());
    assert_eq!(reader.bytes, reverse.len());
    // Multiple progress records at one instant must not hide a trailing input.
    reader.file.seek(SeekFrom::End(0)).unwrap();
    chunk(&mut reader.file, 25, 2, 23, 16);
    let same_ns = chunk(&mut reader.file, 26, 1, 23, 10);
    let meta = reader.file.metadata().unwrap();
    let (coincident, _) = index::replay(&mut reader, &meta, same_ns, 23 * BEAT).unwrap();
    assert_eq!(coincident.len() as u64, header + same_ns - checkpoint);
    // A slower client still using the previous prefix cannot see the append.
    reader.bytes = 0;
    let (older, _) = index::replay(&mut reader, &meta, end, 22 * BEAT).unwrap();
    assert_eq!(older.len() as u64, header + end - checkpoint);
    assert_eq!(reader.bytes, older.len());
}

#[test]
fn behavior_pages_keep_complete_chunks_and_do_not_authorize_gaps() {
    let mut file = tempfile::tempfile().unwrap();
    chunk(&mut file, 1, 0, 0, 128);
    let page_end = chunk(&mut file, 2, 3, 0, 5 << 20);
    let end = chunk(&mut file, 4, 3, 7, 5 << 20);
    assert_eq!(
        index::page(&mut file, 0, end).unwrap().len() as u64,
        page_end
    );
    assert_eq!(
        index::page(&mut file, page_end, end).unwrap().len() as u64,
        end - page_end
    );
    let meta = file.metadata().unwrap();
    let (_, sequence) = index::replay(&mut file, &meta, end, 8 * 62_500_000).unwrap();
    assert_eq!(
        sequence,
        Some(2),
        "sequence 4 after a gap must not be a bootstrap point"
    );
}

#[test]
fn behavior_fixed_cut_reads_constant_bytes_and_chunks_as_future_grows() {
    const TARGET: u64 = 4_192_000_000;
    let mut small = tempfile::tempfile().unwrap();
    let mut large = tempfile::tempfile().unwrap();
    let mut measurements = Vec::new();
    for (file, future) in [(&mut small, 32), (&mut large, 256)] {
        let head = chunk(file, 1, 0, 0, 128);
        chunk(file, 2, 3, 0, 1024 * 1024);
        let checkpoint = chunk(file, 3, 2, 64, 40);
        chunk(file, 4, 3, 64, 12_000);
        chunk(file, 5, 1, 65, 26);
        let edge = chunk_at(file, 6, 2, TARGET, 48);
        for i in 0..future {
            chunk(file, 7 + i, 2, 68 + i, 256);
        }
        let meta = file.metadata().unwrap();
        let end = meta.len();
        let mut reader = Meter {
            file: file.try_clone().unwrap(),
            bytes: 0,
        };
        let mut counts = Vec::new();
        for _ in 0..2 {
            reader.bytes = 0;
            let (header, span, seq) =
                index::ranges(&mut reader, &meta, end, TARGET, Some((42, 1))).unwrap();
            assert_eq!(
                (header.clone(), span.clone(), seq),
                (0..head, checkpoint..edge, 4)
            );
            let index_bytes = reader.bytes;
            let body = index::read_ranges(&mut reader, header, span).unwrap();
            let mut data = std::io::Cursor::new(&body);
            let mut frames = index::Reader::new(&mut data, 0, body.len() as u64).unwrap();
            let mut chunks = 0;
            while frames.pos < frames.end {
                frames.chunk().unwrap();
                chunks += 1;
            }
            assert_eq!(chunks, 4);
            counts.push((index_bytes, reader.bytes, chunks, body.capacity()));
        }
        eprintln!("{future} future chunks, (index bytes, total bytes, engine chunks, buffer capacity) {counts:?}");
        assert!(counts[0].0 < 1024);
        assert_eq!(counts[1].0, 0);
        // The same track can grow by 8x while a browser holds its old cut.
        if future == 32 {
            file.seek(SeekFrom::End(0)).unwrap();
            for i in future..256 {
                chunk(file, 7 + i, 2, 68 + i, 256);
            }
            let meta = file.metadata().unwrap();
            reader.bytes = 0;
            let same =
                index::ranges(&mut reader, &meta, meta.len(), TARGET, Some((42, 1))).unwrap();
            assert_eq!(same, (0..head, checkpoint..edge, 4));
            assert_eq!(reader.bytes, 0);
        }
        measurements.push(counts);
    }
    assert_eq!(measurements[0], measurements[1]);
}

#[test]
fn behavior_stream_identity_disambiguates_equal_timestamps_in_concatenated_sessions() {
    let mut file = tempfile::tempfile().unwrap();
    let header = chunk(&mut file, 1, 0, 0, 12);
    let first = chunk(&mut file, 2, 3, 0, 12);
    let second = chunk(&mut file, 1, 0, 0, 15);
    let end = chunk(&mut file, 2, 3, 0, 16);
    for start in [first, second] {
        file.seek(SeekFrom::Start(start + 7)).unwrap();
        file.write_all(&[2]).unwrap();
    }
    let meta = file.metadata().unwrap();
    assert_eq!(index::header(&mut file, end).unwrap(), 0..header);
    for (epoch, expected) in [
        (1, (0..header, header..first, 2)),
        (2, (first..second, second..end, 2)),
    ] {
        let cut = index::ranges(&mut file, &meta, end, 0, Some((42, epoch))).unwrap();
        assert_eq!(cut, expected);
    }
}

#[test]
fn behavior_live_directory_holds_uncommitted_inputs_and_reuses_index_for_frame() {
    let mut file = tempfile::tempfile().unwrap();
    let head = chunk(&mut file, 1, 0, 0, 120);
    let meta = file.metadata().unwrap();
    assert_eq!(index::start_packet(&mut file, head).unwrap(), 0..head);
    assert_eq!(
        index::ranges(&mut file, &meta, head, u64::MAX, None),
        Err(index::Error::Lagging)
    );
    let checkpoint = chunk(&mut file, 2, 3, 0, 1000);
    let pending = chunk(&mut file, 3, 1, 1, 88);
    let meta = file.metadata().unwrap();
    let mut reader = Meter {
        file: file.try_clone().unwrap(),
        bytes: 0,
    };
    assert_eq!(
        index::ranges(&mut reader, &meta, pending, u64::MAX, None).unwrap(),
        (0..head, head..checkpoint, 2)
    );
    reader.bytes = 0;
    assert_eq!(
        index::ranges(&mut reader, &meta, pending, 0, Some((42, 1))).unwrap(),
        (0..head, head..checkpoint, 2)
    );
    assert_eq!(reader.bytes, 0);
    file.seek(SeekFrom::End(0)).unwrap();
    let committed = chunk(&mut file, 4, 2, 1, 33);
    let meta = file.metadata().unwrap();
    assert_eq!(
        index::ranges(&mut reader, &meta, committed, u64::MAX, None).unwrap(),
        (0..head, head..committed, 2)
    );
    assert_eq!(reader.bytes as u64, committed - pending);
    file.seek(SeekFrom::End(0)).unwrap();
    let gap = chunk(&mut file, 6, 3, 2, 100);
    let meta = file.metadata().unwrap();
    assert_eq!(
        index::ranges(&mut reader, &meta, gap, u64::MAX, None),
        Err(index::Error::Lagging)
    );
}
