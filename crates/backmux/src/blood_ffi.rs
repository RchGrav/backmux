//! C11 FFI bindings to `blood/cabi` (`libbackmux_blood.a`) for vault crypto,
//! streaming Aho-Corasick masking, and Pinot v8 recording & center-out search.
#![allow(dead_code)]

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CPinotCenterOutHit {
    pub chunk_idx: u32,
    pub row: u16,
    pub pad: u16,
    pub beat: u64,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CPinotRecorderStats {
    pub keyframes: u64,
    pub spatial_xor: u64,
    pub spatial_rotate: u64,
    pub logical_lines: u64,
    pub glyph_entries: u64,
    pub uncompressed_bytes: u64,
}

extern "C" {
    pub fn bm_blood_vault_derive_key(
        machine_id_ptr: *const u8,
        machine_id_len: usize,
        uid: u32,
        username_ptr: *const u8,
        username_len: usize,
        salt_ptr: *const u8,
        salt_len: usize,
        out_key32_ptr: *mut u8,
        out_key32_len: usize,
    ) -> i32;

    pub fn bm_blood_vault_aead_encrypt(
        key_ptr: *const u8,
        key_len: usize,
        salt_ptr: *const u8,
        salt_len: usize,
        nonce_ptr: *const u8,
        nonce_len: usize,
        pt_ptr: *const u8,
        pt_len: usize,
        out_ct_ptr: *mut u8,
        out_ct_len: usize,
        out_len: *mut u64,
    ) -> i32;

    pub fn bm_blood_vault_aead_decrypt(
        key_ptr: *const u8,
        key_len: usize,
        salt_ptr: *const u8,
        salt_len: usize,
        nonce_ptr: *const u8,
        nonce_len: usize,
        ct_ptr: *const u8,
        ct_len: usize,
        out_pt_ptr: *mut u8,
        out_pt_len: usize,
        out_len: *mut u64,
    ) -> i32;

    pub fn bm_blood_masker_new(packed_ptr: *const u8, packed_len: usize) -> u64;
    pub fn bm_blood_masker_free(h: u64);
    pub fn bm_blood_masker_is_empty(h: u64) -> bool;
    pub fn bm_blood_masker_max_pattern_len(h: u64) -> u64;
    pub fn bm_blood_masker_match_ranges(
        h: u64,
        input_ptr: *const u8,
        input_len: usize,
        out_pairs_ptr: *mut u64,
        out_pairs_len: usize,
        out_u64_count: *mut u64,
    ) -> i32;
    pub fn bm_blood_masker_apply(
        h: u64,
        input_ptr: *const u8,
        input_len: usize,
        out_buf_ptr: *mut u8,
        out_buf_len: usize,
        out_len: *mut u64,
    ) -> i32;
    pub fn bm_blood_mask_stream_push(
        masker_h: u64,
        pending_ptr: *const u8,
        pending_len: usize,
        masked_prefix_in: u64,
        chunk_ptr: *const u8,
        chunk_len: usize,
        out_buf_ptr: *mut u8,
        out_buf_len: usize,
        out_len: *mut u64,
        out_pending_ptr: *mut u8,
        out_pending_len_cap: usize,
        out_pending_len: *mut u64,
        out_masked_prefix: *mut u64,
    ) -> i32;
    pub fn bm_blood_mask_stream_finish(
        masker_h: u64,
        pending_ptr: *const u8,
        pending_len: usize,
        masked_prefix_in: u64,
        out_buf_ptr: *mut u8,
        out_buf_len: usize,
        out_len: *mut u64,
    ) -> i32;

    pub fn bm_blood_pinot_session_new(rows: u16, cols: u16, is_pty: bool) -> u64;
    pub fn bm_blood_pinot_session_free(h: u64);
    pub fn bm_blood_pinot_session_feed(h: u64, bytes_ptr: *const u8, bytes_len: usize) -> i32;
    pub fn bm_blood_pinot_session_resize(h: u64, rows: u16, cols: u16) -> i32;
    pub fn bm_blood_pinot_session_record_beat(h: u64, beat: u64) -> u64;
    pub fn bm_blood_pinot_session_beat_count(h: u64) -> u64;
    pub fn bm_blood_pinot_session_seal_chunk(
        h: u64,
        session: u64,
        ns: u64,
        window: u64,
        index: u32,
        base: u32,
        clear_beats: bool,
        out_buf_ptr: *mut u8,
        out_buf_len: usize,
        out_len: *mut u64,
    ) -> i32;
    pub fn bm_blood_pinot_search_center_out(
        packed_ptr: *const u8,
        packed_len: usize,
        center_chunk: u64,
        query_ptr: *const u8,
        query_len: usize,
        max_hits: u64,
        out_hits_ptr: *mut CPinotCenterOutHit,
        out_hits_len: usize,
        out_count: *mut u64,
    ) -> i32;
    pub fn bm_blood_pinot_strip_ansi(
        input_ptr: *const u8,
        input_len: usize,
        out_buf_ptr: *mut u8,
        out_buf_len: usize,
        out_len: *mut u64,
    ) -> i32;
    pub fn bm_blood_pinot_clean_log(
        raw_ptr: *const u8,
        raw_len: usize,
        rows: u16,
        cols: u16,
        out_buf_ptr: *mut u8,
        out_buf_len: usize,
        out_len: *mut u64,
    ) -> i32;
    pub fn bm_blood_pinot_extract_chunk_lines(
        chunk_ptr: *const u8,
        chunk_len: usize,
        out_buf_ptr: *mut u8,
        out_buf_len: usize,
        out_len: *mut u64,
    ) -> i32;
    pub fn bm_blood_pinot_session_stats(h: u64, out_stats: *mut CPinotRecorderStats) -> i32;
    pub fn bm_blood_pinot_session_term_modes(h: u64) -> u16;
    pub fn bm_blood_pinot_session_sync_held(h: u64) -> bool;
    pub fn bm_blood_pinot_session_seal_canonical(
        h: u64,
        session: u64,
        index: u32,
        base: u32,
        min_beat: u64,
        max_beat: u64,
        seal_flags: u32,
        out_buf_ptr: *mut u8,
        out_buf_len: usize,
        out_len: *mut u64,
    ) -> i32;
    pub fn bm_blood_pinot_session_welcome(
        h: u64,
        out_buf_ptr: *mut u8,
        out_buf_len: usize,
        out_len: *mut u64,
    ) -> i32;
    pub fn bm_blood_pinot_session_dict(
        h: u64,
        out_buf_ptr: *mut u8,
        out_buf_len: usize,
        out_len: *mut u64,
    ) -> i32;
    pub fn bm_blood_pinot_session_bootstrap_kf(
        h: u64,
        out_buf_ptr: *mut u8,
        out_buf_len: usize,
        out_len: *mut u64,
    ) -> i32;
    pub fn bm_blood_pinot_session_last_beat_wire(
        h: u64,
        out_buf_ptr: *mut u8,
        out_buf_len: usize,
        out_len: *mut u64,
    ) -> i32;
    pub fn bm_blood_pinot_session_verify_replay(h: u64) -> i32;
}
