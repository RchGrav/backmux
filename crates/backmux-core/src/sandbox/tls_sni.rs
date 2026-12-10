//! TLS `ClientHello` SNI (`server_name` extension `0x0000`) extractor.
//!
//! Used by the `CONNECT` proxy to verify that the TLS handshake's SNI matches
//! the allowed `CONNECT` host before dialing upstream, without performing TLS
//! interception/MITM.

use std::io::{self, Read};
use std::time::Instant;

/// Maximum TLS record payload length per RFC 8446 / RFC 5246 (16 KiB).
pub const MAX_TLS_RECORD_LEN: usize = 16 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SniError {
    NotTlsHandshake,
    Truncated,
    InvalidHandshake,
    MissingSni,
}

/// Reads a single complete TLS Handshake record (`0x16`) from `stream` before
/// `deadline`, returning the raw record bytes (5-byte header + payload) so the
/// caller can replay them verbatim to upstream once SNI is verified.
pub fn read_tls_client_hello<R: Read>(
    stream: &mut R,
    set_timeout: &mut dyn FnMut(std::time::Duration),
    deadline: Instant,
    initial_bytes: &[u8],
) -> io::Result<Vec<u8>> {
    let mut buf = Vec::with_capacity(512);
    buf.extend_from_slice(initial_bytes);

    let read_exact_until = |buf: &mut Vec<u8>,
                            target_len: usize,
                            stream: &mut R,
                            set_timeout: &mut dyn FnMut(std::time::Duration)|
     -> io::Result<()> {
        let mut tmp = [0u8; 2048];
        while buf.len() < target_len {
            let now = Instant::now();
            if now >= deadline {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "TLS ClientHello deadline exceeded",
                ));
            }
            set_timeout(deadline.saturating_duration_since(now));
            let need = (target_len - buf.len()).min(tmp.len());
            let n = stream.read(&mut tmp[..need])?;
            if n == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "EOF reading TLS ClientHello",
                ));
            }
            buf.extend_from_slice(&tmp[..n]);
        }
        Ok(())
    };

    read_exact_until(&mut buf, 5, stream, set_timeout)?;
    if buf[0] != 0x16 || buf[1] != 0x03 || buf[2] > 0x04 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "not a TLS handshake record",
        ));
    }
    let rec_len = u16::from_be_bytes([buf[3], buf[4]]) as usize;
    if !(4..=MAX_TLS_RECORD_LEN).contains(&rec_len) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid TLS record length",
        ));
    }
    read_exact_until(&mut buf, 5 + rec_len, stream, set_timeout)?;
    Ok(buf)
}

/// Parses the SNI hostname from a TLS `ClientHello` record (`5`-byte TLS record
/// header followed by a `ClientHello` handshake message).
pub fn parse_client_hello_sni(record: &[u8]) -> Result<String, SniError> {
    if record.len() < 5 {
        return Err(SniError::Truncated);
    }
    if record[0] != 0x16 || record[1] != 0x03 || record[2] > 0x04 {
        return Err(SniError::NotTlsHandshake);
    }
    let rec_len = u16::from_be_bytes([record[3], record[4]]) as usize;
    if rec_len < 4 || record.len() < 5 + rec_len {
        return Err(SniError::Truncated);
    }
    let msg = &record[5..5 + rec_len];
    if msg[0] != 0x01 {
        return Err(SniError::InvalidHandshake);
    }
    let hs_len = ((msg[1] as usize) << 16) | ((msg[2] as usize) << 8) | (msg[3] as usize);
    if msg.len() < 4 + hs_len {
        return Err(SniError::Truncated);
    }
    let body = &msg[4..4 + hs_len];

    // client_version (2) + random (32)
    let mut pos = 2 + 32;
    if pos >= body.len() {
        return Err(SniError::Truncated);
    }
    // session_id (1-byte length + bytes)
    let sid_len = body[pos] as usize;
    pos += 1 + sid_len;
    if pos + 2 > body.len() {
        return Err(SniError::Truncated);
    }
    // cipher_suites (2-byte length + bytes)
    let cs_len = u16::from_be_bytes([body[pos], body[pos + 1]]) as usize;
    pos += 2 + cs_len;
    if pos + 1 > body.len() {
        return Err(SniError::Truncated);
    }
    // compression_methods (1-byte length + bytes)
    let cm_len = body[pos] as usize;
    pos += 1 + cm_len;
    if pos + 2 > body.len() {
        return Err(SniError::MissingSni);
    }
    // extensions (2-byte total length)
    let ext_total = u16::from_be_bytes([body[pos], body[pos + 1]]) as usize;
    pos += 2;
    if pos + ext_total > body.len() {
        return Err(SniError::Truncated);
    }
    let ext_end = pos + ext_total;

    while pos + 4 <= ext_end {
        let ext_type = u16::from_be_bytes([body[pos], body[pos + 1]]);
        let ext_len = u16::from_be_bytes([body[pos + 2], body[pos + 3]]) as usize;
        pos += 4;
        if pos + ext_len > ext_end {
            return Err(SniError::Truncated);
        }
        if ext_type == 0x0000 {
            let ext = &body[pos..pos + ext_len];
            if ext.len() < 2 {
                return Err(SniError::InvalidHandshake);
            }
            let list_len = u16::from_be_bytes([ext[0], ext[1]]) as usize;
            if 2 + list_len > ext.len() {
                return Err(SniError::Truncated);
            }
            let mut epos = 2;
            let list_end = 2 + list_len;
            while epos + 3 <= list_end {
                let name_type = ext[epos];
                let name_len = u16::from_be_bytes([ext[epos + 1], ext[epos + 2]]) as usize;
                epos += 3;
                if epos + name_len > list_end {
                    return Err(SniError::Truncated);
                }
                if name_type == 0x00 && name_len > 0 {
                    let sni = std::str::from_utf8(&ext[epos..epos + name_len])
                        .map_err(|_| SniError::InvalidHandshake)?;
                    return Ok(sni.to_string());
                }
                epos += name_len;
            }
            return Err(SniError::MissingSni);
        }
        pos += ext_len;
    }
    Err(SniError::MissingSni)
}

