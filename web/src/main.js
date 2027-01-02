import { connection, coalescer } from './connection'
import { authenticate, startupError } from './auth'
import { Pane, unavailable } from './player'
import { ViewRegistry, restorePanePrefIds } from './sizing'
import { showPanel } from './panels'
import { openSessionContextMenu, closeContextMenu } from './context_menu'
import { $, all, el, button, icon, modal, close, failure } from './ui'
import layout from './desktop.html?raw'
import css from './styles.css?inline'
import workspaceCss from './workspace.css?inline'

document.head.append(el('style', css + workspaceCss))
const api = connection()
const defaults = { rows: false, compact: false, focus: false }
const prefs = 'backmux.desktop.settings.v1'
const paneLayoutPrefs = 'bm.workspace.panes'

class Workspace {
  lifecycle = new AbortController()
  registry = new ViewRegistry()
  items = []
  active = null
  settings = { ...defaults }
  zoom = false
  busy = false
  selection = 0
  refreshing = 0
  loader = coalescer(async () => {
    const data = await api.list()
    if (this.lifecycle.signal.aborted) return false
    if (data.role !== this.session.role) {
      location.reload()
      return false
    }
    this.items = data.terminals
    $('#board').hidden = !data.features.ai
    $('#error').hidden = true
    this.render()
    return true
  })

  get panes() {
    return this.registry.order
  }

  constructor(session) {
    this.api = api
    this.session = session
    this.operator = session.role === 'operator'
    $('#desktop').innerHTML = layout
    all('[data-icon]').forEach((node) => node.prepend(icon(node.dataset.icon)))
    all('[data-panel]').forEach((node) => (node.onclick = () => showPanel(node.dataset.panel, this)))
    all('[data-view]').forEach((node) => {
      node.href = api.board(node.dataset.view)
      node.target = '_blank'
      node.rel = 'noopener'
      node.title = 'Open in a new tab'
    })
    $('#project').textContent = session.project || 'Workspace'
    $('#project').title = session.project_root
    $('#role').textContent = this.operator ? 'Operator' : 'Viewer · read only'
    $('#connection').append(location.host)
    $('#context').textContent = location.protocol === 'https:' ? 'HTTPS' : 'HTTP'
    $('#create').hidden = !this.operator
    $('#new').onclick = () => this.launch()
    $('#launch').onclick = () => showPanel('launch', this)
    $('#refresh').onclick = () => this.refresh(true)
    $('#filter').oninput = () => this.renderList()
    const events = { signal: this.lifecycle.signal }
    document.addEventListener(
      'keydown',
      (event) => {
        if (event.key === 'Escape' && !$('dialog').open) this.hideMobile()
      },
      events,
    )
    $('#split').onclick = () => this.choose()
    $('#direction').onclick = () => this.setting('rows', !this.settings.rows)
    $('#zoom').onclick = () => this.maximize()
    $('#find').onclick = () => this.active?.controls(true)
    $('#timeline').onclick = () => this.active?.controls(false)
    $('#export').onclick = () => showPanel('export', this)
    $('#error .icon').onclick = () => ($('#error').hidden = true)
    $('#logout').onclick = async () => {
      try {
        await api.auth('logout', {})
        this.lifecycle.abort()
        closeContextMenu()
        for (const pane of [...this.panes]) {
          pane.clear()
          this.registry.remove(pane)
        }
        const card = el('section', undefined, 'intro')
        card.append(
          el('h1', 'Signed out'),
          el('p', 'Your processes are still running. Local access may sign you back in automatically.'),
          button('Return to Backmux', () => location.reload()),
        )
        $('#desktop').replaceChildren(card)
      } catch (error) {
        failure(error)
      }
    }
    this.narrow = matchMedia('(max-width: 720px)')
    $('#sidebar').onclick = () => {
      if (this.narrow.matches) $('#layout').classList.toggle('open')
      else this.setting('focus', !this.settings.focus)
      this.sidebarState()
    }
    this.narrow.addEventListener('change', () => this.sidebarState(), events)
    $('#workspace').onpointerdown = () => this.hideMobile()
    try {
      const data = JSON.parse(localStorage.getItem(prefs))
      for (const key in defaults) this.settings[key] = data?.[key] === true
    } catch {
      /* Optional preferences may be blocked by browser policy. */
    }
    this.apply()
    $('#empty h1').textContent = 'Loading terminals…'
    $('#grid').hidden = true
    this.updateToolbar()
    window.addEventListener('online', () => this.refresh(true), events)
    window.addEventListener(
      'offline',
      () => failure(Error('Browser is offline. Reconnect to resume.'), () => this.refresh(true)),
      events,
    )
    document.addEventListener(
      'visibilitychange',
      () => {
        if (!document.hidden) this.refresh()
      },
      events,
    )
  }

