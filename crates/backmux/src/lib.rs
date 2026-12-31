//! `backmux`: Rust library and C ABI for the Backmux secrets vault,
//! streaming secret masker, OAuth loopback relay, native agent registry, and MCP server.

#[cfg(target_has_atomic = "64")]
pub(crate) use std::sync::atomic::AtomicU64;
#[cfg(not(target_has_atomic = "64"))]
pub(crate) use portable_atomic::AtomicU64;

pub use th;

pub(crate) mod blood_ffi;
pub mod pinot_blood;
pub mod pinot_blood_writer;
pub mod agent_registry;
#[path = "web/term_behavior_index.rs"]
pub mod behavior_index;
#[cfg(feature = "ai")]
pub mod agents_panel;
mod agent_text;
pub mod executable;
pub mod events;
#[cfg(feature = "api-core")]
pub mod api;
#[cfg(not(feature = "api-core"))]
#[path = "api_slim.rs"]
pub mod api;
#[cfg(feature = "api-core")]
pub mod bmux;
#[cfg(feature = "ai")]
pub mod changes_inbox;
pub mod chat_addresses;
#[cfg(feature = "ai")]
pub mod console_search;
pub mod diff;
pub mod export;
pub mod ffi_mask;
#[cfg(feature = "ai")]
pub mod ffi_mcp;
#[cfg(feature = "ai")]
mod ffi_todo_mcp;
pub mod ffi_oauth;
#[cfg(not(feature = "ai"))]
pub mod ffi_stubs;
pub mod ffi_util;
pub mod ffi_vault;
pub mod font;
#[cfg(unix)]
pub mod holder;
#[cfg(feature = "api-core")]
mod history;
#[cfg(feature = "http")]
pub mod http_client;
#[cfg(feature = "http")]
pub mod peer_mesh;
pub mod personas;
#[cfg(feature = "ai")]
pub mod launcher_panel;
pub mod project;
#[cfg(feature = "ai")]
pub mod todo_panel;
#[cfg(feature = "ai")]
pub mod mcp;
pub mod oauth;
mod settings;
mod utf8;
pub mod util;
pub mod vault;
#[cfg(feature = "web")]
pub mod web;
#[cfg(feature = "web")]
pub mod web_panel;
#[cfg(feature = "weather")]
mod weather;

/// Maximum JSON-RPC line length accepted from stdio or child processes (16 MiB).
pub(crate) const MAX_LINE_BYTES: usize = 16 * 1024 * 1024;

/// Result of reading a bounded newline-delimited line with recovery.
pub(crate) enum BoundedLine {
    Line(String),
    Oversized,
    InvalidUtf8,
    Eof,
}

/// Reads a single newline-delimited UTF-8 line up to `max_bytes` bytes.
/// On an oversized line, discards remaining bytes through the next `\n` so
/// callers can emit a JSON-RPC `-32700` parse error and keep serving.
pub(crate) fn read_bounded_line_recovering<R: std::io::BufRead>(
    reader: &mut R,
    max_bytes: usize,
) -> std::io::Result<BoundedLine> {
    use std::io::{BufRead, Read};
    let mut buf = Vec::new();
    let n = reader.take((max_bytes + 1) as u64).read_until(b'\n', &mut buf)?;
    if n == 0 {
        return Ok(BoundedLine::Eof);
    }
    if buf.len() > max_bytes {
        // Discard remainder of the oversized line up to and including `\n`.
        if !buf.ends_with(b"\n") {
            let mut discard = Vec::new();
            loop {
                discard.clear();
                let chunk = reader.take(65536).read_until(b'\n', &mut discard)?;
                if chunk == 0 || discard.ends_with(b"\n") {
                    break;
                }
            }
        }
        return Ok(BoundedLine::Oversized);
    }
    match String::from_utf8(buf) {
        Ok(s) => Ok(BoundedLine::Line(s)),
        Err(_) => Ok(BoundedLine::InvalidUtf8),
    }
}

#[cfg(test)]
mod ffi_tests {
    use std::ffi::{CStr, CString};
    use std::os::raw::c_char;
    use std::ptr;
    use std::slice;

    use rand::rngs::OsRng;
    use rand::RngCore;

