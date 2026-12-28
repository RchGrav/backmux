import { test } from 'node:test'
import assert from 'node:assert/strict'
import { connection } from '../src/connection.js'

test('stream and export URLs stay on the configured server', () => {
  const api = connection('https://[::1]:8787')
  assert.equal(api.stream('abc@work'), 'wss://[::1]:8787/ws/terminal/abc%40work')
  assert.equal(api.stream('name /?#'), 'wss://[::1]:8787/ws/terminal/name%20%2F%3F%23')
  assert.equal(connection('http://localhost:9999').stream('x'), 'ws://localhost:9999/ws/terminal/x')
  assert.equal(api.download('id', 'text&html').searchParams.get('format'), 'text&html')
  assert.equal(api.board('chat').pathname, '/board')
})

test('mutations use current session CSRF and never retry an uncertain launch', async (t) => {
  const api = connection('https://example.test')
  const fetch = t.mock.method(globalThis, 'fetch', async () => Response.json({ csrf_token: 'test-value' }))
  await api.session()
  fetch.mock.mockImplementation(async () => {
    throw Error('offline')
  })
  await assert.rejects(api.create({ name: 'demo' }), /Refresh before repeating/)
  assert.equal(fetch.mock.calls.length, 2)
  const [url, req] = fetch.mock.calls[1].arguments
  assert.equal(url.pathname, '/api/terminals')
  assert.equal(req.credentials, 'same-origin')
  assert.equal(req.headers['X-Backmux-Csrf'], 'test-value')
  assert.deepEqual(JSON.parse(req.body), { name: 'demo' })
})

test('errors retain the server explanation and status', async (t) => {
  t.mock.method(globalThis, 'fetch', async () =>
    Response.json({ error: { message: 'Operator required' } }, { status: 403 }),
  )
  await assert.rejects(connection('http://localhost').create({}), {
    message: 'Operator required',
    status: 403,
  })
})
