import styles from './player.css?inline'
import { attachBehavior } from './behavior_player'
import { escapeStyle } from './connection'
import { measureCssGrid, ViewSizeController } from './sizing'
import { openSessionContextMenu } from './context_menu'
import { $, el, button, icon, modal, close } from './ui'

const BRIDGE_SCRIPT = `<script>(()=>{
const NativeWS=window.WebSocket,inQ=[],outQ=[];
let sock=null,sink=null;
window.__bmAttachSizeSink=(fn)=>{sink=fn;while(inQ.length)fn(inQ.shift());};
window.__bmSendSizeCmd=(cmd)=>{
  const raw=JSON.stringify(cmd);
  if(sock&&sock.readyState===1){sock.send(raw);return true;}
  if(!sock||sock.readyState===0){outQ.push(raw);return true;}
  return false;
};
window.WebSocket=function(url,protos){
  const ws=protos!==undefined?new NativeWS(url,protos):new NativeWS(url);
  sock=ws;
  ws.addEventListener('open',()=>{while(outQ.length&&ws.readyState===1)ws.send(outQ.shift());});
  ws.addEventListener('message',(ev)=>{
    if(typeof ev.data==='string'){
      try{const m=JSON.parse(ev.data);if(sink)sink(m);else inQ.push(m);}catch{}
    }
  });
  return ws;
};
window.WebSocket.prototype=NativeWS.prototype;
Object.assign(window.WebSocket,NativeWS);
})();</script>`