  sidebarState() {
    const shown = this.narrow.matches ? $('#layout').classList.contains('open') : !this.settings.focus
    $('#sidebar').setAttribute('aria-expanded', shown)
  }
  hideMobile() {
    $('#layout').classList.remove('open')
    this.sidebarState()
  }
  setting(key, value) {
    this.settings[key] = value
    this.apply()
  }
  defaults() {
    this.settings = { ...defaults }
    this.apply()
  }
  apply() {
    for (const key in defaults) $('#layout').classList.toggle(key, this.settings[key])
    try {
      localStorage.setItem(prefs, JSON.stringify(this.settings))
    } catch {
      /* Session only. */
    }
    this.sidebarState()
  }

  load(fresh = false) {
    return this.loader(fresh)
  }

  async refresh(reconnect = false) {
    this.refreshing++
    $('#refresh').disabled = true
    try {
      if (!(await this.load())) return
      if (!this.initialized) {
        let savedPanes = []
        let savedActivePref = null
        try {
          const parsed = JSON.parse(sessionStorage.getItem(paneLayoutPrefs))
          if (Array.isArray(parsed)) savedPanes = parsed
          else if (Array.isArray(parsed?.panes)) {
            savedPanes = parsed.panes
            savedActivePref = parsed.activePrefId || null
          }
        } catch {
          /* Session storage optional. */
        }
        this.initialized = true
        const query = new URLSearchParams(location.search)
        const ids = query.getAll('session')
        if (ids.length) {
          const prefIds = restorePanePrefIds(ids, savedPanes, () => this.registry.nextPrefId())
          ids.forEach((id, i) =>
            this.open(this.item(id) || { id, name: id, missing: true }, null, true, { prefId: prefIds[i] }),
          )
          const wantActive = query.get('active')
          const current =
            this.panes.find((p) => p.prefId === savedActivePref && p.id === wantActive) ||
            this.panes.find((pane) => pane.id === wantActive)
          if (current) {
            this.activate(current)
            current.reveal()
          }
        } else if (!query.has('empty')) {
          const first = this.items.find((item) => !unavailable(item))
          if (first) {
            const [prefId] = restorePanePrefIds([first.id], savedPanes, () => this.registry.nextPrefId())
            this.open(first, null, true, { prefId })
          }
        }
      } else if (reconnect) {
        for (const pane of this.panes) if (!pane.frame) pane.connect(this.item(pane.id))
      }
    } catch (error) {
      failure(error, () => this.refresh(reconnect))
    } finally {
      if (--this.refreshing === 0 && !this.lifecycle.signal.aborted) $('#refresh').disabled = false
    }
  }

  item(id) {
    return this.items.find((item) => item.id === id)
  }

  async reconnect(pane) {
    pane.status('Connecting')
    try {
      if ((await this.load()) && this.panes.includes(pane) && !pane.frame) pane.connect(this.item(pane.id))
    } catch (error) {
      if (this.panes.includes(pane)) pane.disconnected(error.message)
      failure(error)
    }
  }

