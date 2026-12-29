//! Embedded stylesheet for Backmux Todo (graphite theme, hairline separators, reduced motion).
pub(super) const APP_CSS: &str = r##"@font-face {
  font-family: "BackmuxMono";
  src: url("/assets/mono.ttf?v=2") format("truetype");
  font-weight: 400;
  font-style: normal;
  font-display: swap;
}
:root {
  --bg: #121417;
  --surface: #191c21;
  --surface-2: #20242b;
  --border: #2b303a;
  --text: #e6ebf2;
  --muted: #9aa5b4;
  --cyan: #39bfd6;
  --cyan-bg: rgba(57, 191, 214, 0.14);
  --amber: #e8a735;
  --amber-bg: rgba(232, 167, 53, 0.14);
  --red: #e05d5d;
  --red-bg: rgba(224, 93, 93, 0.14);
  --green: #4bbf73;
  --green-bg: rgba(75, 191, 115, 0.14);
  --sans: ui-sans-serif, system-ui, -apple-system, "Segoe UI", Roboto, sans-serif;
  --mono: "BackmuxMono", ui-monospace, SFMono-Regular, Menlo, Monaco, Consolas, monospace;
}
* { box-sizing: border-box; }
html, body { height: 100%; margin: 0; background: var(--bg); color: var(--text); font: 14px/1.45 var(--sans); }
.hidden { display: none !important; }
.mono { font-family: var(--mono); font-size: 12.5px; }
.muted { color: var(--muted); }
.auth-gate { min-height: 100%; display: grid; place-items: center; padding: 20px; }
.auth-card { width: min(420px, 100%); background: var(--surface); border: 1px solid var(--border); padding: 24px; display: flex; flex-direction: column; gap: 12px; }
.auth-card h1 { margin: 0; font-size: 18px; }
.auth-card input, input, textarea, select {
  background: var(--bg); color: var(--text); border: 1px solid var(--border); padding: 7px 9px; font: inherit; outline: none;
}
input:focus, textarea:focus, select:focus, button:focus-visible { outline: 2px solid var(--cyan); outline-offset: -1px; }
.app-shell { display: flex; flex-direction: column; height: 100vh; overflow: hidden; }
.topbar {
  height: 44px; min-height: 44px; display: flex; align-items: center; justify-content: space-between;
  gap: 12px; padding: 0 12px; background: var(--surface); border-bottom: 1px solid var(--border);
}
.topbar-left, .topbar-right { display: flex; align-items: center; gap: 8px; min-width: 0; }
.brand { font-weight: 650; white-space: nowrap; }
.project-select {
  color: var(--cyan); background: var(--bg); border: 1px solid var(--border);
  padding: 3px 8px; max-width: 240px; font-size: 12.5px; cursor: pointer;
}
.project-select:hover { border-color: var(--cyan); }
.project-badge { color: var(--cyan); white-space: nowrap; overflow: hidden; text-overflow: ellipsis; max-width: 180px; }
.coin-pill {
  font-size: 11.5px; padding: 1px 7px; color: var(--amber); background: var(--amber-bg);
  border: 1px solid rgba(232, 167, 53, 0.45); white-space: nowrap;
}
.top-search { width: 170px; padding: 4px 8px; font-size: 13px; }
.workspace { flex: 1; display: flex; min-height: 0; overflow: hidden; }
.nav-rail {
  width: 148px; min-width: 148px; background: var(--surface); border-right: 1px solid var(--border);
  display: flex; flex-direction: column; padding: 8px 6px; gap: 2px;
}
.nav-item {
  background: transparent; color: var(--muted); border: 0; text-align: left; padding: 7px 10px;
  cursor: pointer; display: flex; align-items: center; justify-content: space-between; font: inherit;
  border-left: 2px solid transparent;
}
.nav-item:hover { color: var(--text); background: var(--surface-2); }
.nav-item.active { color: var(--text); background: var(--cyan-bg); border-left-color: var(--cyan); font-weight: 600; }
.badge { font-family: var(--mono); font-size: 11px; padding: 0 5px; background: var(--amber-bg); color: var(--amber); border: 1px solid rgba(232,167,53,0.4); }
.list-pane { width: 320px; min-width: 220px; max-width: 60vw; display: flex; flex-direction: column; border-right: 1px solid var(--border); min-height: 0; }
.resizer { width: 4px; cursor: col-resize; background: transparent; flex-shrink: 0; }
.resizer:hover { background: var(--cyan-bg); }
.updates-bar {
  display: flex; align-items: center; justify-content: space-between; gap: 8px;
  padding: 6px 10px; background: var(--cyan-bg); border-bottom: 1px solid var(--cyan); font-size: 12.5px;
}
.list-toolbar { padding: 8px 10px; border-bottom: 1px solid var(--border); display: flex; flex-wrap: wrap; gap: 6px; align-items: center; background: var(--surface); }
.list-body { flex: 1; overflow-y: auto; }
.section-hdr {
  padding: 6px 10px; font-size: 11.5px; text-transform: uppercase; letter-spacing: 0.04em;
  color: var(--muted); background: var(--surface); border-bottom: 1px solid var(--border);
  display: flex; justify-content: space-between; align-items: center;
}
.row {
  padding: 9px 10px; border-bottom: 1px solid var(--border); cursor: pointer;
  border-left: 3px solid transparent; display: flex; flex-direction: column; gap: 2px;
}
.row:hover { background: var(--surface-2); }
.row.selected { background: var(--cyan-bg); border-left-color: var(--cyan); }
.row-top { display: flex; align-items: center; justify-content: space-between; gap: 8px; }
.row-id { font-family: var(--mono); color: var(--cyan); font-size: 12px; }
.row-title { font-weight: 500; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.row-meta { font-size: 12px; color: var(--muted); display: flex; gap: 8px; flex-wrap: wrap; }
.detail-pane { flex: 1; min-width: 0; display: flex; flex-direction: column; overflow: hidden; }
.detail-body { flex: 1; overflow-y: auto; padding: 16px 20px; display: flex; flex-direction: column; gap: 14px; }
.expanded-evidence .nav-rail, .expanded-evidence .list-pane, .expanded-evidence .resizer { display: none; }
.detail-header { display: flex; flex-direction: column; gap: 6px; border-bottom: 1px solid var(--border); padding-bottom: 12px; }
.detail-title { margin: 0; font-size: 20px; line-height: 1.25; }
.detail-meta { display: flex; flex-wrap: wrap; gap: 8px; align-items: center; font-size: 12.5px; }
.tabs { display: flex; gap: 2px; border-bottom: 1px solid var(--border); flex-wrap: wrap; }
.tab {
  background: transparent; border: 0; color: var(--muted); padding: 7px 12px; cursor: pointer;
  border-bottom: 2px solid transparent; font: inherit; font-size: 13px;
}
.tab.active { color: var(--text); border-bottom-color: var(--cyan); font-weight: 600; }
.status-pill {
  font-size: 12px; padding: 2px 7px; border: 1px solid var(--border); white-space: nowrap;
  font-family: var(--mono);
}
.pill-live { color: var(--green); background: var(--green-bg); border-color: rgba(75,191,115,0.4); }
.pill-warn { color: var(--amber); background: var(--amber-bg); border-color: rgba(232,167,53,0.4); }
.pill-err { color: var(--red); background: var(--red-bg); border-color: rgba(224,93,93,0.4); }
.pill-info { color: var(--cyan); background: var(--cyan-bg); border-color: rgba(57,191,214,0.4); }
.btn {
  background: var(--surface-2); color: var(--text); border: 1px solid var(--border);
  padding: 6px 11px; cursor: pointer; font: inherit; font-size: 13px; white-space: nowrap;
}
.btn:hover:not(:disabled) { border-color: var(--cyan); }
.btn:disabled { opacity: 0.45; cursor: not-allowed; }
.btn-sm { padding: 3px 8px; font-size: 12px; }
.btn-primary { background: var(--cyan-bg); border-color: var(--cyan); color: var(--text); font-weight: 600; }
.btn-approve { background: var(--green-bg); border-color: var(--green); color: var(--text); font-weight: 600; }
.btn-danger { background: var(--red-bg); border-color: var(--red); color: var(--text); }
.btn-ghost { background: transparent; }
.row-actions { display: flex; flex-wrap: wrap; gap: 8px; align-items: center; }
.action-bar {
  position: sticky; bottom: 0; background: var(--surface); border-top: 1px solid var(--border);
  padding: 10px 0 4px; display: flex; flex-direction: column; gap: 8px;
}
.prose-block { background: var(--surface); border: 1px solid var(--border); padding: 12px; white-space: pre-wrap; word-break: break-word; }
.code-block, .diff-block {
  font-family: var(--mono); font-size: 12px; line-height: 1.45; background: #0e1013;
  border: 1px solid var(--border); padding: 10px; overflow-x: auto; white-space: pre;
}
.diff-add { color: var(--green); }
.diff-del { color: var(--red); }
.diff-hunk { color: var(--cyan); }
.inline-err { color: var(--red); background: var(--red-bg); border: 1px solid rgba(224,93,93,0.4); padding: 7px 10px; font-size: 12.5px; }
.inline-warn { color: var(--amber); background: var(--amber-bg); border: 1px solid rgba(232,167,53,0.4); padding: 7px 10px; font-size: 12.5px; }
.inline-ok { color: var(--green); background: var(--green-bg); border: 1px solid rgba(75,191,115,0.4); padding: 7px 10px; font-size: 12.5px; }
.kv-grid { display: grid; grid-template-columns: max-content 1fr; gap: 4px 14px; font-size: 13px; }
.kv-grid dt { color: var(--muted); }
.kv-grid dd { margin: 0; word-break: break-word; }
.modal-backdrop { position: fixed; inset: 0; background: rgba(0,0,0,0.68); display: grid; place-items: center; padding: 16px; z-index: 50; }
.modal { width: min(640px, 100%); max-height: 90vh; overflow-y: auto; background: var(--surface); border: 1px solid var(--border); padding: 18px; display: flex; flex-direction: column; gap: 12px; }
.modal h2 { margin: 0; font-size: 16px; }
.field { display: flex; flex-direction: column; gap: 4px; }
.field label { font-size: 12px; color: var(--muted); }
.pin-grid { display: grid; grid-template-columns: repeat(auto-fit, minmax(320px, 1fr)); gap: 10px; }
.pin-card { border: 1px solid var(--border); background: var(--surface); padding: 10px; display: flex; flex-direction: column; gap: 6px; }
.toast-root { position: fixed; right: 16px; bottom: 16px; display: flex; flex-direction: column; gap: 6px; z-index: 60; }
.toast { background: var(--surface-2); border: 1px solid var(--border); padding: 8px 12px; font-size: 13px; }
.mobile-back-bar { display: none; padding: 6px 10px; border-bottom: 1px solid var(--border); background: var(--surface); }
.player-frame { width: 100%; height: 420px; border: 1px solid var(--border); background: #000; }
.evidence-split { display: grid; grid-template-columns: 1fr 1fr; gap: 10px; }
@media (max-width: 960px) {
  .evidence-split { grid-template-columns: 1fr; }
  .top-search { width: 120px; }
  .nav-rail { width: 112px; min-width: 112px; }
}
@media (max-width: 720px) {
  .topbar { height: auto; flex-wrap: wrap; padding: 8px; }
  .workspace { flex-direction: column; }
  .nav-rail { width: 100%; min-width: 0; flex-direction: row; overflow-x: auto; border-right: 0; border-bottom: 1px solid var(--border); padding: 4px; }
  .nav-item { border-left: 0; border-bottom: 2px solid transparent; padding: 6px 9px; white-space: nowrap; }
  .nav-item.active { border-bottom-color: var(--cyan); }
  .list-pane { width: 100%; max-width: none; border-right: 0; flex: 1; }
  .resizer { display: none; }
  .detail-pane { display: none; }
  .app-shell.mobile-detail .list-pane { display: none; }
  .app-shell.mobile-detail .detail-pane { display: flex; flex: 1; }
  .mobile-back-bar { display: block; }
}
@media (prefers-reduced-motion: reduce) {
  * { animation: none !important; transition: none !important; scroll-behavior: auto !important; }
}
"##;
