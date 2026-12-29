import { test } from 'node:test'
import assert from 'node:assert/strict'
import { measureCssGrid, ViewSizeController, ViewRegistry, restorePanePrefIds } from '../src/sizing.js'
import { connection } from '../src/connection.js'

test('CSS pixel grid derivation ignores devicePixelRatio and defers zero/hidden content (§6.2, V07)', () => {
  // 960x480 CSS px with 8x16 CSS px cell advance -> 120x30 at 1x, 2x, or 3x DPR.
  for (const dpr of [1, 2, 3]) {
    globalThis.devicePixelRatio = dpr
    const grid = measureCssGrid(960, 480, 8, 16, false)
    assert.deepEqual(grid, { cols: 120, rows: 30, pixelWidth: 960, pixelHeight: 480 })
  }
  delete globalThis.devicePixelRatio

  assert.equal(measureCssGrid(960, 480, 8, 16, true), null)
  assert.equal(measureCssGrid(0, 480, 8, 16, false), null)
  assert.equal(measureCssGrid(960, 0, 8, 16, false), null)
  assert.equal(measureCssGrid(960, 480, 0, 16, false), null)
  assert.equal(measureCssGrid(5, 10, 8, 16, false), null)
})

test('ViewSizeController enforces single in-flight ProposeSize, candidate replacement, and no reply loop (§6.3)', () => {
  const sent = []
  const ctl = new ViewSizeController('view-1', (cmd) => (sent.push(cmd), true), undefined, {
    operator: true,
  })

  // Before receiving size_state electing view-1, viewport changes never propose sizes.
  ctl.onViewportGrid({ cols: 100, rows: 30, pixelWidth: 800, pixelHeight: 480 })
  assert.equal(sent.length, 0)

  // Receiving observer size_state (controller = 'console') still does not propose sizes.
  ctl.onServerMessage({
    type: 'size_state',
    generation: 1,
    policy: { mode: 'fit', controller: 'console' },
    control_epoch: 1,
    size_revision: 0,
    committed_cols: 80,
    committed_rows: 24,
    source_seq: 1,
  })
  assert.equal(sent.length, 0)

  // Explicit Fit election sends SetResolution(Fit), and once confirmed emits 1 ProposeSize.
  ctl.electFit()
  assert.equal(sent.length, 1)
  assert.equal(sent[0].type, 'set_resolution')
  assert.deepEqual(sent[0].target, { mode: 'fit', view_id: 'view-1' })

  ctl.onServerMessage({
    type: 'size_state',
    generation: 1,
    policy: { mode: 'fit', controller: 'view-1' },
    control_epoch: 2,
    size_revision: 0,
    committed_cols: 80,
    committed_rows: 24,
    source_seq: 2,
  })
  assert.equal(sent.length, 2)
  assert.deepEqual(sent[1], {
    type: 'propose_size',
    session_generation: 1,
    view_id: 'view-1',
    epoch: 2,
    request_id: 2,
    cols: 100,
    rows: 30,
    pixel_width: 800,
    pixel_height: 480,
  })

  // Rapid intermediate resizes while request_id=2 is in flight replace queuedGrid without sending!
  ctl.onViewportGrid({ cols: 110, rows: 32, pixelWidth: 880, pixelHeight: 512 })
  ctl.onViewportGrid({ cols: 120, rows: 35, pixelWidth: 960, pixelHeight: 560 })
  assert.equal(sent.length, 2)

  // Obsolete request_id result is ignored.
  ctl.onServerMessage({
    type: 'size_result',
    view_id: 'view-1',
    request_id: 999,
    status: 'unchanged',
    control_epoch: 2,
    effective_cols: 80,
    effective_rows: 24,
    size_revision: 0,
    is_pty: true,
  })
  assert.equal(sent.length, 2)

  // Completing request_id=2 flushes ONLY the newest queued candidate (120x35), skipping 110x32.
  ctl.onServerMessage({
    type: 'size_result',
    view_id: 'view-1',
    request_id: 2,
    status: 'applied',
    control_epoch: 2,
    effective_cols: 100,
    effective_rows: 30,
    size_revision: 1,
    is_pty: true,
  })
  assert.equal(sent.length, 3)
  assert.equal(sent[2].cols, 120)
  assert.equal(sent[2].rows, 35)
  assert.equal(sent[2].request_id, 3)

  // Completing request_id=3 with no newer local candidate emits 0 follow-up proposals.
  ctl.onServerMessage({
    type: 'size_result',
    view_id: 'view-1',
    request_id: 3,
    status: 'applied',
    control_epoch: 2,
    effective_cols: 120,
    effective_rows: 35,
    size_revision: 2,
    is_pty: true,
  })
  assert.equal(sent.length, 3)
})

