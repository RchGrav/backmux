//! Project only the visible buffer. The native renderer borrows it for one
//! call. Text and images cover the same cells, even for wrapped, wide keys.
use super::{failure, stale, ActionResult};
use crate::vault::mask::SecretMasker;
use serde_json::{json, Value};
use std::sync::{Arc, OnceLock};
use th::{
    cell::{Cell, ROLE_CONTINUATION},
    state::State,
    style::FLAG_CONCEAL,
};

pub use th::ffi::th_state as ScreenHandle;

#[derive(Clone, Copy)]
pub enum RenderFormat {
    Ruler,
    Png,
}

/// The application supplies the existing terminal ruler and PNG encoders.
/// A renderer can only borrow the screen until the function returns.
pub type Renderer = fn(&ScreenHandle, RenderFormat) -> Option<Arc<[u8]>>;
static RENDERER: OnceLock<Renderer> = OnceLock::new();

pub fn install_renderer(renderer: Renderer) -> Result<(), Renderer> {
    RENDERER.set(renderer)
}

const MAX_BYTES: usize = 8 * 1024 * 1024;
fn too_large() -> crate::api::Reply {
    failure("output_limit", "The frame exceeds 8 MiB.")
}

pub(super) struct Frame {
    pub state: State,
    pub lines: Vec<String>,
}

impl Frame {
    pub fn project(mut state: State, masker: Option<&SecretMasker>) -> ActionResult<Self> {
        let (mut bytes, mut offsets, concealed) = extract(&state)?;
        let ranges = masker.map(|m| m.match_ranges(&bytes)).unwrap_or_default();
        if concealed || !ranges.is_empty() {
            redact(&mut state, &ranges)?;
            (bytes, offsets, _) = extract(&state)?;
        }
        let lines = offsets
            .windows(2)
            .map(|r| {
                String::from_utf8_lossy(&bytes[r[0]..r[1]])
                    .trim_end_matches(' ')
                    .to_owned()
            })
            .collect();
        Ok(Self { state, lines })
    }

    pub fn cursor(&self) -> ActionResult<Value> {
        let c = self
            .state
            .cursor(self.state.active_buffer())
            .map_err(|_| stale())?;
        Ok(json!({"row":c.row,"col":c.column,"visible":c.visible,
                  "shape":c.shape,"blink":c.blink,"wrap_pending":c.wrap_pending}))
    }

    pub fn render(&self, format: RenderFormat) -> ActionResult<Arc<[u8]>> {
        let render = RENDERER.get().ok_or_else(|| {
            failure(
                "renderer_unavailable",
                "This host has no native renderer. Select JSON or text.",
            )
        })?;
        let bytes = render(ScreenHandle::borrow_state(&self.state), format)
            .ok_or_else(|| failure("render_failed", "Cannot render the recorded frame."))?;
        if bytes.len() > MAX_BYTES {
            return Err(too_large());
        }
        Ok(bytes)
    }
}

fn extract(state: &State) -> ActionResult<(Vec<u8>, Vec<usize>, bool)> {
    let (cols, rows) = state.dims();
    let buffer = state.active_buffer();
    let mut bytes = Vec::new();
    let mut offsets = vec![0];
    let mut concealed = false;
    for row in 0..rows {
        for col in 0..cols {
            let cell = state.cell(buffer, row, col).map_err(|_| stale())?;
            if cell.role == ROLE_CONTINUATION {
                continue;
            }
            concealed |= cell.style.flags & FLAG_CONCEAL != 0 && !cell.text.is_empty();
            if cell.text.is_empty() {
                bytes.push(b' ')
            } else {
                bytes.extend_from_slice(&cell.text)
            }
            if bytes.len() > MAX_BYTES {
                return Err(too_large());
            }
        }
        offsets.push(bytes.len());
    }
    Ok((bytes, offsets, concealed))
}

fn redact(state: &mut State, ranges: &[(usize, usize)]) -> ActionResult<()> {
    let (cols, rows) = state.dims();
    let buffer = state.active_buffer();
    let mut spans = ranges.iter().peekable();
    let mut offset = 0;
    for row in 0..rows {
        let mut col = 0;
        while col < cols {
            let cell = state.cell(buffer, row, col).map_err(|_| stale())?;
            if cell.role == ROLE_CONTINUATION {
                col += 1;
                continue;
            }
            let next = offset + cell.text.len().max(1);
            while spans.peek().is_some_and(|s| s.1 <= offset) {
                spans.next();
            }
            let matched = spans.peek().is_some_and(|s| s.0 < next);
            let width = u32::from(cell.width.max(1));
            let hidden = cell.style.flags & FLAG_CONCEAL != 0;
            if matched || hidden {
                let replacement = Cell::glyph(if hidden { " " } else { "*" }, 1, cell.style);
                for x in col..(col + width).min(cols) {
                    state
                        .set_cell(buffer, row, x, &replacement)
                        .map_err(|_| stale())?;
                }
            }
            offset = next;
            col += width;
        }
    }
    Ok(())
}
