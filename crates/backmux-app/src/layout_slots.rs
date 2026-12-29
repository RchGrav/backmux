//! Numbered layouts are projections of layout zero. Source and destination
//! indices are zone-local home ranks, never process handles or names.
use std::ffi::{c_char, CStr};

const EMPTY: u8 = 0;
const N: usize = 36;

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layout {
    x: u8,
    y: u8,
    w: u8,
    h: u8,
    grid: u8,
    wide: [u8; 9],
    // One-based source at each destination. Zero leaves space for expansion.
    source: [u8; N],
    columns: [u16; 6],
    rows: [u16; 6],
}

impl Layout {
    fn inside(self, rank: usize) -> bool {
        let x = (rank / 4 % 3 * 2 + rank % 2) as u8;
        let y = (rank / 12 * 2 + rank / 2 % 2) as u8;
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }

    fn project(mut self, occupied: u64) -> Self {
        // An absent source remains reserved. Only park additional processes
        // outside the viewport, leaving them available for explicit placement.
        let mut extra = occupied;
        for &src in &self.source {
            if src != EMPTY {
                extra &= !(1 << (src - 1));
            }
        }
        for i in 0..N {
            if extra == 0 {
                break;
            }
            if self.source[i] == EMPTY && !self.inside(i) {
                let bit = extra.trailing_zeros();
                self.source[i] = bit as u8 + 1;
                extra &= extra - 1;
            }
        }
        self
    }

    fn encode(self) -> String {
        let mut fields = vec![
            1,
            self.x as u16,
            self.y as u16,
            self.w as u16,
            self.h as u16,
            self.grid as u16,
        ];
        fields.extend(self.wide.map(u16::from));
        fields.extend(self.source.map(u16::from));
        fields.extend(self.columns);
        fields.extend(self.rows);
        fields
            .iter()
            .map(u16::to_string)
            .collect::<Vec<_>>()
            .join(",")
    }

    fn decode(s: &str) -> Option<Self> {
        let mut fields = s.split(',');
        let mut bytes = [0u8; 51];
        for b in &mut bytes {
            *b = fields.next()?.parse().ok()?;
        }
        let [version, x, y, w, h, grid, ..] = bytes;
        if version != 1
            || x >= 6
            || y >= 6
            || !(1..=6).contains(&w)
            || !(1..=6).contains(&h)
            || bytes[5..15].iter().any(|&v| v > 1)
        {
            return None;
        }
        let wide = bytes[6..15].try_into().ok()?;
        let source = bytes[15..].try_into().ok()?;
        let mut seen = [false; N + 1];
        for &v in &bytes[15..] {
            if v > 0 && std::mem::replace(seen.get_mut(v as usize)?, true) {
                return None;
            }
        }
        let mut columns = [0; 6];
        let mut rows = [0; 6];
        for v in columns.iter_mut().chain(&mut rows) {
            *v = fields.next()?.parse().ok()?;
            if !(1..=1000).contains(v) {
                return None;
            }
        }
        fields.next().is_none().then_some(Self {
            x,
            y,
            w,
            h,
            grid,
            wide,
            source,
            columns,
            rows,
        })
    }
}

#[derive(Default)]
pub struct Slots([[Option<Layout>; 9]; 9]);

#[no_mangle]
pub extern "C" fn bm_slots_open() -> *mut Slots {
    Box::into_raw(Box::<Slots>::default())
}

#[no_mangle]
pub unsafe extern "C" fn bm_slots_close(slots: *mut Slots) {
    if !slots.is_null() {
        drop(Box::from_raw(slots));
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_slots_read(
    slots: &mut Slots,
    zone: u8,
    number: u8,
    value: *const c_char,
) {
    let Some(cell) = slots
        .0
        .get_mut(zone as usize)
        .and_then(|z| z.get_mut(number.wrapping_sub(1) as usize))
    else {
        return;
    };
    *cell = if value.is_null() {
        None
    } else {
        CStr::from_ptr(value).to_str().ok().and_then(Layout::decode)
    };
}

#[no_mangle]
pub extern "C" fn bm_slots_mask(slots: &Slots, zone: u8) -> u16 {
    slots.0.get(zone as usize).map_or(0, |z| {
        z.iter()
            .enumerate()
            .fold(0, |mask, (i, v)| mask | ((v.is_some() as u16) << (i + 1)))
    })
}

#[no_mangle]
pub extern "C" fn bm_slots_get(
    slots: &Slots,
    zone: u8,
    number: u8,
    base: Layout,
    occupied: u64,
) -> Layout {
    if let Some(Some(saved)) = slots
        .0
        .get(zone as usize)
        .and_then(|z| z.get(number.wrapping_sub(1) as usize))
    {
        return *saved;
    }
    let mut draft = base;
    draft.source = [0; N];
    for i in 0..N {
        if occupied & (1 << i) != 0 {
            draft.source[i] = i as u8 + 1;
        }
    }
    draft
}

#[no_mangle]
pub extern "C" fn bm_slots_project(layout: Layout, occupied: u64) -> Layout {
    layout.project(occupied)
}

#[no_mangle]
pub unsafe extern "C" fn bm_slots_encode(
    layout: Layout,
    out: *mut c_char,
    capacity: usize,
) -> bool {
    let value = layout.encode();
    if out.is_null() || value.len() >= capacity || Layout::decode(&value) != Some(layout) {
        return false;
    }
    std::ptr::copy_nonoverlapping(value.as_ptr(), out.cast(), value.len());
    *out.add(value.len()) = 0;
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    fn base() -> Layout {
        Layout {
            x: 0,
            y: 0,
            w: 2,
            h: 2,
            grid: 0,
            wide: [0; 9],
            source: [0; N],
            columns: [1000; 6],
            rows: [1000; 6],
        }
    }

    #[test]
    fn missing_markers_stay_reserved_and_extras_never_fill_the_view() {
        let mut s = base();
        s.source[0] = 3;
        s.source[2] = 2;
        let p = s.project(0b1101);
        assert_eq!(&p.source[..6], &[3, 0, 2, 0, 1, 4]);
        assert_eq!(p.project(0b1111), p);
        s.w = 6;
        s.h = 6;
        assert_eq!(s.project((1 << 36) - 1), s);
    }

    #[test]
    fn zone_slots_roundtrip_and_reject_duplicate_sources() {
        let mut bank = Slots::default();
        let mut layout = bm_slots_get(&bank, 0, 1, base(), 0b10011);
        assert_eq!(&layout.source[..5], &[1, 2, 0, 0, 5]);
        bank.0[0][0] = Layout::decode(&layout.encode());
        assert_eq!(bm_slots_mask(&bank, 0), 2);
        assert_eq!(bm_slots_mask(&bank, 1), 0);
        assert_eq!(bm_slots_get(&bank, 0, 1, base(), 0), layout);
        layout.source[3] = 1;
        assert!(Layout::decode(&layout.encode()).is_none());
        assert!(Layout::decode("1,2,3").is_none());
    }
}
