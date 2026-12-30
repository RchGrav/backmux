/// Reference for isolated foreground samples. Preserve all other samples and
/// explicit optical contributions, including moving illumination.
pub(super) fn without_cell_dots(
    s: &fluitty_host_adapter::HostEngineSession,
    cells: &[fluitty_scene_api::CellRecord],
    row: usize,
    x: usize,
) -> fluitty_scene_api::ColorSpec {
    let (cols, rows) = s.world().viewport();
    let mut cv = s.canvas().clone();
    for k in 0..8 {
        cv.set_pixel((2 * x + k % 2) as u32, (4 * row + k / 2) as u32, [0; 4]);
    }
    let mut tints = Vec::new();
    s.world().collect_cell_bg_tints(&mut tints);
    fluitty_render::LayerCompositor::compose_cells_with_tints(
        rows,
        cols,
        cells,
        cv.view(),
        &[],
        Some(1),
        &s.world().config().readability,
        &[],
        None,
        &tints,
    )[row * usize::from(cols) + x]
        .bg
}
