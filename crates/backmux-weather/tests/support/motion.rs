//! Opt-in capture. Borrow the live world for a retained presentation,
//! without advancing its clock or copying a checkpoint.
use fluitty_core::{EngineWorld, SourceGlyphSeed};
use fluitty_host_adapter::{HostEngineSession, LayerBinding, RetainedCompositor, RetainedLayer};
use fluitty_scene_api::*;
use std::{fmt::Write, fs, path::PathBuf};

pub struct Strip {
    path: Option<PathBuf>,
    lens: Option<Lens>,
    frames: Vec<serde_json::Value>,
    glyphs: Vec<SourceGlyphSeed>,
    changed: bool,
    rev: u64,
    cells: Option<Vec<CellRecord>>,
}

impl Strip {
    pub fn new(name: &str) -> Self {
        Self {
            path: std::env::var_os("BACKMUX_MOTION_DIR")
                .map(|dir| PathBuf::from(dir).join(format!("{name}.json"))),
            lens: None,
            frames: Vec::new(),
            glyphs: Vec::new(),
            changed: true,
            rev: 0,
            cells: None,
        }
    }

    // Some fixtures have a text ledge, others have open water.
    #[allow(dead_code)]
    pub fn glyphs(&mut self, seeds: &[SourceGlyphSeed]) {
        if self.path.is_some() {
            self.glyphs.clear();
            self.glyphs.extend_from_slice(seeds);
            self.changed = true;
        }
    }

    #[allow(dead_code)]
    pub fn cells(&mut self, cells: &[CellRecord]) {
        self.cells = Some(cells.to_vec());
        self.changed = true;
    }

    #[allow(dead_code)]
    pub fn frame(&mut self, w: &mut EngineWorld, caption: &str) {
        if self.path.is_some() {
            self.present(w, caption);
        }
    }

    #[allow(dead_code)]
    pub fn sample(&mut self, w: &mut EngineWorld, caption: &str) -> Vec<CellRecord> {
        self.present(w, caption).to_vec()
    }

    fn present(&mut self, w: &mut EngineWorld, caption: &str) -> &[CellRecord] {
        let (cols, rows) = w.viewport();
        if self.lens.as_ref().is_none_or(|l| l.size != (cols, rows)) {
            self.lens = Some(Lens::new(w));
            self.changed = true;
        }
        let lens = self.lens.as_mut().unwrap();
        self.rev += 1;
        let rev = self.rev;
        if self.changed {
            if let Some(cells) = &self.cells {
                lens.publish(cells.clone(), rev);
            } else {
                lens.source(&self.glyphs, rev);
            }
            self.changed = false;
        }
        let cells = lens.commit(w, rev);
        if self.path.is_some() && !caption.is_empty() {
            self.frames
                .push(frame_json(cols, rows, w.sim_time_ns(), caption, cells));
        }
        cells
    }

    #[allow(dead_code)]
    pub fn record_cells(
        &mut self,
        cols: u16,
        rows: u16,
        ns: u64,
        caption: &str,
        cells: &[CellRecord],
    ) {
        if self.path.is_some() {
            self.frames.push(frame_json(cols, rows, ns, caption, cells));
        }
    }

    pub fn finish(&self) {
        if let Some(path) = &self.path {
            assert!(
                self.frames.len() >= 2,
                "need a sequence: {}",
                path.display()
            );
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            let tmp = path.with_extension("partial");
            fs::write(&tmp, serde_json::to_vec(&self.frames).unwrap()).unwrap();
            fs::rename(tmp, path).unwrap();
        }
    }
}

pub(super) struct Lens {
    host: HostEngineSession,
    graph: RetainedCompositor,
    size: (u16, u16),
    session: SessionId,
}

impl Lens {
    pub(super) fn new(w: &EngineWorld) -> Self {
        let (cols, rows) = w.viewport();
        let profile = ViewProfile {
            rows,
            cols,
            ..Default::default()
        };
        let host = HostEngineSession::with_scheduler(
            1,
            profile,
            w.config().clone(),
            w.scheduler().clone(),
        )
        .unwrap();
        let mut graph = RetainedCompositor::with_scheduler(rows, cols, w.scheduler().clone());
        let session = graph.alloc_session();
        RetainedLayer::attach(
            &mut graph,
            session,
            LayerBinding::View(ViewViewport::pinned(cols, rows)),
            CellRect::new(0, 0, rows, cols),
            0,
        )
        .unwrap();
        Self {
            host,
            graph,
            session,
            size: (cols, rows),
        }
    }

