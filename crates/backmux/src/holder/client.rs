//! Unified controller client speaking `PNSTRM01` over:
//!   - Local Unix domain socket
//!   - Direct SSH / subprocess stdin/stdout (`--stdio`)
//!   - Controller WebSocket (`ws://` / `wss://` `/ws/cord/{id}?role=controller`)

use super::wss_client::{WsConn, WsConnectError};
use std::io::{self, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::time::{Duration, Instant};
use th::pinot::archive::PinotArchive;
use th::pinot::block::BeatRecord;
use th::pinot::player::PinotPlayer;
use th::pinot::search_pinot::dump_screen_text;
use th::pinot::wire::{decode_history_slice, encode_handshake, KeyKind, WireFrame};
use th::pinot::wire_frag::WireReassembler;
use th::pinot::Codec;

enum Transport {
    Unix(UnixStream),
    Stdio {
        child: Child,
        stdin: ChildStdin,
        stdout: ChildStdout,
    },
    Ws(WsConn),
}

/// Transport-agnostic controller speaking `PNSTRM01` to any `th::pinot` holder.
pub struct CordClient {
    t: Transport,
    rx: Vec<u8>,
    reasm: WireReassembler,
    next_frag_id: u32,
    pub player: PinotPlayer,
    pub last_exit: Option<i32>,
}

impl CordClient {
    fn new(t: Transport) -> Self {
        Self {
            t,
            rx: Vec::new(),
            reasm: WireReassembler::new(),
            next_frag_id: 1,
            player: PinotPlayer::from_archive(PinotArchive::new(24, 80, Codec::Stored)),
            last_exit: None,
        }
    }

    pub fn connect_unix(path: &Path, cap_bits: u8) -> io::Result<Self> {
        let mut s = UnixStream::connect(path)?;
        s.set_read_timeout(Some(Duration::from_millis(200)))?;
        s.write_all(&encode_handshake(cap_bits))?;
        s.flush()?;
        Ok(Self::new(Transport::Unix(s)))
    }

    pub fn spawn_stdio(program: &str, args: &[&str]) -> io::Result<Self> {
        let mut child = Command::new(program)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| io::Error::other("missing child stdin"))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| io::Error::other("missing child stdout"))?;
        Ok(Self::new(Transport::Stdio {
            child,
            stdin,
            stdout,
        }))
    }

    pub fn connect_ws(url: &str, token: &str, ca_cert: Option<&Path>) -> io::Result<Self> {
        let conn = WsConn::connect(url, token, ca_cert).map_err(|e| match e {
            WsConnectError::AuthRejected(code) => io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!("controller rejected (HTTP {code})"),
            ),
            WsConnectError::Io(err) => err,
        })?;
        conn.set_read_timeout(Some(Duration::from_millis(200)))?;
        Ok(Self::new(Transport::Ws(conn)))
    }

    pub fn send(&mut self, frame: &WireFrame) -> io::Result<()> {
        for pkt in frame.encode_packets(&mut self.next_frag_id) {
            match &mut self.t {
                Transport::Unix(s) => {
                    s.write_all(&pkt)?;
                    s.flush()?;
                }
                Transport::Stdio { stdin, .. } => {
                    stdin.write_all(&pkt)?;
                    stdin.flush()?;
                }
                Transport::Ws(conn) => conn.send_binary(&pkt)?,
            }
        }
        Ok(())
    }

    pub fn send_text(&mut self, text: &str) -> io::Result<()> {
        self.send(&WireFrame::UpText(text.as_bytes().to_vec()))
    }

    pub fn send_key(&mut self, code: u16, mods: u8, kind: KeyKind) -> io::Result<()> {
        self.send(&WireFrame::UpKey { code, mods, kind })
    }

    pub fn resize(&mut self, rows: u16, cols: u16) -> io::Result<()> {
        self.send(&WireFrame::CtrlResize {
            rows,
            cols,
            xpx: 0,
            ypx: 0,
        })
    }

    pub fn signal(&mut self, sig: u8) -> io::Result<()> {
        self.send(&WireFrame::CtrlSignal(sig))
    }

    pub fn send_spool_ack(&mut self, offset: u64) -> io::Result<()> {
        self.send(&WireFrame::CtrlSpoolAck(offset))
    }

    pub fn send_tombstone_reap(&mut self, reason: u8) -> io::Result<()> {
        self.send(&WireFrame::CtrlTombstoneReap(reason))
    }

    /// Receive the next `WireFrame`, updating `self.player` for `Welcome`/`Frame`.
    pub fn recv_frame(&mut self, timeout: Duration) -> io::Result<Option<WireFrame>> {
        let deadline = Instant::now() + timeout;
        loop {
            match self.reasm.decode_next(&mut self.rx) {
                Ok(Some(frame)) => {
                    self.apply_downstream(&frame);
                    return Ok(Some(frame));
                }
                Ok(None) => {}
                Err(e) => {
                    self.reasm.reset();
                    return Err(io::Error::new(io::ErrorKind::InvalidData, format!("{e:?}")));
                }
            }
            if Instant::now() >= deadline {
                return Ok(None);
            }
            let mut tmp = [0u8; 8192];
            match &mut self.t {
                Transport::Unix(s) => match s.read(&mut tmp) {
                    Ok(0) => return Ok(None),
                    Ok(n) => self.rx.extend_from_slice(&tmp[..n]),
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock || e.kind() == io::ErrorKind::TimedOut => {}
                    Err(e) => return Err(e),
                },
                Transport::Stdio { stdout, .. } => match stdout.read(&mut tmp) {
                    Ok(0) => return Ok(None),
                    Ok(n) => self.rx.extend_from_slice(&tmp[..n]),
                    Err(e) => return Err(e),
                },
                Transport::Ws(conn) => match conn.try_recv_binary() {
                    Ok(Some(raw)) => self.rx.extend_from_slice(&raw),
                    Ok(None) => {}
                    Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
                    Err(e) => return Err(e),
                },
            }
        }
    }

    fn apply_downstream(&mut self, frame: &WireFrame) {
        match frame {
            WireFrame::Welcome(w) => {
                self.player =
                    PinotPlayer::from_archive(PinotArchive::new(w.rows, w.cols, Codec::Stored));
            }
            WireFrame::Dict(b) => {
                if let Some((snap, _)) = th::pinot::glyphs::GlyphSnapshot::decode(b) {
                    self.player.glyphs.restore_snapshot(&snap);
                }
            }
            WireFrame::Frame(b) => {
                if let Ok((rec, _)) = BeatRecord::decode(b, 0) {
                    let _ = self.player.apply_forward(&rec);
                }
            }
            WireFrame::TimedFrame {
                kind,
                dict_bytes,
                frame_bytes,
                ..
            } => {
                if *kind != th::pinot::wire::TimedFrameKind::SeekPreview {
                    if !dict_bytes.is_empty() {
                        if let Some((snap, _)) = th::pinot::glyphs::GlyphSnapshot::decode(dict_bytes)
                        {
                            self.player.glyphs.restore_snapshot(&snap);
                        }
                    }
                    if let Ok((rec, _)) = BeatRecord::decode(frame_bytes, 0) {
                        let _ = self.player.apply_forward(&rec);
                    }
                }
            }
            WireFrame::Event(th::pinot::wire::DnEvent::ChildExit(code)) => {
                self.last_exit = Some(*code);
            }
            _ => {}
        }
    }

    pub fn screenshot_text(&mut self) -> String {
        let view = self.player.compose_native();
        dump_screen_text(&view.screen, &self.player.glyphs)
    }

    pub fn wait_text(&mut self, needle: &str, timeout: Duration) -> io::Result<bool> {
        let deadline = Instant::now() + timeout;
        if self.screenshot_text().contains(needle) {
            return Ok(true);
        }
        while Instant::now() < deadline {
            let left = deadline.saturating_duration_since(Instant::now());
            match self.recv_frame(left.min(Duration::from_millis(200)))? {
                Some(_) => {
                    if self.screenshot_text().contains(needle) {
                        return Ok(true);
                    }
                    if self.last_exit.is_some() {
                        return Ok(false);
                    }
                }
                None => return Ok(self.screenshot_text().contains(needle)),
            }
        }
        Ok(false)
    }

    pub fn scrollback_slice(&mut self, before_line: u64, count: u16, timeout: Duration) -> io::Result<Vec<String>> {
        self.send(&WireFrame::CtrlHistory { thalt_slot: 0, before_line, count })?;
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            let left = deadline.saturating_duration_since(Instant::now());
            if let Some(WireFrame::History(bytes)) = self.recv_frame(left)? {
                if let Ok((_slot, _start, _osc8, lines)) = decode_history_slice(&bytes) {
                    return Ok(lines.into_iter().map(|l| l.text).collect());
                }
            }
        }
        Ok(Vec::new())
    }

    pub fn close(self) {
        if let Transport::Ws(mut conn) = self.t {
            conn.send_close();
        } else if let Transport::Stdio { mut child, stdin, .. } = self.t {
            drop(stdin);
            let _ = child.wait();
        }
    }
}
