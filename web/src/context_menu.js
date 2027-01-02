import { unavailable } from './player'
import { $, el, button, modal, close, failure } from './ui'

let activeMenu = null
let activeAbort = null

export function closeContextMenu() {
  if (activeAbort) {
    activeAbort.abort()
    activeAbort = null
  }
  if (activeMenu) {
    activeMenu.remove()
    activeMenu = null
  }
}

function renameModal(workspace, item) {
  const current = item.name || item.id
  const body = modal('Rename terminal')
  const form = el('form', undefined, 'stack')
  const label = el('label', 'Terminal name')
  const input = el('input')
  input.value = current
  input.required = true
  input.maxLength = 64
  label.append(input)
  const actions = el('div', undefined, 'choices')
  const save = el('button', 'Rename', 'primary')
  save.type = 'submit'
  actions.append(
    save,
    button('Cancel', () => close()),
  )
  form.append(label, actions)
  form.onsubmit = async (ev) => {
    ev.preventDefault()
    const next = input.value.trim()
    if (!next || next === current) return close()
    save.disabled = true
    try {
      await workspace.api.action('process.rename', { target: item.id, name: next })
      close()
      for (const view of workspace.registry.viewsForSession(item.id)) {
        view.name = next
        view.node.setAttribute('aria-label', next)
        const btn = $('.pane-name', view.bar)
        if (btn) {
          for (const child of btn.childNodes) {
            if (child.nodeType === Node.TEXT_NODE) child.nodeValue = next
          }
        }
      }
      await workspace.refresh()
    } catch (error) {
      save.disabled = false
      failure(error)
    }
  }
  body.append(form)
  requestAnimationFrame(() => {
    input.focus()
    input.select()
  })
}

async function terminateProcess(workspace, item, action) {
  try {
    await workspace.api.action(action, { target: item.id })
    for (const view of [...workspace.registry.viewsForSession(item.id)]) {
      workspace.remove(view)
    }
    await workspace.refresh()
  } catch (error) {
    failure(error, () => workspace.refresh())
  }
}

function confirmKillModal(workspace, item) {
  const label = item.name || item.id
  const body = modal('Force kill ' + label + '?')
  body.append(
    el('p', 'Immediately terminates the running process with SIGKILL. Unsaved work inside it will be lost.'),
  )
  const actions = el('div', undefined, 'choices')
  const confirmBtn = button(
    'Force kill',
    async () => {
      confirmBtn.disabled = true
      close()
      await terminateProcess(workspace, item, 'process.kill')
    },
    'danger',
  )
  actions.append(
    confirmBtn,
    button('Cancel', () => close()),
  )
  body.append(actions)
}

export function openSessionContextMenu(ev, workspace, item, pane = null) {
  ev.preventDefault()
  ev.stopPropagation()
  closeContextMenu()

  const menu = el('div', undefined, 'ctx-menu')
  menu.setAttribute('role', 'menu')
  const label = item?.name || pane?.name || item?.id || pane?.id || 'Terminal'
  const head = el('div', label, 'ctx-head')
  menu.append(head)

  const addItem = (text, fn, cls = '', disabled = false) => {
    const btn = button(
      text,
      () => {
        closeContextMenu()
        fn()
      },
      'ctx-item' + (cls ? ' ' + cls : ''),
    )
    btn.setAttribute('role', 'menuitem')
    btn.disabled = disabled
    menu.append(btn)
  }

  const target = item || { id: pane.id, name: pane.name, live: true }
  const openViews = workspace.registry.viewsForSession(target.id)
  const blocked = Boolean(unavailable(target))

  if (pane) {
    addItem('Switch terminal…', () => workspace.choose(pane))
    addItem(
      'Open duplicate split view',
      () => workspace.open(target, null, true, { newView: true }),
      '',
      blocked,
    )
    addItem('Terminal size & font…', () => pane.openSizeModal())
    addItem('Close pane (leave running)', () => workspace.remove(pane))
  } else {
    if (openViews.length === 1) {
      addItem('Focus open pane', () => {
        const view = openViews[0]
        workspace.activate(view)
        if (!view.frame) workspace.reconnect(view)
        else view.focus()
        view.reveal()
      })
    } else {
      addItem('Open terminal', () => workspace.open(target), '', blocked)
    }
    if (workspace.panes.length > 0 && (openViews.length === 0 || workspace.panes.length > 1)) {
      addItem('Open in split pane', () => workspace.open(target, null, true, { newView: true }), '', blocked)
    }
    if (openViews.length > 0) {
      addItem(
        openViews.length === 1
          ? 'Close pane (leave running)'
          : `Close ${openViews.length} panes (leave running)`,
        () => {
          for (const view of [...openViews]) workspace.remove(view)
        },
      )
    }
  }

  if (workspace.operator) {
    const canManageLocal = target.kind !== 'remote-cord' && target.kind !== 'linked-remote' && !target.missing
    menu.append(el('hr', undefined, 'ctx-sep'))
    addItem('Rename…', () => renameModal(workspace, target), '', !canManageLocal)
    addItem(
      'End process',
      () => terminateProcess(workspace, target, 'process.end'),
      'danger',
      !canManageLocal,
    )
    addItem('Force kill…', () => confirmKillModal(workspace, target), 'danger', !canManageLocal)
  }

  document.body.append(menu)
  const rect = menu.getBoundingClientRect()
  const x = Math.max(8, Math.min(ev.clientX, window.innerWidth - rect.width - 8))
  const y = Math.max(8, Math.min(ev.clientY, window.innerHeight - rect.height - 8))
  menu.style.left = x + 'px'
  menu.style.top = y + 'px'

  const abort = new AbortController()
  activeMenu = menu
  activeAbort = abort
  const opts = { signal: abort.signal, capture: true }
  document.addEventListener(
    'pointerdown',
    (e) => {
      if (!menu.contains(e.target)) closeContextMenu()
    },
    opts,
  )
  document.addEventListener(
    'keydown',
    (e) => {
      if (e.key === 'Escape') closeContextMenu()
    },
    opts,
  )
  window.addEventListener('blur', closeContextMenu, { signal: abort.signal })
  window.addEventListener('resize', closeContextMenu, { signal: abort.signal })
}
