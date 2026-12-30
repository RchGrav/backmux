import assert from 'node:assert/strict'
import { test } from 'node:test'
import { crc32 } from 'node:zlib'
import { BehaviorTrack, rationalClock } from '../src/behavior.js'
import { BehaviorPlayer, attachBehavior } from '../src/behavior_player.js'
import { connection } from '../src/connection.js'

const url = connection('https://backmux.test').behavior('example/1')
const origin = 1_797_777_777_777_777_777n
const session = 9_007_199_254_740_993n
const beat = 62_500_000n

// Independent binary writer for FBEH v1, including unquoted u64 JSON fields.
function varint(n) {
  const out = []
  for (; n >= 128n; n >>= 7n) out.push(Number(n & 127n) | 128)
  return [...out, Number(n)]
}

function packet(seq, ns, data, epoch = 1) {
  const tag = ['StreamStart', 'ActiveInput', 'Progress', 'Checkpoint'].indexOf(data.kind)
  const raw = Buffer.from(
    JSON.stringify(data)
      .replace('"ORIGIN"', String(origin))
      .replace('"SESSION"', String(session))
      .replace('"EPOCH"', String(epoch)),
  )
  const frame = Buffer.from([
    ...varint(2n * (ns / beat)),
    1,
    ...varint(2n * BigInt(seq)),
    ...varint(2n * (ns % beat)),
    tag,
    0,
    1,
    ...varint(BigInt(raw.length)),
    ...raw,
  ])
  const checksum = Buffer.alloc(4)
  checksum.writeUInt32LE(crc32(frame))
  return Buffer.concat([
    Buffer.from('FBEH'),
    Buffer.from([1, 0, ...varint(session), ...varint(BigInt(epoch)), ...varint(BigInt(frame.length))]),
    frame,
    checksum,
  ])
}

const start = (epoch = 1) =>
  packet(
    1,
    0n,
    {
      kind: 'StreamStart',
      session_id: 'SESSION',
      stream_epoch: 'EPOCH',
      timeline_id: 'ORIGIN',
      engine_semantics_version: 1,
      world_dims: { rows: 2, cols: 4 },
    },
    epoch,
  )
const cp = (seq, ns, epoch = 1) =>
  packet(
    seq,
    ns,
    {
      kind: 'Checkpoint',
      cut_ns: Number(ns),
      cut_tick: Number(ns / 16_000_000n),
      cut_sequence: seq - 1,
      clock_phase: { rate_num: 1_000_000_000, rate_den: 16_000_000, paused: false, remainder: '0' },
      simulation_digest: Array(32).fill(seq),
      snapshot_payload: [1, 2, 3],
    },
    epoch,
  )
const input = (seq, ns, payload = { EnvironmentValue: { wind_x: 0.5 } }) =>
  packet(seq, ns, {
    kind: 'ActiveInput',
    sequence: seq,
    payload,
  })
const progress = (seq, ns, epoch = 1) =>
  packet(
    seq,
    ns,
    {
      kind: 'Progress',
      simulation_digest: Array(32).fill(2),
      committed_ns: Number(ns),
      last_contiguous_seq: seq - 1,
      required_sources: [],
    },
    epoch,
  )
const initial = Buffer.concat([start(), cp(2, 0n), input(3, 16_000_000n), progress(4, 32_000_000n)])
const head = { headers: { ETag: '"file"', 'X-Backmux-Pinot-Start-Ns': String(origin - 101n) } }
const frame = (ns, options) =>
  Response.json({
    target_ns: String(ns),
    checkpoint_ns: '0',
    suffix_count: ns >= 16_000_000n ? 1 : 0,
    tick: String(ns / 16_000_000n),
    digest: '02'.repeat(32),
    rows: 2,
    cols: 4,
    cells: [
      [0, 0x2801, 0xffddaa],
      [1, 0x2802, 0xfefefe],
    ],
    ...options,
  })

