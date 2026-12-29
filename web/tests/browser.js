// Real Chromium, two cookie jars and an isolated Backmux process store.
// The browser only receives assets from the tested executable.
import assert from 'node:assert/strict'
import { fixture } from './fixture.js'

await fixture(async ({ page, browser, origin, bm, bmInput, api, token }) => {
  const errors = []
  const monitor = (p) => {
    p.on('pageerror', (error) => errors.push(error.message))
    p.on('request', (request) => {
      if (new URL(request.url()).origin !== origin) errors.push('Unexpected external request')
    })
  }
  monitor(page)
  const click = (selector) => page.locator(selector).click()
  const first = page.frameLocator('iframe').first()
  const connected = (index) =>
    page.locator('.pane').nth(index).getByText('Connected', { exact: true }).waitFor()
  const ids = () => new URL(page.url()).searchParams.getAll('session')
  const terminals = () => api('process.list').records.filter((row) => row.type === 'Terminal')
  const wait = (id, text) => bm('wait', id, '--match', text, '--timeout', '6000')
  async function type(frame, command) {
    await frame.locator('[data-frame]').click()
    await page.keyboard.type(command)
    await page.keyboard.press('Enter')
  }
  async function terminalCols(label) {
    await type(first, "printf '" + label + " '; stty size")
    const pattern = label + ' [0-9]+ [0-9]+'
    bm('wait', id, '--regex', pattern, '--timeout', '6000')
    return Number(bm('screenshot', id, '--text').match(new RegExp(pattern))[0].split(' ').at(-1))
  }
  await page.goto(origin)
  await page.locator('#empty h1').getByText('Welcome to Backmux').waitFor()
  const webStatus = api('web.status')
  assert.equal(webStatus.running, true)
  assert.ok(webStatus.pid > 0)
  const hasManagedWeb = api('process.list').records.some((row) => row.name === 'backmux-web')
  if (hasManagedWeb) {
    const service = api('process.observe', { target: 'backmux-web' })
    assert.equal(service.type, 'Service')
    assert.equal(service.pid, webStatus.pid)
  }
  assert.equal(terminals().length, 0)
  assert.equal(await page.locator('#count').innerText(), '0')
  await click('#connection')
  await page.locator('#content').getByText('127.0.0.1:', { exact: false }).last().waitFor()
  await page.keyboard.press('Escape')
  await click('#new')
  await connected(0)
  const [id] = ids()
  assert.equal(terminals()[0].id, id)
  const loadedMono = await first.locator('body').evaluate(async () => {
    await document.fonts.ready
    return [...document.fonts].some(
      (f) => f.family.replaceAll('"', '').replaceAll("'", '') === 'BackmuxMono' && f.status === 'loaded',
    )
  })
  assert.ok(loadedMono, 'BackmuxMono @font-face must load inside terminal iframe')
  await type(first, 'echo $((401+530))')
  wait(id, '931')
  const initial = terminals()[0].pid
  const columns = await terminalCols('original')
  const before = await first.locator('body').evaluate((el) => el.clientWidth)
  console.log('PASS explicit creation, BackmuxMono font, operator input and native process identity')
  await click('#find')
  const input = first.locator('[data-search-input]')
  await input.fill('931')
  // Verify paste into search input does not bubble to libth or leak to live PTY (#87).
  const pasteBubbled = await first.locator('[data-search-input]').evaluate((node) => {
    let leaked = false
    const root = document.querySelector('[data-th-recording]')
    const probe = () => {
      leaked = true
    }
    root.addEventListener('paste', probe)
    const dt = new DataTransfer()
    dt.setData('text/plain', 'echo PASTE_LEAK_87\n')
    node.focus()
    node.dispatchEvent(new ClipboardEvent('paste', { bubbles: true, cancelable: true, clipboardData: dt }))
    root.removeEventListener('paste', probe)
    return leaked
  })
  assert.equal(pasteBubbled, false, 'search input paste must not bubble to terminal root')
  await page.keyboard.press('Escape')
  await input.waitFor({ state: 'hidden' })
  await type(first, 'echo AFTER_PASTE_87')
  wait(id, 'AFTER_PASTE_87')
  assert.ok(!bm('screenshot', id, '--text').includes('PASTE_LEAK_87'))
  console.log('PASS search-input paste isolation (#87)')
  await click('#timeline')
  await click('#export')
  await page.locator('#content a[download]').first().waitFor()
  await page.keyboard.press('Escape')
  await click('[data-panel=records]')
  await page
    .locator('#content .choice')
    .filter({ hasText: hasManagedWeb ? 'backmux-web' : id })
    .waitFor()
  await page.keyboard.press('Escape')
  await click('[data-panel=machines]')
  await page.getByText(/No machines configured/).waitFor()
  await page.keyboard.press('Escape')
  bm('remote', 'add', 'lab', '--', 'ssh', 'private-host.invalid')
  const machines = await page.evaluate(async () => {
    const { csrf_token } = await fetch('/api/auth/session').then((r) => r.json())
    const reply = await fetch('/api/action', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json', 'X-Backmux-Csrf': csrf_token },
      body: JSON.stringify({ action: 'remote.list', arguments: {} }),
    })
    return reply.json()
  })
  assert.equal(machines.data.machines[0].machine, 'lab')
  assert.ok(!JSON.stringify(machines).includes('private-host.invalid'))
  console.log('PASS history, export capabilities, records and machines')

  await click('#split')
  await page.locator('dialog').getByText('New shell').click()
  await connected(1)
  const second = ids()[1]
  assert.ok((await first.locator('body').evaluate((el) => el.clientWidth)) < before)
  assert.ok((await terminalCols('split')) < columns)
  await type(page.frameLocator('iframe').nth(1), 'echo $((600+301))')
  wait(second, '901')
  assert.ok(!bm('screenshot', id, '--text').includes('901'))
  await first.locator('[data-frame]').click()
  assert.equal(new URL(page.url()).searchParams.get('active'), id)
  await page.reload()
  await connected(0)
  await connected(1)
  assert.deepEqual(ids(), [id, second])
  assert.ok(
    await page
      .locator('.pane')
      .first()
      .evaluate((el) => el.classList.contains('active') && el.contains(document.activeElement)),
  )
  await page.keyboard.type('echo $((719+240))')
  await page.keyboard.press('Enter')
  wait(id, '959')
  assert.ok(!bm('screenshot', second, '--text').includes('959'))
  await click('#direction')
  await click('#zoom')
  assert.equal(await page.locator('.pane:visible').count(), 1)
  await click('#zoom')
  await page.locator('.pane').nth(1).locator('.icon').click()
  assert.equal(terminals().length, 2)
  await page.reload()
  await connected(0)
  assert.deepEqual(ids(), [id])
  assert.equal(terminals().find((t) => t.id === id).pid, initial)
  console.log('PASS split routing, zoom, close, reload and PID continuity')

  const viewer = await browser.newContext()
  viewer.setDefaultTimeout(6000)
  const watch = await viewer.newPage()
  monitor(watch)
  await watch.goto(origin + '/?session=' + id + '#login=expired')
  await watch.getByText(/sign-in link failed/).waitFor()
  assert.equal(new URL(watch.url()).hash, '')
  await watch.locator('#auth-form input').fill(token('viewer'))
  await watch.locator('#auth-form button').click()
  await watch.locator('.pane[data-state=Viewing]').waitFor()
  assert.ok(await watch.locator('#new').isHidden())
  await watch.locator('#export').click()
  const downloads = watch.locator('#content a[download]')
  await downloads.first().waitFor()
  const formats = await downloads.evaluateAll((links) =>
    links.map((link) => new URL(link.href).searchParams.get('format')),
  )
  assert.deepEqual(formats.sort(), ['log', 'text'])
  const exportUrl = origin + '/api/terminal/' + id + '/export?format='
  for (const format of formats) assert.equal((await viewer.request.get(exportUrl + format)).status(), 200)
  for (const format of ['pinot', 'archive', 'raw', 'html', 'video'])
    assert.equal((await viewer.request.get(exportUrl + format)).status(), 403)
  const forbidden = await viewer.request.post(origin + '/api/terminals', { data: { console: true } })
  assert.equal(forbidden.status(), 403)
  assert.equal(terminals().length, 2)
  const denied = await viewer.request.post(origin + '/api/action', {
    data: { action: 'remote.add', arguments: {} },
  })
  assert.equal(denied.status(), 403)
  await viewer.close()
  const rejected = await page.request.post(origin + '/api/terminals', {
    headers: { Origin: 'https://invalid.example' },
    data: {},
  })
  assert.equal(rejected.status(), 403)
  console.log('PASS viewer session, denied console creation, cross-origin denial')

  for (const viewport of [
    { width: 320, height: 568 },
    { width: 360, height: 640 },
  ]) {
    await page.setViewportSize(viewport)
    assert.ok(
      await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth),
      'no horizontal page overflow at ' + viewport.width + 'px',
    )
    await click('#find')
    await input.waitFor()
    assert.ok(
      await input.evaluate((node) => node.getBoundingClientRect().right <= innerWidth),
      'search input fits within ' + viewport.width + 'px',
    )
    await page.keyboard.press('Escape')
    await input.waitFor({ state: 'hidden' })
  }
  await page.setViewportSize({ width: 320, height: 568 })
  async function reachable(selector) {
    const target = first.locator(selector)
    await target.waitFor()
    assert.ok(
      await target.evaluate((node) => {
        const r = node.getBoundingClientRect()
        return node.contains(document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2))
      }),
      selector,
    )
  }
  await reachable('[data-scrub]')
  await first.locator('[data-settings]').click()
  await reachable('[data-options]')
  await first.locator('[data-settings]').click()
  const scrub = first.locator('[data-scrub]')
  await scrub.press('Home')
  await first.locator('[data-playback]').click()
  await first.locator('[data-pinot-live]').click()
  await first.locator('[data-playback]:not([data-playing])').waitFor()
  await first.locator('[data-pinot-live]').waitFor({ state: 'hidden' })
  await click('#sidebar')
  await page.locator('#filter').fill('missing-session')
  await page.getByText('No matches').waitFor()
  await click('#sidebar')
  await page.setViewportSize({ width: 1100, height: 740 })
  await page.locator('#filter').fill('')
  await click('[data-panel=settings]')
  await page.locator('dialog input').nth(1).check()
  await page.keyboard.press('Escape')
  assert.ok(await page.locator('#layout.compact').isVisible())
  await click('#launch')
  await page.locator('dialog select').selectOption('console')
  await page.locator('dialog input').fill('native-console')
  await page.locator('dialog button.primary').click()
  await connected(1)
  const native = ids()[1]
  wait(native, '≡')
  console.log('PASS 320px/360px narrow search, sidebar filtering and managed native console')

  // When the web service is managed (4b7b1b4b + 96354e7f), also verify in-place web restart.
  await page.locator('.pane').nth(1).locator('.icon').click()
  if (hasManagedWeb) {
    bm('web', 'restart')
    await page.getByText('Reconnect', { exact: true }).waitFor()
    await page.getByText('Reconnect', { exact: true }).click()
    await connected(0)
    await type(first, 'echo $((600+365))')
    wait(id, '965')
    assert.equal(terminals().find((t) => t.id === id).pid, initial)
    console.log('PASS managed server restart and explicit stream reconnect')
  }
  if (await page.locator('#board').isVisible()) {
    const [board] = await Promise.all([page.context().waitForEvent('page'), click('[data-view=issues]')])
    await board.locator('.nav-item.active[data-view=issues]').waitFor({ timeout: 6000 })
    await board.close()
    console.log('PASS Board navigation')
  }
  await page.locator('.pane .icon').click()
  await page.reload()
  await page.locator('#empty h1').getByText('Choose a terminal').waitFor()
  assert.equal(page.frames().length, 1)
  const count = terminals().length
  await page.goto(origin + '/?session=not-a-real-terminal')
  await page.getByText(/no longer listed/).waitFor()
  assert.equal(page.frames().length, 1)
  assert.equal(terminals().length, count)
  await click('#logout')
  await page.getByText('Signed out', { exact: true }).waitFor()
  assert.ok(terminals().some((t) => t.id === id))
  await page.evaluate(() => {
    document.dispatchEvent(new Event('visibilitychange'))
    window.dispatchEvent(new Event('online'))
    document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape' }))
  })
  assert.deepEqual(errors, [])
  console.log('PASS sign out without stopping managed programs')
})

