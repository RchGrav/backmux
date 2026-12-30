import { BehaviorTrack, rationalClock } from './behavior.js'

const statusOf = (code) => {
  if (code === 404) return 'Absent'
  if (code === 401 || code === 403) return 'Disabled'
  if (code === 429 || code === 409 || code === 413) return 'Lagging'
  return 'Corrupt'
}

function requireField(valid) {
  if (!valid) throw Error('Invalid behavior directory or frame')
}

function integer(text) {
  requireField(typeof text === 'string' && /^\d{1,20}$/.test(text))
  const n = BigInt(text)
  requireField(n < 1n << 64n)
  return n
}

// The server has validated the sequence from StreamStart to the selected
// checkpoint. Independently check the phase and identity against the frame.
function readCut(data, wanted, prior) {
  const session = integer(data.session)
  const epoch = integer(data.epoch)
  const origin = integer(data.origin_ns)
  const target = integer(data.target_ns)
  const horizon = integer(data.horizon_ns)
  const checkpoint = integer(data.checkpoint_ns)
  const first = integer(data.checkpoint_seq)
  const sequence = integer(data.sequence)
  const suffix = data.suffix_count
  const digest = /^[0-9a-f]{64}$/
  requireField(checkpoint <= target && target <= horizon && target === (wanted ?? horizon))
  requireField(first >= 2n && first <= sequence && Number.isSafeInteger(suffix) && suffix >= 0)
  requireField(BigInt(suffix) <= sequence - first && typeof data.paused === 'boolean')
  requireField(digest.test(data.digest) && (data.expected === null || digest.test(data.expected)))
  if (prior) {
    const same = session === prior.session && epoch === prior.epoch
    if (wanted !== undefined) requireField(same)
    else requireField(session > prior.session || (session === prior.session && epoch >= prior.epoch))
    if (same) {
      requireField(origin === prior.origin)
      if (wanted === undefined) requireField(sequence >= prior.sequence)
    }
  }
  const phase = rationalClock(
    data.paused ? 0n : target - checkpoint,
    integer(data.rate_num),
    integer(data.rate_den),
    data.remainder,
  )
  const steps = integer(data.steps) + phase.steps
  const expected = data.expected
  if (target === checkpoint && sequence === first) requireField(expected === data.digest)
  return { session, epoch, origin, target, checkpoint, sequence, suffix, steps, expected }
}

// One in-flight cut per pane. Historical playback asks only for the selected
// interval. Live mode waits for an append after each observed file prefix.
export class BehaviorPlayer {
  #connected = false
  #busy = false
  #wait
  #abort = new AbortController()
  #etag
  #offset = 0n
  #pinotStart = 0n
  #stream
  #wanted = { live: true, position: 0n }

  constructor(url, present) {
    this.url = url
    this.present = present
  }

  close() {
    this.#connected = false
    this.#abort.abort()
    this.#wait?.abort()
  }

