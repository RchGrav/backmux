//! Capture against the previous native frame before publishing new VT seeds.
use super::*;

#[repr(C)]
#[derive(Default, Clone, Copy)]
pub(super) struct Motion {
    id: u64,
    base: u64,
    top: i32,
    left: i32,
    bottom: i32,
    right: i32,
    offset_rows: i32,
}

const CAPTURE: &str = "scroll_capture";
const MOTION: &str = "scroll_motion";
const DURATION_MS: i64 = 400;
type Band = [i32; 5];
// (prior plan, trigger, optional band). An absent band releases the lease.
type Update = (Option<u64>, i64, Option<Band>);

#[derive(Clone, Copy)]
pub(super) struct Active {
    instance: InstanceId,
    trigger: i64,
}

fn valid([top, left, bottom, right, offset]: Band, (cols, rows): (u16, u16)) -> bool {
    top >= 0
        && left >= 0
        && bottom <= i32::from(rows)
        && right <= i32::from(cols)
        && top < bottom
        && left < right
        && offset != 0
        && offset.unsigned_abs() < (bottom - top) as u32
}

impl Motion {
    fn band(self, old: &[View], new: &[View], (rows, cols): (u16, u16)) -> Option<Band> {
        let band = [
            self.top,
            self.left,
            self.bottom,
            self.right,
            self.offset_rows,
        ];
        if self.id == 0 || !valid(band, (cols, rows)) {
            return None;
        }
        let index = new.iter().position(|v| v.id == self.id)?;
        let prev = *old.get(index)?;
        let view = new[index];
        if !prev.same_layout(view)
            || (self.base != 0
                && (self.base != prev.generation || prev.generation == view.generation))
            || self.top < view.row
            || self.left < view.col
            || self.bottom > view.row.checked_add(view.rows)?
            || self.right > view.col.checked_add(view.cols)?
        {
            return None;
        }
        Some(band)
    }
}

impl Scene {
    pub(super) fn prepare_scroll(
        &mut self,
        input: &Input,
        views: &[View],
        layout_changed: bool,
    ) -> Option<()> {
        let enabled = input.smooth_scroll && !layout_changed && !input.hidden;
        if enabled && input.scroll.id == 0 {
            return Some(());
        }
        let band = if enabled {
            input.scroll.band(&self.views, views, self.shape)
        } else {
            None
        };
        let active = self.scrolling;
        if band.is_none() && active.is_none() {
            return Some(());
        }
        let trigger = active.map_or(1, |s| s.trigger.saturating_add(1));
        let update = (active.map(|s| s.instance.0), trigger, band);
        self.scrolling = apply(&mut self.engine, update)?;
        if self.sidecar.is_attached() {
            let now = self.engine.world().sim_time_ns();
            let payload = serde_json::json!({"LayoutOrSupportChange": {
                "cols": self.shape.1, "rows": self.shape.0,
                "support_revision": self.revision.commit_seq, "applied_ns": now,
                "scroll_motion": update
            }});
            let acquisition = now.saturating_add(self.input_elapsed_ms(input.now) * 1_000_000);
            self.record_global(acquisition, payload.to_string());
        }
        Some(())
    }
}

