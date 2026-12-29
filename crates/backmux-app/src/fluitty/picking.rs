use super::*;
#[repr(C)]
#[derive(Default)]
struct Pick {
    revision: u64,
    source: u64,
    row: i32,
    col: i32,
    layer: u16,
    grabbed: bool,
    stroke: bool,
    program: bool,
}

#[no_mangle]
unsafe extern "C" fn bm_display_program_grab(
    session: *mut c_void,
    pointer: u32,
    press: *const Pick,
) {
    // SAFETY: mux_viewport_mouse lends the current pick on the owning UI thread.
    let Some(s) = (unsafe { session.cast::<Sink>().as_mut() }) else {
        return;
    };
    let Some(p) = (unsafe { press.as_ref() }) else {
        return;
    };
    let Some(d) = s.grid.desktop.as_mut() else {
        return;
    };
    if p.revision == d.revision && p.grabbed && p.source != 0 && p.row >= 0 && p.col >= 0 {
        if let Some(slot) = d.program_grabs.get_mut(pointer as usize) {
            *slot = Some((p.source, p.row, p.col));
        }
    }
}

#[no_mangle]
unsafe extern "C" fn bm_display_pick(
    session: *mut c_void,
    pointer: u32,
    phase: u8,
    row: i32,
    col: i32,
    out: *mut Pick,
) -> bool {
    // SAFETY: console thread passes its live sink and exclusive result storage.
    let Some(s) = (unsafe { session.cast::<Sink>().as_mut() }) else {
        return false;
    };
    let Some(out) = (unsafe { out.as_mut() }) else {
        return false;
    };
    let Some(d) = s.grid.desktop.as_mut() else {
        return false;
    };
    let pt = CellPoint::new(row, col);
    let (surface, source, grabbed, stroke, action) = if phase == 4 {
        let p = d.graph.inspect_at_point(pt);
        (
            p.visible_owner,
            p.source_range
                .map(|r| (r.session, r.source_row, r.source_col)),
            false,
            p.join_group.is_some(),
            p.selected_action.map(|a| a.action),
        )
    } else {
        let event = match phase {
            0 => {
                if let Some(slot) = d.program_grabs.get_mut(pointer as usize) {
                    *slot = None;
                }
                d.graph.cancel_pointer_grab(pointer);
                PointerPhase::Down
            }
            1 => PointerPhase::Drag,
            2 => PointerPhase::Up,
            3 => PointerPhase::Move,
            _ => return false,
        };
        let routed = d.graph.route_pointer(pointer, event, pt);
        // A drag outside the viewport has no PTY coordinate. Deliver its
        // release at the last valid source cell, even over the bottom bar.
        if matches!(phase, 1 | 2) {
            if let Some(slot) = d.program_grabs.get_mut(pointer as usize) {
                if let Some((id, mut y, mut x)) = slot.take() {
                    if let Some((_, r, c)) = routed
                        .as_ref()
                        .filter(|h| h.grabbed)
                        .and_then(|h| h.source_cell)
                    {
                        (y, x) = (i32::from(r), i32::from(c));
                    }
                    if phase == 1 {
                        *slot = Some((id, y, x));
                    }
                    *out = Pick {
                        revision: d.revision,
                        source: id,
                        row: y,
                        col: x,
                        grabbed: true,
                        program: true,
                        ..Default::default()
                    };
                    return true;
                }
            }
        }
        let Some(hit) = routed else {
            return false;
        };
        (
            Some(hit.surface),
            hit.source_cell,
            hit.grabbed,
            hit.surface == d.network,
            hit.action,
        )
    };
    let Some(surface) = surface else { return false };
    *out = Pick {
        revision: d.revision,
        grabbed,
        stroke,
        ..Default::default()
    };
    if action == Some(HitActionId(16)) {
        out.layer = 16;
        out.stroke = false;
    } else if stroke {
        out.layer = 2;
    }
    if let Some((key, _)) = d.layers.iter().find(|(_, e)| e.layer.surface() == surface) {
        match key {
            Key::Pane(id) | Key::Zoom(id) => {
                out.source = *id;
                if let Some((_, r, c)) = source {
                    out.row = i32::from(r);
                    out.col = i32::from(c);
                } else {
                    out.row = -1;
                    out.col = -1;
                }
            }
            Key::Widget(tag, _) => out.layer = *tag,
            Key::Snapshot | Key::History(_) => {}
        }
    }
    true
}
