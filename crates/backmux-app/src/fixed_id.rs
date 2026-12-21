//! Stack-inline fixed-length ASCII identifiers (no heap allocation for 12-hex
//! process/pane IDs or 16-hex linked store IDs).
use libc::c_char;
use std::fmt;

/// NUL-terminated inline buffer holding up to 15 ASCII bytes (e.g. 12-hex
/// process and pane IDs) for direct C interop with zero heap allocation.
#[repr(transparent)]
#[derive(Clone, Copy, Default, PartialEq, Eq, Hash)]
pub(crate) struct FixedId([u8; 16]);

const _: () = {
    assert!(core::mem::size_of::<FixedId>() == 16);
    assert!(core::mem::align_of::<FixedId>() == 1);
};

impl FixedId {
    pub(crate) const EMPTY: Self = Self([0; 16]);

    pub(crate) fn from_str(s: &str) -> Self {
        let mut id = Self::EMPTY;
        id.set(s);
        id
    }

    pub(crate) fn set(&mut self, s: &str) {
        self.0 = [0; 16];
        let bytes = s.as_bytes();
        let n = bytes.len().min(15);
        self.0[..n].copy_from_slice(&bytes[..n]);
    }

    pub(crate) fn clear(&mut self) {
        self.0 = [0; 16];
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.0[0] == 0
    }

    pub(crate) fn as_str(&self) -> &str {
        let len = self.0.iter().position(|&b| b == 0).unwrap_or(15);
        core::str::from_utf8(&self.0[..len]).unwrap_or("")
    }

    pub(crate) fn as_c_ptr(&self) -> *const c_char {
        self.0.as_ptr().cast::<c_char>()
    }
}

impl fmt::Debug for FixedId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("FixedId").field(&self.as_str()).finish()
    }
}

impl PartialEq<&str> for FixedId {
    fn eq(&self, other: &&str) -> bool {
        self.as_str() == *other
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stores_clears_and_truncates_safely() {
        let mut id = FixedId::from_str("0123456789ab");
        assert_eq!(id.as_str(), "0123456789ab");
        assert!(id == "0123456789ab");
        assert!(!id.is_empty());
        id.set("abcdefghijklmnopqr");
        assert_eq!(id.as_str().len(), 15);
        assert_eq!(id.0[15], 0);
        id.clear();
        assert!(id.is_empty());
        assert_eq!(id.as_str(), "");
    }
}