test('ViewSizeController suspends proposals during history/Find (V08) and honors Keep vs Fit zoom (V06)', () => {
  const sent = []
  const ctl = new ViewSizeController('view-2', (cmd) => (sent.push(cmd), true), undefined, {
    operator: true,
    zoomPolicy: 'keep',
  })
  ctl.onServerMessage({
    type: 'size_state',
    generation: 1,
    policy: { mode: 'fit', controller: 'view-2' },
    control_epoch: 1,
    size_revision: 1,
    committed_cols: 80,
    committed_rows: 24,
    source_seq: 1,
  })

  // V08: While suspended in history/Find, resizing the viewport emits 0 ProposeSize requests.
  ctl.setSuspended(true)
  ctl.onViewportGrid({ cols: 95, rows: 28, pixelWidth: 760, pixelHeight: 448 })
  assert.equal(sent.length, 0)
  ctl.setSuspended(false)
  assert.equal(sent.length, 1)
  assert.equal(sent[0].cols, 95)
  ctl.onServerMessage({
    type: 'size_result',
    view_id: 'view-2',
    request_id: sent[0].request_id,
    status: 'applied',
    control_epoch: 1,
    effective_cols: 95,
    effective_rows: 28,
    size_revision: 2,
    is_pty: true,
  })

  // V06 KeepResolution: maximizing to 160x50 sends 0 resize proposals!
  ctl.beginZoom(true)
  ctl.onViewportGrid({ cols: 160, rows: 50, pixelWidth: 1280, pixelHeight: 800 })
  assert.equal(sent.length, 1)
  ctl.onViewportGrid({ cols: 95, rows: 28, pixelWidth: 760, pixelHeight: 448 })
  ctl.beginZoom(false)
  assert.equal(sent.length, 1)

  // V06 FitApplication: intermediate frames & interrupted reversal send 0 proposals; settle sends 1.
  ctl.setZoomPolicy('fit')
  ctl.beginZoom(true)
  ctl.onViewportGrid({ cols: 120, rows: 35, pixelWidth: 960, pixelHeight: 560 })
  ctl.onViewportGrid({ cols: 145, rows: 42, pixelWidth: 1160, pixelHeight: 672 })
  assert.equal(sent.length, 1)
  // Reversed halfway before settling -> 0 proposals!
  ctl.cancelZoomTransition(false)
  assert.equal(sent.length, 1)

  // Full FitApplication zoom -> 0 during motion, 1 on settle.
  ctl.beginZoom(true)
  ctl.onViewportGrid({ cols: 130, rows: 38, pixelWidth: 1040, pixelHeight: 608 })
  assert.equal(sent.length, 1)
  ctl.settleZoomTransition({ cols: 160, rows: 50, pixelWidth: 1280, pixelHeight: 800 })
  assert.equal(sent.length, 2)
  assert.equal(sent[1].cols, 160)
  assert.equal(sent[1].rows, 50)
})

test('ViewRegistry keeps 5+ views without replacing running panes and allows multi-view sessions (§6)', () => {
  const reg = new ViewRegistry()
  const opened = []
  for (const sid of ['s1', 's2', 's3', 's4', 's5', 's1']) {
    const view = { viewId: reg.nextViewId(), id: sid, fontPx: sid === 's1' && opened.length ? 20 : 14 }
    reg.add(view)
    opened.push(view)
  }
  assert.equal(reg.order.length, 6)
  assert.equal(reg.viewsForSession('s1').length, 2)
  assert.notEqual(reg.viewsForSession('s1')[0].viewId, reg.viewsForSession('s1')[1].viewId)
  assert.notEqual(reg.viewsForSession('s1')[0].fontPx, reg.viewsForSession('s1')[1].fontPx)

  reg.remove(opened[0])
  assert.equal(reg.order.length, 5)
  assert.equal(reg.viewsForSession('s1').length, 1)

  const api = connection('http://localhost:8787')
  assert.equal(api.stream('s1'), 'ws://localhost:8787/ws/terminal/s1')
  assert.equal(
    api.stream('s1', { view: 'view-6', claimFit: true }),
    'ws://localhost:8787/ws/terminal/s1?view=view-6&claim_fit=1',
  )

  // Distinct ViewRegistry instances (two independent browser tabs) never generate colliding viewIds.
  const tabB = new ViewRegistry()
  assert.notEqual(reg.nextViewId(), tabB.nextViewId())
})

