// HTTP, WebSocket and navigation paths stay on the server's own origin.
// A desktop webview can load that origin without handling session cookies itself.
export function connection(origin = location.origin) {
  let csrf
  const at = (path) => new URL(path, origin)
  async function request(path, body) {
    const headers = {}
    if (body !== undefined) {
      headers['Content-Type'] = 'application/json'
      if (csrf) headers['X-Backmux-Csrf'] = csrf
    }
    let response
    try {
      response = await fetch(at(path), {
        credentials: 'same-origin',
        cache: 'no-store',
        headers,
        method: body === undefined ? 'GET' : 'POST',
        body: JSON.stringify(body),
        signal: AbortSignal.timeout(15000),
      })
    } catch {
      throw Error(
        body === undefined
          ? 'Cannot reach Backmux. Check your connection and retry.'
          : 'No reply from Backmux. Refresh before repeating the action.',
      )
    }
    const data = await response.json().catch(() => null)
    if (!response.ok || !data || data.status === 'error') {
      const message = data?.error?.message || data?.error || data?.message
      const error = Error(typeof message === 'string' ? message : 'Backmux returned HTTP ' + response.status)
      error.status = response.status
      throw error
    }
    return data
  }
  const terminal = (id) => '/api/terminal/' + encodeURIComponent(id)
  return {
    async session() {
      const session = await request('/api/auth/session')
      csrf = session.csrf_token
      return session
    },
    auth: (path, data) => request('/api/auth/' + path, data),
    ca: at('/ca.pem'),
    sso: at('/api/auth/oauth/start?return_to=/'),
    status: () => request('/api/web/status'),
    list: () => request('/api/terminals'),
    create: (options) => request('/api/terminals', options),
    action: async (action, args = {}) => (await request('/api/action', { action, arguments: args })).data,
    stream(id, opts) {
      const url = at('/ws/terminal/' + encodeURIComponent(id))
      url.protocol = url.protocol === 'https:' ? 'wss:' : 'ws:'
      if (opts?.view) url.searchParams.set('view', opts.view)
      if (opts?.claimFit) url.searchParams.set('claim_fit', '1')
      return url.href
    },
    behavior: (id) => at(terminal(id) + '/behavior'),
    formats: (id) => request(terminal(id) + '/export?format=capabilities'),
    download: (id, format) => at(terminal(id) + '/export?format=' + encodeURIComponent(format)),
    board: (view) => at('/board?view=' + encodeURIComponent(view)),
  }
}

export function coalescer(run) {
  let active = null
  let queued = null
  const start = () => {
    const task = (async () => {
      try {
        return await run()
      } finally {
        if (active === task) active = null
      }
    })()
    active = task
    return task
  }
  return (fresh = false) => {
    if (!active) return start()
    if (!fresh) return active
    if (!queued) {
      const next = () => {
        queued = null
        return active || start()
      }
      queued = active.then(next, next)
    }
    return queued
  }
}

export function escapeStyle(css) {
  return String(css).replace(/<\/(style)/gi, '<\\/$1')
}