  async launch(options = {}, replace = null) {
    if (!this.operator || this.busy) return
    const selection = this.selection
    this.busy = true
    this.hideMobile()
    this.render()
    try {
      const result = await api.create(options)
      if (!result.session_id) throw Error('Refresh to check whether Backmux started the shell.')
      const id = result.session_id
      try {
        await this.load(true)
      } catch {
        failure(Error('The shell started, but its details could not load. Refresh to reconnect.'), () =>
          this.refresh(true),
        )
      }
      if (this.lifecycle.signal.aborted) return
      const item = this.item(id)
      const foreground = selection === this.selection
      this.open(item || { id, name: result.name, live: true, resize_available: true }, replace, foreground, {
        claimFit: true,
      })
    } catch (error) {
      failure(error, () => this.refresh())
    } finally {
      this.busy = false
      if (!this.lifecycle.signal.aborted) this.render()
    }
  }

  choose(replace = null) {
    const body = modal(replace ? 'Switch terminal' : 'Split pane')
    const options = replace ? this.items.filter((t) => t.id !== replace.id) : this.items
    body.append(
      el(
        'p',
        replace
          ? 'The previous process will keep running.'
          : 'Choose a terminal to open in a new view alongside current views.',
      ),
    )
    if (this.operator)
      body.append(
        button(
          'New shell',
          () => {
            close()
            this.launch({}, replace)
          },
          'primary',
        ),
      )
    for (const item of options) {
      const openCount = this.registry.viewsForSession(item.id).length
      const row = button(
        item.name,
        () => {
          close()
          this.open(item, replace, true, { newView: true })
        },
        'choice',
      )
      const reason = unavailable(item)
      if (reason) {
        row.disabled = true
        row.append(el('small', reason))
      } else if (openCount > 0) {
        row.append(el('small', openCount === 1 ? 'Open in 1 view' : `Open in ${openCount} views`))
      }
      body.append(row)
    }
    if (!options.length && !this.operator) body.append(el('p', 'There are no other terminals to view.'))
  }

  open(item, replace = null, foreground = true, opts = {}) {
    // A delayed launch may add a view in the background, without replacing or
    // stealing focus after the user selected another pane.
    if (!foreground && (replace || !this.active)) return
    if (foreground) {
      this.selection++
      this.hideMobile()
    }
    const pane = new Pane(item, this, {
      claimFit: Boolean(opts.claimFit),
      prefId: opts.prefId || replace?.prefId,
    })
    if (replace && this.panes.includes(replace)) {
      replace.clear()
      replace.node.replaceWith(pane.node)
      this.registry.add(pane, replace)
    } else {
      this.registry.add(pane)
      $('#grid').append(pane.node)
    }
    if (foreground) {
      if (this.zoom) this.#setZoom(false)
      this.active = pane
    }
    this.render()
    if (foreground) pane.reveal()
    pane.connect(item)
    return pane
  }

  remove(pane) {
    this.selection++
    pane.clear()
    pane.node.remove()
    this.registry.remove(pane)
    if (this.zoom) this.#setZoom(false)
    if (this.active === pane) this.active = this.panes.at(-1) || null
    this.render()
    this.active?.reveal()
    this.active?.focus()
  }

  activate(pane) {
    if (!this.panes.includes(pane)) return
    this.selection++
    if (this.active === pane) return
    this.active = pane
    this.render()
  }

