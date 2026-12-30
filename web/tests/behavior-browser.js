// Optional cross-client gate. Pass left.fbeh from tests/behavior_checkpoint_test.c.
// Use the same isolated Backmux web service and real Chromium as browser.js.
import assert from 'node:assert/strict'
import { appendFileSync, readFileSync, writeFileSync } from 'node:fs'
import { join } from 'node:path'
import { BehaviorTrack } from '../src/behavior.js'
import { fixture } from './fixture.js'

const file = process.argv[2]
assert.ok(file, 'Pass a 100×30 C checkpoint fixture')
const track = new BehaviorTrack()
const bytes = readFileSync(file)
track.ingest(bytes)
assert.equal(track.status, 'Active')
assert.equal(track.seek(4192000000n).steps, 262n)

await fixture(async ({ page, origin, home, bm }) => {
  const errors = []
  const requests = []
  page.on('pageerror', (error) => errors.push(error.message))
  page.on('request', (req) => {
    if (req.url().includes('/behavior')) requests.push(req.url())
  })
  await page.goto(origin)
  await page.locator('#new').click()
  await page.locator('.pane[data-state=Connected]').waitFor()
  const id = new URL(page.url()).searchParams.get('session')
  const terminal = page.frameLocator('iframe').first()
  const root = terminal.locator('[data-th-recording]')
  // Schedule a single terminal event beyond the fixture's last cut so the
  // real libth timeline includes the entire scene when we jog backwards.
  await terminal.locator('[data-frame]').click()
  await page.keyboard.type("node -e 'setTimeout(()=>console.log(3000+1209),5000)'")
  await page.keyboard.press('Enter')
  bm('wait', id, '--match', '4209', '--timeout', '9000')
  assert.deepEqual(requests, [])
  // Send the initial StreamStart and Checkpoint, then append the live suffix.
  const split = bytes.indexOf('FBEH', bytes.indexOf('FBEH', 4) + 4)
  assert.ok(split > 0)
  const sidecar = join(home, 'state/backmux', id + '.fbeh')
  writeFileSync(sidecar, bytes.subarray(0, split))
  const overlayAt = (ns) => terminal.locator('[data-behavior-ns="' + ns + '"]')
  await page.goto(page.url() + '&behavior=1')
  await overlayAt(4128000000).waitFor()
  const initialText = await root.evaluate((el) => el.thPlayer.getRowText(0))
  appendFileSync(sidecar, bytes.subarray(split))
  await overlayAt(4384000000).waitFor()
  assert.equal(await root.evaluate((el) => el.thPlayer.getRowText(0)), initialText)
  assert.ok(requests.some((s) => s.includes('after_bytes=' + split + '&wait=1')))
  const seen = new Map()
  const pixels = new Map()
  for (const ms of [4192, 4256, 4192]) {
    const ns = ms * 1_000_000
    const response = page.waitForResponse((r) => r.url().includes('target_ns=' + ns))
    await terminal.locator('[data-scrub]').evaluate((slider, ms) => {
      slider.value = String(ms / 1000)
      slider.dispatchEvent(new Event('input', { bubbles: true }))
    }, ms)
    const result = await response
    assert.equal(result.status(), 200)
    const data = await result.json()
    assert.equal(BigInt(data.tick), track.seek(BigInt(ns)).steps)
    assert.equal(data.target_ns, String(ns))
    assert.ok(data.cells.length > 0)
    if (ms === 4192) assert.equal(data.digest, track.seek(BigInt(ns)).digest)
    if (seen.has(ms)) assert.deepEqual(data, seen.get(ms))
    seen.set(ms, data)
    const overlay = overlayAt(ns)
    await overlay.waitFor()
    assert.ok(
      await overlay.evaluate((canvas) =>
        canvas
          .getContext('2d')
          .getImageData(0, 0, canvas.width, canvas.height)
          .data.some((v) => v !== 0),
      ),
    )
    const image = await overlay.evaluate((canvas) => canvas.toDataURL())
    if (pixels.has(ms)) assert.equal(image, pixels.get(ms))
    pixels.set(ms, image)
    console.log(ms + ' ms', data.digest, data.cells.length + ' cells')
  }
  assert.notDeepEqual(seen.get(4192).cells, seen.get(4256).cells)
  assert.deepEqual(errors, [])
})
