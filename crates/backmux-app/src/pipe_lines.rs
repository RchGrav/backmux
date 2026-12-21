//! Per-stream line coalescing for non-TTY pipe screen/recording capture.
//! Raw output logs and live attached output bypass this buffer and stay immediate.
use std::ffi::c_void;

const BACKMUX_OUTPUT_STDERR: u32 = 2;
const MAX_PARTIAL_BYTES: usize = 65536;

pub type EmitFn =
    extern "C" fn(ctx: *mut c_void, channel: u32, data: *const u8, len: usize);

#[derive(Default)]
pub struct PipeLines {
    bufs: [Vec<u8>; 2],
    channels: [u32; 2],
    last_stream: Option<usize>,
    last_ended_nl: bool,
}

impl PipeLines {
    fn emit_bytes(
        &mut self,
        idx: usize,
        channel: u32,
        bytes: &[u8],
        emit: EmitFn,
        ctx: *mut c_void,
    ) {
        if bytes.is_empty() {
            return;
        }
        if !self.last_ended_nl && self.last_stream.is_some_and(|prev| prev != idx) {
            emit(ctx, channel, b"\n".as_ptr(), 1);
        }
        emit(ctx, channel, bytes.as_ptr(), bytes.len());
        self.last_stream = Some(idx);
        self.last_ended_nl = bytes.ends_with(b"\n");
    }

    pub fn push(&mut self, channel: u32, data: &[u8], emit: EmitFn, ctx: *mut c_void) {
        if data.is_empty() {
            return;
        }
        let idx = usize::from(channel == BACKMUX_OUTPUT_STDERR);
        self.channels[idx] = channel;
        self.bufs[idx].extend_from_slice(data);
        if let Some(pos) = self.bufs[idx].iter().rposition(|&b| b == b'\n') {
            let chunk: Vec<u8> = self.bufs[idx].drain(..=pos).collect();
            self.emit_bytes(idx, channel, &chunk, emit, ctx);
        }
        if self.bufs[idx].len() > MAX_PARTIAL_BYTES {
            let chunk = std::mem::take(&mut self.bufs[idx]);
            self.emit_bytes(idx, channel, &chunk, emit, ctx);
        }
    }

    pub fn flush(&mut self, channel: u32, emit: EmitFn, ctx: *mut c_void) {
        let idx = usize::from(channel == BACKMUX_OUTPUT_STDERR);
        let chunk = std::mem::take(&mut self.bufs[idx]);
        self.emit_bytes(idx, channel, &chunk, emit, ctx);
    }

    pub fn flush_all(&mut self, emit: EmitFn, ctx: *mut c_void) {
        for idx in 0..2 {
            if !self.bufs[idx].is_empty() {
                let channel = if self.channels[idx] != 0 {
                    self.channels[idx]
                } else {
                    1 + idx as u32
                };
                let chunk = std::mem::take(&mut self.bufs[idx]);
                self.emit_bytes(idx, channel, &chunk, emit, ctx);
            }
        }
    }

    pub fn peek(&self, emit: EmitFn, ctx: *mut c_void) {
        for idx in 0..2 {
            if !self.bufs[idx].is_empty() {
                let channel = if self.channels[idx] != 0 {
                    self.channels[idx]
                } else {
                    1 + idx as u32
                };
                emit(ctx, channel, self.bufs[idx].as_ptr(), self.bufs[idx].len());
            }
        }
    }
}

#[no_mangle]
pub extern "C" fn bm_pipe_lines_new() -> *mut PipeLines {
    Box::into_raw(Box::default())
}

/// # Safety
/// Consumes a unique handle returned by `bm_pipe_lines_new`, or ignores null.
#[no_mangle]
pub unsafe extern "C" fn bm_pipe_lines_free(pl: *mut PipeLines) {
    if !pl.is_null() {
        drop(Box::from_raw(pl));
    }
}

