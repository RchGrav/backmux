//! Foreign C11 declarations for symbols exported by `blood/cabi` (`libbackmux_blood.a`).
#![allow(dead_code)]

use crate::fill::{Fill, Panes};
use crate::viewport::{ScrollbarThumb, ViewportMap};
use crate::zones::{Choice, Window, Windows};
use crate::zoom_motion::ZoomRect;
use libc::c_char;

#[repr(C)]
pub struct BmHostFns {
    pub init_resolver: u64,
    pub cli_main: u64,
    pub show_help: u64,
    pub sanitize_stdio_and_locale: u64,
    pub capture_self_bin: u64,
    pub init_services: u64,
    pub try_askpass: u64,
    pub try_worker: u64,
    pub run_export: u64,
    pub run_operations: u64,
}

extern "C" {
    pub fn bm_blood_main(argc: i32, argv_raw: u64, host: *const BmHostFns) -> i32;
    pub fn bm_blood_password_prompt(question_ptr: *const u8, question_len: usize) -> bool;
    pub fn bm_blood_bt_selftest(out_beat: *mut u64) -> i32;
    pub fn bm_blood_indexed_rgb(idx: u8) -> u32;

    pub fn bm_blood_watermark_braille_svg(
        svg_utf8_ptr: *const u8,
        svg_utf8_len: usize,
        out_masks_ptr: *mut u8,
        out_masks_len: usize,
        out_has_natural: *mut u8,
        out_natural: *mut u64,
    ) -> i32;

    pub fn bm_blood_vault_seal(
        machine_id_ptr: *const u8,
        machine_id_len: usize,
        uid: u32,
        username_ptr: *const u8,
        username_len: usize,
        salt_in_ptr: *const u8,
        salt_in_len: usize,
        nonce_in_ptr: *const u8,
        nonce_in_len: usize,
        plaintext_ptr: *const u8,
        plaintext_len: usize,
        out_buf_ptr: *mut u8,
        out_buf_len: usize,
        out_len: *mut u64,
    ) -> i32;

    pub fn bm_blood_vault_open(
        machine_id_ptr: *const u8,
        machine_id_len: usize,
        uid: u32,
        username_ptr: *const u8,
        username_len: usize,
        blob_ptr: *const u8,
        blob_len: usize,
        out_buf_ptr: *mut u8,
        out_buf_len: usize,
        out_len: *mut u64,
    ) -> i32;

    pub fn bm_fill_panes(x: u32, y: u32, w: u32, h: u32, input: Panes) -> Fill;
    pub fn bm_zone_decide(choice: Choice, event: i32, current: i32, owner: i32, local: bool) -> Choice;
    pub fn bm_free_subquad(occupied: u32) -> i32;
    pub fn bm_pull_home(free_homes: u64, visible: u64) -> i32;
    pub fn bm_zone_window(table: *const Windows, zone: i32) -> Window;
    pub fn bm_zone_remember(table: *mut Windows, zone: i32, window: Window) -> bool;
    pub fn bm_link_color_fg(color: u8) -> u8;

    pub fn bm_compositor_wait_timeout(
        refresh: i64,
        scroll: i64,
        link: i64,
        flash: i64,
        chat: i64,
        hold: i64,
        bus: i64,
        approval: i64,
        effect: i64,
        motion: i64,
        requested_zone: i32,
        zone_deadline: i64,
        now_ms: i64,
    ) -> i32;

    pub fn bm_viewport_compute(
        source_cols: u16,
        source_rows: u16,
        pane_cols: u16,
        pane_rows: u16,
        pan_right: u16,
        pan_up: u16,
    ) -> ViewportMap;
    pub fn bm_viewport_pane_to_mouse(
        vp: ViewportMap,
        pane_col: i32,
        pane_row: i32,
        out_src_col: *mut u16,
        out_src_row: *mut u16,
    ) -> bool;
    pub fn bm_viewport_source_to_pane(
        vp: ViewportMap,
        src_col: i32,
        src_row: i32,
        out_pane_col: *mut u16,
        out_pane_row: *mut u16,
    ) -> bool;
    pub fn bm_viewport_is_cropped_wide(rel_col: u16, visible_cols: u16, cell_width: u8) -> bool;
    pub fn bm_viewport_scrollbar(
        track_len: u16,
        visible_extent: u16,
        source_extent: u16,
        source_origin: u16,
    ) -> ScrollbarThumb;
    pub fn bm_viewport_scrollbar_drag(
        track_len: u16,
        visible_extent: u16,
        source_extent: u16,
        thumb_offset: i32,
        out_origin: *mut u16,
    ) -> bool;
    pub fn bm_viewport_reveal_cursor(
        source_cols: u16,
        source_rows: u16,
        pane_cols: u16,
        pane_rows: u16,
        cursor_col: u16,
        cursor_row: u16,
        pan_right: *mut u16,
        pan_up: *mut u16,
    );

    pub fn bm_zoom_motion_new() -> u64;
    pub fn bm_zoom_motion_free(h: u64);
    pub fn bm_zoom_motion_set_policy(h: u64, policy: u8);
    pub fn bm_zoom_motion_policy(h: u64) -> u8;
    pub fn bm_zoom_motion_begin(
        h: u64,
        pane_id: *const c_char,
        from_if_idle: ZoomRect,
        target: ZoomRect,
        now_ms: i64,
        duration_ms: f64,
    );
    pub fn bm_zoom_motion_sample(h: u64, now_ms: i64, out_rect: *mut ZoomRect) -> bool;
    pub fn bm_zoom_motion_active(h: u64) -> bool;
    pub fn bm_zoom_motion_cancel(h: u64);
    pub fn bm_zoom_motion_take_settled_fit(
        h: u64,
        cur_cols: u16,
        cur_rows: u16,
        out_cols: *mut u16,
        out_rows: *mut u16,
    ) -> bool;
    pub fn bm_blood_zoom_motion_pane_id_copy(h: u64, out_buf: *mut u8, out_len: usize) -> u64;
    pub fn bm_blood_zoom_motion_sample_f64(
        h: u64,
        now_ms: i64,
        out_pos: *mut f64,
        out_pos_len: usize,
        out_vel: *mut f64,
        out_vel_len: usize,
    ) -> bool;

    pub fn bm_float_mgr_open() -> u64;
    pub fn bm_float_mgr_close(h: u64);
    pub fn bm_float_open(h: u64, id: u8, x: i16, y: i16, w: u16, hh: u16, min_w: u16, min_h: u16);
    pub fn bm_float_close(h: u64, id: u8);
    pub fn bm_float_set_user_rect(h: u64, id: u8, x: i16, y: i16, w: u16, hh: u16, min_w: u16, min_h: u16);
    pub fn bm_float_fit(h: u64, id: u8, w: u16, hh: u16, rows: u16, cols: u16);
    pub fn bm_float_step(
        h: u64,
        id: u8,
        now_ms: i64,
        motion_ms: f64,
        x: *mut i16,
        y: *mut i16,
        w: *mut u16,
        hh: *mut u16,
    ) -> bool;
    pub fn bm_float_rect(h: u64, id: u8, x: *mut i16, y: *mut i16, w: *mut u16, hh: *mut u16) -> bool;
    pub fn bm_float_is_open(h: u64, id: u8) -> bool;
    pub fn bm_float_is_shelved(h: u64, id: u8) -> bool;
    pub fn bm_float_is_pinned(h: u64, id: u8) -> bool;
    pub fn bm_float_toggle_pin(h: u64, id: u8) -> bool;
    pub fn bm_float_set_pinned(h: u64, id: u8, pinned: bool);
    pub fn bm_float_shelve_anim(
        h: u64,
        now_ms: i64,
        motion_ms: f64,
        x: *mut i16,
        y: *mut i16,
        w: *mut u16,
        hh: *mut u16,
    ) -> bool;
    pub fn bm_float_set_shelf_anchor(h: u64, anchor_x: i16, bar_row: u16);
    pub fn bm_float_shelve(h: u64, id: u8);
    pub fn bm_float_unshelve(h: u64, id: u8, now_ms: i64);
    pub fn bm_float_shelf_count(h: u64) -> u8;
    pub fn bm_float_shelf_id_at(h: u64, index: u8) -> u8;
    pub fn bm_float_shelf_label(id: u8) -> *const c_char;
    pub fn bm_float_part_at(h: u64, id: u8, row: i16, col: i16) -> u8;
    pub fn bm_float_pointer(h: u64, id: u8, b: u8, row: i16, col: i16, release: bool, rows: u16, cols: u16) -> u8;
    pub fn bm_float_on_pane_focus(
        h: u64,
        pane_id: *const c_char,
        pane_row: i16,
        pane_col: i16,
        pane_rows: u16,
        pane_cols: u16,
        arows: u16,
        tcols: u16,
        now_ms: i64,
        active_float: u8,
    ) -> bool;
    pub fn bm_shelf_open(h: u64, anchor_x: i16);
    pub fn bm_shelf_close(h: u64);
    pub fn bm_shelf_is_open(h: u64) -> bool;
    pub fn bm_shelf_selected(h: u64) -> u8;
    pub fn bm_shelf_set_selected(h: u64, sel: u8);
    pub fn bm_shelf_place(h: u64, arows: u16, tcols: u16, y: *mut u16, x: *mut u16, hh: *mut u16, w: *mut u16);
    pub fn bm_shelf_key(h: u64, key: *const u8, len: usize, out_pin: *mut bool, out_close: *mut bool) -> u8;

    pub fn bm_zoom_peek_open() -> u64;
    pub fn bm_zoom_peek_close(h: u64);
    pub fn bm_zoom_active(h: u64) -> bool;
    pub fn bm_blood_zoom_pane_id_copy(h: u64, out_buf: *mut u8, out_len: usize) -> u64;
    pub fn bm_zoom_toggle(
        h: u64,
        target_id: *const c_char,
        current_focus_id: *const c_char,
        allow_single: bool,
        restore_focus: *mut c_char,
        cap: u64,
    ) -> i8;
    pub fn bm_zoom_exit(h: u64, restore_focus: *mut c_char, cap: u64) -> bool;
    pub fn bm_zoom_follow(h: u64, pane_id: *const c_char);
    pub fn bm_zoom_on_pane_gone(h: u64, pane_id: *const c_char, restore_focus: *mut c_char, cap: u64) -> bool;
    pub fn bm_zoom_bar_has(h: u64, pane_id: *const c_char) -> bool;
    pub fn bm_zoom_bar_toggle(h: u64, pane_id: *const c_char) -> bool;
    pub fn bm_zoom_bar_count(h: u64) -> u8;
    pub fn bm_blood_zoom_bar_at_copy(h: u64, index: u8, out_buf: *mut u8, out_len: usize) -> u64;
    pub fn bm_zoom_panel_click(h: u64, pane_id: *const c_char, now_ms: i64) -> bool;
    pub fn bm_pane_menu_open(
        h: u64,
        pane_id: *const c_char,
        title: *const c_char,
        flags: u8,
        free_slot: i16,
        row: i16,
        col: i16,
    );
    pub fn bm_pane_menu_close(h: u64);
    pub fn bm_pane_menu_is_open(h: u64) -> bool;
    pub fn bm_blood_pane_menu_title_copy(h: u64, out_buf: *mut u8, out_len: usize) -> u64;
    pub fn bm_blood_pane_menu_target_id_copy(h: u64, out_buf: *mut u8, out_len: usize) -> u64;
    pub fn bm_pane_menu_target_slot(h: u64) -> i16;
    pub fn bm_pane_menu_count(h: u64) -> u8;
    pub fn bm_blood_pane_menu_label_copy(h: u64, index: u8, out_buf: *mut u8, out_len: usize) -> u64;
    pub fn bm_pane_menu_usable(h: u64, index: u8) -> bool;
    pub fn bm_pane_menu_action(h: u64, index: u8) -> u8;
    pub fn bm_pane_menu_selected(h: u64) -> u8;
    pub fn bm_pane_menu_set_selected(h: u64, sel: u8);
    pub fn bm_pane_menu_place(h: u64, arows: u16, tcols: u16, y: *mut u16, x: *mut u16, hh: *mut u16, w: *mut u16);
    pub fn bm_pane_menu_key(h: u64, key: *const u8, len: usize, out_close: *mut bool) -> u8;

    pub fn bm_agy_submit(header: *const c_char, screen: *const c_char) -> u64;
    pub fn bm_agy_update(slot_ptr: *mut u64, screen: *const c_char) -> bool;
    pub fn bm_blood_agy_submit_expired(header: *const c_char, screen: *const c_char) -> u64;
    pub fn bm_blood_agy_matches(h: u64, screen: *const c_char) -> bool;
    pub fn bm_blood_agy_free(h: u64);
}