  #setZoom(next) {
    this.zoom = Boolean(next)
    const target = this.active
    if (!target) return
    target.sizer.beginZoom(this.zoom)
    if (target.sizer.zoomPolicy === 'fit') {
      requestAnimationFrame(() => {
        if (this.active === target && this.zoom === next) {
          target.measureAndPropose()
          target.sizer.settleZoomTransition()
        }
      })
    }
  }

  maximize() {
    this.selection++
    this.#setZoom(!this.zoom)
    this.render()
    this.active?.reveal()
    this.active?.focus()
  }

  renderList() {
    const list = $('#sessions')
    const query = $('#filter').value.trim().toLowerCase()
    const fragment = document.createDocumentFragment()
    for (const item of this.items) {
      if (![item.name, item.id].join(' ').toLowerCase().includes(query)) continue
      const reason = unavailable(item)
      const openViews = this.registry.viewsForSession(item.id)
      const row = button('', () => {
        if (openViews.length === 1) {
          const view = openViews[0]
          this.activate(view)
          if (!view.frame) this.reconnect(view)
          else view.focus()
          view.reveal()
        } else {
          this.open(item)
        }
      })
      row.title = (reason || item.id) + ' (right-click for actions)'
      row.oncontextmenu = (ev) => openSessionContextMenu(ev, this, item)
      row.setAttribute('aria-current', item.id === this.active?.id ? 'true' : 'false')
      row.prepend(icon('term'), el('span', item.name || item.id))
      const badge = reason
        ? item.kind === 'linked-remote'
          ? 'Linked'
          : item.legacy_broker
            ? 'Legacy'
            : 'Offline'
        : item.kind === 'remote-cord'
          ? 'Remote'
          : openViews.length > 1
            ? `${openViews.length} views`
            : ''
      if (badge) row.append(el('small', badge))
      else row.append(el('i', '', 'dot'))
      fragment.append(row)
    }
    if (!fragment.childNodes.length) fragment.append(el('p', query ? 'No matches' : 'No terminals yet'))
    list.replaceChildren(fragment)
  }

  updateToolbar() {
    const ready = ['Connected', 'Viewing'].includes(this.active?.node.dataset.state)
    $('#find').disabled = $('#timeline').disabled = !ready
    $('#export').disabled = !this.active
  }

  render() {
    const count = this.panes.length
    $('#count').textContent = this.items.length
    $('#new').disabled = $('#launch').disabled = this.busy
    $('#new').lastChild.textContent = this.busy ? 'Starting…' : 'New shell'
    $('#title').textContent = 'Terminals'
    $('#new').title = 'Start a managed shell in a new view'
    $('#access').textContent = this.operator ? '' : 'Read only'
    this.updateToolbar()
    $('#split').disabled = !count
    $('#direction').disabled = $('#zoom').disabled = count < 2
    $('#zoom').setAttribute('aria-pressed', this.zoom)
    $('#zoom').title = this.zoom ? 'Restore panes' : 'Maximize pane'
    $('#summary').textContent = this.busy
      ? 'Starting terminal…'
      : count + (count === 1 ? ' open pane' : ' open panes')
    $('#zoom').setAttribute('aria-label', $('#zoom').title)
    $('#grid').dataset.count = count
    $('#grid').classList.toggle('zoom', this.zoom)
    $('#grid').hidden = !count
    $('#empty').hidden = !!count
    for (const pane of this.panes) {
      pane.node.inert = this.zoom && pane !== this.active
      pane.node.classList.toggle('active', pane === this.active)
    }
    if (!count) {
      const has = this.items.length > 0
      $('#empty h1').textContent = has ? 'Choose a terminal' : 'Welcome to Backmux'
      $('#empty p').textContent = has
        ? 'Open a terminal from the sidebar. Closing a pane leaves its process running.'
        : this.operator
          ? 'Start a shell in your project or open the native console for the full Backmux menu.'
          : 'No terminals are available yet. An operator can start one on the host.'
      const choices = $('.choices')
      choices.replaceChildren()
      if (this.operator) {
        choices.append(
          button('New shell', () => this.launch(), 'primary'),
          button('Native console', () => this.launch({ console: true })),
        )
      }
      if (has || !this.operator) choices.append(button('Refresh', () => this.refresh()))
      all('button', choices).forEach((b) => (b.disabled = this.busy))
    }
    this.renderList()
    if (this.initialized) {
      const url = new URL(location.href)
      for (const key of ['session', 'active', 'empty']) url.searchParams.delete(key)
      if (!count) url.searchParams.set('empty', '1')
      if (count > 1 && this.active) url.searchParams.set('active', this.active.id)
      this.panes.forEach((p) => url.searchParams.append('session', p.id))
      history.replaceState(null, '', url)
      try {
        sessionStorage.setItem(
          paneLayoutPrefs,
          JSON.stringify({
            panes: this.panes.map((p) => ({ sessionId: p.id, prefId: p.prefId })),
            activePrefId: this.active?.prefId || null,
          }),
        )
      } catch {
        /* Session storage optional. */
      }
    }
  }
}

async function boot() {
  const session = await authenticate(api)
  if (!session) return
  const ws = new Workspace(session)
  await ws.refresh()
}
boot().catch(startupError)