    use crate::ffi_mask::*;
    use crate::ffi_util::BM_OK;
    use crate::ffi_vault::*;
    use crate::vault::machine_id::with_machine_id_override;

    #[test]
    fn c_abi_vault_and_masker_round_trip() {
        let mut r = [0u8; 8];
        OsRng.fill_bytes(&mut r);
        let dir = std::env::temp_dir().join(format!(
            "backmux-ffi-test-{}-{:016x}",
            std::process::id(),
            u64::from_le_bytes(r)
        ));
        let path = dir.join("vault.bmv1");
        let c_path = CString::new(path.to_str().unwrap()).unwrap();
        let c_name = CString::new("claude-token").unwrap();
        let c_val = CString::new("sk-ant-secret-999").unwrap();
        let mut err = [0 as c_char; 256];

        with_machine_id_override("ffi-machine-1", || unsafe {
            let v = bm_vault_open(c_path.as_ptr(), err.as_mut_ptr(), err.len());
            assert!(
                !v.is_null(),
                "open failed: {:?}",
                CStr::from_ptr(err.as_ptr())
            );
            assert_eq!(
                bm_vault_set(
                    v,
                    c_name.as_ptr(),
                    c_val.as_ptr(),
                    err.as_mut_ptr(),
                    err.len()
                ),
                BM_OK
            );

            let mut got: *mut c_char = ptr::null_mut();
            assert_eq!(
                bm_vault_get(v, c_name.as_ptr(), &mut got, err.as_mut_ptr(), err.len()),
                BM_OK
            );
            assert_eq!(CStr::from_ptr(got).to_str().unwrap(), "sk-ant-secret-999");
            bm_secret_free(got);

            let mut names: *mut *mut c_char = ptr::null_mut();
            let mut count: usize = 0;
            assert_eq!(
                bm_vault_list(v, &mut names, &mut count, err.as_mut_ptr(), err.len()),
                BM_OK
            );
            assert_eq!(count, 1);
            assert_eq!(CStr::from_ptr(*names).to_str().unwrap(), "claude-token");
            bm_vault_list_free(names, count);

            let masker = bm_masker_new(v, err.as_mut_ptr(), err.len());
            assert!(!masker.is_null());

            let msg = b"token=sk-ant-secret-999!";
            let mut out_buf: *mut u8 = ptr::null_mut();
            let mut out_len: usize = 0;
            assert_eq!(
                bm_masker_apply(
                    masker,
                    msg.as_ptr(),
                    msg.len(),
                    &mut out_buf,
                    &mut out_len,
                    err.as_mut_ptr(),
                    err.len()
                ),
                BM_OK
            );
            assert_eq!(
                slice::from_raw_parts(out_buf, out_len),
                b"token=[secret:claude-token]!"
            );
            bm_bytes_free(out_buf, out_len);

            let stream = bm_mask_stream_new(masker, err.as_mut_ptr(), err.len());
            assert!(!stream.is_null());
            bm_masker_free(masker);

            let mut combined = Vec::new();
            for chunk in [&b"token=sk-ant-"[..], &b"secret-999!"[..]] {
                assert_eq!(
                    bm_mask_stream_push(
                        stream,
                        chunk.as_ptr(),
                        chunk.len(),
                        &mut out_buf,
                        &mut out_len,
                        err.as_mut_ptr(),
                        err.len()
                    ),
                    BM_OK
                );
                if out_len > 0 {
                    combined.extend_from_slice(slice::from_raw_parts(out_buf, out_len));
                    bm_bytes_free(out_buf, out_len);
                }
            }
            assert_eq!(
                bm_mask_stream_finish(
                    stream,
                    &mut out_buf,
                    &mut out_len,
                    err.as_mut_ptr(),
                    err.len()
                ),
                BM_OK
            );
            if out_len > 0 {
                combined.extend_from_slice(slice::from_raw_parts(out_buf, out_len));
                bm_bytes_free(out_buf, out_len);
            }
            assert_eq!(combined, b"token=[secret:claude-token]!");
            bm_mask_stream_free(stream);

            assert_eq!(
                bm_vault_remove(v, c_name.as_ptr(), err.as_mut_ptr(), err.len()),
                BM_OK
            );
            bm_vault_close(v);
        });

        let _ = std::fs::remove_dir_all(&dir);
    }
}
