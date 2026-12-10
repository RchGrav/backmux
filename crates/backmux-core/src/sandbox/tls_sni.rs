//! TLS `ClientHello` SNI (`server_name` extension `0x0000`) extractor.
//!
//! Used by the `CONNECT` proxy to verify that the TLS handshake's SNI matches
//! the allowed `CONNECT` host before dialing upstream, without performing TLS
//! interception/MITM. Refuses Encrypted Client Hello (`0xfe0d`), duplicate
//! `server_name` extensions, and multi-entry `server_name_list` payloads.

use std::io::{self, Read};
use std::time::Instant;

/// Maximum TLS record payload length per RFC 8446 / RFC 5246 (16 KiB).
pub const MAX_TLS_RECORD_LEN: usize = 16 * 1024;

const EXT_SERVER_NAME: u16 = 0x0000;
const EXT_ECH_RANGE_START: u16 = 0xfe00;
const EXT_ECH_RANGE_END: u16 = 0xfe0f;
const EXT_ESNI: u16 = 0xffce;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SniError {
    NotTlsHandshake,
    Truncated,
    InvalidHandshake,
    MissingSni,
    DuplicateSni,
    EchNotAllowed,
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
/// Scans all extensions to reject ECH (`0xfe0d`), duplicate `server_name`
/// extensions, and multiple entries in `server_name_list`.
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

    let mut pos = 2 + 32;
    if pos >= body.len() {
        return Err(SniError::Truncated);
    }
    let sid_len = body[pos] as usize;
    pos += 1 + sid_len;
    if pos + 2 > body.len() {
        return Err(SniError::Truncated);
    }
    let cs_len = u16::from_be_bytes([body[pos], body[pos + 1]]) as usize;
    pos += 2 + cs_len;
    if pos + 1 > body.len() {
        return Err(SniError::Truncated);
    }
    let cm_len = body[pos] as usize;
    pos += 1 + cm_len;
    if pos + 2 > body.len() {
        return Err(SniError::MissingSni);
    }
    let ext_total = u16::from_be_bytes([body[pos], body[pos + 1]]) as usize;
    pos += 2;
    if pos + ext_total > body.len() {
        return Err(SniError::Truncated);
    }
    let ext_end = pos + ext_total;

    let mut found_sni: Option<String> = None;
    let mut sni_ext_count = 0usize;

    while pos + 4 <= ext_end {
        let ext_type = u16::from_be_bytes([body[pos], body[pos + 1]]);
        let ext_len = u16::from_be_bytes([body[pos + 2], body[pos + 3]]) as usize;
        pos += 4;
        if pos + ext_len > ext_end {
            return Err(SniError::Truncated);
        }
        if (EXT_ECH_RANGE_START..=EXT_ECH_RANGE_END).contains(&ext_type) || ext_type == EXT_ESNI {
            return Err(SniError::EchNotAllowed);
        }
        if ext_type == EXT_SERVER_NAME {
            sni_ext_count += 1;
            if sni_ext_count > 1 {
                return Err(SniError::DuplicateSni);
            }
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
            let mut entry_count = 0usize;
            while epos < list_end {
                if epos + 3 > list_end {
                    return Err(SniError::Truncated);
                }
                let name_type = ext[epos];
                let name_len = u16::from_be_bytes([ext[epos + 1], ext[epos + 2]]) as usize;
                epos += 3;
                if epos + name_len > list_end {
                    return Err(SniError::Truncated);
                }
                entry_count += 1;
                if entry_count > 1 {
                    return Err(SniError::DuplicateSni);
                }
                if name_type == 0x00 && name_len > 0 {
                    let sni = std::str::from_utf8(&ext[epos..epos + name_len])
                        .map_err(|_| SniError::InvalidHandshake)?;
                    found_sni = Some(sni.to_string());
                }
                epos += name_len;
            }
        }
        pos += ext_len;
    }

    found_sni.ok_or(SniError::MissingSni)
}

