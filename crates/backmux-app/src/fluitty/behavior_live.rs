//! The producer owns a separate follower sink. Only FBEH bytes update its world.
use super::*;

fn follower(sink: &mut Sink) -> Option<&mut Sink> {
    if !sink.scene.as_ref()?.sidecar.is_attached() {
        return Some(sink);
    }
    let scene = sink.scene.as_mut()?;
    if scene.follower.is_none() {
        let profile = sink.presenter.profile().clone();
        let scheduler = scene.engine.world().scheduler().clone();
        let (cols, rows) = scene.engine.world().viewport();
        let mut copy = Scene::with_scheduler(profile.clone(), rows, cols, 0, scheduler.clone())?;
        copy.receiver = Some(Box::new(Receiver::new(LiveBehaviorSync::new(
            scene.sidecar.session_id(),
            scene.sidecar.stream_epoch(),
            256,
            8,
        ))));
        scene.follower = Some(Box::new(Sink {
            scene: Some(copy),
            grid: Grid::default(),
            revision: 0,
            presenter: HostOutputSession::with_scheduler(
                profile,
                PerformancePolicy::Auto,
                scheduler,
            ),
        }));
    }
    // Only the terminal planes are shared inputs. The follower's physics
    // and effect canvas come entirely from its own replay session.
    let copy = scene.follower.as_deref_mut()?;
    let base = if sink
        .grid
        .desktop
        .as_ref()
        .is_some_and(|d| d.graph.subpixel_canvas().is_some())
    {
        &scene.source.cells
    } else {
        &sink.grid.cells
    };
    if copy.revision != sink.revision || copy.grid.cells.len() != base.len() {
        copy.grid.cells.clone_from(base);
        copy.grid.chrome.clone_from(&sink.grid.chrome);
        copy.revision = sink.revision;
    }
    Some(copy)
}

#[no_mangle]
unsafe extern "C" fn bm_scene_behavior_follower(handle: *mut c_void) -> *mut c_void {
    let Some(sink) = (unsafe { handle.cast::<Sink>().as_mut() }) else {
        return std::ptr::null_mut();
    };
    if !sink.scene.as_ref().is_some_and(|s| s.sidecar.is_attached()) {
        return std::ptr::null_mut();
    }
    follower(sink).map_or(std::ptr::null_mut(), |s| std::ptr::from_mut(s).cast())
}

fn resize_grid(scene: &mut Scene, grid: &mut Grid) {
    let (cols, rows) = scene.engine.world().viewport();
    scene.shape = (rows, cols);
    let len = usize::from(rows) * usize::from(cols);
    grid.cells.resize(len, CellRecord::default());
    grid.chrome.resize(len, CellRecord::default());
}

fn ingest(sink: &mut Sink, bytes: &[u8], terminal_ns: u64) -> Option<()> {
    let records = decode_sidecar_chunks(bytes).ok()?;
    let first = records.first()?.key;
    if sink.scene.is_none() {
        let profile = sink.presenter.profile().clone();
        sink.scene = Some(Scene::with_scheduler(
            profile.clone(),
            profile.rows,
            profile.cols,
            0,
            shared_host_scheduler(),
        )?);
    }
    let sink = follower(sink)?;
    let scene = sink.scene.as_mut()?;
    let receiver = scene.receiver.get_or_insert_with(|| {
        Box::new(Receiver::new(LiveBehaviorSync::new(
            first.session_id,
            first.stream_epoch,
            256,
            8,
        )))
    });
    let sync = &mut receiver.sync;
    let prior = sync.resume_request();
    if first.session_id != prior.session_id || first.stream_epoch < prior.stream_epoch {
        return None;
    }
    for record in records {
        sync.ingest_record(record);
    }
    sync.consume_contiguous_through(u64::MAX);
    let target = sync.committed_ns().min(terminal_ns);
    sync.advance_terminal_ns(if terminal_ns == u64::MAX {
        target
    } else {
        terminal_ns
    });
    if sync.checkpoint_at(target).is_some() {
        receiver.replay(&mut scene.engine, target, true)?;
        resize_grid(scene, &mut sink.grid);
    }
    Some(())
}

