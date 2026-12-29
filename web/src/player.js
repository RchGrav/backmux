import styles from './player.css?inline'
import { escapeStyle } from './connection'
import { $, el, button, icon } from './ui'

// Each player owns document-level keyboard, pointer and selection handlers.
// Use an inert, server-generated player, with no user HTML or command strings.
function source(url, operator, resize) {
  const copy = $('#player').cloneNode(true)
  const head = $('[data-th-head]', copy.content)
  const options = JSON.parse(head.textContent)
  Object.assign(options, { wsUrl: url, control: operator, resizeOwner: operator && resize })
  head.textContent = JSON.stringify(options).replaceAll('<', '\\u003c')
  return (
    '<!doctype html><html lang="en"><meta charset="utf-8"><body data-th-standalone>' +
    copy.innerHTML +
    '<style>' +
    escapeStyle(styles) +
    '</style></body></html>'
  )
}

export function unavailable(item) {
  if (!item || item.missing)
    return 'This terminal is no longer listed. Refresh to check for other running terminals.'
  if (item.kind === 'linked-remote')
    return 'Open this terminal from the linked machine or the native console. This link has no browser stream.'
  if (item.legacy_broker)
    return 'This terminal has no live browser stream. Attach in the native console or start a new shell.'
  if (!item.live) return 'This machine is offline. Reconnect after its link returns.'
  return ''
}

export class Pane {
  constructor(item, workspace) {
    this.id = item.id
    this.name = item.name || item.id
    this.workspace = workspace
    this.node = el('section', undefined, 'pane')
    this.node.setAttribute('aria-label', this.name)
    this.bar = el('div', undefined, 'pane-bar')
    this.state = el('span', '', 'state')
    this.state.setAttribute('role', 'status')
    this.body = el('div', undefined, 'surface')
    const name = button(this.name, () => workspace.choose(this), 'pane-name')
    name.title = 'Switch terminal'
    name.prepend(icon('term'))
    name.append(icon('down'))
    const detach = button('', () => workspace.remove(this), 'icon')
    detach.append(icon('close'))
    detach.title = 'Close pane and leave the process running'
    detach.setAttribute('aria-label', 'Close pane ' + this.name)
    this.bar.append(name, el('span', '', 'spacer'), this.state, detach)
    this.node.append(this.bar, this.body)
    this.node.onpointerdown = () => workspace.activate(this)
    this.node.onfocusin = () => workspace.activate(this)
    this.node.ondblclick = (e) => {
      if (e.target === this.bar) workspace.maximize()
    }
  }

  status(message) {
    this.state.textContent = message
    this.node.dataset.state = message
    if (this.workspace.active === this) this.workspace.updateToolbar()
  }

  focus() {
    if (this.workspace.active !== this || $('dialog').open) return
    const doc = this.frame?.contentDocument
    if (doc) ($('[data-pinot-ime]', doc) || $('[data-th-recording]', doc))?.focus({ preventScroll: true })
  }

  reveal() {
    this.node.scrollIntoView({ block: 'nearest' })
  }

  controls(find) {
    this.reveal()
    const doc = this.frame?.contentDocument
    if (!doc) return
    const nav = $('nav', doc)
    if (!nav) return
    if (nav.hidden) $('[data-show-controls]', doc)?.click()
    else if (!find) {
      if (!$('[data-search-ui]', doc)?.hidden) $('[data-search-close]', doc)?.click()
      $('[data-hide-controls]', doc)?.click()
      this.focus()
      return
    }
    if (find) {
      if ($('[data-search-ui]', doc)?.hidden) $('[data-find]', doc)?.click()
      $('[data-search-input]', doc)?.focus()
    }
  }

  clear() {
    this.observer?.disconnect()
    clearTimeout(this.deadline)
    this.frame = null
    this.body.replaceChildren()
  }

  disconnected(reason) {
    this.clear()
    this.status('Disconnected')
    const card = el('div', undefined, 'intro')
    card.append(
      el('h2', this.name),
      el('p', reason),
      button('Reconnect', () => this.workspace.reconnect(this), 'primary'),
      button('Choose terminal', () => this.workspace.choose(this)),
    )
    this.body.append(card)
  }

  connect(item) {
    this.clear()
    const reason = unavailable(item)
    if (reason) return this.disconnected(reason)
    this.status('Connecting')
    const frame = el('iframe')
    this.frame = frame
    frame.title = this.name
    frame.allowFullscreen = true
    const previousFocus = document.activeElement
    frame.onload = () => {
      if (this.frame !== frame) return
      const doc = frame.contentDocument
      const root = $('[data-th-recording]', doc)
      const status = root && $('[role=status]', root)
      if (!status) return this.disconnected('The terminal player could not load.')
      const live = $('[data-pinot-live]', root)
      const search = $('[data-search-ui]', root)
      // A playing timeline can seek back into history on its next animation
      // frame. Pause it before libth handles Go live, including from search.
      live?.setAttribute('aria-label', 'Go live')
      live?.addEventListener(
        'click',
        () => {
          root.thPlayer?.pause()
          if (search && !search.hidden) $('[data-search-close]', search)?.click()
          this.focus()
        },
        true,
      )
      const onChange = () => {
        if (this.frame !== frame) return
        if (status.hidden) {
          clearTimeout(this.deadline)
          if (live?.hidden && $('[data-playback][data-playing]', root)) root.thPlayer?.pause()
          this.status(this.workspace.operator ? 'Connected' : 'Viewing')
        } else if (/closed|error|could not/i.test(status.textContent)) {
          this.disconnected('The stream closed. The process may still be running.')
        }
      }
      this.observer = new MutationObserver(onChange)
      this.observer.observe(status, { attributes: true, childList: true, subtree: true })
      if (live) this.observer.observe(live, { attributes: true, attributeFilter: ['hidden'] })
      if (search) {
        const nav = $('nav', root)
        if (nav) root.insertBefore(search, nav)
        search.setAttribute('role', 'search')
        $('[data-search-input]', search)?.setAttribute('aria-label', 'Search terminal history')
        search.addEventListener('paste', (e) => e.stopPropagation())
      }
      doc.addEventListener(
        'pointerdown',
        (event) => {
          this.workspace.activate(this)
          if (event.button === 0 && event.target?.closest?.('[data-frame]')) this.focus()
        },
        true,
      )
      frame.contentWindow.addEventListener('focus', () => this.workspace.activate(this))
      onChange()
      const focused = document.activeElement
      if (
        focused === document.body ||
        focused === frame ||
        (focused === previousFocus && focused !== $('#filter'))
      )
        this.focus()
    }
    this.deadline = setTimeout(() => {
      if (this.frame === frame)
        this.disconnected('Backmux did not open the stream. Check the connection and try again.')
    }, 15000)
    frame.srcdoc = source(this.workspace.api.stream(item.id), this.workspace.operator, item.resize_available)
    this.body.append(frame)
  }
}
