#pragma once
/* include/backmux/app_bar.h - Rust-owned bottom-bar layout, rank shortening/
 * dropping, Left/Right Button Manager with inward stacking, and unified
 * ' ☰ ' Menu model (crates/backmux-app/src/bar.rs, bar_menu.rs). */
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

struct bm_bar;

#define BM_BTN_NONE 0xFFu
#define BM_BAR_F_BRIEF 0x01u

/* Optional button IDs managed by the Button Manager.
 * Non-optional anchor (' ☰ ' far left) is always present and cannot be hidden. */
enum bm_bar_btn {
    BM_BTN_COUNTERS = 0,
    BM_BTN_CHAT = 1,
    BM_BTN_INFO = 2,
    BM_BTN_RECORDS = 3,
    BM_BTN_MOVE = 4,
    BM_BTN_LOCK = 5,
    BM_BTN_SLIDE = 6,
    BM_BTN_EQUAL = 7,
    BM_BTN_HELP = 8,
    BM_BTN_STATS = 9,
    BM_BTN_CLOCK = 10,
    BM_BTN_TODO = 11,
    BM_BTN_AGENTS = 12,
    BM_BTN_EFFECTS = 13,
    BM_BTN_VAULT = 14,
    BM_BTN_SERVER = 15,
    BM_BTN_WINDOWS = 16,
    BM_BTN_ZONES = 17,
    BM_BTN_WEATHER = 18,
    BM_BTN_DRAIN = 19,
    BM_BTN_COUNT = 20
};

/* Menu actions dispatched when the user selects an item from ' ☰ ' Menu. */
enum bm_menu_act {
    BM_MENU_NONE = 0,
    BM_MENU_CHAT = 1,
    BM_MENU_RECORDS = 2,
    BM_MENU_ZOOM_BAR = 3,
    BM_MENU_BUTTONS = 4,
    BM_MENU_TODO = 5,
    BM_MENU_AGENTS = 6,
    BM_MENU_EFFECTS = 7,
    BM_MENU_VAULT = 8,
    BM_MENU_SERVER = 9,
    BM_MENU_HELP = 10,
    BM_MENU_LAUNCHER = 11,
    BM_MENU_PREFIX = 12,
    BM_MENU_RECOVER_LOST = 13,
    BM_MENU_EXPORT = 14,
    BM_MENU_WEATHER = 15
};

/* Candidate bar item passed from C runtime into bm_bar_layout(). */
struct bm_bar_item_in {
    uint8_t btn_id;      /* BM_BTN_* or BM_BTN_NONE for anchors/dynamic items */
    uint8_t group;       /* 0 left, 1 center (pinned terminals/hint), 2 right */
    uint8_t rank;        /* higher stays longer before dropping; 99 = never drop */
    uint8_t brief_rank;  /* higher stays in full form longer */
    uint16_t full_w;     /* display columns of full form */
    uint16_t brief_w;    /* display columns of brief form (0 = none) */
    uint8_t action;      /* opaque C enum bar_act */
    uint8_t payload;     /* opaque payload (e.g., pinned bar pane index) */
    uint8_t slot_index;  /* caller's array index returned in out[] */
};

struct bm_bar_item_out {
    uint16_t x0;
    uint16_t x1;
    uint8_t slot_index;
    uint8_t group;
    uint8_t action;
    uint8_t payload;
    uint8_t flags; /* BM_BAR_F_* */
};

struct bm_bar *bm_bar_open(void);
void bm_bar_close(struct bm_bar *bar);

/* Persistence using user config value ("bar-layout"). */
void bm_bar_load(struct bm_bar *bar, const char *value);
size_t bm_bar_save(const struct bm_bar *bar, char *out, size_t cap);
void bm_bar_reset(struct bm_bar *bar);