await fixture(async ({ page, origin, bm }) => {
  await page.goto(origin)
  const panes = page.locator('.pane[data-state=Connected]')
  for (const index of [0, 1]) {
    await page.click('#new')
    await panes.nth(index).waitFor()
  }

  // Delay only the response. The manager has already started a real shell.
  let release, ready
  const pending = new Promise((resolve) => {
    release = resolve
  })
  const started = new Promise((resolve) => {
    ready = resolve
  })
  await page.route('**/api/terminals', async (route) => {
    if (route.request().method() !== 'POST') return route.continue()
    const response = await route.fetch()
    ready()
    await pending
    await route.fulfill({ response })
  })
  await page.click('#new')
  await started
  await page.frameLocator('iframe').first().locator('[data-frame]').click()
  release()
  await panes.nth(2).waitFor()
  await page.unroute('**/api/terminals')
  const ids = new URL(page.url()).searchParams.getAll('session')
  assert.equal(new URL(page.url()).searchParams.get('active'), ids[0])
  assert.ok(await panes.first().evaluate((n) => n.contains(document.activeElement)))
  await page.keyboard.type('echo $((40+825))')
  await page.keyboard.press('Enter')
  bm('wait', ids[0], '--match', '865', '--timeout', '5000')
  assert.ok(!bm('screenshot', ids[2], '--text').includes('865'))
  console.log('PASS delayed launch respects pane selection and keyboard destination')

  await page.setViewportSize({ width: 760, height: 520 })
  const third = page.frameLocator('iframe').nth(2)
  await third.locator('[data-frame]').click()
  await page.click('#find')
  await third.locator('[data-search-input]').waitFor()
  const figure = third.locator('figure')
  await figure.click({ trial: true })
  assert.ok((await figure.boundingBox()).height >= 80)
  for (const selector of ['[data-search-input]', '[data-scrub]', '[data-settings]'])
    await third.locator(selector).click({ trial: true })
  await page.keyboard.press('Escape')
  await page.frameLocator('iframe').nth(1).locator('[data-frame]').click()
  await page.reload()
  await panes.nth(2).waitFor()
  assert.equal(new URL(page.url()).searchParams.get('active'), ids[1])
  const restored = await panes.nth(1).boundingBox()
  const grid = await page.locator('#grid').boundingBox()
  assert.ok(restored.y >= grid.y && restored.y + restored.height <= grid.y + grid.height)
  console.log('PASS small split keeps terminal, Find controls and restored selection reachable')

  // Concurrent load() regressions (#47.1):
  // 1) Clicking Reconnect on 2+ disconnected panes + visibilitychange while GET /api/terminals is in flight.
  // 2) Overlapping online (refresh(true)) + visibilitychange (refresh(false)) while GET /api/terminals is in flight.
  let dropStreams = true
  await page.routeWebSocket('**/ws/terminal/*', (ws) => {
    if (dropStreams) {
      ws.close({ code: 1006, reason: 'simulated drop' })
      return
    }
    const server = ws.connectToServer()
    ws.onMessage((msg) => server.send(msg))
    server.onMessage((msg) => ws.send(msg))
    ws.onClose(() => server.close())
    server.onClose(() => ws.close())
  })
  await page.reload()
  for (const idx of [0, 1, 2])
    await page.locator('.pane').nth(idx).getByText('Reconnect', { exact: true }).waitFor()
  dropStreams = false
  let releaseClicks
  const holdClicks = new Promise((resolve) => {
    releaseClicks = resolve
  })
  let clickHits = 0
  await page.route('**/api/terminals', async (route) => {
    if (route.request().method() !== 'GET') return route.continue()
    clickHits++
    const response = await route.fetch()
    await holdClicks
    await route.fulfill({ response })
  })
  await page.locator('.pane').nth(0).getByText('Reconnect', { exact: true }).click()
  await page.locator('.pane').nth(1).getByText('Reconnect', { exact: true }).click()
  await page.locator('.pane').nth(2).getByText('Reconnect', { exact: true }).click()
  await page.evaluate(() => document.dispatchEvent(new Event('visibilitychange')))
  releaseClicks()
  for (const idx of [0, 1, 2]) await panes.nth(idx).waitFor()
  await page.unroute('**/api/terminals')
  assert.equal(clickHits, 1, 'concurrent reconnect clicks + visibilitychange should coalesce to one load')

  dropStreams = true
  await page.reload()
  for (const idx of [0, 1, 2])
    await page.locator('.pane').nth(idx).getByText('Reconnect', { exact: true }).waitFor()
  dropStreams = false
  let releaseOnline
  const holdOnline = new Promise((resolve) => {
    releaseOnline = resolve
  })
  let onlineHits = 0
  await page.route('**/api/terminals', async (route) => {
    if (route.request().method() !== 'GET') return route.continue()
    onlineHits++
    const response = await route.fetch()
    await holdOnline
    await route.fulfill({ response })
  })
  await page.evaluate(() => {
    window.dispatchEvent(new Event('online'))
    document.dispatchEvent(new Event('visibilitychange'))
  })
  releaseOnline()
  for (const idx of [0, 1, 2]) await panes.nth(idx).waitFor()
  await page.unroute('**/api/terminals')
  assert.equal(onlineHits, 1, 'overlapping online + visibilitychange should coalesce to one load')
  console.log('PASS concurrent Reconnect clicks and online/visibilitychange coalescing (#47.1)')
})

