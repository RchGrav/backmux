//! A compositor owns one lazy worker. The socket wakes its existing wait loop
//! after the worker sends a result, even if the pane has stopped producing output.
use super::Artwork;
use crate::cell::{
    BackmuxCell, BACKMUX_CELL_BG_DEFAULT, BACKMUX_CELL_BG_INDEXED, BACKMUX_CELL_FG_DEFAULT,
    BACKMUX_CELL_FG_INDEXED,
};
use std::collections::{hash_map::Entry, HashMap};
use std::ffi::{c_char, CStr};
use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::sync::mpsc::{self, Receiver, Sender};

const MAX_ROWS: usize = 16;

/// Palette fallback matching `src/console/indexed_rgb.h` for cells carrying
/// only an indexed background color (`BACKMUX_CELL_BG_INDEXED`) without cached RGB.
fn indexed_rgb(idx: u8) -> [u8; 3] {
    const ANSI: [[u8; 3]; 16] = [
        [0x00, 0x00, 0x00],
        [0xcd, 0x31, 0x31],
        [0x0d, 0xbc, 0x79],
        [0xe5, 0xe5, 0x10],
        [0x24, 0x72, 0xc8],
        [0xbc, 0x3f, 0xbc],
        [0x11, 0xa8, 0xcd],
        [0xd8, 0xda, 0xdf],
        [0x66, 0x66, 0x66],
        [0xf1, 0x4c, 0x4c],
        [0x23, 0xd1, 0x8b],
        [0xf5, 0xf5, 0x43],
        [0x3b, 0x8e, 0xea],
        [0xd6, 0x70, 0xd6],
        [0x29, 0xb8, 0xdb],
        [0xff, 0xff, 0xff],
    ];
    const CUBE: [u8; 6] = [0x00, 0x5f, 0x87, 0xaf, 0xd7, 0xff];
    if idx < 16 {
        ANSI[idx as usize]
    } else if idx < 232 {
        let v = usize::from(idx - 16);
        [CUBE[v / 36], CUBE[(v / 6) % 6], CUBE[v % 6]]
    } else {
        let g = 8 + (idx - 232) * 10;
        [g, g, g]
    }
}

struct Logo {
    masks: Vec<Vec<u8>>,
    natural: Option<usize>,
}
impl Logo {
    fn new(art: Artwork) -> Self {
        let natural = art
            .dots
            .as_ref()
            .map(|dots| (dots.height * dots.step).div_ceil(4));
        Self {
            masks: (1..=MAX_ROWS).map(|n| art.braille(n)).collect(),
            natural,
        }
    }

    fn draw(
        &self,
        frame: &mut [BackmuxCell],
        cols: usize,
        pane: &Pane,
        theme: &Theme,
        chrome: &[bool],
        mut paint: Option<&mut crate::fluitty::Paint>,
    ) {
        if pane.width < 2 || pane.height < 1 {
            return;
        }
        let available = (pane.width as usize / 2).min(pane.height as usize);
        let fit = (available * 2 / 3).clamp(1, MAX_ROWS);
        let height = self
            .natural
            .filter(|n| *n > 0 && *n <= fit && fit - *n <= 1)
            .unwrap_or(fit);
        let width = height * 2;
        let left = pane.x as i64 + (pane.width as i64 - width as i64) / 2;
        let top = pane.y as i64 + (pane.height as i64 - height as i64) / 2;
        for (i, &bits) in self.masks[height - 1].iter().enumerate() {
            if bits == 0 {
                continue;
            }
            let (x, y) = (left + (i % width) as i64, top + (i / width) as i64);
            if x < 0 || y < 0 || x >= cols as i64 || y >= (frame.len() / cols) as i64 {
                continue;
            }
            let index = y as usize * cols + x as usize;
            if chrome.get(index) == Some(&true) {
                continue;
            }
            let cell = &mut frame[index];
            // Keep text, wide characters, decorations, links and effect glyphs intact.
            if !matches!(cell.ch, 0 | 32)
                || cell.width != 1
                || cell.attrs != 0
                || cell.marks != 0
                || cell.link != 0
            {
                continue;
            }
            let bg = if cell.flags & BACKMUX_CELL_BG_DEFAULT != 0 {
                theme.bg
            } else if cell.flags & BACKMUX_CELL_BG_INDEXED != 0 && cell.bg == [0, 0, 0] {
                indexed_rgb(cell.bg_idx)
            } else {
                cell.bg
            };
            cell.ch = 0x2800 + u32::from(bits);
            cell.flags &= !(BACKMUX_CELL_FG_DEFAULT | BACKMUX_CELL_FG_INDEXED);
            for (i, c) in bg.iter().enumerate() {
                cell.fg[i] = ((u16::from(*c) * 4 + u16::from(theme.fg[i]) + 2) / 5) as u8;
            }
            if let Some(log) = paint.as_deref_mut() {
                log.mark(index, 100, *cell);
            }
        }
    }
}

