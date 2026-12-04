//! Browser adapter for the native recording reader. The host lends archive
//! bytes on demand and receives only the current viewport.
#![cfg(target_arch = "wasm32")]

use std::cell::RefCell;

use th::io::Storage;
use th::reader::Reader;
use th::state::State;
use th::style::{Color, COLOR_DEFAULT, COLOR_INDEXED};
use th::{Error, Result};

#[link(wasm_import_module = "env")]
extern "C" {
    fn read_archive(offset: u64, dst: *mut u8, len: usize) -> i32;
}

struct Archive(u64);

impl Storage for Archive {
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<()> {
        if offset
            .checked_add(buf.len() as u64)
            .is_none_or(|end| end > self.0)
        {
            return Err(Error::Io);
        }
        if unsafe { read_archive(offset, buf.as_mut_ptr(), buf.len()) } == 0 {
            Ok(())
        } else {
            Err(Error::Io)
        }
    }

    fn size(&self) -> Result<u64> {
        Ok(self.0)
    }
    fn append(&mut self, _: &[u8]) -> Result<u64> {
        Err(Error::Unsupported)
    }
    fn truncate(&mut self, _: u64) -> Result<()> {
        Err(Error::Unsupported)
    }
    fn flush(&mut self) -> Result<()> {
        Err(Error::Unsupported)
    }
    fn sync(&mut self) -> Result<()> {
        Err(Error::Unsupported)
    }
}

struct Playback {
    reader: Reader<Archive>,
    start: u64,
    end: u64,
    viewport: Vec<u8>,
}

thread_local! {
    static PLAYBACK: RefCell<Option<Playback>> = const { RefCell::new(None) };
}

#[no_mangle]
pub extern "C" fn open_recording(length: u64) -> i32 {
    let result = (|| {
        let reader = Reader::open(Archive(length))?;
        let run = reader.run(1)?;
        let end = run.end_ns.min(reader.committed_through_ns());
        if end < run.start_ns {
            return Err(Error::Corrupt);
        }
        PLAYBACK.with(|slot| {
            *slot.borrow_mut() = Some(Playback {
                reader,
                start: run.start_ns,
                end,
                viewport: Vec::new(),
            });
        });
        Ok(())
    })();
    result.err().map_or(0, Error::code)
}

#[no_mangle]
pub extern "C" fn duration_ns() -> u64 {
    PLAYBACK.with(|slot| slot.borrow().as_ref().map_or(0, |p| p.end - p.start))
}

fn display_color(color: Color) -> u32 {
    // RGB values fit in 24 bits. Tags above that range identify default
    // colors and indexes in the palette supplied by the exporting terminal.
    match color.kind {
        COLOR_DEFAULT => 0x0200_0000,
        COLOR_INDEXED => 0x0100_0000 | color.value,
        _ => color.value,
    }
}

fn serialize(state: &State, out: &mut Vec<u8>) -> Result<()> {
    let (cols, rows) = state.dims();
    if cols > 1000 || rows > 1000 {
        return Err(Error::BudgetExceeded);
    }
    let active = state.active_buffer();
    let cursor = state.cursor(active)?;
    out.clear();
    for value in [cols, rows, cursor.column, cursor.row] {
        out.extend_from_slice(&(value as u16).to_le_bytes());
    }
    out.extend_from_slice(&[cursor.shape, cursor.visible as u8, cursor.blink as u8]);
    for row in 0..rows {
        for col in 0..cols {
            let cell = state.cell(active, row, col)?;
            out.extend_from_slice(&display_color(cell.style.fg).to_le_bytes());
            out.extend_from_slice(&display_color(cell.style.bg).to_le_bytes());
            out.extend_from_slice(&[cell.style.flags as u8, cell.style.underline, cell.width]);
            out.extend_from_slice(&(cell.text.len() as u16).to_le_bytes());
            out.extend_from_slice(&cell.text);
        }
    }
    Ok(())
}

#[no_mangle]
pub extern "C" fn seek_recording(elapsed: u64) -> i32 {
    let result = PLAYBACK.with(|slot| {
        let mut slot = slot.borrow_mut();
        let p = slot.as_mut().ok_or(Error::InvalidArg)?;
        let at = p.start.saturating_add(elapsed).min(p.end);
        // The reader lends its working screen and says whether it changed
        // since the last frame, so an unchanged frame costs nothing more.
        let frame = p.reader.playback_frame(at, 80, 24)?;
        if !frame.changed {
            return Ok(0);
        }
        serialize(frame.state, &mut p.viewport)?;
        Ok(1)
    });
    result.unwrap_or_else(Error::code)
}

#[no_mangle]
pub extern "C" fn viewport() -> *const u8 {
    PLAYBACK.with(|slot| {
        slot.borrow()
            .as_ref()
            .map_or(std::ptr::null(), |p| p.viewport.as_ptr())
    })
}

#[no_mangle]
pub extern "C" fn viewport_length() -> usize {
    PLAYBACK.with(|slot| slot.borrow().as_ref().map_or(0, |p| p.viewport.len()))
}
