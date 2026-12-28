// Real Chromium, two cookie jars and an isolated Backmux process store.
// The browser only receives assets from the tested executable.
import assert from 'node:assert/strict'
import { fixture } from './fixture.js'

await fixture(async ({ page, browser, origin, bm, api, token }) => {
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
  const service = api('process.observe', { target: 'backmux-web' })
  assert.equal(service.type, 'Service')
  assert.equal(service.pid, api('web.status').pid)
  assert.equal(terminals().length, 0)
  assert.equal(await page.locator('#count').innerText(), '0')
  await click('#connection')
  await page.locator('#content').getByText('127.0.0.1:', { exact: false }).last().waitFor()
  await page.keyboard.press('Escape')
  await click('#new')
  await connected(0)
  const [id] = ids()
  assert.equal(terminals()[0].id, id)
  await type(first, 'echo $((401+530))')
  wait(id, '931')
  const initial = terminals()[0].pid
  const columns = await terminalCols('original')
  const before = await first.locator('body').evaluate((el) => el.clientWidth)
  console.log('PASS explicit creation, operator input and native process identity')
  await click('#find')
  const input = first.locator('[data-search-input]')
  await input.fill('931')
  await page.keyboard.press('Escape')
  await input.waitFor({ state: 'hidden' })
  await click('#timeline')
  await click('#export')
  await page.locator('#content a[download]').first().waitFor()
  await page.keyboard.press('Escape')
  await click('[data-panel=records]')
  await page.locator('#content .choice').filter({ hasText: 'backmux-web' }).waitFor()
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

  await page.setViewportSize({ width: 360, height: 640 })
  await click('#find')
  await input.waitFor()
  assert.ok(await input.evaluate((node) => node.getBoundingClientRect().right <= innerWidth))
  await page.keyboard.press('Escape')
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
  console.log('PASS narrow search, sidebar filtering and managed native console')

  await page.locator('.pane').nth(1).locator('.icon').click()
  bm('web', 'restart')
  await page.getByText('Reconnect', { exact: true }).waitFor()
  await page.getByText('Reconnect', { exact: true }).click()
  await connected(0)
  await type(first, 'echo $((600+365))')
  wait(id, '965')
  assert.equal(terminals().find((t) => t.id === id).pid, initial)
  console.log('PASS managed server restart and explicit stream reconnect')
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
})
