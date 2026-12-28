export const $ = (selector, root = document) => root.querySelector(selector)
export const all = (selector, root = document) => [...root.querySelectorAll(selector)]
export function el(tag, text, className = '') {
  const node = document.createElement(tag)
  node.className = className
  if (text !== undefined) node.textContent = text
  return node
}
export function button(text, onClick, cls = '') {
  const node = el('button', text, cls)
  node.type = 'button'
  node.onclick = onClick
  return node
}
const icons = {
  find: 'M17 10a7 7 0 1 1-14 0 7 7 0 1 1 14 0M15 15l6 6',
  rail: 'M3 4h18v16H3zM9 4v16',
  network: 'M8 3h8v6H8zM12 9v4M5 16v-3h14v3M2 16h6v5H2zM16 16h6v5h-6z',
  records: 'M3 4h18v16H3zM7 9h2m3 0h5M7 15h2m3 0h5',
  settings: 'M3 7h4m4 0h10M3 17h10m4 0h4M7 4h4v6H7zM13 14h4v6h-4z',
  help: 'M22 12a10 10 0 1 1-20 0 10 10 0 1 1 20 0M9 9a3 3 0 1 1 4 3l-1 1v1m0 3h.01',
  close: 'M6 6l12 12M18 6 6 18',
  add: 'M4 12h16M12 4v16',
  down: 'M6 9l6 6 6-6',
  refresh: 'M20 11a8 8 0 1 0-2 7M20 5v6h-6',
  server: 'M3 4h18v6H3zM3 14h18v6H3zM7 7h1M7 17h1',
  todo: 'M4 5h16v16H4zM9 3h6v4H9zM8 13l3 3 5-5',
  chat: 'M3 4h18v13H9l-6 4zM7 9h10M7 13h6',
  clock: 'M22 12a10 10 0 1 1-20 0 10 10 0 1 1 20 0M12 6v6l4 2',
  split: 'M3 4h18v16H3zM12 4v16',
  rows: 'M3 4h18v16H3zM3 12h18',
  zoom: 'M4 10V4h6m4 0h6v6m0 4v6h-6m-4 0H4v-6',
  download: 'M12 3v12m-5-5 5 5 5-5M4 16v4h16v-4',
  term: 'M5 6l6 6-6 6M13 18h6',
}
export function icon(key) {
  const ns = 'http://www.w3.org/2000/svg'
  const svg = document.createElementNS(ns, 'svg')
  svg.setAttribute('viewBox', '0 0 24 24')
  svg.setAttribute('aria-hidden', 'true')
  const path = document.createElementNS(ns, 'path')
  path.setAttribute('d', icons[key])
  svg.append(path)
  return svg
}
export function modal(title) {
  const dialog = $('dialog')
  $('#modal-title').textContent = title
  const body = el('div')
  $('#content').replaceChildren(body)
  if (!dialog.open) dialog.showModal()
  return body
}
export function close() {
  $('dialog').close()
}
export function failure(error, retry) {
  if (error.status === 401) return location.reload()
  const bar = $('#error')
  if (!bar) return
  bar.hidden = false
  $('span', bar).textContent = error.message
  $('#retry').hidden = !retry
  $('#retry').onclick = () => {
    bar.hidden = true
    retry()
  }
}
