//! Unified floating-window geometry, per-window Pin toggle, and `Shelf (N)` popup state.
//! Implemented in Blood (`blood/console/src/float_host.blood` + `blood/cabi/src/float_abi.blood`).
#![allow(dead_code)]

pub const FLOAT_COUNT: usize = 10;
pub const FLOAT_NONE: u8 = 0xFF;

#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FloatPart {
    None = 0,
    Title = 1,
    Pin = 2,
    Shelve = 3,
    Close = 4,
    Body = 5,
    Resize = 6,
}

#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FloatEvent {
    None = 0,
    Took = 1,
    Closed = 2,
    Pinned = 3,
    Shelved = 4,
}
