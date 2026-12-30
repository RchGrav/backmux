import { execFileSync } from 'node:child_process'
import { mkdtempSync, rmSync, readFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { resolve, join } from 'node:path'
import { createServer } from 'node:net'
import { once } from 'node:events'

export async function fixture(test, beforeStart) {
  const { chromium } = await import('playwright-core')
  await serverFixture(async (server) => {
    const browser = await chromium.launch({ executablePath: process.env.BACKMUX_CHROMIUM, headless: true })
    try {
      const context = await browser.newContext({ viewport: { width: 1200, height: 760 } })
      context.setDefaultTimeout(6000)
      const page = await context.newPage()
      await test({ ...server, page, browser })
    } finally {
      await browser.close()
    }
  }, beforeStart)
}

export async function serverFixture(test, beforeStart) {
  const binary = resolve(process.env.BACKMUX_TEST_BIN || '../backmux-test')
  const base = process.platform === 'darwin' && tmpdir().length > 20 ? '/tmp' : tmpdir()
  const home = mkdtempSync(join(base, 'bm-desktop-'))
  const env = {
    PATH: process.env.PATH,
    SHELL: '/bin/sh',
    HOME: home,
    XDG_STATE_HOME: home + '/state',
    XDG_CONFIG_HOME: home + '/config',
    BACKMUX_ACTOR_HOME: home,
    TERM: 'xterm-256color',
  }
  function run(command, args, input) {
    return execFileSync(command, args, {
      env,
      cwd: home,
      encoding: 'utf8',
      timeout: 20000,
      stdio: 'pipe',
      input,
    }).trim()
  }
  const bm = (...args) => run(binary, args)
  const bmInput = (input, ...args) => run(binary, args, input)
  const api = (method, args = {}) => JSON.parse(bm('api', method, JSON.stringify(args))).data
  try {
    run('git', ['init', '-q'])
    bm('config', 'set', 'wizard', 'skipped')
    const probe = createServer().listen(0, '127.0.0.1')
    await once(probe, 'listening')
    const port = probe.address().port
    await new Promise((done) => probe.close(done))
    api('web.control', { action: 'configure', mode: 'http-only', http_only_addr: '127.0.0.1:' + port })
    if (beforeStart) await beforeStart({ bm, bmInput, api, home })
    bm('web', 'start')
    const status = api('web.status')
    if (!status.running) throw Error('Test server did not start')
    const token = (role) =>
      readFileSync(join(env.XDG_STATE_HOME, 'backmux/web', role + '.token'), 'utf8').trim()
    await test({ origin: status.url, token, bm, bmInput, api, home })
  } finally {
    try {
      bm('web', 'stop')
    } finally {
      bm('purge', 'all')
      rmSync(home, { recursive: true, force: true })
    }
  }
}