pub(super) fn apply(
    engine: &mut HostEngineSession,
    (prior, trigger, band): Update,
) -> Option<Option<Active>> {
    let prior = prior.map(InstanceId);
    if let Some(id) = prior {
        engine.world().find_node_by_label(id, CAPTURE)?;
        engine.world().find_node_by_label(id, MOTION)?;
    }
    let Some(band) = band else {
        engine.cancel_plan(prior?).ok()?;
        return Some(None);
    };
    if !valid(band, engine.world().viewport()) || trigger < 1 {
        return None;
    }
    let [top, left, bottom, right, offset] = band;
    let parameters = [
        ("row_start", top),
        ("row_end", bottom),
        ("col_start", left),
        ("col_end", right),
    ];
    let offset = ParamValue::Float(offset.into());
    let seq = ParamValue::Int(trigger);
    // A continuation carries fractional geometry. Never carry it to a
    // different pane or a changed scrolling region, even during a gesture.
    let continuing = if let Some(id) = prior {
        let world = engine.world();
        let node = world.find_node_by_label(id, MOTION)?;
        let params = &world
            .instances()
            .get(&id)?
            .compiled
            .nodes
            .get(&node)?
            .params;
        if parameters
            .iter()
            .any(|&(key, n)| params.get(key) != Some(&ParamValue::Int(n.into())))
        {
            engine.cancel_plan(id).ok()?;
            None
        } else {
            Some((id, params.get("offset_rows") != Some(&offset)))
        }
    } else {
        None
    };
    let id = if let Some((id, changed)) = continuing {
        if changed {
            engine
                .set_plan_param(id, MOTION, "offset_rows", offset)
                .ok()?;
        }
        // Re-capture only after the new region and direction are in place.
        engine
            .set_plan_param(id, CAPTURE, "trigger_seq", seq)
            .ok()?;
        id
    } else {
        let mut plan = fluitty_effects::smooth_scroll_plan();
        // Installation itself captures the previous source synchronously.
        for label in [CAPTURE, MOTION] {
            let node = plan.nodes.iter_mut().find(|n| n.label == label)?;
            for (key, value) in parameters {
                node.params
                    .insert(key.into(), ParamValue::Int(value.into()));
            }
            if label == CAPTURE {
                node.params.insert("trigger_seq".into(), seq.clone());
            } else {
                node.params.insert("offset_rows".into(), offset.clone());
                node.params
                    .insert("duration_ms".into(), ParamValue::Int(DURATION_MS));
            }
        }
        engine.install_plan(plan).ok()?
    };
    Some(Some(Active {
        instance: id,
        trigger,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn changing_panes_drops_the_previous_fractional_geometry() {
        let mut scene = Scene::new(ViewProfile::default(), 12, 40, 0).unwrap();
        let engine = &mut scene.engine;
        let left = [1, 0, 10, 19, -1];
        let right = [1, 21, 10, 40, 1];
        let start = apply(engine, (None, 1, Some(left)))
            .unwrap()
            .unwrap()
            .instance;
        engine.step_retained_ns(160_000_000);
        let turn = apply(engine, (Some(start.0), 2, Some(left)))
            .unwrap()
            .unwrap()
            .instance;
        assert_eq!(start, turn);
        let next = apply(engine, (Some(turn.0), 3, Some(right)))
            .unwrap()
            .unwrap()
            .instance;
        assert_ne!(next, turn);
        assert!(engine.world().find_node_by_label(turn, CAPTURE).is_none());
        assert!(engine.world().find_node_by_label(next, CAPTURE).is_some());
    }

    #[test]
    fn signed_motion_requires_its_exact_pane_and_published_origin() {
        let old = [View {
            id: 7,
            row: 1,
            col: 41,
            rows: 20,
            cols: 39,
            generation: 32,
            alternate: false,
        }];
        let new = [View {
            generation: 35,
            ..old[0]
        }];
        let motion = Motion {
            id: 7,
            base: 32,
            top: 2,
            left: 41,
            bottom: 19,
            right: 80,
            offset_rows: -1,
        };
        let band = |m: Motion| m.band(&old, &new, (24, 80));
        assert_eq!(band(motion), Some([2, 41, 19, 80, -1]));
        assert_eq!(
            band(Motion {
                base: 0,
                offset_rows: 3,
                ..motion
            }),
            Some([2, 41, 19, 80, 3])
        );
        assert!(motion.band(&new, &new, (24, 80)).is_none());
        for bad in [
            Motion { base: 33, ..motion },
            Motion { id: 9, ..motion },
            Motion { left: 40, ..motion },
            Motion { top: 0, ..motion },
            Motion {
                bottom: 22,
                ..motion
            },
            Motion {
                right: 81,
                ..motion
            },
            Motion {
                offset_rows: 17,
                ..motion
            },
            Motion {
                offset_rows: i32::MIN,
                ..motion
            },
        ] {
            assert!(band(bad).is_none());
        }
    }
}

#[cfg(test)]
#[test]
fn repeated_captures_and_cancel_replay_on_both_sides_of_a_cut() {
    use behavior_sidecar::{decode_sidecar_chunks, SidecarRecord};
    unsafe extern "C" fn marks(_: u32) -> *const u32 {
        std::ptr::null()
    }

    let mut scene = Scene::new(ViewProfile::default(), 12, 40, 0).unwrap();
    let mut views = [View {
        id: 7,
        generation: 1,
        rows: 12,
        cols: 40,
        ..Default::default()
    }];
    let mut input = Input {
        snow: false,
        smooth_scroll: true,
        ..super::tests::request()
    };
    let mut cells = vec![
        BackmuxCell {
            ch: 32,
            width: 1,
            flags: 3,
            ..Default::default()
        };
        480
    ];
    for (i, c) in cells[200..208].iter_mut().enumerate() {
        c.ch = 'A' as u32 + i as u32;
    }
    let commit = |s: &mut Scene, q: &Input, views: &[View], raw: &[BackmuxCell]| {
        s.commit_source(q, views, 12, 40, raw, &[false; 480], marks, &[], None)
            .unwrap();
    };
    commit(&mut scene, &input, &views, &cells);
    scene.attach_behavior_sidecar(None, 233, 1, 1).unwrap();
    let mut records = Vec::new();
    let mut cuts = Vec::new();
    for tick in 1..=20 {
        input.now += 16;
        input.scroll = Motion::default();
        match tick {
            1 | 8 => {
                let up = tick == 1;
                input.scroll = Motion {
                    id: 7,
                    base: views[0].generation,
                    top: 2,
                    bottom: 10,
                    left: 0,
                    right: 40,
                    offset_rows: if up { -1 } else { 1 },
                };
                if up {
                    cells[80..400].rotate_left(40)
                } else {
                    cells[80..400].rotate_right(40)
                }
                views[0].generation += 1;
            }
            11 => {
                cells[201].ch = 'Z' as u32;
                views[0].generation += 1;
            }
            16 => input.smooth_scroll = false,
            _ => {}
        }
        commit(&mut scene, &input, &views, &cells);
        if tick == 10 {
            scene.record_behavior_checkpoint(false).unwrap();
        }
        if matches!(tick, 6 | 7 | 9 | 10 | 13 | 15 | 16) {
            assert_eq!(scene.scrolling.is_some(), tick < 16);
            let engine = &mut scene.engine;
            engine.flush_canvas();
            let composed = engine.compose_cells(Some(0), 12, 40, &scene.source.cells, &[], None);
            let mut expected = cells.clone();
            for ((out, c), base) in expected.iter_mut().zip(composed).zip(&scene.source.cells) {
                if c != *base {
                    write_effect_cell(out, c, base);
                }
            }
            assert_eq!(expected != cells, tick < 16);
            cuts.push((
                engine.world().sim_time_ns(),
                engine.simulation_digest(),
                cells.clone(),
                expected,
            ));
        }
        while let Some(packet) = scene.drain_behavior_packet() {
            records.extend(decode_sidecar_chunks(&packet.body).unwrap());
        }
    }
    assert_eq!(
        records
            .iter()
            .filter(|r| matches!(r.record, SidecarRecord::Checkpoint { .. }))
            .count(),
        2
    );
    let mut player = replay::BehaviorPlayer::open_range(records, None).unwrap();
    for (ns, digest, raw, expected) in cuts.iter().chain(cuts.iter().rev()) {
        player.seek(*ns).unwrap_or_else(|| panic!("seek at {ns}"));
        let mut cells = raw.clone();
        assert_eq!(&player.render(&mut cells, 12, 40, marks).unwrap(), digest);
        for (i, (a, b)) in cells.iter().zip(expected).enumerate() {
            assert_eq!(a, b, "cut {ns} cell {i}");
        }
    }
}