test('ViewSizeController adopts server view_bound canonical rename on multi-tab viewId collision (V07)', () => {
  const sent = []
  const reg = new ViewRegistry()
  const stablePrefId = reg.nextPrefId()
  const paneB = { viewId: 'view-1', prefId: stablePrefId, id: 's1' }
  reg.add(paneB)
  const ctlB = new ViewSizeController('view-1', (cmd) => (sent.push(cmd), true), undefined, {
    operator: true,
    onViewBound: (canonical) => reg.rebind(paneB, canonical),
  })

  // Server renames colliding Tab B from 'view-1' -> 'view-1#2' without mutating stable prefId!
  ctlB.onServerMessage({ type: 'view_bound', view_id: 'view-1#2' })
  assert.equal(ctlB.viewId, 'view-1#2')
  assert.equal(paneB.viewId, 'view-1#2')
  assert.equal(paneB.prefId, stablePrefId)
  assert.equal(reg.views.get('view-1#2'), paneB)
  assert.equal(reg.views.has('view-1'), false)

  // Tab A ('view-1') owns Fit -> Tab B ('view-1#2') knows it is an observer (NOT Fit!).
  ctlB.onServerMessage({
    type: 'size_state',
    generation: 1,
    policy: { mode: 'fit', controller: 'view-1' },
    control_epoch: 1,
    size_revision: 1,
    committed_cols: 120,
    committed_rows: 36,
    source_seq: 1,
  })
  assert.equal(ctlB.isFitController(), false)

  // Tab B clicking 'Fit this pane' targets its canonical 'view-1#2' handle and accepts 'view-1#2' results!
  ctlB.onViewportGrid({ cols: 90, rows: 28, pixelWidth: 720, pixelHeight: 448 })
  assert.equal(sent.length, 0)
  ctlB.electFit()
  assert.equal(sent.length, 1)
  assert.deepEqual(sent[0].target, { mode: 'fit', view_id: 'view-1#2' })

  ctlB.onServerMessage({
    type: 'size_state',
    generation: 1,
    policy: { mode: 'fit', controller: 'view-1#2' },
    control_epoch: 2,
    size_revision: 1,
    committed_cols: 120,
    committed_rows: 36,
    source_seq: 2,
  })
  assert.equal(ctlB.isFitController(), true)
  assert.equal(sent.length, 2)
  assert.equal(sent[1].type, 'propose_size')
  assert.equal(sent[1].view_id, 'view-1#2')
  assert.equal(sent[1].cols, 90)
})

test('restorePanePrefIds preserves distinct per-pane preferences across duplicate views and partial close (§5)', () => {
  const regReload = new ViewRegistry()
  const saved = [
    { sessionId: 's1', prefId: 'pref-a-1' },
    { sessionId: 's2', prefId: 'pref-a-2' },
    { sessionId: 's1', prefId: 'pref-a-3' },
  ]
  // Reloading [s1, s2, s1] restores distinct pref-a-1 and pref-a-3 for the two s1 views,
  // while allocating a fresh prefId for any newly appended session s3.
  const restored = restorePanePrefIds(['s1', 's2', 's1', 's3'], saved, () => regReload.nextPrefId())
  assert.equal(restored[0], 'pref-a-1')
  assert.equal(restored[1], 'pref-a-2')
  assert.equal(restored[2], 'pref-a-3')
  assert.match(restored[3], /^pref-/)
  assert.notEqual(restored[0], restored[2])

  // If the first s1 pane was closed before reload (leaving [{s2, pref-a-2}, {s1, pref-a-3}]),
  // the remaining s1 view restores pref-a-3 (its own font size, not the closed pane's!).
  const afterClose = restorePanePrefIds(['s2', 's1'], saved.slice(1), () => regReload.nextPrefId())
  assert.deepEqual(afterClose, ['pref-a-2', 'pref-a-3'])
})