/// # Safety
/// `pl` and `ctx` are borrowed for this call; `data` must be valid for `len` bytes when non-null.
#[no_mangle]
pub unsafe extern "C" fn bm_pipe_lines_push(
    pl: *mut PipeLines,
    channel: u32,
    data: *const u8,
    len: usize,
    emit: EmitFn,
    ctx: *mut c_void,
) {
    let (Some(pl), false) = (pl.as_mut(), data.is_null() || len == 0) else {
        return;
    };
    pl.push(channel, std::slice::from_raw_parts(data, len), emit, ctx);
}

/// # Safety
/// `pl` and `ctx` are borrowed for this call.
#[no_mangle]
pub unsafe extern "C" fn bm_pipe_lines_flush(
    pl: *mut PipeLines,
    channel: u32,
    emit: EmitFn,
    ctx: *mut c_void,
) {
    if let Some(pl) = pl.as_mut() {
        pl.flush(channel, emit, ctx);
    }
}

/// # Safety
/// `pl` and `ctx` are borrowed for this call.
#[no_mangle]
pub unsafe extern "C" fn bm_pipe_lines_flush_all(
    pl: *mut PipeLines,
    emit: EmitFn,
    ctx: *mut c_void,
) {
    if let Some(pl) = pl.as_mut() {
        pl.flush_all(emit, ctx);
    }
}

/// # Safety
/// `pl` and `ctx` are borrowed for this call; emitted slices are borrowed for the callback only.
#[no_mangle]
pub unsafe extern "C" fn bm_pipe_lines_peek(
    pl: *const PipeLines,
    emit: EmitFn,
    ctx: *mut c_void,
) {
    if let Some(pl) = pl.as_ref() {
        pl.peek(emit, ctx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    extern "C" fn collect(ctx: *mut c_void, channel: u32, data: *const u8, len: usize) {
        let out = unsafe { &mut *ctx.cast::<Vec<(u32, Vec<u8>)>>() };
        let bytes = unsafe { std::slice::from_raw_parts(data, len) };
        out.push((channel, bytes.to_vec()));
    }

    #[test]
    fn interleaving_partial_stdout_and_stderr_keeps_lines_separate() {
        let mut pl = PipeLines::default();
        let mut out = Vec::<(u32, Vec<u8>)>::new();
        let ctx = (&mut out as *mut Vec<_>).cast::<c_void>();
        pl.push(1, b"standard ", collect, ctx);
        assert!(out.is_empty());
        pl.push(2, b"separate error\n", collect, ctx);
        pl.push(1, b"output\n", collect, ctx);
        pl.flush_all(collect, ctx);
        assert_eq!(
            out,
            vec![
                (2, b"separate error\n".to_vec()),
                (1, b"standard output\n".to_vec()),
            ]
        );
    }

    #[test]
    fn flushing_partial_stream_separates_following_stream_with_newline() {
        let mut pl = PipeLines::default();
        let mut out = Vec::<(u32, Vec<u8>)>::new();
        let ctx = (&mut out as *mut Vec<_>).cast::<c_void>();
        pl.push(1, b"partial-out", collect, ctx);
        pl.flush(1, collect, ctx);
        pl.push(2, b"err-line\n", collect, ctx);
        assert_eq!(
            out,
            vec![
                (1, b"partial-out".to_vec()),
                (2, b"\n".to_vec()),
                (2, b"err-line\n".to_vec()),
            ]
        );
    }

    #[test]
    fn peek_exposes_partial_bytes_without_draining() {
        let mut pl = PipeLines::default();
        let mut seen = Vec::<(u32, Vec<u8>)>::new();
        let mut out = Vec::<(u32, Vec<u8>)>::new();
        pl.push(1, b"before ", collect, (&mut out as *mut Vec<_>).cast());
        assert!(out.is_empty());
        pl.peek(collect, (&mut seen as *mut Vec<_>).cast());
        assert_eq!(seen, vec![(1, b"before ".to_vec())]);
        pl.push(2, b"err\n", collect, (&mut out as *mut Vec<_>).cast());
        pl.push(1, b"after\n", collect, (&mut out as *mut Vec<_>).cast());
        assert_eq!(
            out,
            vec![(2, b"err\n".to_vec()), (1, b"before after\n".to_vec())]
        );
    }
}
