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

const start = (epoch = 1, semantics = 2) =>
  packet(
    1,
    0n,
    {
      kind: 'StreamStart',
      session_id: 'SESSION',
      stream_epoch: 'EPOCH',
      timeline_id: 'ORIGIN',
      engine_semantics_version: semantics,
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
const identity = (ns) => ({
  session: String(session),
  epoch: '1',
  sequence: ns >= 64000000n ? '5' : ns >= 32000000n ? '4' : ns >= 16000000n ? '3' : '2',
})
const directory = (ns = 32000000n, size = initial.length, options = {}) =>
  Response.json(
    {
      ...identity(ns),
      origin_ns: String(origin),
      horizon_ns: String(ns),
      target_ns: String(ns),
      checkpoint_ns: '0',
      checkpoint_seq: '2',
      steps: '0',
      rate_num: '1000000000',
      rate_den: '16000000',
      paused: false,
      remainder: '0',
      digest: '02'.repeat(32),
      expected: ns === 16000000n ? null : '02'.repeat(32),
      suffix_count: ns >= 16000000n ? 1 : 0,
      ...options,
    },
    { headers: { ...head.headers, 'X-Backmux-Behavior-Length': String(size) } },
  )
const frame = (ns, options) =>
  Response.json(
    {
      ...identity(ns),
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
    },
    head,
  )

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

test('a valid FBEH envelope cannot activate incompatible engine checkpoints', () => {
  const track = new BehaviorTrack()
  track.ingest(Buffer.concat([start(1, 1), cp(2, 0n)]))
  assert.equal(track.status, 'Corrupt')
  assert.equal(track.seek(0n), null)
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

test('32 support edits use one directory per cut and no binary history on reverse', async (t) => {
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
  const reference = new BehaviorTrack()
  for (const slice of slices) reference.ingest(slice)
  assert.equal(reference.gap, false)
  const cuts = [],
    states = [],
    pages = []
  const client = new BehaviorPlayer(url, (status, result) => states.push([status, result?.target_ns]))
  t.mock.method(globalThis, 'fetch', async (url, opts) => {
    const query = url.searchParams
    if (query.has('after_bytes')) {
      assert.equal(query.get('after_bytes'), String(total))
      return new Response(null, { status: 204 })
    }
    const ns = BigInt(query.get('target_ns') ?? query.get('cut_ns') ?? reference.horizon)
    const suffix_count = reference.seek(ns).suffix.length
    const sequence = String(2 + 2 * suffix_count)
    if (query.has('target_ns')) {
      cuts.push([ns, query.get('through_bytes')])
      return frame(ns, { suffix_count, sequence })
    }
    pages.push([query.get('directory'), opts.headers['If-Match']])
    return directory(ns, total, { suffix_count, sequence })
  })
  await client.connect()
  await client.seek(8n * step + 101n)
  client.close()
  assert.deepEqual(pages, [
    ['live', undefined],
    ['cut', '"file"'],
  ])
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
      return directory(32000000n, 95430907)
    }
    if (requests.length === 2) return frame(32000000n)
    return new Response(null, { status: requests.length === 3 ? 409 : 404 })
  })
  const client = new BehaviorPlayer(url, (state) => states.push(state))
  await client.connect()
  client.close()
  assert.deepEqual(requests, [
    ['?directory=live', undefined],
    ['?target_ns=32000000&through_bytes=95430907&session=' + session + '&epoch=1', '"file"'],
    ['?directory=live&after_bytes=95430907&wait=1', '"file"'],
    ['?directory=live', undefined],
  ])
  assert.deepEqual(states, ['Active', 'Lagging', 'Absent'])
})

test('replay requests identify the latest session and epoch with exact u64 values', async (t) => {
  const epoch = 18_446_744_073_709_551_615n
  const bytes = Buffer.concat([initial, start(epoch), cp(2, 0n, epoch)])
  const renders = []
  t.mock.method(globalThis, 'fetch', async (url) => {
    if (url.searchParams.get('directory') === 'live' && !url.searchParams.has('wait'))
      return directory(0n, bytes.length, { epoch: String(epoch) })
    if (url.searchParams.has('after_bytes')) return new Response(null, { status: 204 })
    renders.push(Object.fromEntries(url.searchParams))
    return frame(0n, { epoch: String(epoch) })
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
    if (url.search === '?directory=live') return directory()
    assert.equal(url.pathname, '/api/terminal/example%2F1/behavior')
    assert.equal(opts.headers['If-Match'], '"file"')
    if (url.searchParams.has('after_bytes')) return new Response(null, { status: 204 })
    assert.equal(url.searchParams.get('through_bytes'), String(initial.length))
    assert.equal(url.searchParams.get('session'), String(session))
    assert.equal(url.searchParams.get('epoch'), '1')
    if (url.searchParams.has('cut_ns')) return directory(BigInt(url.searchParams.get('cut_ns')))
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
  const wrongFrame = (ns, options) =>
    request.mock.mockImplementation(async (url) =>
      url.searchParams.has('directory') ? directory(ns) : frame(ns, options),
    )
  wrongFrame(16_000_000n, { tick: '99' })
  notify = Promise.withResolvers()
  client.seek(16_000_101n)
  await notify.promise
  assert.equal(states.at(-1)[0], 'Corrupt')
  wrongFrame(0n, { digest: '09'.repeat(32) })
  notify = Promise.withResolvers()
  client.seek(101n)
  await notify.promise
  assert.equal(states.at(-1)[0], 'Corrupt')
  notify = Promise.withResolvers()
  wrongFrame(32_000_000n, { digest: '33'.repeat(32) })
  client.seek(32_000_101n)
  await notify.promise
  assert.equal(states.at(-1)[0], 'Corrupt')
  client.close()
})

test('live progress arrives independently and closing a pane cancels the pending watch', async (t) => {
  const ready = Promise.withResolvers()
  const pendingSize = initial.length + input(5, 48000000n).length
  const committedSize = pendingSize + progress(6, 64_000_000n).length
  const frames = []
  const stop = Promise.withResolvers()
  let watch
  t.mock.method(globalThis, 'fetch', async (url, { signal }) => {
    if (url.search === '?directory=live') return directory()
    if (url.searchParams.has('target_ns')) {
      const ns = BigInt(url.searchParams.get('target_ns'))
      frames.push(ns)
      return frame(ns, ns === 64000000n ? { sequence: '6', suffix_count: 2 } : {})
    }
    assert.equal(url.searchParams.get('wait'), '1')
    const offset = Number(url.searchParams.get('after_bytes'))
    if (offset === initial.length) return directory(32000000n, pendingSize)
    if (offset === pendingSize) return directory(64000000n, committedSize, { sequence: '6', suffix_count: 2 })
    assert.equal(offset, committedSize)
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
  assert.deepEqual(frames, [32000000n, 64000000n])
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
    if (url.search === '?directory=live') return directory()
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

test('cold historical bootstrap validates directory identity, sequence, horizon and digest before drawing', async (t) => {
  const mock = t.mock.method(globalThis, 'fetch')
  for (const [fields, rendered, status] of [
    [{}, {}, 'Active'],
    [{ epoch: '2' }, {}, 'Corrupt'],
    [{ origin_ns: '0' }, {}, 'Corrupt'],
    [{ suffix_count: 3 }, {}, 'Corrupt'],
    [{ horizon_ns: '31999999' }, {}, 'Corrupt'],
    [{}, { sequence: '3' }, 'Corrupt'],
    [{}, { digest: '77'.repeat(32) }, 'Corrupt'],
  ]) {
    const requests = []
    mock.mock.mockImplementation(async (url) => {
      requests.push(url.search)
      if (url.search === '?directory=start')
        return new Response(start(), {
          headers: { ...head.headers, 'X-Backmux-Behavior-Length': '58123456' },
        })
      if (url.searchParams.has('cut_ns')) return directory(32000000n, 58123456, fields)
      return frame(32000000n, rendered)
    })
    const states = []
    const client = new BehaviorPlayer(url, (state) => states.push(state))
    client.seek(32000101n)
    await client.connect()
    client.close()
    assert.deepEqual(states, [status])
    assert.equal(requests.length, Object.keys(fields).length ? 2 : 3)
    assert.equal(
      requests[1],
      '?directory=cut&cut_ns=32000000&through_bytes=58123456&session=' + session + '&epoch=1',
    )
  }
})

test('live start waits for a committed checkpoint and scrubbing cancels the append watch', async (t) => {
  const ready = Promise.withResolvers()
  const states = []
  t.mock.method(globalThis, 'fetch', async (url, { signal }) => {
    if (url.search === '?directory=live')
      return Response.json(
        { lagging: true },
        {
          headers: { ...head.headers, 'X-Backmux-Behavior-Length': String(start().length) },
        },
      )
    if (url.searchParams.has('target_ns')) return frame(BigInt(url.searchParams.get('target_ns')))
    if (url.searchParams.has('cut_ns')) return directory(0n)
    if (url.searchParams.get('after_bytes') === String(start().length)) return directory()
    ready.resolve(signal)
    return new Promise((_, reject) => signal.addEventListener('abort', () => reject(signal.reason)))
  })
  const client = new BehaviorPlayer(url, (status, frame) => states.push([status, frame?.target_ns]))
  const pending = client.connect()
  const signal = await ready.promise
  client.seek(101n)
  await pending
  client.close()
  assert.equal(signal.aborted, true)
  assert.deepEqual(states, [
    ['Lagging', undefined],
    ['Active', '32000000'],
    ['Active', '0'],
  ])
})