// SPAKE2+ password login regression test (#136): works even when replacing a Viewer cookie.
const spakePassword = 'backmux-spake2-pass-42'
await fixture(
  async ({ browser, origin, token }) => {
    const ctx = await browser.newContext()
    ctx.setDefaultTimeout(6000)
    const p = await ctx.newPage()
    const errors = []
    p.on('pageerror', (error) => errors.push(error.message))
    await p.goto(origin + '/#login=expired')
    await p.locator('#spake2-form').waitFor({ state: 'visible' })
    await p.locator('details summary').click()
    await p.locator('#auth-form input').fill(token('viewer'))
    await p.locator('#auth-form button').click()
    await p.locator('#role').getByText('Viewer', { exact: false }).waitFor()
    await p.goto(origin + '/?reauth=1#login=expired')
    await p.locator('#spake2-form').waitFor({ state: 'visible' })
    await p.locator('#spake2-form input').fill('wrong-password-999')
    await p.locator('#spake2-form button').click()
    await p
      .locator('[role=alert]')
      .filter({ hasText: /invalid|failed|incorrect|auth|password/i })
      .waitFor()
    await p.locator('#spake2-form input').fill(spakePassword)
    await p.locator('#spake2-form button').click()
    await p.locator('#role').getByText('Operator', { exact: true }).waitFor()
    assert.ok(await p.locator('#new').isVisible())
    const session = await p.evaluate(() => fetch('/api/auth/session').then((r) => r.json()))
    assert.equal(session.authenticated, true)
    assert.equal(session.role, 'operator')
    assert.notEqual(session.auth_origin, 'loopback_auto')
    assert.deepEqual(errors, [])
    await ctx.close()
    console.log('PASS SPAKE2+ password login regression (#136)')
  },
  ({ bmInput }) => {
    bmInput(spakePassword + '\n', 'web', 'password')
  },
)

