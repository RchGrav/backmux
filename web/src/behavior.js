// FBEH v1 travels outside the terminal wire. Keep a compact index here. The
// native replay endpoint owns snapshots, physics and canonical digest checks.
// Checkpoint compatibility follows the engine independently of the FBEH framing.
const ENGINE_SEMANTICS_VERSION = 2
const BEAT = 62_500_000n
const SECOND = 1_000_000_000n
const MAX = (1n << 64n) - 1n
const kinds = ['StreamStart', 'ActiveInput', 'Progress', 'Checkpoint']

function check(condition) {
  if (!condition) throw Error('Invalid behavioral sidecar')
}

function uint(value) {
  check(
    typeof value === 'bigint' ||
      Number.isSafeInteger(value) ||
      (typeof value === 'string' && /^\d+$/.test(value)),
  )
  const n = BigInt(value)
  check(n >= 0n && n <= MAX)
  return n
}

export function rationalClock(ns, p = 240n, q = 1n, remainder = 0n) {
  ns = uint(ns)
  const denominator = SECOND * uint(q)
  const numerator = uint(p)
  remainder = BigInt(remainder)
  check(denominator > 0n && numerator > 0n && remainder >= 0n && remainder < denominator)
  const scaled = ns * numerator + remainder
  return {
    beat: ns / BEAT,
    offset: ns % BEAT,
    steps: scaled / denominator,
    remainder: scaled % denominator,
  }
}

class Reader {
  pos = 0
  constructor(bytes) {
    this.bytes = bytes
  }

  get left() {
    return this.bytes.length - this.pos
  }

  take(n) {
    check(n <= this.left)
    const start = this.pos
    this.pos += n
    return this.bytes.subarray(start, this.pos)
  }

  byte() {
    check(this.left > 0)
    return this.bytes[this.pos++]
  }

  varint() {
    let value = 0n
    for (let shift = 0n; shift < 64n; shift += 7n) {
      const byte = this.byte()
      value |= BigInt(byte & 127) << shift
      if (byte < 128) return uint(value)
    }
    throw Error('FBEH varint overflow')
  }

  delta(base) {
    const z = this.varint()
    return uint(base + ((z >> 1n) ^ -(z & 1n)))
  }

  get magic() {
    const i = this.pos
    const b = this.bytes
    return b[i] === 70 && b[i + 1] === 66 && b[i + 2] === 69 && b[i + 3] === 72
  }
}

// Generate lazily so a terminal with behavior disabled does no checksum work.
let crcTable
function crc32(bytes) {
  crcTable ??= Uint32Array.from({ length: 256 }, (_, crc) => {
    for (let bit = 0; bit < 8; ++bit) crc = (crc >>> 1) ^ (crc & 1 ? 0xedb88320 : 0)
    return crc
  })
  let crc = 0xffffffff
  for (const byte of bytes) crc = (crc >>> 8) ^ crcTable[(crc ^ byte) & 255]
  return ~crc >>> 0
}

function digestHex(digest) {
  check(
    Array.isArray(digest) &&
      digest.length === 32 &&
      digest.every((b) => Number.isInteger(b) && b >= 0 && b <= 255),
  )
  return digest.map((b) => b.toString(16).padStart(2, '0')).join('')
}

function metadata(bytes) {
  // Preserve exact 64-bit metadata before JSON.parse converts numbers into
  // doubles. Avoid a reviver callback per byte of the (often large) snapshot.
  const text = new TextDecoder('utf-8', { fatal: true })
    .decode(bytes)
    .replace(
      /("(?:session_id|timeline_id|stream_epoch|sequence|committed_ns|cut_ns|cut_tick|total_steps|rate_num|rate_den|remainder)"\s*:\s*)(\d{16,})(?=\s*[,}])/g,
      '$1"$2"',
    )
  const data = JSON.parse(text)
  const { kind } = data
  switch (kind) {
    case 'StreamStart':
      check(data.engine_semantics_version === ENGINE_SEMANTICS_VERSION)
      check(data.world_dims?.rows > 0 && data.world_dims?.cols > 0)
      return {
        kind,
        session: uint(data.session_id),
        origin: uint(data.timeline_id),
        epoch: uint(data.stream_epoch),
      }
    case 'Progress':
      return {
        kind,
        committed: uint(data.committed_ns),
        digest: data.simulation_digest === undefined ? undefined : digestHex(data.simulation_digest),
      }
    case 'ActiveInput':
      return { kind, seq: uint(data.sequence), rate: data.payload?.QualityChange }
    case 'Checkpoint': {
      check(Array.isArray(data.snapshot_payload) && data.snapshot_payload.length > 0)
      const clock = data.clock_phase
      const p = uint(clock.rate_num),
        q = uint(clock.rate_den),
        remainder = BigInt(clock.remainder)
      rationalClock(0n, p, q, remainder)
      return {
        kind,
        cut: uint(data.cut_ns),
        steps: uint(data.cut_tick),
        p,
        q,
        remainder,
        paused: clock.paused,
        digest: digestHex(data.simulation_digest),
      }
    }
    default:
      throw Error('Unknown FBEH record')
  }
}