test('rational clock preserves phase over partitions, beat boundaries and beyond 53 bits', () => {
  const almost = rationalClock(4_166_666n)
  assert.equal(almost.steps, 0n)
  assert.equal(rationalClock(1n, 240n, 1n, almost.remainder).steps, 1n)
  assert.deepEqual(rationalClock(240_000_000_000n), {
    beat: 3840n,
    offset: 0n,
    steps: 57_600n,
    remainder: 0n,
  })
  assert.equal(rationalClock(86_400_000_000_000n).steps, 20_736_000n)
  const ns = (1n << 55n) + 17n
  const exact = rationalClock(ns, 60_000n, 1001n)
  assert.equal(exact.steps * 1_001_000_000_000n + exact.remainder, ns * 60_000n)
  assert.throws(() => rationalClock(ns, 1n, 0n))
})

test('optional sidecar handles disabled, absent and damaged packets without accepting a cut', () => {
  const disabled = new BehaviorTrack(false)
  disabled.ingest(initial)
  assert.equal(disabled.status, 'Disabled')
  const bad = Buffer.from(initial)
  bad[bad.length - 1] ^= 64
  for (const bytes of [bad, initial.subarray(0, -2), Buffer.from('bad')]) {
    const track = new BehaviorTrack()
    assert.equal(track.status, 'Absent')
    track.ingest(bytes)
    assert.equal(track.status, 'Corrupt')
    assert.equal(track.seek(0n), null)
  }
})

test('contiguous progress caps cuts across gaps, reconnects, duplicates and epochs', () => {
  const track = new BehaviorTrack()
  track.ingest(initial)
  assert.equal(track.origin, origin)
  assert.equal(track.seek(32_000_000n).expected, '02'.repeat(32))
  assert.equal(track.seek(24_000_000n).expected, undefined)
  track.ingest(progress(6, 240_000_000_000n))
  assert.equal(track.gap, true)
  assert.equal(track.seek(240_000_000_000n), null)
  track.ingest(input(5, 48_000_000n))
  track.ingest(initial)
  assert.equal(track.gap, false)
  assert.deepEqual(track.seek(240_000_000_000n).suffix, [3n, 5n])
  track.ingest(cp(2, 0n, 2))
  track.ingest(progress(7, 240_000_000_001n))
  assert.equal(track.sequence, 0n)
  assert.equal(track.seek(0n), null)
  track.ingest(start(2))
  assert.equal(track.sequence, 2n)
  assert.deepEqual(track.seek(0n).suffix, [])
})

test('reverse restores prior checkpoint and exact ordered suffix with a rate change', () => {
  const track = new BehaviorTrack()
  track.ingest(initial)
  track.ingest(
    Buffer.concat([
      input(5, 48_000_000n),
      input(6, 48_000_000n),
      cp(7, 64_000_000n),
      input(8, 80_000_000n, { QualityChange: { rate_num: 240, rate_den: 1 } }),
      progress(9, 180_000_000n),
    ]),
  )
  const forward = track.seek(180_000_000n)
  assert.equal(forward.steps, 29n)
  assert.equal(forward.checkpoint, 64_000_000n)
  assert.deepEqual(forward.suffix, [8n])
  assert.deepEqual(track.seek(48_000_000n).suffix, [3n, 5n, 6n])
  assert.deepEqual(track.seek(180_000_000n), forward)
})

test('HTTP failures never request a behavioral frame', async (t) => {
  const request = t.mock.method(globalThis, 'fetch')
  for (const [code, state] of [
    [403, 'Disabled'],
    [404, 'Absent'],
    [413, 'Lagging'],
    [422, 'Corrupt'],
  ]) {
    request.mock.mockImplementation(async () => new Response(null, { status: code }))
    const states = []
    const client = new BehaviorPlayer(url, (s) => states.push(s))
    await client.connect()
    client.seek(0n)
    client.close()
    assert.deepEqual(states, [state])
  }
  assert.equal(request.mock.calls.length, 4)
})