#[repr(C)]
pub struct Theme {
    fg: [u8; 3],
    bg: [u8; 3],
}
#[repr(C)]
pub struct Pane {
    harness: *const c_char,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
}

struct Worker {
    wake: UnixStream,
    send: Sender<String>,
    ready: Receiver<(String, Option<Logo>)>,
}
impl Worker {
    fn start() -> Option<Self> {
        let (wake, mut notify) = UnixStream::pair().ok()?;
        wake.set_nonblocking(true).ok()?;
        let (send, requests) = mpsc::channel::<String>();
        let (finished, ready) = mpsc::channel();
        std::thread::Builder::new()
            .name("registry-icons".into())
            .spawn(move || {
                for id in requests {
                    let logo = backmux::agent_registry::harness_icon(&id)
                        .and_then(|source| Artwork::parse(&source))
                        .map(Logo::new);
                    if finished.send((id, logo)).is_err() || notify.write_all(&[1]).is_err() {
                        break;
                    }
                }
            })
            .ok()?;
        Some(Self { wake, send, ready })
    }
}

#[derive(Default)]
pub struct Watermarks {
    worker: Option<Worker>,
    cache: HashMap<String, Option<Logo>>,
}

impl Watermarks {
    fn get(&mut self, id: &str) -> Option<&Logo> {
        if !self.cache.contains_key(id) {
            if self.worker.is_none() {
                self.worker = Worker::start();
            }
            self.worker.as_ref()?.send.send(id.to_owned()).ok()?;
            self.cache.insert(id.to_owned(), None);
        }
        self.cache.get(id)?.as_ref()
    }
}

#[no_mangle]
pub extern "C" fn bm_watermarks_new() -> *mut Watermarks {
    Box::into_raw(Box::<Watermarks>::default())
}

/// # Safety
/// Consume the unique handle allocated by bm_watermarks_new.
#[no_mangle]
pub unsafe extern "C" fn bm_watermarks_free(state: *mut Watermarks) {
    if !state.is_null() {
        drop(Box::from_raw(state));
    }
}

/// # Safety
/// The handle is borrowed for this call. The returned descriptor belongs to it.
#[no_mangle]
pub unsafe extern "C" fn bm_watermarks_fd(state: *const Watermarks) -> i32 {
    state
        .as_ref()
        .and_then(|s| s.worker.as_ref())
        .map_or(-1, |w| w.wake.as_raw_fd())
}

/// # Safety
/// Called on the compositor thread with the live, exclusive handle.
#[no_mangle]
pub unsafe extern "C" fn bm_watermarks_ready(state: *mut Watermarks) -> bool {
    let Some(state) = state.as_mut() else {
        return false;
    };
    let Some(worker) = state.worker.as_mut() else {
        return false;
    };
    let closed = matches!(worker.wake.read(&mut [0; 256]), Ok(0));
    let mut changed = false;
    for (name, logo) in worker.ready.try_iter() {
        if let Entry::Occupied(mut entry) = state.cache.entry(name) {
            changed |= logo.is_some();
            entry.insert(logo);
        }
    }
    if closed {
        state.worker = None;
    }
    changed
}

