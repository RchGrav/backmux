//! Bounded HTTP/1.1 request body forwarding for `Content-Length` and
//! `Transfer-Encoding: chunked`.
//!
//! Guarantees that no trailing bytes (e.g. a smuggled second pipelined request)
//! ever reach upstream after the declared body ends.

use std::io::{self, Read, Write};
use std::net::TcpStream;
use std::os::unix::net::UnixStream;
use std::time::Duration;

const BODY_IO_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_CHUNK_LINE: usize = 4096;
const MAX_TRAILER_BYTES: usize = 16 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BodyFraming {
    None,
    ContentLength(u64),
    Chunked,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BodyError {
    Malformed,
    Io,
}

/// Forwards exactly `content_len` bytes from `leftover` + `client` to `upstream`.
/// Never reads or forwards any byte past `content_len`.
pub fn forward_content_length(
    client: &mut UnixStream,
    upstream: &mut TcpStream,
    leftover: &[u8],
    content_len: u64,
) -> Result<(), BodyError> {
    if (leftover.len() as u64) > content_len {
        return Err(BodyError::Malformed);
    }
    let _ = client.set_read_timeout(Some(BODY_IO_TIMEOUT));
    let _ = upstream.set_write_timeout(Some(BODY_IO_TIMEOUT));

    if !leftover.is_empty() {
        upstream.write_all(leftover).map_err(|_| BodyError::Io)?;
    }
    let mut rem = content_len - leftover.len() as u64;
    let mut buf = [0u8; 16 * 1024];
    while rem > 0 {
        let want = (rem as usize).min(buf.len());
        let n = client.read(&mut buf[..want]).map_err(|_| BodyError::Io)?;
        if n == 0 {
            return Err(BodyError::Malformed);
        }
        upstream.write_all(&buf[..n]).map_err(|_| BodyError::Io)?;
        rem -= n as u64;
    }
    upstream.flush().map_err(|_| BodyError::Io)?;
    Ok(())
}

struct BufferedReader<'a> {
    stream: &'a mut UnixStream,
    buf: Vec<u8>,
    pos: usize,
}

impl<'a> BufferedReader<'a> {
    fn new(stream: &'a mut UnixStream, initial: &[u8]) -> Self {
        Self {
            stream,
            buf: initial.to_vec(),
            pos: 0,
        }
    }

    fn fill(&mut self) -> io::Result<usize> {
        if self.pos > 0 {
            self.buf.drain(..self.pos);
            self.pos = 0;
        }
        let mut tmp = [0u8; 8192];
        let n = self.stream.read(&mut tmp)?;
        self.buf.extend_from_slice(&tmp[..n]);
        Ok(n)
    }

    fn read_crlf_line(&mut self, max_len: usize) -> Result<Vec<u8>, BodyError> {
        loop {
            let slice = &self.buf[self.pos..];
            for i in 0..slice.len() {
                if slice[i] == b'\n' {
                    if i == 0 || slice[i - 1] != b'\r' {
                        return Err(BodyError::Malformed);
                    }
                    let line = slice[..i + 1].to_vec();
                    self.pos += i + 1;
                    return Ok(line);
                }
            }
            if slice.len() >= max_len {
                return Err(BodyError::Malformed);
            }
            match self.fill() {
                Ok(0) => return Err(BodyError::Malformed),
                Ok(_) => {}
                Err(_) => return Err(BodyError::Io),
            }
        }
    }

    fn read_exact_to(&mut self, mut rem: u64, dst: &mut TcpStream) -> Result<(), BodyError> {
        while rem > 0 {
            let avail = self.buf.len() - self.pos;
            if avail > 0 {
                let take = (rem as usize).min(avail);
                dst.write_all(&self.buf[self.pos..self.pos + take])
                    .map_err(|_| BodyError::Io)?;
                self.pos += take;
                rem -= take as u64;
                continue;
            }
            match self.fill() {
                Ok(0) => return Err(BodyError::Malformed),
                Ok(_) => {}
                Err(_) => return Err(BodyError::Io),
            }
        }
        Ok(())
    }

    fn read_crlf(&mut self) -> Result<(), BodyError> {
        while self.buf.len() - self.pos < 2 {
            match self.fill() {
                Ok(0) => return Err(BodyError::Malformed),
                Ok(_) => {}
                Err(_) => return Err(BodyError::Io),
            }
        }
        if self.buf[self.pos] != b'\r' || self.buf[self.pos + 1] != b'\n' {
            return Err(BodyError::Malformed);
        }
        self.pos += 2;
        Ok(())
    }

    fn has_trailing_bytes(&self) -> bool {
        self.pos < self.buf.len()
    }
}

/// Parses and forwards a `Transfer-Encoding: chunked` request body through the
/// terminating `0\r\n` chunk and trailer section, refusing malformed framing or
/// any trailing bytes after the final chunk.
pub fn forward_chunked(
    client: &mut UnixStream,
    upstream: &mut TcpStream,
    leftover: &[u8],
) -> Result<(), BodyError> {
    let _ = client.set_read_timeout(Some(BODY_IO_TIMEOUT));
    let _ = upstream.set_write_timeout(Some(BODY_IO_TIMEOUT));
    let mut r = BufferedReader::new(client, leftover);

    loop {
        let line = r.read_crlf_line(MAX_CHUNK_LINE)?;
        let text = std::str::from_utf8(&line[..line.len() - 2]).map_err(|_| BodyError::Malformed)?;
        let size_hex = text.split(';').next().unwrap_or("").trim();
        if size_hex.is_empty() || !size_hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(BodyError::Malformed);
        }
        let chunk_size = u64::from_str_radix(size_hex, 16).map_err(|_| BodyError::Malformed)?;
        upstream.write_all(&line).map_err(|_| BodyError::Io)?;
        if chunk_size == 0 {
            // Read trailer lines up to the empty terminating CRLF line.
            let mut trailer_bytes = 0usize;
            loop {
                let tline = r.read_crlf_line(MAX_CHUNK_LINE)?;
                trailer_bytes += tline.len();
                if trailer_bytes > MAX_TRAILER_BYTES {
                    return Err(BodyError::Malformed);
                }
                upstream.write_all(&tline).map_err(|_| BodyError::Io)?;
                if tline == b"\r\n" {
                    break;
                }
            }
            if r.has_trailing_bytes() {
                return Err(BodyError::Malformed);
            }
            upstream.flush().map_err(|_| BodyError::Io)?;
            return Ok(());
        }
        r.read_exact_to(chunk_size, upstream)?;
        r.read_crlf()?;
        upstream.write_all(b"\r\n").map_err(|_| BodyError::Io)?;
    }
}
