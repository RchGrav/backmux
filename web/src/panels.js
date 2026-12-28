import { $, el, modal, close, button } from './ui'
import { unavailable } from './player'

function line(body, label, value) {
  if (value == null || value === '') return
  const row = el('div', undefined, 'detail')
  row.append(el('span', label), el('strong', String(value)))
  body.append(row)
}

function guidance(body, heading, text) {
  body.append(el('h2', heading), el('p', text))
}

export function setup(body, session) {
  guidance(
    body,
    'Start on this computer',
    'Backmux is running. New shell starts a managed terminal in the server project. Open an existing terminal to continue its work.',
  )
  line(body, 'Project directory', session.project_root)
  guidance(
    body,
    'Use the native console',
    'Open Launch options and choose Native console for the Backmux menu, layouts, pane controls, agents and settings. Use the menu in the bottom bar for shortcuts.',
  )
  guidance(
    body,
    'Arrange your workspace',
    'Split adds an existing terminal or a new shell. Select a pane title to switch terminals. Closing a pane only disconnects this view. Type exit to end a shell.',
  )
  guidance(
    body,
    'Review output',
    'Use Find to search history and Playback to rewind. Return to live output before typing. Export lists the formats available for the selected terminal.',
  )
  guidance(
    body,
    'Connect from another device',
    'In the native Server window enable LAN access, set a password and use HTTPS. Use the server’s network address, not 0.0.0.0 or localhost. Trust only a verified Backmux certificate.',
  )
}

export async function showPanel(key, ws) {
  const title = {
    server: 'Server',
    machines: 'Machines',
    records: 'Process records',
    help: 'Using Backmux',
    settings: 'Workspace settings',
    export: 'Export terminal',
    launch: 'Start a terminal',
  }[key]
  const body = modal(title)
  const { api, session } = ws
  if (key === 'help') return setup(body, session)
  if (key === 'settings') {
    for (const [id, text] of [
      ['rows', 'Stack split panes vertically'],
      ['compact', 'Compact sidebar'],
      ['focus', 'Hide the sidebar'],
    ]) {
      const label = el('label', text)
      const input = el('input')
      input.type = 'checkbox'
      input.checked = ws.settings[id]
      input.onchange = () => ws.setting(id, input.checked)
      label.prepend(input)
      body.append(label)
    }
    guidance(
      body,
      'Display',
      'These settings apply to this browser. Use the gear in a terminal for the available playback and display options.',
    )
    body.append(
      button('Restore defaults', () => {
        ws.defaults()
        close()
      }),
    )
    return
  }
  if (key === 'launch') {
    const form = el('form')
    form.innerHTML = `<label>Terminal name (optional)<input name="label" autocomplete="off" placeholder="Automatic"></label>
      <label>Start with<select name="kind"><option value="shell">Shell</option><option value="console">Native console</option></select></label>
      <p>A console starts the full Backmux interface with its own managed shell. Closing the pane leaves it running.</p>
      <button class="primary">Start</button>`
    form.onsubmit = (e) => {
      e.preventDefault()
      const name = form.elements.label.value.trim()
      close()
      ws.launch({ name: name || undefined, console: form.elements.kind.value === 'console' })
    }
    body.append(form)
    $('input', form).focus()
    return
  }
  body.append(el('p', 'Loading…'))
  try {
    if (key === 'export') {
      const pane = ws.active
      const caps = await api.formats(pane.id)
      body.replaceChildren(el('p', pane.name))
      for (const [format, label] of Object.entries({
        pinot: 'Pinot recording',
        archive: 'Archive',
        log: 'Output log',
        raw: 'Raw log',
        text: 'Plain text',
        html: 'HTML player',
        video: 'MP4 video',
      })) {
        if (!caps[format]) continue
        const a = el('a', label, 'choice')
        a.href = api.download(pane.id, format)
        a.download = ''
        body.append(a)
      }
      if (!$('a', body)) body.append(el('p', 'No exports available for this terminal and role.'))
    } else if (key === 'server') {
      const status = await api.status()
      body.replaceChildren()
      line(body, 'Browser address', location.origin)
      line(body, 'Project', session.project_root)
      line(body, 'Access', session.role)
      line(body, 'Sign-in', session.auth_origin)
      line(body, 'Mode', status.mode)
      for (const [field, label] of [
        ['local_http_addr', 'Local HTTP'],
        ['http_addr', 'HTTP'],
        ['https_addr', 'HTTPS'],
        ['proxy_http_addr', 'Proxy HTTP'],
        ['proxy_https_addr', 'Proxy HTTPS'],
      ]) {
        line(body, label + ' listener', status[field])
      }
      guidance(
        body,
        'Listener addresses',
        '0.0.0.0 listens on all IPv4 interfaces. A browser URL may use 127.0.0.1 to reach this computer. Check the listener before sharing access.',
      )
      if (status.uses_lan_ca) {
        const link = el('a', 'Download LAN certificate')
        link.href = api.ca
        link.download = 'backmux-ca.pem'
        guidance(
          body,
          'LAN certificate',
          'Verify the fingerprint with backmux web status on the server before trusting this certificate.',
        )
        body.append(link)
      }
      guidance(
        body,
        'Server settings',
        'Local HTTP is loopback only. Choose an unused high port such as 8787 if a bind is denied. Check backmux web status for active listeners.',
      )
      if (ws.operator)
        body.append(
          button('Open a native console', () => {
            close()
            ws.launch({ console: true })
          }),
        )
    } else {
      const records = key === 'records'
      const data = await api.action(records ? 'process.list' : 'remote.list', records ? { all: true } : {})
      const entries = records ? data.records : data.machines
      body.replaceChildren()
      const filter = el('input')
      filter.type = 'search'
      filter.placeholder = records ? 'Filter by name, ID or state' : 'Filter by machine'
      filter.setAttribute('aria-label', filter.placeholder)
      const list = el('div')
      const render = () => {
        list.replaceChildren()
        for (const row of entries || []) {
          const name = row.name || row.machine || row.id
          const info = records
            ? [row.type, row.state, row.id]
            : [row.cached_probe?.system, row.link_status || 'Not linked']
          if (![name, ...info].join(' ').toLowerCase().includes(filter.value.toLowerCase())) continue
          const term = records && ws.items.find((t) => t.id === row.id)
          const entry =
            term && !unavailable(term)
              ? button(
                  name,
                  () => {
                    close()
                    ws.open(term)
                  },
                  'choice',
                )
              : el('div', name, 'choice')
          entry.append(el('small', info.filter(Boolean).join(' · ')))
          list.append(entry)
        }
        if (!list.childElementCount)
          list.append(
            el(
              'p',
              filter.value
                ? 'No matches.'
                : records
                  ? 'No process records yet.'
                  : 'No machines configured. Use backmux connect on the host to add a machine.',
            ),
          )
      }
      filter.oninput = render
      body.append(filter, list)
      render()
      filter.focus()
    }
  } catch (error) {
    body.replaceChildren(
      el('p', error.message),
      button('Retry', () => showPanel(key, ws)),
    )
    if (error.status === 401) body.append(button('Sign in', () => location.reload()))
  }
}