/// # Safety
/// The caller exclusively lends the frame of rows * cols cells and the
/// handle, plus an immutable rows * cols chrome mask. Pane descriptors and their C strings live through this call.
#[no_mangle]
pub unsafe extern "C" fn bm_watermarks_draw(
    state: *mut Watermarks,
    cells: *mut BackmuxCell,
    rows: i32,
    cols: i32,
    panes: *const Pane,
    count: usize,
    theme: &Theme,
    chrome: *const bool,
    paint: *mut crate::fluitty::Paint,
) {
    let Some(state) = state.as_mut() else { return };
    if rows <= 0
        || cols <= 0
        || cells.is_null()
        || chrome.is_null()
        || count == 0
        || panes.is_null()
    {
        return;
    }
    let frame = std::slice::from_raw_parts_mut(cells, rows as usize * cols as usize);
    let chrome = std::slice::from_raw_parts(chrome, frame.len());
    for pane in std::slice::from_raw_parts(panes, count) {
        let Ok(id) = CStr::from_ptr(pane.harness).to_str() else {
            continue;
        };
        if let Some(logo) = state.get(id) {
            logo.draw(frame, cols as usize, pane, theme, chrome, paint.as_mut());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn pane(width: i32, height: i32) -> Pane {
        Pane {
            harness: std::ptr::null(),
            x: 0,
            y: 0,
            width,
            height,
        }
    }
    const THEME: Theme = Theme {
        fg: [210; 3],
        bg: [14; 3],
    };
    fn blank() -> BackmuxCell {
        BackmuxCell {
            width: 1,
            flags: BACKMUX_CELL_FG_DEFAULT | BACKMUX_CELL_BG_DEFAULT,
            ..Default::default()
        }
    }
    fn solid() -> Logo {
        Logo::new(Artwork::parse(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 4 4"><rect width="4" height="4"/></svg>"#).unwrap())
    }
    #[test]
    fn centered_and_clipped() {
        let logo = solid();
        for (w, h) in [
            (1, 1),
            (2, 1),
            (10, 4),
            (40, 12),
            (80, 24),
            (121, 37),
            (300, 110),
        ] {
            let mut frame = vec![blank(); w * h];
            logo.draw(&mut frame, w, &pane(w as i32, h as i32), &THEME, &[], None);
            let ink: Vec<_> = frame
                .iter()
                .enumerate()
                .filter_map(|(i, c)| (c.ch != 0).then_some(i))
                .collect();
            if w == 1 {
                assert!(ink.is_empty());
                continue;
            }
            let (a, b) = (ink[0], *ink.last().unwrap());
            assert!((a % w).abs_diff(w - 1 - b % w) <= 1);
            assert!((a / w).abs_diff(h - 1 - b / w) <= 1);
            assert!(ink.len() <= MAX_ROWS * MAX_ROWS * 2);
        }
    }
    #[test]
    fn preserves_text_effects_and_other_panes() {
        let mut frame = [blank(); 24 * 12];
        let mut p = pane(12, 12);
        p.x = 12;
        let start = 4 * 24 + 14;
        frame[start].ch = 'x' as u32;
        frame[start + 1].marks = 2;
        frame[start + 2].width = 0;
        frame[start + 3].attrs = 8;
        frame[start + 4].link = 4;
        frame[start + 5].ch = '⡇' as u32;
        frame[start + 6].flags = BACKMUX_CELL_FG_INDEXED;
        frame[start + 6].bg = [14, 42, 70];
        let before = frame;
        solid().draw(&mut frame, 24, &p, &THEME, &[], None);
        assert_eq!(&frame[start..start + 6], &before[start..start + 6]);
        assert_eq!(frame[start + 6].fg, [53, 76, 98]);
        assert_eq!(frame[start + 6].bg, before[start + 6].bg);
        assert_eq!(frame[start + 7].fg, [53; 3]);
        assert!(frame
            .iter()
            .enumerate()
            .all(|(i, c)| i % 24 >= 12 || *c == blank()));
    }

    #[test]
    fn preserves_shaded_prompt_banner_rgb_and_indexed_backgrounds() {
        let (w, h) = (40, 12);
        let mut frame = vec![blank(); w * h];
        // Row 5: RGB-shaded Codex/Claude style prompt banner with text on the left
        // and blank shaded cells spanning across the centered watermark region.
        let rgb_row = 5;
        let banner_rgb = [54, 54, 54];
        for col in 0..w {
            let cell = &mut frame[rgb_row * w + col];
            cell.ch = ' ' as u32;
            cell.flags = BACKMUX_CELL_FG_DEFAULT;
            cell.bg = banner_rgb;
        }
        frame[rgb_row * w + 2].ch = '>' as u32;

        // Row 6: Indexed 256-color shaded prompt banner (grey 238 => [68, 68, 68])
        // with uncached cell.bg == [0, 0, 0], as produced by snapshots/overlays.
        let idx_row = 6;
        for col in 0..w {
            let cell = &mut frame[idx_row * w + col];
            cell.ch = ' ' as u32;
            cell.flags = BACKMUX_CELL_FG_DEFAULT | BACKMUX_CELL_BG_INDEXED;
            cell.bg = [0, 0, 0];
            cell.bg_idx = 238;
        }

        solid().draw(
            &mut frame,
            w,
            &pane(w as i32, h as i32),
            &THEME,
            &vec![false; w * h],
            None,
        );

        let mut rgb_painted = 0;
        for col in 0..w {
            let cell = &frame[rgb_row * w + col];
            assert_eq!(cell.flags & BACKMUX_CELL_BG_DEFAULT, 0);
            assert_eq!(cell.flags & BACKMUX_CELL_BG_INDEXED, 0);
            assert_eq!(cell.bg, banner_rgb);
            if col == 2 {
                assert_eq!(cell.ch, '>' as u32);
            } else if (0x2800..=0x28ff).contains(&cell.ch) {
                rgb_painted += 1;
                // Blended subtly against banner_rgb [54,54,54] toward THEME.fg [210,210,210] => 85.
                assert_eq!(cell.fg, [85, 85, 85]);
            }
        }
        assert!(rgb_painted > 0);

        let mut idx_painted = 0;
        for col in 0..w {
            let cell = &frame[idx_row * w + col];
            assert_eq!(cell.flags & BACKMUX_CELL_BG_DEFAULT, 0);
            assert_ne!(cell.flags & BACKMUX_CELL_BG_INDEXED, 0);
            assert_eq!(cell.bg_idx, 238);
            assert_eq!(cell.bg, [0, 0, 0]);
            if (0x2800..=0x28ff).contains(&cell.ch) {
                idx_painted += 1;
                // Blended against indexed_rgb(238) == [68,68,68], NOT [0,0,0] dark cutout ([42,42,42]).
                assert_eq!(cell.fg, [96, 96, 96]);
            }
        }
        assert!(idx_painted > 0);
    }
}
