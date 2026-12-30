import { BehaviorTrack } from './behavior.js'

const statusOf = (code) => {
  if (code === 404) return 'Absent'
  if (code === 401 || code === 403) return 'Disabled'
  if (code === 429 || code === 409 || code === 413) return 'Lagging'
  return 'Corrupt'
}

// Each pane owns one cancellable append subscription and at most one
// in-flight render. A slow engine must never block the libth transport.
export class BehaviorPlayer {
  #track = new BehaviorTrack()
  #abort = new AbortController()
  #offset = 0n
  #snapshotEnd = 0n
  #etag
  #pinotStart = 0n
  #position = 0n
  #live = true
  #wanted
  #rendering = false
  #last

  constructor(url, present) {
    this.url = url
    this.present = present
  }

  close() {
    this.#abort.abort()
    this.#wanted = null
  }

  #fetch(query) {
    const url = new URL(this.url)
    url.search = query
    return fetch(url, {
      credentials: 'same-origin',
      cache: 'no-store',
      headers: this.#etag ? { 'If-Match': this.#etag } : {},
      signal: this.#abort.signal,
    })
  }

  // wait=1 blocks on a file-change event. No polling or playback timer.
  async connect() {
    try {
      while (!this.#abort.signal.aborted) {
        const res = await this.#fetch(this.#offset ? '?after_bytes=' + this.#offset + '&wait=1' : '')
        if (res.status === 409 && this.#offset) {
          this.#track = new BehaviorTrack()
          this.#etag = this.#last = this.#wanted = undefined
          this.#offset = this.#snapshotEnd = 0n
          this.present('Lagging')
          continue
        }
        if (res.status === 204) return
        if (!res.ok) {
          this.#track.status = statusOf(res.status)
          this.#wanted = null
          this.present(this.#track.status)
          return
        }
        if (!this.#offset) {
          this.#pinotStart = BigInt(res.headers.get('X-Backmux-Pinot-Start-Ns') || '0')
          // Each response ends on a complete FBEH chunk. Index the startup
          // snapshot before rendering, even if more data arrives as we read.
          this.#snapshotEnd = BigInt(res.headers.get('X-Backmux-Behavior-Length') || '0')
        }
        this.#etag = res.headers.get('ETag')
        const bytes = new Uint8Array(await res.arrayBuffer())
        if (this.#abort.signal.aborted) return
        this.#track.ingest(bytes)
        if (this.#track.status !== 'Active') {
          this.#wanted = null
          this.present(this.#track.status)
          return
        }
        this.#offset += BigInt(bytes.length)
        this.seek(this.#position, this.#live)
      }
    } catch {
      if (!this.#abort.signal.aborted) {
        this.#wanted = null
        this.present('Lagging')
      }
    }
  }

  seek(elapsed, live = false) {
    this.#live = live
    this.#position = elapsed
    const track = this.#track
    if (track.status !== 'Active' || this.#abort.signal.aborted || this.#offset < this.#snapshotEnd) return
    const start = this.#pinotStart && track.origin > this.#pinotStart ? track.origin - this.#pinotStart : 0n
    // A silent terminal need not produce new frames for behavior to advance.
    const target = live ? track.horizon : elapsed - start
    const cut = target < 0n ? null : track.seek(target)
    if (!cut || (live && track.gap)) {
      this.#wanted = this.#last = null
      this.present('Lagging')
      return
    }
    const key = [track.session, track.epoch, target, cut.checkpoint, cut.digest, cut.suffix.at(-1)].join('/')
    if (key === this.#last) return
    this.#last = key
    this.#wanted = { ...cut, through: this.#offset, live, track, session: track.session, epoch: track.epoch }
    this.#render()
  }

  async #render() {
    if (this.#rendering) return
    this.#rendering = true
    const cut = this.#wanted
    try {
      const res = await this.#fetch(
        `?target_ns=${cut.target}&through_bytes=${cut.through}&session=${cut.session}&epoch=${cut.epoch}`,
      )
      const frame = res.ok ? await res.json() : null
      // While the source advances, show each completed live cut and
      // coalesce the backlog. Seeks and new epochs invalidate old renders.
      if (
        cut !== this.#wanted &&
        !(
          cut.live &&
          this.#wanted?.live &&
          this.#wanted.track === cut.track &&
          this.#wanted.session === cut.session &&
          this.#wanted.epoch === cut.epoch
        )
      )
        return
      if (!frame) {
        this.present(statusOf(res.status))
        return
      }
      if (
        BigInt(frame.target_ns) !== cut.target ||
        BigInt(frame.checkpoint_ns) !== cut.checkpoint ||
        frame.suffix_count !== cut.suffix.length ||
        BigInt(frame.tick) !== cut.steps ||
        !/^[0-9a-f]{64}$/.test(frame.digest) ||
        (cut.expected !== undefined && frame.digest !== cut.expected)
      ) {
        this.present('Corrupt')
        return
      }
      this.present('Active', frame)
    } catch {
      if (cut === this.#wanted) this.present('Corrupt')
    } finally {
      this.#rendering = false
      if (this.#wanted && this.#wanted !== cut) this.#render()
    }
  }
}

function paint(root, overlay, frame) {
  const player = root.thPlayer
  const view = player.getViewport()
  const { rows, cols, cells } = frame
  if (view.up || !view.rows || !view.cols || player.getState().view !== 'terminal') return
  const surface = root.querySelector('[data-frame] canvas')
  overlay.width = surface.width
  overlay.height = surface.height
  const ctx = overlay.getContext('2d')
  // Match native playback by clipping the canonical scene to the visible grid.
  const w = surface.width / view.cols,
    h = surface.height / view.rows
  ctx.font = h / 1.2 + 'px ' + (root.ownerDocument.defaultView.thFonts || 'monospace')
  ctx.textAlign = 'center'
  ctx.textBaseline = 'middle'
  const lines = new Map()
  for (const [index, codepoint, fg] of cells) {
    const row = Math.floor(index / cols),
      col = index % cols
    if (row >= rows || row >= view.rows || col >= view.cols) continue
    if (!lines.has(row)) lines.set(row, player.getRowText(row))
    const text = lines.get(row)
    // libth strips wide continuations from row text. Withhold effects on
    // ambiguous rows so a non-ASCII cluster cannot shift an overlay onto text.
    if (text === null || /[^ -~]/.test(text) || (text[col] && text[col] !== ' ')) continue
    ctx.fillStyle = '#' + fg.toString(16).padStart(6, '0')
    ctx.fillText(String.fromCodePoint(codepoint), (col + 0.5) * w, (row + 0.5) * h, w)
  }
  overlay.hidden = false
}

export function attachBehavior(root, url) {
  const scrub = root.querySelector('[data-scrub]')
  const live = root.querySelector('[data-pinot-live]')
  const frame = root.querySelector('[data-frame]')
  if (!scrub || !frame || !root.thPlayer) return
  const overlay = root.ownerDocument.createElement('canvas')
  overlay.setAttribute('aria-hidden', 'true')
  overlay.style.cssText = 'position:absolute;inset:0;pointer-events:none;user-select:none'
  overlay.hidden = true
  let latest
  const player = new BehaviorPlayer(url, (status, result) => {
    latest = result
    root.dataset.behavior = status
    overlay.hidden = true
    if (!result) return
    overlay.dataset.behaviorNs = result.target_ns
    if (!overlay.isConnected) frame.append(overlay)
    paint(root, overlay, result)
  })
  // libth updates the scrubber on every live, jog, seek and reverse cut.
  // Capture before libth rounds its terminal preview to a 16 Hz beat.
  // Behavior still has exact sub-beat timing within that preview.
  let requested
  const onInput = () => {
    requested = Number(scrub.value)
  }
  scrub.addEventListener('input', onInput, true)
  const sync = () => {
    const state = root.thPlayer.getState()
    const atEdge = Boolean(live?.hidden && state.streaming)
    if (atEdge || state.playing || Math.floor(requested * 16) !== Math.floor(state.elapsed * 16)) {
      requested = undefined
    }
    player.seek(BigInt(Math.round((requested ?? state.elapsed) * 1e9)), atEdge)
    // libth can deliver the initial terminal grid after the first live cut.
    if (atEdge && latest) {
      overlay.hidden = true
      paint(root, overlay, latest)
    }
  }
  const observer = new MutationObserver(sync)
  observer.observe(scrub, { attributes: true, attributeFilter: ['style', 'max'] })
  if (live) observer.observe(live, { attributes: true, attributeFilter: ['hidden'] })
  sync()
  player.connect()
  return () => {
    scrub.removeEventListener('input', onInput, true)
    observer.disconnect()
    player.close()
    overlay.remove()
  }
}