/* Query & edit Button Manager configuration. */
bool bm_bar_auto_chat(const struct bm_bar *bar);
bool bm_bar_btn_visible(const struct bm_bar *bar, uint8_t btn_id);
/* 0 = Left, 2 = Right. */
uint8_t bm_bar_btn_side(const struct bm_bar *bar, uint8_t btn_id);
/* Toggling on stacks inward: tail of Left (before Braille pair) or head of Right. */
void bm_bar_btn_toggle(struct bm_bar *bar, uint8_t btn_id);
void bm_bar_btn_switch_side(struct bm_bar *bar, uint8_t btn_id);
/* Position within optional items of that side (-1 if hidden). */
int8_t bm_bar_btn_order(const struct bm_bar *bar, uint8_t btn_id);

/* Lay out visible items inside tcols. Enforces:
 * - ' ☰ ' far left, optional Left items in order, Braille pair rightmost in Left
 * - group 1 centered between Left and Right
 * - Right items in order against right edge (with dynamic Shelf inner-left)
 * Returns number of placed items written to out (<= out_cap). */
size_t bm_bar_layout(const struct bm_bar *bar, const struct bm_bar_item_in *items, size_t count,
                     uint16_t tcols, struct bm_bar_item_out *out, size_t out_cap);
/* The left column nearest to want with width free columns among the placed
 * items, or -1. For a button the user has dragged along the bar. */
int bm_bar_free_spot(const struct bm_bar_item_out *placed, size_t count, int tcols, int width, int want);

/* Unified ' ☰ ' Menu model. */
void bm_menu_open(struct bm_bar *bar, int16_t anchor_x);
void bm_menu_close(struct bm_bar *bar);
bool bm_menu_is_open(const struct bm_bar *bar);
uint8_t bm_menu_count(const struct bm_bar *bar);
const char *bm_menu_label(const struct bm_bar *bar, uint8_t index);
uint8_t bm_menu_action(const struct bm_bar *bar, uint8_t index);
uint8_t bm_menu_selected(const struct bm_bar *bar);
void bm_menu_set_selected(struct bm_bar *bar, uint8_t sel);
void bm_menu_place(const struct bm_bar *bar, uint16_t arows, uint16_t tcols,
                   uint16_t *y, uint16_t *x, uint16_t *h, uint16_t *w);
uint8_t bm_menu_key(struct bm_bar *bar, const unsigned char *key, size_t len, bool *out_close);

/* Button Manager dialog model. */
void bm_btns_open(struct bm_bar *bar);
void bm_btns_close(struct bm_bar *bar);
bool bm_btns_is_open(const struct bm_bar *bar);
uint8_t bm_btns_count(void);
uint8_t bm_btns_id_at(uint8_t index);
uint8_t bm_btns_selected(const struct bm_bar *bar);
void bm_btns_set_selected(struct bm_bar *bar, uint8_t sel);
const char *bm_btns_label(uint8_t btn_id);
/* Returns true if config changed (caller should save bar-layout). Sets *out_close on Esc. */
bool bm_btns_key(struct bm_bar *bar, const unsigned char *key, size_t len, bool *out_close);

/* Prefix Key picker dialog model (crates/backmux-app/src/prefix_picker.rs). */
void bm_prefix_open(struct bm_bar *bar, uint8_t current_lead);
void bm_prefix_close(struct bm_bar *bar);
bool bm_prefix_is_open(const struct bm_bar *bar);
uint8_t bm_prefix_count(void);
uint8_t bm_prefix_selected(const struct bm_bar *bar);
void bm_prefix_set_selected(struct bm_bar *bar, uint8_t sel);
uint8_t bm_prefix_byte_at(uint8_t index);
const char *bm_prefix_label_at(uint8_t index);
/* Format canonical settings value ("ctrl-space", "ctrl-a", ..., "ctrl-_"). */
size_t bm_prefix_canonical(uint8_t lead, char *out, size_t cap);
/* Returns true if the prefix key should be changed to *out_lead (or reset when *out_reset).
 * Pass ctrl_chord_byte >= 0 when backmux_term_ctrl_chord_byte decoded a multi-byte chord. */
bool bm_prefix_key(struct bm_bar *bar, const unsigned char *key, size_t len, int ctrl_chord_byte,
                   uint8_t *out_lead, bool *out_reset, bool *out_close);