#[no_mangle]
pub(in crate::fluitty::scene) unsafe extern "C" fn bm_scene_behavior_ingest_live(
    handle: *mut c_void,
    data: *const u8,
    len: usize,
    terminal_ns: u64,
) -> bool {
    let Some(sink) = (unsafe { handle.cast::<Sink>().as_mut() }) else {
        return false;
    };
    if data.is_null() || len == 0 {
        return false;
    }
    ingest(
        sink,
        unsafe { std::slice::from_raw_parts(data, len) },
        terminal_ns,
    )
    .is_some()
}

#[no_mangle]
unsafe extern "C" fn bm_scene_behavior_matches(producer: *mut c_void, copy: *const c_void) -> bool {
    if std::ptr::eq(producer, copy) {
        return false;
    }
    // Standalone comparison is explicitly requested by this diagnostic.
    // The normal retained presenter never updates the standalone canvas.
    let Some(source) = (unsafe { producer.cast::<Sink>().as_mut() }).and_then(|s| s.scene.as_mut())
    else {
        return false;
    };
    source.engine.flush_canvas();
    let Some(src) = (unsafe { producer.cast::<Sink>().as_ref() }).and_then(|s| s.scene.as_ref())
    else {
        return false;
    };
    let Some(dst) = (unsafe { copy.cast::<Sink>().as_ref() }).and_then(|s| s.scene.as_ref()) else {
        return false;
    };
    let (rows, cols) = src.shape;
    let render = |s: &Scene| {
        s.engine
            .compose_cells(Some(0), rows, cols, &src.source.cells, &[], None)
    };
    src.shape == dst.shape
        && src.engine.simulation_digest() == dst.engine.simulation_digest()
        && render(src) == render(dst)
}

#[no_mangle]
pub(in crate::fluitty::scene) unsafe extern "C" fn bm_scene_behavior_seek(
    handle: *mut c_void,
    target_ns: u64,
    out_checkpoint_ns: *mut u64,
    out_suffix_count: *mut usize,
) -> bool {
    let Some(sink) = (unsafe { handle.cast::<Sink>().as_mut() }).and_then(follower) else {
        return false;
    };
    let Some(scene) = sink.scene.as_mut() else {
        return false;
    };
    let Some(cut) = scene
        .receiver
        .as_mut()
        .and_then(|r| r.replay(&mut scene.engine, target_ns, false))
    else {
        return false;
    };
    resize_grid(scene, &mut sink.grid);
    unsafe { write_cut(cut, out_checkpoint_ns, out_suffix_count) };
    true
}
/// Query attached `LiveBehaviorSync` status: `-1` detached, `0` Synced, `1` Lagging, `2` Gap.
#[no_mangle]
pub(in crate::fluitty::scene) unsafe extern "C" fn bm_scene_behavior_status(
    handle: *const c_void,
    out_behavior_ns: *mut u64,
    out_missing_start: *mut u64,
    out_missing_end: *mut u64,
) -> i32 {
    let Some(sync) = (unsafe { handle.cast::<Sink>().as_ref() })
        .and_then(|s| s.scene.as_ref())
        .and_then(|sc| {
            sc.follower
                .as_ref()
                .and_then(|s| s.scene.as_ref())
                .unwrap_or(sc)
                .receiver
                .as_ref()
        })
        .map(|r| &r.sync)
    else {
        return -1;
    };
    if !out_behavior_ns.is_null() {
        unsafe { *out_behavior_ns = sync.committed_ns() };
    }
    match sync.sync_status() {
        LiveSyncStatus::Synced { .. } => 0,
        LiveSyncStatus::Lagging { .. } => 1,
        LiveSyncStatus::GapDetected {
            missing_start,
            missing_end,
            ..
        } => {
            if !out_missing_start.is_null() {
                unsafe { *out_missing_start = missing_start };
            }
            if !out_missing_end.is_null() {
                unsafe { *out_missing_end = missing_end };
            }
            2
        }
    }
}