test('bounded FBEH reads index 32 support edits before rendering, then seek backwards', async (t) => {
  const step = 16_000_000n
  const slices = [Buffer.concat([start(), cp(2, 0n)])]
  for (let i = 1; i <= 32; ++i) {
    const ns = BigInt(i) * step
    const edit = input(2 * i + 1, ns, {
      LayoutOrSupportChange: { support_revision: i, cols: 100, rows: 30, edits: [[i, 'A']] },
    })
    slices.push(Buffer.concat([edit, progress(2 * i + 2, ns)]))
  }
  const total = slices.reduce((n, bytes) => n + bytes.length, 0)
  const offsets = []
  const cuts = []
  const states = []
  let notify = Promise.withResolvers()
  const client = new BehaviorPlayer(url, (status, result) => {
    states.push([status, result?.target_ns])
    notify.resolve()
  })
  t.mock.method(globalThis, 'fetch', async (url, opts) => {
    const query = url.searchParams
    if (query.has('target_ns')) {
      const ns = BigInt(query.get('target_ns'))
      cuts.push([ns, query.get('through_bytes')])
      return frame(ns, { suffix_count: Number(ns / step) })
    }
    const bytes = slices[offsets.length]
    offsets.push([query.get('after_bytes'), opts.headers['If-Match']])
    if (!bytes) return new Response(null, { status: 204 })
    // Simulate a terminal repaint between consecutive archive reads.
    client.seek(0n, true)
    return new Response(bytes, {
      headers: { ...head.headers, 'X-Backmux-Behavior-Length': String(total) },
    })
  })
  await client.connect()
  await notify.promise
  notify = Promise.withResolvers()
  client.seek(8n * step + 101n)
  await notify.promise
  client.close()
  assert.deepEqual(offsets.shift(), [null, undefined])
  let end = 0
  for (const bytes of slices) {
    end += bytes.length
    assert.deepEqual(offsets.shift(), [String(end), '"file"'])
  }
  assert.deepEqual(offsets, [])
  assert.deepEqual(cuts, [
    [32n * step, String(total)],
    [8n * step, String(total)],
  ])
  assert.deepEqual(states, [
    ['Active', '512000000'],
    ['Active', '128000000'],
  ])
})

test('large initial archive continues by byte offset and resets on replacement', async (t) => {
  const requests = []
  const states = []
  t.mock.method(globalThis, 'fetch', async (url, opts) => {
    requests.push([url.search, opts.headers['If-Match']])
    if (requests.length === 1) {
      return new Response(initial, {
        headers: { ...head.headers, 'X-Backmux-Behavior-Length': '95430907' },
      })
    }
    return new Response(null, { status: requests.length === 2 ? 409 : 404 })
  })
  const client = new BehaviorPlayer(url, (state) => states.push(state))
  await client.connect()
  client.close()
  assert.deepEqual(requests, [
    ['', undefined],
    ['?after_bytes=' + initial.length + '&wait=1', '"file"'],
    ['', undefined],
  ])
  assert.deepEqual(states, ['Lagging', 'Absent'])
})

test('replay requests identify the latest session and epoch with exact u64 values', async (t) => {
  const epoch = 18_446_744_073_709_551_615n
  const bytes = Buffer.concat([initial, start(epoch), cp(2, 0n, epoch)])
  const renders = []
  t.mock.method(globalThis, 'fetch', async (url) => {
    if (!url.search) return new Response(bytes, head)
    if (url.searchParams.has('after_bytes')) return new Response(null, { status: 204 })
    renders.push(Object.fromEntries(url.searchParams))
    return frame(0n)
  })
  const client = new BehaviorPlayer(url, () => {})
  await client.connect()
  client.close()
  assert.deepEqual(renders, [
    { target_ns: '0', through_bytes: String(bytes.length), session: String(session), epoch: String(epoch) },
  ])
})