#[cfg(test)]
fn wrap_client_hello(exts: &[u8]) -> Vec<u8> {
    let mut body = Vec::new();
    body.extend_from_slice(&[0x03, 0x03]);
    body.extend_from_slice(&[0u8; 32]);
    body.push(0);
    body.extend_from_slice(&[0x00, 0x02, 0x13, 0x01]);
    body.extend_from_slice(&[0x01, 0x00]);
    body.extend_from_slice(&(exts.len() as u16).to_be_bytes());
    body.extend_from_slice(exts);

    let mut hs = vec![0x01];
    let blen = body.len();
    hs.push(((blen >> 16) & 0xff) as u8);
    hs.push(((blen >> 8) & 0xff) as u8);
    hs.push((blen & 0xff) as u8);
    hs.extend_from_slice(&body);

    let mut rec = vec![0x16, 0x03, 0x01];
    rec.extend_from_slice(&(hs.len() as u16).to_be_bytes());
    rec.extend_from_slice(&hs);
    rec
}

#[cfg(test)]
fn encode_sni_ext(hosts: &[&str]) -> Vec<u8> {
    let mut entries = Vec::new();
    for h in hosts {
        let b = h.as_bytes();
        entries.push(0x00);
        entries.extend_from_slice(&(b.len() as u16).to_be_bytes());
        entries.extend_from_slice(b);
    }
    let mut ext_body = Vec::new();
    ext_body.extend_from_slice(&(entries.len() as u16).to_be_bytes());
    ext_body.extend_from_slice(&entries);

    let mut ext = Vec::new();
    ext.extend_from_slice(&EXT_SERVER_NAME.to_be_bytes());
    ext.extend_from_slice(&(ext_body.len() as u16).to_be_bytes());
    ext.extend_from_slice(&ext_body);
    ext
}

/// Builds a minimal valid TLS `ClientHello` record carrying `sni` (for tests).
#[cfg(test)]
pub fn build_test_client_hello(sni: Option<&str>) -> Vec<u8> {
    let exts = match sni {
        Some(h) => encode_sni_ext(&[h]),
        None => Vec::new(),
    };
    wrap_client_hello(&exts)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_sni_and_rejects_missing_ech_duplicate_and_non_tls() {
        let hello = build_test_client_hello(Some("api.anthropic.com"));
        assert_eq!(parse_client_hello_sni(&hello), Ok("api.anthropic.com".to_string()));

        let no_sni = build_test_client_hello(None);
        assert_eq!(parse_client_hello_sni(&no_sni), Err(SniError::MissingSni));

        // ECH/draft range (0xfe00..=0xfe0f) and ESNI (0xffce) must be rejected.
        for ech_code in [0xfe00, 0xfe08, 0xfe09, 0xfe0a, 0xfe0b, 0xfe0c, 0xfe0d, 0xfe0f, EXT_ESNI] {
            let mut ech_exts = encode_sni_ext(&["api.anthropic.com"]);
            ech_exts.extend_from_slice(&ech_code.to_be_bytes());
            ech_exts.extend_from_slice(&4u16.to_be_bytes());
            ech_exts.extend_from_slice(&[0u8; 4]);
            assert_eq!(
                parse_client_hello_sni(&wrap_client_hello(&ech_exts)),
                Err(SniError::EchNotAllowed)
            );
        }

        // Duplicate server_name extension must be rejected.
        let mut dup_exts = encode_sni_ext(&["api.anthropic.com"]);
        dup_exts.extend_from_slice(&encode_sni_ext(&["evil.example.com"]));
        assert_eq!(
            parse_client_hello_sni(&wrap_client_hello(&dup_exts)),
            Err(SniError::DuplicateSni)
        );

        // Multiple entries in server_name_list must be rejected.
        let multi = encode_sni_ext(&["api.anthropic.com", "evil.example.com"]);
        assert_eq!(
            parse_client_hello_sni(&wrap_client_hello(&multi)),
            Err(SniError::DuplicateSni)
        );

        assert_eq!(
            parse_client_hello_sni(b"SSH-2.0-OpenSSH_9.0\r\n"),
            Err(SniError::NotTlsHandshake)
        );
        assert_eq!(parse_client_hello_sni(&[0x16, 0x03]), Err(SniError::Truncated));
    }
}
