//! Console experiment. A nonempty beat holds the elapsed beat count,
//! the byte length and the program's output in order. No line versions.
use std::hint::black_box;

fn number(out: &mut Vec<u8>, mut n: u64) {
    while n >= 128 {
        out.push(n as u8 | 128);
        n >>= 7;
    }
    out.push(n as u8);
}

fn read(input: &mut &[u8]) -> u64 {
    let mut n = 0;
    for shift in (0..64).step_by(7) {
        let (&b, rest) = input.split_first().unwrap();
        *input = rest;
        n |= u64::from(b & 127) << shift;
        if b < 128 {
            return n;
        }
    }
    panic!("invalid trial fixture")
}

fn encode(beats: &[(u64, &[u8])]) -> Vec<u8> {
    let mut body = Vec::new();
    let mut prev = 0;
    for &(beat, bytes) in beats {
        if !bytes.is_empty() {
            number(&mut body, beat - prev);
            number(&mut body, bytes.len() as u64);
            body.extend_from_slice(bytes);
            prev = beat;
        }
    }
    body
}

fn decode(mut body: &[u8]) -> Vec<(u64, &[u8])> {
    let mut at = 0;
    let mut beats = Vec::new();
    while !body.is_empty() {
        at += read(&mut body);
        let len = read(&mut body) as usize;
        let (text, rest) = body.split_at(len);
        beats.push((at, text));
        body = rest;
    }
    beats
}

pub fn run() {
    let lines: String = (0..128)
        .map(|n| format!("entry {n:04} abcdefghijklmnopqrstuvwxyz 0123456789\r\n"))
        .collect();
    for (label, input) in [
        ("spinner", b"\r|\r/\r-\r\\".repeat(384)),
        ("identical", b"\r|".repeat(1536)),
        ("plain lines", lines.into_bytes()),
        ("mixed", b"abc\rXYZ\x08Q\rT\rT\nx\x08ya\rbcd\r".to_vec()),
    ] {
        let beats = [(0, input.as_slice())];
        let body = encode(&beats);
        assert_eq!(decode(&body), beats);
        let start = std::time::Instant::now();
        for _ in 0..1000 {
            black_box(encode(black_box(&beats)));
        }
        let ns = start.elapsed().as_nanos() / 1000;
        println!("Console trial {label}, {} input, {ns} ns/encode", input.len());
        super::sizes(label, body);
    }
    // A beat can divide a UTF-8 sequence. Keep the decoder across beats.
    let utf8 = "a界b".as_bytes();
    let beats = [(0, &utf8[..2]), (1, &[][..]), (16000, &utf8[2..])];
    let body = encode(&beats);
    let got = decode(&body);
    assert_eq!(got, [beats[0], beats[2]]);
    assert_eq!([got[0].1, got[1].1].concat(), utf8);
    assert!(encode(&[(0, b""), (16000, b"")]).is_empty());
}