  async #fetch(query, signal = this.#abort.signal) {
    const url = new URL(this.url)
    url.search = query
    const res = await fetch(url, {
      credentials: 'same-origin',
      cache: 'no-store',
      headers: this.#etag ? { 'If-Match': this.#etag } : {},
      signal,
    })
    if (!res.ok) throw res
    if (res.status !== 204) {
      const tag = res.headers.get('ETag')
      requireField(tag && (!this.#etag || this.#etag === tag))
      this.#etag = tag
    }
    return res
  }

  connect() {
    this.#connected = true
    return this.#run()
  }

  seek(position, live = false) {
    if (live === this.#wanted.live && (live || position === this.#wanted.position)) return
    this.#wanted = { position, live }
    this.#wait?.abort()
    return this.#run()
  }

  async #directory({ position, live }, waiting) {
    if (!live && !this.#stream) {
      const start = await this.#fetch('?directory=start')
      const stream = new BehaviorTrack()
      stream.ingest(new Uint8Array(await start.arrayBuffer()))
      requireField(stream.status === 'Active' && stream.sequence === 1n && !stream.gap)
      this.#stream = stream
      this.#offset = integer(start.headers.get('X-Backmux-Behavior-Length'))
      this.#pinotStart = integer(start.headers.get('X-Backmux-Pinot-Start-Ns') ?? '0')
    }
    let query = '?directory=live'
    let target
    if (!live) {
      const { origin, session, epoch } = this.#stream
      const delta = this.#pinotStart && origin > this.#pinotStart ? origin - this.#pinotStart : 0n
      if (position < delta) throw new Response(null, { status: 409 })
      target = position - delta
      query = `?directory=cut&cut_ns=${target}&through_bytes=${this.#offset}&session=${session}&epoch=${epoch}`
    } else if (waiting) {
      query += `&after_bytes=${this.#offset}&wait=1`
      this.#wait = new AbortController()
    }
    const res = await this.#fetch(query, this.#wait?.signal)
    if (res.status === 204) return
    const size = integer(res.headers.get('X-Backmux-Behavior-Length'))
    requireField(live ? size > (waiting ? this.#offset : 0n) : size === this.#offset)
    if (live && !waiting) this.#pinotStart = integer(res.headers.get('X-Backmux-Pinot-Start-Ns') ?? '0')
    const data = await res.json()
    this.#offset = size
    if (live && data.lagging === true) return 'Lagging'
    const cut = readCut(data, target, this.#stream)
    this.#stream = cut
    return cut
  }

  async #frame(cut) {
    const res = await this.#fetch(
      `?target_ns=${cut.target}&through_bytes=${this.#offset}&session=${cut.session}&epoch=${cut.epoch}`,
    )
    const frame = await res.json()
    requireField(
      integer(frame.session) === cut.session &&
        integer(frame.epoch) === cut.epoch &&
        integer(frame.sequence) === cut.sequence &&
        integer(frame.target_ns) === cut.target &&
        integer(frame.checkpoint_ns) === cut.checkpoint &&
        frame.suffix_count === cut.suffix &&
        integer(frame.tick) === cut.steps &&
        /^[0-9a-f]{64}$/.test(frame.digest) &&
        (cut.expected === null || frame.digest === cut.expected),
    )
    return frame
  }

  async #run() {
    if (!this.#connected || this.#busy) return
    this.#busy = true
    let waiting = false
    let shown
    try {
      while (this.#connected) {
        const wanted = this.#wanted
        try {
          const cut = await this.#directory(wanted, waiting)
          this.#wait = undefined
          waiting = false
          if (wanted !== this.#wanted) continue
          if (!cut || !this.#connected) return
          if (cut === 'Lagging') {
            shown = undefined
            this.present('Lagging')
            waiting = wanted === this.#wanted
            continue
          }
          // One input packet can arrive before its committing progress.
          // Wait at the new byte offset without downloading the old frame.
          if (
            wanted.live &&
            shown &&
            shown.session === cut.session &&
            shown.epoch === cut.epoch &&
            shown.sequence === cut.sequence &&
            shown.target === cut.target
          ) {
            waiting = true
            continue
          }
          const frame = await this.#frame(cut)
          if (!this.#connected || wanted !== this.#wanted) continue
          shown = cut
          this.present('Active', frame)
          if (wanted !== this.#wanted) continue
          if (!wanted.live) return
          waiting = true
        } catch (err) {
          this.#wait = undefined
          waiting = false
          if (!this.#connected) return
          if (wanted !== this.#wanted) continue
          if (err.status === 409 && this.#etag && wanted.live) {
            shown = this.#etag = this.#stream = undefined
            this.#offset = 0n
            this.present('Lagging')
            continue
          }
          const status = statusOf(err.status)
          if (!this.#stream || status === 'Absent' || status === 'Disabled') this.#connected = false
          this.present(status)
          return
        }
      }
    } finally {
      this.#busy = false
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