// Each player owns document-level keyboard, pointer and selection handlers.
// Use an inert, server-generated player, with no user HTML or command strings.
function source(url, operator, resize, font) {
  const copy = $('#player').cloneNode(true)
  const head = $('[data-th-head]', copy.content)
  const options = JSON.parse(head.textContent)
  Object.assign(options, { wsUrl: url, control: operator, resizeOwner: operator && resize })
  if (font !== undefined) options.font = font
  head.textContent = JSON.stringify(options).replaceAll('<', '\\u003c')
  return (
    '<!doctype html><html lang="en"><meta charset="utf-8"><body data-th-standalone>' +
    BRIDGE_SCRIPT +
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
  constructor(item, workspace, opts = {}) {
    this.viewId = opts.viewId || workspace.registry.nextViewId()
    this.prefId = opts.prefId || workspace.registry.nextPrefId()
    this.claimFit = Boolean(opts.claimFit)
    this.id = item.id
    this.name = item.name || item.id
    this.workspace = workspace
    this.fontMode = opts.fontMode === 'fit' ? 'fit' : 'px'
    this.fontPx = Number.isFinite(opts.fontPx) ? Math.max(8, Math.min(48, Math.round(opts.fontPx))) : 14
    this.#loadViewPrefs()
    this.sizer = new ViewSizeController(
      this.viewId,
      (cmd) => this.frame?.contentWindow?.__bmSendSizeCmd?.(cmd) || false,
      () => this.#syncBadge(),
      {
        operator: workspace.operator,
        zoomPolicy: this.zoomPolicy,
        onViewBound: (canonicalId) => {
          workspace.registry.rebind(this, canonicalId)
          this.viewId = canonicalId
          this.node.dataset.viewId = canonicalId
        },
      },
    )
    this.node = el('section', undefined, 'pane')
    this.node.dataset.viewId = this.viewId
    this.node.dataset.prefId = this.prefId
    this.node.setAttribute('aria-label', this.name)
    this.bar = el('div', undefined, 'pane-bar')
    this.sizeBtn = button('', () => this.openSizeModal(), 'pane-size')
    this.sizeBtn.title = 'View display and terminal resolution'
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
    this.bar.append(name, el('span', '', 'spacer'), this.sizeBtn, this.state, detach)
    this.bar.oncontextmenu = (ev) =>
      openSessionContextMenu(ev, workspace, workspace.item(this.id) || item, this)
    this.node.append(this.bar, this.body)
    this.node.onpointerdown = () => workspace.activate(this)
    this.node.onfocusin = () => workspace.activate(this)
    this.node.ondblclick = (e) => {
      if (e.target === this.bar) workspace.maximize()
    }
    this.#syncBadge()
  }

  #prefKey() {
    return 'backmux.view.pref.' + this.prefId
  }

  #loadViewPrefs() {
    this.zoomPolicy = 'keep'
    try {
      const saved = JSON.parse(sessionStorage.getItem(this.#prefKey()))
      if (saved?.fontMode === 'fit' || saved?.fontMode === 'px') this.fontMode = saved.fontMode
      if (Number.isFinite(saved?.fontPx)) this.fontPx = Math.max(8, Math.min(48, Math.round(saved.fontPx)))
      if (saved?.zoomPolicy === 'fit' || saved?.zoomPolicy === 'keep') this.zoomPolicy = saved.zoomPolicy
    } catch {
      /* Storage optional. */
    }
  }

  #saveViewPrefs() {
    try {
      sessionStorage.setItem(
        this.#prefKey(),
        JSON.stringify({ fontMode: this.fontMode, fontPx: this.fontPx, zoomPolicy: this.sizer.zoomPolicy }),
      )
    } catch {
      /* Session only. */
    }
  }

  #syncBadge() {
    const label = this.sizer.badgeText()
    const fontLabel = this.fontMode === 'fit' ? 'Fit font' : `${this.fontPx}px`
    this.sizeBtn.textContent = label ? `${label} · ${fontLabel}` : fontLabel
    if (this.sizer.state?.committed_cols) {
      this.node.dataset.sizeCols = String(this.sizer.state.committed_cols)
    }
    this.node.dataset.sizeRole = this.sizer.isFixed()
      ? 'fixed'
      : this.sizer.isFitController()
        ? 'fit'
        : 'observer'
  }

  setFont(mode, px = this.fontPx) {
    this.fontMode = mode === 'fit' ? 'fit' : 'px'
    if (Number.isFinite(px)) this.fontPx = Math.max(8, Math.min(48, Math.round(px)))
    this.#saveViewPrefs()
    const doc = this.frame?.contentDocument
    const sel = doc && $('[data-size] select', doc)
    if (sel) {
      const val = this.fontMode === 'fit' ? 'fit' : String(this.fontPx)
      if (val !== 'fit' && ![...sel.options].some((o) => o.value === val)) {
        sel.add(new Option(val, val))
      }
      sel.value = val
      sel.dispatchEvent(new Event('change'))
    }
    this.measureAndPropose()
    this.#syncBadge()
  }

  openSizeModal() {
    const body = modal(`${this.name} · View ${this.viewId}`)
    const st = this.sizer.state
    if (st) {
      const roleText = this.sizer.isFixed()
        ? `Fixed ${st.committed_cols}×${st.committed_rows}`
        : this.sizer.isFitController()
          ? `Fit to this pane (${st.committed_cols}×${st.committed_rows})`
          : `Observer (${st.committed_cols}×${st.committed_rows}${st.policy?.controller ? ' · sized by ' + st.policy.controller : ' · retained size'})`
      const row = el('div', undefined, 'detail')
      row.append(el('span', 'Session resolution'), el('strong', roleText))
      body.append(row)
    }
    if (this.sizer.lastResult?.status === 'failed' && this.sizer.lastResult.diagnostic) {
      body.append(el('p', 'Last resize error: ' + this.sizer.lastResult.diagnostic))
    }
    body.append(el('h2', 'Font in this view'))
    const fontRow = el('div', undefined, 'choices')
    fontRow.append(
      button('−', () => this.setFont('px', this.fontPx - 2)),
      button('Reset 14px', () => this.setFont('px', 14)),
      button('+', () => this.setFont('px', this.fontPx + 2)),
      button('Fit font', () => this.setFont('fit')),
    )
    body.append(fontRow)
    if (this.workspace.operator) {
      body.append(el('h2', 'Terminal grid size'))
      const sizeChoices = el('div', undefined, 'choices')
      sizeChoices.append(
        button(
          'Fit this pane',
          () => {
            this.sizer.electFit()
            close()
          },
          this.sizer.isFitController() ? 'primary' : '',
        ),
      )
      for (const [c, r] of [
        [80, 24],
        [120, 36],
        [160, 50],
      ]) {
        sizeChoices.append(
          button(`${c}×${r}`, () => {
            this.sizer.electFixed(c, r)
            close()
          }),
        )
      }
      body.append(sizeChoices)
      const policyLabel = el('label', 'Resize terminal when maximizing this view')
      const policyBox = el('input')
      policyBox.type = 'checkbox'
      policyBox.checked = this.sizer.zoomPolicy === 'fit'
      policyBox.onchange = () => {
        this.sizer.setZoomPolicy(policyBox.checked ? 'fit' : 'keep')
        this.#saveViewPrefs()
      }
      policyLabel.prepend(policyBox)
      body.append(policyLabel)
    }
  }

  measureAndPropose() {
    if (this.fontMode === 'fit') return
    const doc = this.frame?.contentDocument
    const stage = doc && $('[data-stage]', doc)
    if (!stage || !this.cellRatio) return
    const hidden = this.node.inert || doc.hidden || stage.clientWidth <= 0 || stage.clientHeight <= 0
    const lineHeightPx = this.fontPx * 1.2
    const advancePx = lineHeightPx * this.cellRatio
    const grid = measureCssGrid(stage.clientWidth, stage.clientHeight, advancePx, lineHeightPx, hidden)
    if (grid) this.sizer.onViewportGrid(grid)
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
    this.detachBehavior?.()
    this.detachBehavior = null
    this.observer?.disconnect()
    this.stageResize?.disconnect()
    clearTimeout(this.deadline)
    this.frame = null
    this.cellRatio = 0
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
      const win = frame.contentWindow
      const root = $('[data-th-recording]', doc)
      const stage = root && $('[data-stage]', root)
      const status = root && $('[role=status]', root)
      if (!status) return this.disconnected('The terminal player could not load.')
      if (new URLSearchParams(location.search).get('behavior') === '1') {
        this.detachBehavior = attachBehavior(root, this.workspace.api.behavior(item.id))
      }
      win.__bmAttachSizeSink?.((msg) => this.sizer.onServerMessage(msg))
      // Once connected, any subsequent reconnect should preserve rather than re-claim Fit automatically.
      this.claimFit = false
      const live = $('[data-pinot-live]', root)
      const search = $('[data-search-ui]', root)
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
      const syncHistorySuspension = () => {
        const inHistory = Boolean((live && !live.hidden) || root.hasAttribute('data-search'))
        this.sizer.setSuspended(inHistory)
      }
      const onChange = () => {
        if (this.frame !== frame) return
        syncHistorySuspension()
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
      this.observer.observe(root, { attributes: true, attributeFilter: ['data-search'] })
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
      win.addEventListener('focus', () => this.workspace.activate(this))
      ;(doc.fonts?.ready || Promise.resolve()).then(() => {
        if (this.frame !== frame) return
        const canvas = $('canvas', root)
        const ctx = canvas?.getContext('2d')
        if (ctx && win.thFonts) {
          ctx.font = '100px ' + win.thFonts
          this.cellRatio = ctx.measureText('M').width / 120
        } else {
          this.cellRatio = 0.5
        }
        if (stage && win.ResizeObserver) {
          this.stageResize = new win.ResizeObserver(() => this.measureAndPropose())
          this.stageResize.observe(stage)
        }
        this.measureAndPropose()
      })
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
    const isRemoteCord = item.kind === 'remote-cord'
    const fontInit = this.fontMode === 'fit' ? 'fit' : this.fontPx
    const wsUrl = this.workspace.api.stream(item.id, { view: this.viewId, claimFit: this.claimFit })
    frame.srcdoc = source(
      wsUrl,
      this.workspace.operator,
      isRemoteCord && Boolean(item.resize_available),
      fontInit,
    )
    this.body.append(frame)
  }
}