/// Builds a minimal valid TLS 1.2/1.3 `ClientHello` record carrying `sni` (for tests).
#[cfg(test)]
pub fn build_test_client_hello(sni: Option<&str>) -> Vec<u8> {
    let mut body = Vec::new();
    body.extend_from_slice(&[0x03, 0x03]); // TLS 1.2 legacy version
    body.extend_from_slice(&[0u8; 32]); // random
    body.push(0); // session_id len
    body.extend_from_slice(&[0x00, 0x02, 0x13, 0x01]); // cipher_suites
    body.extend_from_slice(&[0x01, 0x00]); // compression_methods
    if let Some(host) = sni {
        let h = host.as_bytes();
        let entry_len = 1 + 2 + h.len();
        let ext_len = 2 + entry_len;
        let total_ext = 4 + ext_len;
        body.extend_from_slice(&(total_ext as u16).to_be_bytes());
        body.extend_from_slice(&0x0000u16.to_be_bytes()); // server_name
        body.extend_from_slice(&(ext_len as u16).to_be_bytes());
        body.extend_from_slice(&(entry_len as u16).to_be_bytes());
        body.push(0x00); // host_name
        body.extend_from_slice(&(h.len() as u16).to_be_bytes());
        body.extend_from_slice(h);
    } else {
        body.extend_from_slice(&[0x00, 0x00]); // empty extensions
    }
    let mut hs = Vec::new();
    hs.push(0x01); // ClientHello
    let blen = body.len();
    hs.push(((blen >> 16) & 0xff) as u8);
    hs.push(((blen >> 8) & 0xff) as u8);
    hs.push((blen & 0xff) as u8);
    hs.extend_from_slice(&body);

    let mut rec = Vec::new();
    rec.extend_from_slice(&[0x16, 0x03, 0x01]); // Handshake, TLS 1.0 record layer
    rec.extend_from_slice(&(hs.len() as u16).to_be_bytes());
    rec.extend_from_slice(&hs);
    rec
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_sni_and_rejects_missing_or_non_tls() {
        let hello = build_test_client_hello(Some("api.anthropic.com"));
        assert_eq!(parse_client_hello_sni(&hello), Ok("api.anthropic.com".to_string()));

        let no_sni = build_test_client_hello(None);
        assert_eq!(parse_client_hello_sni(&no_sni), Err(SniError::MissingSni));

        assert_eq!(
            parse_client_hello_sni(b"SSH-2.0-OpenSSH_9.0\r\n"),
            Err(SniError::NotTlsHandshake)
        );
        assert_eq!(parse_client_hello_sni(&[0x16, 0x03]), Err(SniError::Truncated));
    }
}
