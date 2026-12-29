// FluiTTY 1.0 RC2 §§5–6 browser view sizing:
// - DPR-invariant CSS pixel grid derivation (never multiplies by devicePixelRatio)
// - Single in-flight ProposeSize per view with newest-candidate replacement
// - History/Find suspension (V08) and KeepResolution vs FitApplication zoom (V06)
// - View-keyed workspace session registry (5+ views without replacing running panes)

export function measureCssGrid(innerWidth, innerHeight, advancePx, lineHeightPx, hidden = false) {
  if (hidden) return null
  if (
    !Number.isFinite(innerWidth) ||
    !Number.isFinite(innerHeight) ||
    !Number.isFinite(advancePx) ||
    !Number.isFinite(lineHeightPx) ||
    innerWidth <= 0 ||
    innerHeight <= 0 ||
    advancePx <= 0 ||
    lineHeightPx <= 0
  ) {
    return null
  }
  const cols = Math.floor(innerWidth / advancePx)
  const rows = Math.floor(innerHeight / lineHeightPx)
  if (cols < 1 || rows < 1) return null
  return {
    cols: Math.min(cols, 1000),
    rows: Math.min(rows, 500),
    pixelWidth: Math.round(innerWidth),
    pixelHeight: Math.round(innerHeight),
  }
}

export class ViewSizeController {
  constructor(viewId, send, onChange = () => {}, options = {}) {
    this.viewId = String(viewId)
    this.send = send
    this.onChange = onChange
    this.onViewBound = typeof options.onViewBound === 'function' ? options.onViewBound : null
    this.operator = Boolean(options.operator)
    this.zoomPolicy = options.zoomPolicy === 'fit' ? 'fit' : 'keep'
    this.state = null
    this.lastResult = null
    this.inFlight = null
    this.queuedGrid = null
    this.lastMeasuredGrid = null
    this.preZoomGrid = null
    this.suspended = false
    this.zoomActive = false
    this.zoomAnimating = false
    this.nextRequestId = 1
  }

  isFitController() {
    return Boolean(
      this.operator &&
      this.state &&
      this.state.policy?.mode === 'fit' &&
      this.state.policy.controller === this.viewId,
    )
  }

  isFixed() {
    return Boolean(this.state && this.state.policy?.mode === 'fixed')
  }

  committedGrid() {
    if (!this.state) return null
    return { cols: this.state.committed_cols, rows: this.state.committed_rows }
  }

  badgeText() {
    if (!this.state) return ''
    const dims = `${this.state.committed_cols}×${this.state.committed_rows}`
    if (this.isFixed()) return `${dims} · Fixed`
    if (this.isFitController()) return `${dims} · Fit`
    return dims
  }

  setZoomPolicy(policy) {
    this.zoomPolicy = policy === 'fit' ? 'fit' : 'keep'
    this.onChange(this)
  }

  setSuspended(suspended) {
    const next = Boolean(suspended)
    if (this.suspended === next) return
    this.suspended = next
    if (!this.suspended && this.lastMeasuredGrid) this.#maybePropose(this.lastMeasuredGrid)
    this.onChange(this)
  }

  beginZoom(zoomed) {
    const next = Boolean(zoomed)
    if (this.zoomPolicy === 'keep') {
      if (next && !this.zoomActive) this.preZoomGrid = this.lastMeasuredGrid
      this.zoomActive = next
      this.zoomAnimating = false
      if (!next && this.lastMeasuredGrid) this.#maybePropose(this.lastMeasuredGrid)
      this.onChange(this)
      return
    }
    this.zoomActive = next
    this.zoomAnimating = true
    this.queuedGrid = null
    this.onChange(this)
  }

  cancelZoomTransition(zoomed) {
    this.zoomActive = Boolean(zoomed)
    this.zoomAnimating = false
    this.queuedGrid = null
    this.onChange(this)
  }

  settleZoomTransition(finalGrid = this.lastMeasuredGrid) {
    this.zoomAnimating = false
    if (finalGrid) {
      this.lastMeasuredGrid = finalGrid
      this.#maybePropose(finalGrid)
    }
    this.onChange(this)
  }

  electFit() {
    if (!this.operator) return false
    const requestId = this.nextRequestId++
    const sent = this.send({
      type: 'set_resolution',
      session_generation: this.state?.generation,
      request_id: requestId,
      target: { mode: 'fit', view_id: this.viewId },
    })
    return Boolean(sent)
  }

  electFixed(cols, rows) {
    if (!this.operator) return false
    const c = Math.max(2, Math.min(1000, Math.trunc(Number(cols) || 0)))
    const r = Math.max(1, Math.min(500, Math.trunc(Number(rows) || 0)))
    const requestId = this.nextRequestId++
    this.inFlight = null
    this.queuedGrid = null
    return Boolean(
      this.send({
        type: 'set_resolution',
        session_generation: this.state?.generation,
        request_id: requestId,
        target: { mode: 'fixed', cols: c, rows: r },
      }),
    )
  }

  onViewportGrid(grid) {
    if (!grid) return
    this.lastMeasuredGrid = grid
    this.#maybePropose(grid)
  }

