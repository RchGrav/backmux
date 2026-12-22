//! Extended client helpers for Conversation, Changes, Replay/Search, Live pinning, and Saved views.
pub(super) const JS_EXTRA: &str = r##"(() => {
"use strict";
const BM = window.BM;
const { state, esc, fmtTime, fmtElapsed, fmtStateBadge, renderDiff, toast, canWrite, apiAction, refreshData, selectIssue } = BM;

function loadSavedViews() {
  try { return JSON.parse(localStorage.getItem(BM.VIEW_KEY) || "[]"); } catch (_) { return []; }
}
function saveViews(list) {
  try { localStorage.setItem(BM.VIEW_KEY, JSON.stringify(list)); } catch (_) {}
}

function renderPinnedGrid() {
  const runs = (state.status && state.status.running) || [];
  const pinned = runs.filter((r) => state.pinnedRuns.includes(Number(r.issue_id)));
  if (!pinned.length) return "";
  return `<div class="pin-grid">${pinned.map((r) => `
    <div class="pin-card">
      <div class="row-top">
        <span class="row-id">${esc(r.issue_identifier || `BM-${r.issue_id}`)}</span>
        <button type="button" class="btn btn-sm btn-ghost" data-unpin="${esc(r.issue_id)}">Unpin</button>
      </div>
      <div class="row-title">${esc(r.title || "Running attempt")}</div>
      <div class="row-meta"><span class="mono">${esc(r.worker_host || "local")}</span><span>attempt #${esc(r.attempt || 1)}</span><span>${esc(fmtElapsed(r.elapsed_ms))}</span></div>
    </div>`).join("")}</div>`;
}

function renderConversationTab(runs) {
  const last = runs && runs.length ? runs[runs.length - 1] : null;
  const target = (last && (last.session_id || last.broker)) || ":user";
  const host = (last && last.worker_host) || "local";
  return `<h3>Conversation &amp; Native Messaging</h3>
    ${BM.readonlyHint()}
    <dl class="kv-grid">
      <dt>Target</dt><dd class="mono">${esc(target)}</dd>
      <dt>Host</dt><dd class="mono">${esc(host)}</dd>
      <dt>Session</dt><dd class="mono">${esc((last && last.session_id) || "none")}</dd>
    </dl>
    <div class="field">
      <label for="conv-target">Recipient (native backmux msg target)</label>
      <input id="conv-target" class="mono" value="${esc(target)}" placeholder="name, id, or :user">
    </div>
    <div class="field">
      <label for="conv-msg">Message</label>
      <textarea id="conv-msg" rows="2" placeholder="Write a message to deliver via backmux msg"></textarea>
    </div>
    <div class="row-actions">
      <button id="btn-conv-send" type="button" class="btn btn-primary" ${!canWrite() ? "disabled" : ""}>Send message</button>
    </div>`;
}

async function bindConversationTab() {
  const sendBtn = document.getElementById("btn-conv-send");
  if (sendBtn) sendBtn.onclick = async () => {
    const target = (document.getElementById("conv-target").value || "").trim();
    const text = (document.getElementById("conv-msg").value || "").trim();
    if (!target) return toast("Enter a recipient first.", true);
    if (!text) return toast("Enter a message first.", true);
    try {
      await apiAction("message.send", { target, text });
      document.getElementById("conv-msg").value = "";
      toast(`Message sent to ${target}.`);
    } catch (e) { toast(e.message, true); }
  };
}

function renderReplayTab(runs) {
  const lastRun = runs && runs.length ? runs[runs.length - 1] : null;
  const execParts = (lastRun && lastRun.execution ? String(lastRun.execution).split(":") : []);
  const target = state.recordingView.target || execParts[0] || "";
  const runNum = state.recordingView.run || execParts[1] || "";
  const atMs = Number(state.recordingView.atMs || 0);
  const banner = state.recordingView.viewingHistory
    ? `<div class="inline-warn">Viewing history — live stream paused while inspecting reconstructed frame.</div>` : "";
  const atQuery = atMs > 0 ? `?at_ms=${encodeURIComponent(String(atMs))}` : "";
  const player = canWrite() && target && runNum
    ? `<iframe class="player-frame" title="Recording player" src="/api/recording/${encodeURIComponent(target)}/${encodeURIComponent(runNum)}/player${atQuery}"></iframe>`
    : `<div class="muted" style="font-size:12px">Full raw HTML player requires an operator session and a recorded target/run. Viewers can reconstruct masked frames below.</div>`;
  const frameBox = state.recordingView.lines && state.recordingView.lines.length
    ? `<div class="inline-warn">${esc(state.recordingView.header || "Matched recording frame")}</div><pre class="code-block">${esc(state.recordingView.lines.join("\n"))}</pre>`
    : (state.recordingView.header ? `<div class="inline-warn">${esc(state.recordingView.header)}</div>` : "");
  return `${banner}
    <div class="row-actions">
      <input id="rec-target" class="mono" placeholder="target id" value="${esc(target)}" style="width:130px">
      <input id="rec-query" placeholder="Search recording…">
      <input id="rec-region" class="mono" placeholder="row,col (opt)" style="width:105px">
      <button id="btn-rec-search" type="button" class="btn btn-sm btn-primary">Find</button>
      <button id="btn-rec-hide" type="button" class="btn btn-sm">Hide similar</button>
      <button id="btn-rec-undo" type="button" class="btn btn-sm">Undo</button>
      <button id="btn-rec-live" type="button" class="btn btn-sm">Jump to live</button>
    </div>
    <div id="rec-screen">${frameBox}</div>
    <div id="rec-results" class="prose-block muted">Search a target recording to inspect exact retained occurrences. Raw logs remain distinct from playable recordings.</div>
    ${player}`;
}

function renderSearchResults(data, out) {
  const hits = (data && (data.matches || data.results || data.items)) || [];
  if (!hits.length) {
    out.innerHTML = `<div class="muted">No matches returned.</div><pre class="code-block">${esc(JSON.stringify(data, null, 2))}</pre>`;
    return;
  }
  out.innerHTML = hits.map((h) => `
    <div class="row" data-occ="${esc(h.occurrence || "")}">
      <div class="row-top"><span class="mono">${esc(h.line ?? h.row ?? "")}</span><span class="muted mono">${esc(h.time || fmtTime(h.at_ms))}</span></div>
      <div class="mono">${esc(h.text || h.snippet || JSON.stringify(h))}</div>
    </div>`).join("");
  out.querySelectorAll("[data-occ]").forEach((el) => {
    const occ = el.getAttribute("data-occ");
    if (!occ) return;
    el.onclick = async () => {
      try {
        const rec = await apiAction("recording.reconstruct", { occurrence: occ, cols: 100, rows: 28 });
        state.recordingView.viewingHistory = true;
        const scr = document.getElementById("rec-screen");
        const lines = (rec.data && rec.data.lines) || [];
        if (scr) scr.innerHTML = `<div class="inline-warn">Viewing history (exact occurrence reconstructed)</div><pre class="code-block">${esc(lines.join("\n"))}</pre>`;
      } catch (e) { toast(e.message, true); }
    };
  });
}

window.BM_EXTRA = {
  loadSavedViews, saveViews, renderPinnedGrid,
  renderConversationTab, bindConversationTab, renderReplayTab, renderSearchResults,
};
})();
"##;
