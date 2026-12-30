// Run from web/ with node tests/behavior-scaling.js /path/to/left.fbeh.
// Use the real C ABI fixture and a managed HTTP server, without a browser binary.
import assert from 'node:assert/strict'
import { appendFileSync, readFileSync, statSync, writeFileSync } from 'node:fs'
import { join } from 'node:path'
import { crc32 } from 'node:zlib'
import { BehaviorTrack } from '../src/behavior.js'
import { BehaviorPlayer } from '../src/behavior_player.js'
import { connection } from '../src/connection.js'
import { serverFixture } from './fixture.js'

const target = 4_192_000_000n
assert.ok(process.argv[2], 'Pass left.fbeh from tests/test_behavior_checkpoint.sh')
const data = readFileSync(process.argv[2])
const reference = new BehaviorTrack()
reference.ingest(data)
assert.equal(reference.status, 'Active')
assert.equal(reference.gap, false)
assert.equal(reference.horizon, 4_384_000_000n)
const digest = reference.seek(target).digest
const cut = data.indexOf('"cut_ns":' + target)
assert.ok(cut > 0)
const end = data.indexOf('FBEH', cut)
assert.ok(end > cut)
const checkpointSize = end - data.lastIndexOf('FBEH', cut)

function varint(n) {
  const bytes = []
  for (; n >= 128n; n >>= 7n) bytes.push(Number(n & 127n) | 128)
  return [...bytes, Number(n)]
}

// Repeat an explicit checkpoint at the later 4384 ms cut. Advance the record
// and cut sequences together and renew the CRC. Preserve 64-bit RNG values
// verbatim by changing only the JSON prefix before the opaque snapshot.
function futureCheckpoint(seq) {
  const start = data.indexOf('{', data.lastIndexOf('FBEH'))
  const raw = data.subarray(start, -4)
  const field = Buffer.from('"cut_sequence":' + (reference.sequence - 1n))
  const offset = raw.indexOf(field)
  assert.ok(offset >= 0)
  const json = Buffer.concat([
    raw.subarray(0, offset),
    Buffer.from('"cut_sequence":' + (seq - 1n)),
    raw.subarray(offset + field.length),
  ])
  const beat = 62_500_000n
  const frame = Buffer.from([
    ...varint(2n * (reference.horizon / beat)),
    1,
    ...varint(2n * seq),
    ...varint(2n * (reference.horizon % beat)),
    3,
    0,
    1,
    ...varint(BigInt(json.length)),
  ])
  const crc = Buffer.alloc(4)
  crc.writeUInt32LE(crc32(json, crc32(frame)))
  const header = Buffer.from([
    1,
    0,
    ...varint(reference.session),
    ...varint(reference.epoch),
    ...varint(BigInt(frame.length + json.length)),
  ])
  return Buffer.concat([Buffer.from('FBEH'), header, frame, json, crc])
}

async function measure(url, cookie, size) {
  const realFetch = globalThis.fetch
  const requests = []
  const first = Promise.withResolvers()
  const client = new BehaviorPlayer(url, (status, frame) => {
    if (status === 'Active') first.resolve(frame)
    else first.reject(Error('First frame failed: ' + status))
  })
  const timeout = setTimeout(() => first.reject(Error('Timed out waiting for first frame')), 15000)
  const begin = performance.now()
  globalThis.fetch = async (input, options) => {
    const entry = { query: new URL(input).searchParams, bytes: 0, read: null }
    requests.push(entry)
    const res = await realFetch(input, {
      ...options,
      headers: { ...options.headers, cookie, 'Accept-Encoding': 'identity' },
    })
    entry.bytes = (await res.clone().arrayBuffer()).byteLength
    entry.read = res.headers.get('x-backmux-behavior-read-bytes')
    return res
  }
  try {
    client.seek(target)
    const connected = client.connect()
    const frame = await first.promise
    const elapsed = Math.round(performance.now() - begin)
    client.close()
    await connected
    assert.equal(frame.target_ns, String(target))
    assert.equal(frame.tick, '262')
    assert.equal(frame.digest, digest)
    assert.ok(frame.cells.length > 0)
    const bytes = requests.reduce((sum, r) => sum + r.bytes, 0)
    const read = requests.reduce((sum, r) => sum + Number(r.read), 0)
    console.log({ size, requests: requests.length, bytes, read, elapsed_ms: elapsed })
    for (const req of requests) {
      assert.ok(!req.query.has('wait') && !req.query.has('after_bytes'), 'historical seek subscribed to live')
      assert.match(req.read ?? '', /^\d+$/, 'missing FBEH read instrumentation')
    }
    assert.ok(requests.length <= 3)
    assert.ok(
      requests.some((r) => r.query.has('directory')),
      'missing metadata bootstrap',
    )
    assert.deepEqual(
      requests.filter((r) => r.query.has('target_ns')).map((r) => r.query.get('target_ns')),
      [String(target)],
    )
    assert.ok(bytes <= 128 * 1024, 'client downloaded checkpoint payloads')
    assert.ok(read > 0 && read <= checkpointSize + 128 * 1024, 'server read outside requested checkpoint')
    return { frame, requests: requests.length, bytes, read }
  } finally {
    clearTimeout(timeout)
    client.close()
    globalThis.fetch = realFetch
  }
}

await serverFixture(async ({ bm, home, token, origin }) => {
  const login = await fetch(new URL('/api/auth/login', origin), {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ token: token('operator') }),
  })
  assert.equal((await login.json()).role, 'operator')
  const cookie = login.headers.get('set-cookie').split(';')[0]
  // Distinct files force two cold starts. A warmed cache must not mask any
  // unnecessary work that only occurs on the first frame.
  const results = []
  for (const name of ['short', 'long']) {
    const id = bm('detach', '--name', name, '--', '/bin/sh')
    const path = join(home, 'state/backmux', id + '.fbeh')
    writeFileSync(path, name === 'short' ? data.subarray(0, end) : data)
    if (name === 'long') {
      for (let n = 1n; n <= 14n; n++) appendFileSync(path, futureCheckpoint(reference.sequence + n))
      assert.ok(statSync(path).size >= 8 * end)
    }
    results.push(await measure(connection(origin).behavior(id), cookie, statSync(path).size))
  }
  const [short, long] = results
  assert.deepEqual(long.frame, short.frame)
  assert.equal(long.requests, short.requests)
  // Permit length metadata to gain digits and a small read-ahead for the
  // first future header, which resolves coincident checkpoint/input times.
  assert.ok(long.bytes <= short.bytes + 128)
  assert.ok(long.read <= short.read + 4096)
})