// FluiTTY RC2 §6: View-keyed workspace opens 5+ views without replacing running panes,
// supports multiple independent views of the same session with distinct font sizes,
// never steals sizing across independent browser tabs, and hands off Fit cleanly when elected.
await fixture(async ({ page, origin, bm }) => {
  const errors = []
  page.on('pageerror', (e) => errors.push(e.message))
  await page.goto(origin)
  const panes = page.locator('.pane[data-state=Connected]')
  for (let i = 0; i < 4; i++) {
    await page.click('#new')
    await panes.nth(i).waitFor()
  }
  const beforeIds = new URL(page.url()).searchParams.getAll('session')
  assert.equal(beforeIds.length, 4)
  const firstLabel = await page.locator('.pane').nth(0).getAttribute('aria-label')

  // Opening a 5th view via Split -> specifically selecting Pane 0's session adds a 5th view without replacing any pane!
  assert.equal(await page.locator('#split').isDisabled(), false)
  await page.click('#split')
  await page.locator('dialog button.choice').filter({ hasText: firstLabel }).first().click()
  await panes.nth(4).waitFor()
  assert.equal(await panes.count(), 5)
  const afterIds = new URL(page.url()).searchParams.getAll('session')
  assert.equal(afterIds.length, 5)
  assert.equal(afterIds[4], beforeIds[0])

  // View 0 remains Fit controller while newly opened View 4 of the same session is a non-stealing observer.
  await page.locator('.pane').nth(0).and(page.locator('[data-size-role=fit]')).waitFor()
  assert.equal(await page.locator('.pane').nth(4).getAttribute('data-size-role'), 'observer')

  // Adjust font sizes in duplicate views of the SAME session (View 0 -> 18px, View 4 -> 16px)
  // and verify reload preserves each duplicate pane's distinct font preference!
  await page.locator('.pane').nth(0).locator('.pane-size').click()
  await page.locator('dialog').getByText('+', { exact: true }).click()
  await page.locator('dialog').getByText('+', { exact: true }).click()
  await page.keyboard.press('Escape')
  await page.locator('.pane').nth(4).locator('.pane-size').click()
  await page.locator('dialog').getByText('+', { exact: true }).click()
  await page.keyboard.press('Escape')
  assert.match(await page.locator('.pane').nth(0).locator('.pane-size').innerText(), /18px/)
  assert.match(await page.locator('.pane').nth(4).locator('.pane-size').innerText(), /16px/)

  await page.reload()
  await panes.nth(4).waitFor()
  assert.match(await page.locator('.pane').nth(0).locator('.pane-size').innerText(), /18px/)
  assert.match(await page.locator('.pane').nth(4).locator('.pane-size').innerText(), /16px/)
  assert.match(await page.locator('.pane').nth(1).locator('.pane-size').innerText(), /14px/)

  // Two-independent-tabs V07 + canonical #N rename font-persistence regression:
  // Both Tab A and Tab B start at per-tab reload sequence 1 ('00000001', forcing broker view_bound #N rename
  // on Tab B), while reloading increments that tab's UUID prefix ('00000002') so only stable prefId restores 12px!
  const seqUuidScript = () => {
    const seq = (Number(sessionStorage.getItem('__bm_test_seq')) || 0) + 1
    sessionStorage.setItem('__bm_test_seq', String(seq))
    const prefix = String(seq).padStart(8, '0')
    Object.defineProperty(crypto, 'randomUUID', { value: () => `${prefix}-0000-4000-8000-000000000000` })
  }
  await page.addInitScript(seqUuidScript)
  await page.evaluate(() => sessionStorage.removeItem('__bm_test_seq'))
  await page.goto(origin + '/?empty=1')
  await page.locator('#empty h1').waitFor()
  await page.setViewportSize({ width: 1200, height: 760 })
  await page.click('#new')
  await panes.first().waitFor()
  await page.locator('.pane').first().and(page.locator('[data-size-role=fit]')).waitFor()
  const tabSid = new URL(page.url()).searchParams.get('session')
  const readCols = () => Number(JSON.parse(bm('screenshot', tabSid, '--json')).cols)
  const colsA = readCols()
  assert.ok(colsA > 90, `expected wide Tab A grid, got ${colsA}`)

  const pageB = await page.context().newPage()
  pageB.on('pageerror', (e) => errors.push(e.message))
  await pageB.addInitScript(seqUuidScript)
  await pageB.setViewportSize({ width: 720, height: 500 })
  await pageB.goto(page.url())
  await pageB.locator('.pane[data-state=Connected]').first().waitFor()
  assert.match(await pageB.locator('.pane').first().getAttribute('data-view-id'), /#/)
  assert.equal(await page.locator('.pane').first().getAttribute('data-size-role'), 'fit')
  assert.equal(await pageB.locator('.pane').first().getAttribute('data-size-role'), 'observer')
  assert.equal(readCols(), colsA, 'opening Tab B must not steal sizing from Tab A')

  // Set Tab B font to 12px AFTER broker canonical #N rename, reload Tab B, and verify 12px persists!
  await pageB.locator('.pane').first().locator('.pane-size').click()
  await pageB.locator('dialog').getByText('−', { exact: true }).click()
  await pageB.keyboard.press('Escape')
  assert.match(await pageB.locator('.pane').first().locator('.pane-size').innerText(), /12px/)
  await pageB.reload()
  await pageB.locator('.pane[data-state=Connected]').first().waitFor()
  assert.match(await pageB.locator('.pane').first().locator('.pane-size').innerText(), /12px/)
  assert.equal(await pageB.locator('.pane').first().getAttribute('data-size-role'), 'observer')

  // Explicitly elect 'Fit this pane' in Tab B -> Tab B becomes 'fit', Tab A drops to 'observer', and PTY shrinks!
  await pageB.locator('.pane').first().locator('.pane-size').click()
  await pageB.locator('dialog').getByText('Fit this pane', { exact: true }).click()
  await pageB.locator('.pane').first().and(pageB.locator('[data-size-role=fit]')).waitFor()
  await page.locator('.pane').first().and(page.locator('[data-size-role=observer]')).waitFor()
  await pageB.waitForFunction(
    (maxCols) => Number(document.querySelector('.pane')?.dataset.sizeCols || maxCols) < maxCols,
    colsA,
  )
  assert.ok(readCols() < colsA, `expected Tab B Fit election to shrink PTY below ${colsA}, got ${readCols()}`)
  await pageB.close()

  assert.deepEqual(errors, [])
  console.log('PASS view-keyed 5+ panes, multi-tab Fit handoff, and per-view font (#178)')
})
