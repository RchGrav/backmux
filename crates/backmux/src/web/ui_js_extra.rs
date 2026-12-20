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

async function populateAgentChanges(runs) {
  const box = document.getElementById("agent-changes-box");
  if (!box) return;
  const prevScroll = box.scrollTop;
  try {
    const ls = await apiAction("agent.list", {});
    const brokers = (ls.data && ls.data.brokers) || [];
    const lastRun = runs && runs.length ? runs[runs.length - 1] : null;
    const broker = (lastRun && lastRun.broker) || brokers[0];
    if (!broker) {
      box.innerHTML = `<div class="muted">No ACP broker sessions available for reported patch data.</div>`;
      return;
    }
    const ch = await apiAction("agent.changes", { broker, diff: true });
    const files = (ch.data && (ch.data.changes || ch.data.files)) || [];
    if (!files.length) {
      box.innerHTML = `<div class="muted">No file edits reported by broker <span class="mono">${esc(broker)}</span>. An empty list does not prove the working tree is unchanged.</div>`;
      return;
    }
    box.innerHTML = files.map((f) => {
      const patch = f.diff || f.patch;
      return `<div class="prose-block" style="margin-bottom:8px">
        <div class="mono"><b>${esc(f.path || f.file || "unknown")}</b> · ${esc(f.kind || f.op || "edit")}</div>
        ${patch ? renderDiff(patch) : `<div class="muted">Patch hunks unavailable for this entry.</div>`}
      </div>`;
    }).join("");
    box.scrollTop = prevScroll;
  } catch (e) {
    box.innerHTML = `<div class="inline-err">${esc(e.message)}</div>`;
  }
}

function renderConversationTab(runs) {
  const last = runs && runs.length ? runs[runs.length - 1] : null;
  const broker = (last && last.broker) || "";
  const host = (last && last.worker_host) || "local";
  return `<h3>Conversation &amp; Agent Controls</h3>
    ${BM.readonlyHint()}
    <dl class="kv-grid">
      <dt>Broker / Target</dt><dd class="mono">${esc(broker || "none attached")}</dd>
      <dt>Host</dt><dd class="mono">${esc(host)}</dd>
      <dt>Session</dt><dd class="mono">${esc((last && last.session_id) || "unknown")}</dd>
      <dt>Controller</dt><dd id="conv-status" class="mono">Checking without taking control…</dd>
    </dl>
    <div class="field">
      <label for="conv-msg">Message or steering update (does not hijack controller)</label>
      <textarea id="conv-msg" rows="2" placeholder="Write a message or steering note"></textarea>
    </div>
    <div class="row-actions">
      <button id="btn-conv-send" type="button" class="btn btn-primary" ${!canWrite() ? "disabled" : ""}>Send message</button>
      <button id="btn-conv-steer" type="button" class="btn" ${!canWrite() || !broker ? "disabled" : ""}>Steer turn</button>
      <button id="btn-conv-cancel" type="button" class="btn btn-danger" ${!canWrite() || !broker ? "disabled" : ""}>Cancel turn</button>
    </div>`;
}

async function bindConversationTab(runs) {
  const last = runs && runs.length ? runs[runs.length - 1] : null;
  const statusEl = document.getElementById("conv-status");
  let broker = (last && last.broker) || "";
  if (!broker) {
    try {
      const ls = await apiAction("agent.list", {});
      broker = ((ls.data && ls.data.brokers) || [])[0] || "";
    } catch (_) {}
  }
  if (statusEl) {
    if (!broker) statusEl.textContent = "No active ACP broker";
    else {
      try {
        const st = await apiAction("agent.status", { broker });
        statusEl.textContent = `${st.data.controller || "observer"} · session ${st.data.session || "active"}`;
      } catch (e) { statusEl.textContent = `Unavailable (${e.message})`; }
    }
  }
  const sendBtn = document.getElementById("btn-conv-send");
  if (sendBtn) sendBtn.onclick = async () => {
    const text = (document.getElementById("conv-msg").value || "").trim();
    if (!text) return toast("Enter a message first.", true);
    try {
      await apiAction("message.send", { target: broker || ":user", text });
      document.getElementById("conv-msg").value = "";
      toast("Message queued.");
    } catch (e) { toast(e.message, true); }
  };
  const steerBtn = document.getElementById("btn-conv-steer");
  if (steerBtn && broker) steerBtn.onclick = async () => {
    const text = (document.getElementById("conv-msg").value || "").trim();
    if (!text) return toast("Enter steering text first.", true);
    try {
      await apiAction("agent.steer", { broker, text });
      document.getElementById("conv-msg").value = "";
      toast("Steering update delivered.");
    } catch (e) { toast(e.message, true); }
  };
  const cancelBtn = document.getElementById("btn-conv-cancel");
  if (cancelBtn && broker) cancelBtn.onclick = async () => {
    try {
      await apiAction("agent.cancel", { broker });
      toast("Cancellation requested for current turn.");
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
  loadSavedViews, saveViews, renderPinnedGrid, populateAgentChanges,
  renderConversationTab, bindConversationTab, renderReplayTab, renderSearchResults,
};
})();
"##;