test('forward and reverse verify server cut, clock and checkpoint digest', async (t) => {
  const states = []
  let notify = Promise.withResolvers()
  const client = new BehaviorPlayer(url, (status, result) => {
    states.push([status, result?.target_ns])
    notify.resolve()
  })
  const request = t.mock.method(globalThis, 'fetch', async (url, opts) => {
    if (!url.search) return new Response(initial, head)
    assert.equal(url.pathname, '/api/terminal/example%2F1/behavior')
    assert.equal(opts.headers['If-Match'], '"file"')
    if (url.searchParams.has('after_bytes')) return new Response(null, { status: 204 })
    assert.equal(url.searchParams.get('through_bytes'), String(initial.length))
    assert.equal(url.searchParams.get('session'), String(session))
    assert.equal(url.searchParams.get('epoch'), '1')
    const ns = BigInt(url.searchParams.get('target_ns'))
    return frame(ns)
  })
  await client.connect()
  await notify.promise
  for (const ns of [0n, 16_000_000n, 32_000_000n, 0n]) {
    notify = Promise.withResolvers()
    client.seek(ns + 101n)
    await notify.promise
  }
  assert.deepEqual(
    states,
    ['32000000', '0', '16000000', '32000000', '0'].map((time) => ['Active', time]),
  )
  request.mock.mockImplementation(async () => frame(16_000_000n, { tick: '99' }))
  notify = Promise.withResolvers()
  client.seek(16_000_101n)
  await notify.promise
  assert.equal(states.at(-1)[0], 'Corrupt')
  request.mock.mockImplementation(async () => frame(0n, { digest: '09'.repeat(32) }))
  notify = Promise.withResolvers()
  client.seek(101n)
  await notify.promise
  assert.equal(states.at(-1)[0], 'Corrupt')
  notify = Promise.withResolvers()
  request.mock.mockImplementation(async () => frame(32_000_000n, { digest: '33'.repeat(32) }))
  client.seek(32_000_101n)
  await notify.promise
  assert.equal(states.at(-1)[0], 'Corrupt')
  client.close()
})

test('live progress arrives independently and closing a pane cancels the pending watch', async (t) => {
  const ready = Promise.withResolvers()
  const appended = progress(5, 64_000_000n)
  const stop = Promise.withResolvers()
  let watch
  t.mock.method(globalThis, 'fetch', async (url, { signal }) => {
    if (!url.search) return new Response(initial, head)
    if (url.searchParams.has('target_ns')) return frame(BigInt(url.searchParams.get('target_ns')))
    assert.equal(url.searchParams.get('wait'), '1')
    const offset = Number(url.searchParams.get('after_bytes'))
    if (offset === initial.length) return new Response(appended, head)
    assert.equal(offset, initial.length + appended.length)
    watch = signal
    signal.addEventListener('abort', () => stop.reject(signal.reason))
    return stop.promise
  })
  const client = new BehaviorPlayer(url, (status, result) => {
    if (status === 'Active' && result.target_ns === '64000000') ready.resolve()
  })
  const subscription = client.connect()
  await ready.promise
  client.close()
  await subscription
  assert.equal(watch.aborted, true)
})

test('pane presents a separate pointer-transparent layer, leaving terminal text and pixels untouched', async (t) => {
  const draws = []
  const applied = Promise.withResolvers()
  const overlay = {
    style: {},
    dataset: {},
    setAttribute() {},
    remove() {
      this.isConnected = false
    },
    getContext() {
      return {
        fillText(...args) {
          draws.push(args)
          applied.resolve()
        },
      }
    },
  }
  const terminal = Object.freeze({ width: 48, height: 48 })
  const nodes = {
    '[data-scrub]': { addEventListener() {}, removeEventListener() {} },
    '[data-pinot-live]': { hidden: true },
    '[data-frame]': {
      append(node) {
        node.isConnected = true
      },
    },
    '[data-frame] canvas': terminal,
  }
  const root = {
    dataset: {},
    querySelector: (selector) => nodes[selector],
    ownerDocument: { createElement: () => overlay, defaultView: {} },
    thPlayer: Object.freeze({
      getState: () => ({ elapsed: 0, streaming: true, view: 'terminal' }),
      getViewport: () => ({ cols: 4, rows: 2 }),
      getRowText: () => 'A',
    }),
  }
  const original = globalThis.MutationObserver
  t.after(() => {
    if (original) globalThis.MutationObserver = original
    else delete globalThis.MutationObserver
  })
  globalThis.MutationObserver = class {
    observe() {}
    disconnect() {}
  }
  t.mock.method(globalThis, 'fetch', async (url) => {
    if (!url.search) return new Response(initial, head)
    if (url.searchParams.has('after_bytes')) return new Response(null, { status: 204 })
    return frame(32_000_000n)
  })
  const detach = attachBehavior(root, url)
  await applied.promise
  assert.deepEqual(draws, [['⠂', 18, 12, 12]])
  assert.match(overlay.style.cssText, /pointer-events:none;user-select:none/)
  assert.equal(root.dataset.behavior, 'Active')
  assert.equal(root.thPlayer.getRowText(0), 'A')
  assert.equal(overlay.isConnected, true)
  detach()
  assert.equal(overlay.isConnected, false)
})
