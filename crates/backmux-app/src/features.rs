//! Compile-time modular feature flags shared with C menus and commands.

pub const BM_FEAT_AI: u8 = 1 << 0;
pub const BM_FEAT_WEB: u8 = 1 << 1;
pub const BM_FEAT_MONTY: u8 = 1 << 2;
pub const BM_FEAT_FX: u8 = 1 << 3;
pub const BM_FEAT_PLAYER: u8 = 1 << 4;

pub const fn compiled_features() -> u8 {
    let mut mask = 0u8;
    if cfg!(feature = "ai") {
        mask |= BM_FEAT_AI;
    }
    if cfg!(feature = "web") {
        mask |= BM_FEAT_WEB;
    }
    if cfg!(feature = "monty") {
        mask |= BM_FEAT_MONTY;
    }
    if cfg!(feature = "fx") {
        mask |= BM_FEAT_FX;
    }
    if cfg!(feature = "player") {
        mask |= BM_FEAT_PLAYER;
    }
    mask
}

#[no_mangle]
pub extern "C" fn bm_compiled_features() -> u8 {
    compiled_features()
}
