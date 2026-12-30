use backmux_weather::{EffectControls, EnvironmentReport};
use fluitty_host_adapter::HostEngineSession;
use fluitty_scene_api::{
    CellRecord, ClusterTable, GlyphRef, LayoutRevision, SemanticFlags, SourceRevision,
    TerminalSnapshotView, ViewProfile,
};

#[test]
fn report_legacy_and_host_roundtrip() {
    let mut value = serde_json::to_value(EnvironmentReport::default()).unwrap();
    for key in ["inhabitants", "water_flow", "drainage"] {
        value.as_object_mut().unwrap().remove(key).unwrap();
    }
    let mut r: EnvironmentReport = serde_json::from_value(value).unwrap();
    assert_eq!((r.water_flow, r.drainage, r.inhabitants), (0, 0, true));
    let mut s = HostEngineSession::new(
        1,
        ViewProfile {
            cols: 40,
            rows: 12,
            epoch: 1,
            endpoint_id: 1,
            ..Default::default()
        },
        Default::default(),
    )
    .unwrap();
    for flow in 0..3 {
        for mode in 0..4 {
            r.water_flow = flow;
            r.drainage = mode;
            r.inhabitants = mode % 2 == 1;
            r.drain_open = mode == 2;
            s.apply_environment_report(&r);
            assert_eq!(s.environment_report(), r);
        }
    }
}

#[test]
fn named_bar_and_plain_ink_stop_a_falling_body() {
    for kind in [
        SemanticFlags::TEXT_GLYPH,
        SemanticFlags::PROTECTED_CHROME,
        SemanticFlags::DIVIDER,
    ] {
        let mut s = HostEngineSession::new(
            1,
            ViewProfile {
                cols: 40,
                rows: 12,
                epoch: 1,
                endpoint_id: 1,
                ..Default::default()
            },
            Default::default(),
        )
        .unwrap();
        let mut cells = vec![CellRecord::default(); 480];
        for (x, c) in cells[240..280].iter_mut().enumerate() {
            c.width = 1;
            c.glyph = GlyphRef::Scalar(if kind == SemanticFlags::PROTECTED_CHROME {
                if x % 2 == 0 {
                    ' '
                } else {
                    'A'
                }
            } else {
                'X'
            });
            c.semantic = SemanticFlags(kind);
        }
        s.sync_snapshot(&TerminalSnapshotView {
            source: SourceRevision {
                pane_id: 1,
                buffer_epoch: 1,
                commit_seq: 1,
                ..Default::default()
            },
            scroll: Default::default(),
            rows: 12,
            cols: 40,
            cursor_row: 0,
            cursor_col: 0,
            cursor_visible: false,
            cells: &cells,
            clusters: &ClusterTable::new(),
            layout: &LayoutRevision {
                layout_seq: 1,
                rows: 12,
                cols: 40,
                ..Default::default()
            },
        })
        .unwrap();
        assert!(s.world().occupancy()[240..280].iter().all(|v| *v != 0));
        s.apply_environment_report(&EnvironmentReport::default());
        s.throw_snowball(20.5, 3., 0., 12., 40.);
        for _ in 0..70 {
            s.step_ns(16_000_000);
            let (_, b) = s.world().material_state().bodies.iter().next().unwrap();
            assert!(b.pos[1] >= 96. + b.r() - 0.01, "{kind} {:?}", b.pos);
        }
        assert!(s.world().ledger().verify_closure());
    }
}