  onServerMessage(msg) {
    if (!msg || typeof msg !== 'object') return
    if (msg.type === 'view_bound' && typeof msg.view_id === 'string' && msg.view_id) {
      if (this.viewId !== msg.view_id) {
        const wasController = this.isFitController()
        this.viewId = msg.view_id
        this.onViewBound?.(msg.view_id)
        if (!this.isFitController()) {
          this.inFlight = null
          this.queuedGrid = null
        } else if (!wasController && this.lastMeasuredGrid) {
          this.#maybePropose(this.lastMeasuredGrid)
        }
      }
      this.onChange(this)
      return
    }
    if (msg.type === 'size_state') {
      const wasController = this.isFitController()
      this.state = msg
      if (!this.isFitController()) {
        this.inFlight = null
        this.queuedGrid = null
      } else if (!wasController && this.lastMeasuredGrid) {
        this.#maybePropose(this.lastMeasuredGrid)
      }
      this.onChange(this)
    } else if (msg.type === 'size_committed') {
      if (this.state && msg.generation === this.state.generation) {
        this.state = {
          ...this.state,
          size_revision: msg.size_revision,
          control_epoch: msg.control_epoch,
          committed_cols: msg.cols,
          committed_rows: msg.rows,
          source_seq: msg.source_seq,
        }
      }
      this.onChange(this)
    } else if (msg.type === 'size_result') {
      if (msg.view_id && msg.view_id !== this.viewId) return
      this.lastResult = msg
      if (this.state && msg.size_revision >= this.state.size_revision) {
        this.state = {
          ...this.state,
          control_epoch: msg.control_epoch,
          size_revision: msg.size_revision,
          committed_cols: msg.effective_cols,
          committed_rows: msg.effective_rows,
        }
      }
      if (this.inFlight && msg.request_id === this.inFlight.requestId) {
        this.inFlight = null
        // Never emit a new proposal solely because a reply arrived; only flush
        // a newer local viewport candidate measured while the request was in flight.
        const next = this.queuedGrid
        this.queuedGrid = null
        if (next && (msg.status === 'applied' || msg.status === 'unchanged' || msg.status === 'superseded')) {
          this.#maybePropose(next)
        }
      }
      this.onChange(this)
    }
  }

  #zoomBlocksProposal() {
    if (this.zoomAnimating) return true
    if (this.zoomPolicy === 'keep' && this.zoomActive) return true
    return false
  }

  #maybePropose(grid) {
    if (!grid || !this.isFitController() || this.suspended || this.#zoomBlocksProposal()) return
    if (this.inFlight) {
      if (grid.cols !== this.inFlight.cols || grid.rows !== this.inFlight.rows) {
        this.queuedGrid = grid
      } else {
        this.queuedGrid = null
      }
      return
    }
    if (grid.cols === this.state.committed_cols && grid.rows === this.state.committed_rows) {
      return
    }
    const requestId = this.nextRequestId++
    const epoch = this.state.control_epoch
    this.inFlight = {
      requestId,
      epoch,
      cols: grid.cols,
      rows: grid.rows,
    }
    this.send({
      type: 'propose_size',
      session_generation: this.state.generation,
      view_id: this.viewId,
      epoch,
      request_id: requestId,
      cols: grid.cols,
      rows: grid.rows,
      pixel_width: grid.pixelWidth,
      pixel_height: grid.pixelHeight,
    })
  }
}

export function restorePanePrefIds(sessionIds, savedEntries, allocPrefId) {
  const pool = Array.isArray(savedEntries)
    ? savedEntries
        .filter((e) => e && typeof e.sessionId === 'string' && typeof e.prefId === 'string' && e.prefId)
        .map((e) => ({ sessionId: e.sessionId, prefId: e.prefId, used: false }))
    : []
  return (sessionIds || []).map((sid) => {
    const hit = pool.find((entry) => !entry.used && entry.sessionId === sid)
    if (hit) {
      hit.used = true
      return hit.prefId
    }
    return allocPrefId()
  })
}

export class ViewRegistry {
  views = new Map()
  sessions = new Map()
  order = []
  seq = 0
  prefSeq = 0
  tabId =
    typeof globalThis.crypto?.randomUUID === 'function'
      ? globalThis.crypto.randomUUID().slice(0, 8)
      : Math.random().toString(36).slice(2, 10)

  nextViewId() {
    return `view-${this.tabId}-${++this.seq}`
  }

  nextPrefId() {
    return `pref-${this.tabId}-${++this.prefSeq}`
  }

  rebind(view, canonicalViewId) {
    if (!view || !canonicalViewId || view.viewId === canonicalViewId) return
    if (this.views.get(view.viewId) === view) {
      this.views.delete(view.viewId)
      view.viewId = canonicalViewId
      this.views.set(canonicalViewId, view)
    } else {
      view.viewId = canonicalViewId
    }
  }

  add(view, replaceView = null) {
    if (replaceView && this.views.has(replaceView.viewId)) {
      const idx = this.order.indexOf(replaceView)
      this.#unlink(replaceView)
      this.views.set(view.viewId, view)
      this.order[idx] = view
    } else {
      this.views.set(view.viewId, view)
      this.order.push(view)
    }
    let entry = this.sessions.get(view.id)
    if (!entry) {
      entry = { id: view.id, views: new Set() }
      this.sessions.set(view.id, entry)
    }
    entry.views.add(view)
    return view
  }

  remove(view) {
    if (!this.views.has(view.viewId)) return false
    this.#unlink(view)
    this.order = this.order.filter((v) => v !== view)
    return true
  }

  viewsForSession(sessionId) {
    return [...(this.sessions.get(sessionId)?.views || [])]
  }

  #unlink(view) {
    this.views.delete(view.viewId)
    const entry = this.sessions.get(view.id)
    if (entry) {
      entry.views.delete(view)
      if (!entry.views.size) this.sessions.delete(view.id)
    }
  }
}