function decode(bytes) {
  const src = new Reader(bytes)
  const records = []
  while (src.left) {
    check(src.magic)
    src.take(4)
    check(src.byte() === 1 && src.byte() === 0)
    const session = src.varint(),
      epoch = src.varint()
    let beat = 0n,
      seq = 0n
    const dictionary = new Map()
    while (src.left && !src.magic) {
      const frame = new Reader(src.take(Number(src.varint())))
      const crc = src.take(4)
      check(crc32(frame.bytes) === new DataView(crc.buffer, crc.byteOffset, 4).getUint32(0, true))
      beat = frame.delta(beat)
      let offset = 0n
      for (let count = Number(frame.varint()); count > 0; --count) {
        seq = frame.delta(seq)
        offset = frame.delta(offset)
        check(seq > 0n && offset < BEAT)
        const tag = frame.byte(),
          mode = frame.byte(),
          id = frame.varint()
        check(mode <= 1)
        if (mode === 0) dictionary.set(id, metadata(frame.take(Number(frame.varint()))))
        const item = dictionary.get(id)
        check(item && item.kind === kinds[tag])
        const ns = uint(beat * BEAT + offset)
        if (item.kind === 'StreamStart') check(item.session === session && item.epoch === epoch && seq === 1n)
        if (item.kind === 'ActiveInput') check(item.seq === seq)
        if (item.kind === 'Checkpoint') check(item.cut === ns)
        records.push({ ...item, seq, session, epoch, ns })
      }
      check(!frame.left)
    }
  }
  check(records.length)
  return records.sort((a, b) => Number(a.session - b.session || a.epoch - b.epoch || a.seq - b.seq))
}

// Keep only out-of-order arrivals in the bounded receive queue. The seek
// index contains contiguous records exclusively, including across reconnects.
export class BehaviorTrack {
  status = 'Absent'
  sequence = 0n
  horizon = 0n
  #highest = 0n
  #pending = new Map()
  #archive = []
  #checkpoints = []

  constructor(enabled = true) {
    if (!enabled) this.status = 'Disabled'
  }

  get gap() {
    return this.#highest > this.sequence
  }

  ingest(bytes) {
    if (this.status === 'Disabled' || this.status === 'Corrupt') return
    try {
      for (const entry of decode(bytes)) {
        if (entry.session < this.session || (entry.session === this.session && entry.epoch < this.epoch))
          continue
        if (entry.session !== this.session || entry.epoch !== this.epoch) {
          this.session = entry.session
          this.epoch = entry.epoch
          this.#archive = []
          this.#checkpoints = []
          this.#pending.clear()
          this.sequence = this.#highest = this.horizon = 0n
        }
        if (entry.seq <= this.sequence) continue
        if (entry.seq > this.#highest) this.#highest = entry.seq
        this.#pending.set(entry.seq, entry)
        while (this.#pending.has(this.sequence + 1n)) {
          const rec = this.#pending.get(++this.sequence)
          this.#pending.delete(this.sequence)
          if (rec.seq === 1n) {
            check(rec.kind === 'StreamStart')
            this.origin = rec.origin
          }
          const through = rec.committed ?? rec.cut
          if (through > this.horizon) this.horizon = through
          if (rec.kind === 'Checkpoint') {
            const previous = this.#checkpoints.at(-1)
            check(previous === undefined || this.#archive[previous].ns <= rec.ns)
            this.#checkpoints.push(this.#archive.length)
          }
          if (rec.kind !== 'StreamStart') this.#archive.push(rec)
        }
        if (this.#pending.size > 256) {
          let highest = 0n
          for (const seq of this.#pending.keys()) if (seq > highest) highest = seq
          this.#pending.delete(highest)
        }
      }
      this.status = 'Active'
    } catch {
      this.status = 'Corrupt'
    }
  }

  seek(target) {
    target = uint(target)
    if (this.status !== 'Active' || target > this.horizon) return null
    let lo = 0,
      hi = this.#checkpoints.length
    while (lo < hi) {
      const mid = Math.floor((lo + hi) / 2)
      if (this.#archive[this.#checkpoints[mid]].ns <= target) lo = mid + 1
      else hi = mid
    }
    if (!lo) return null
    const i = this.#checkpoints[lo - 1]
    const cp = this.#archive[i]
    let { steps, p, q, remainder, ns } = cp
    const advance = (to) => {
      if (cp.paused || to <= ns) return
      const next = rationalClock(to - ns, p, q, remainder)
      steps += next.steps
      remainder = next.remainder
      ns = to
    }
    let expected = target === cp.ns ? cp.digest : undefined
    const suffix = []
    for (let j = i + 1; j < this.#archive.length; ++j) {
      const rec = this.#archive[j]
      if (rec.kind === 'Checkpoint' || (rec.committed ?? rec.ns) > target) break
      if (rec.committed === target && rec.digest) expected = rec.digest
      if (rec.kind !== 'ActiveInput') continue
      expected = undefined
      suffix.push(rec.seq)
      if (rec.rate) {
        advance(rec.ns)
        p = uint(rec.rate.rate_num)
        const den = uint(rec.rate.rate_den)
        remainder = (remainder * den) / q
        q = den
      }
    }
    advance(target)
    return { target, steps, remainder, checkpoint: cp.ns, digest: cp.digest, expected, suffix }
  }
}