    pub(super) fn source(&mut self, seeds: &[SourceGlyphSeed], commit_seq: u64) {
        let (cols, rows) = self.size;
        let mut blank = CellRecord {
            width: 1,
            ..Default::default()
        };
        blank.fg.rgb = [216, 218, 223];
        blank.bg.rgb = [22, 24, 29];
        let mut cells = vec![blank; usize::from(cols) * usize::from(rows)];
        for g in seeds {
            let cell = &mut cells[usize::from(g.row) * usize::from(cols) + usize::from(g.col)];
            cell.glyph = GlyphRef::Scalar(g.ch);
            cell.fg = ColorSpec {
                rgb: g.fg_rgb,
                provenance: ColorProvenance::TrueColor,
            };
            cell.semantic = SemanticFlags(SemanticFlags::TEXT_GLYPH);
        }
        self.publish(cells, commit_seq);
    }

    fn publish(&mut self, cells: Vec<CellRecord>, commit_seq: u64) {
        let (cols, rows) = self.size;
        assert_eq!(cells.len(), usize::from(cols) * usize::from(rows));
        self.graph.publish_session_full(
            self.session,
            rows,
            cols,
            SourceRevision {
                commit_seq,
                ..Default::default()
            },
            cells,
            ClusterTable::new(),
        );
    }

    pub(super) fn commit(&mut self, w: &mut EngineWorld, rev: u64) -> &[CellRecord] {
        std::mem::swap(w, self.host.world_mut());
        let modes = TerminalModeWant {
            cursor_visible: false,
            ..Default::default()
        };
        self.host
            .commit_and_present_retained(&mut self.graph, rev, &modes)
            .unwrap();
        std::mem::swap(w, self.host.world_mut());
        let out = self.host.output_mut();
        if let Some(batch_id) = out.pending_batch_id() {
            out.on_output_progress(OutputProgress::WriteAccepted {
                endpoint_id: 1,
                epoch: 1,
                batch_id,
                bytes_written: out.pending_bytes().len(),
                batch_complete: true,
            });
        }
        self.graph.committed_frame().cells
    }
}

fn frame_json(
    cols: u16,
    rows: u16,
    ns: u64,
    caption: &str,
    cells: &[CellRecord],
) -> serde_json::Value {
    assert_eq!(cells.len(), usize::from(rows) * usize::from(cols));
    serde_json::json!({
        "cols":cols,"rows":rows,"ns":ns,"caption":caption,"lines":ansi(cells, cols)
    })
}

// Self-contained rows let a terminal display several samples side by side.
fn ansi(cells: &[CellRecord], cols: u16) -> Vec<String> {
    cells
        .chunks(usize::from(cols))
        .map(|row| {
            let mut line = String::new();
            let mut last = None;
            for c in row {
                let colors = if c.attrs.contains(CellAttrs::REVERSE) {
                    (c.bg.rgb, c.fg.rgb)
                } else {
                    (c.fg.rgb, c.bg.rgb)
                };
                if last != Some(colors) {
                    let ([r, g, b], [x, y, z]) = colors;
                    write!(line, "\x1b[38;2;{r};{g};{b};48;2;{x};{y};{z}m").unwrap();
                    last = Some(colors);
                }
                line.push(match c.glyph {
                    GlyphRef::Blank => ' ',
                    GlyphRef::Scalar(ch) => ch,
                    GlyphRef::Cluster(_) => panic!("motion fixtures expect scalar text"),
                });
            }
            line.push_str("\x1b[0m");
            line
        })
        .collect()
}

// Independent OKLab L oracle from the sRGB transfer and linear LMS matrix.
#[allow(dead_code)]
pub fn lightness(rgb: [u8; 3]) -> f64 {
    let [r, g, b] = rgb.map(|v| {
        let x = f64::from(v) / 255.;
        if x <= 0.04045 {
            x / 12.92
        } else {
            ((x + 0.055) / 1.055).powf(2.4)
        }
    });
    let l = (0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b).cbrt();
    let m = (0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b).cbrt();
    let s = (0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b).cbrt();
    0.2104542553 * l + 0.793617785 * m - 0.0040720468 * s
}
