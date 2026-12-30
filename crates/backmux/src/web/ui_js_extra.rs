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

function personaStatusLabel(statusVal) {
  if (typeof statusVal === "string") return statusVal;
  if (statusVal && typeof statusVal === "object" && statusVal.consolidated_into) {
    return `consolidated → ${statusVal.consolidated_into}`;
  }
  return "eligible";
}

function fmtPersonaBadge(statusVal) {
  const s = personaStatusLabel(statusVal);
  if (s === "active") return `<span class="status-pill pill-live">● active</span>`;
  if (s === "eligible") return `<span class="status-pill pill-info">◈ eligible</span>`;
  if (s.startsWith("consolidated")) return `<span class="status-pill pill-warn">⇄ ${esc(s)}</span>`;
  return `<span class="status-pill">○ ${esc(s)}</span>`;
}

function openAddProjectModal() {
  if (!canWrite()) {
    toast("Operator access is required to register a project.", true);
    return;
  }
  const root = document.getElementById("modal-root");
  state.modalOpen = true;
  root.classList.remove("hidden");
  root.innerHTML = `<div class="modal">
    <div class="row-actions" style="justify-content:space-between">
      <h2>Register Local Project</h2>
      <button id="ap-close" type="button" class="btn btn-sm btn-ghost">×</button>
    </div>
    <p class="muted" style="margin:0;font-size:13px">Tickets remain strictly isolated per project journal (<code>&lt;store&gt;/tasks/&lt;scope&gt;.sqlite</code>). Each browser tab can view a different registered project simultaneously.</p>
    <div class="field">
      <label for="ap-path">Local directory path</label>
      <input id="ap-path" class="mono" placeholder="/Users/you/another-repo or ~/another-repo">
    </div>
    <div id="ap-err" class="inline-err hidden"></div>
    <div class="row-actions">
      <button id="ap-submit" type="button" class="btn btn-primary">Register &amp; switch</button>
      <button id="ap-cancel" type="button" class="btn btn-ghost">Cancel</button>
    </div>
  </div>`;
  const close = () => {
    state.modalOpen = false;
    root.classList.add("hidden");
    root.innerHTML = "";
  };
  document.getElementById("ap-close").onclick = close;
  document.getElementById("ap-cancel").onclick = close;
  const input = document.getElementById("ap-path");
  input.focus();
  const submit = async () => {
    const path = (input.value || "").trim();
    const errEl = document.getElementById("ap-err");
    if (!path) {
      errEl.textContent = "Enter an existing project directory path.";
      errEl.classList.remove("hidden");
      return;
    }
    try {
      const res = await apiAction("project.add", { path });
      const proj = res.data && res.data.project;
      close();
      if (proj && proj.project_id) {
        await BM.switchProject(proj.project_id);
        toast(`Switched to project ${proj.name}.`);
      } else {
        await refreshData(true);
      }
    } catch (e) {
      errEl.textContent = e.message || "Failed to register project.";
      errEl.classList.remove("hidden");
    }
  };
  document.getElementById("ap-submit").onclick = submit;
  input.onkeydown = (e) => {
    if (e.key === "Enter") { e.preventDefault(); submit(); }
    else if (e.key === "Escape") { e.preventDefault(); close(); }
  };
}

async function selectPersona(personaId) {
  if (!personaId) return;
  state.selectedPersonaId = personaId;
  document.getElementById("app").classList.add("mobile-detail");
  if (window.renderAll) window.renderAll();
  try {
    const res = await apiAction("persona.dossier", { target: personaId });
    state.dossierCache[personaId] = res.data || {};
    if (window.renderDetail) window.renderDetail();
  } catch (e) {
    toast(e.message, true);
  }
}

function personaRating(p) {
  return p.evaluated_tickets > 0 ? (p.total_coins / p.evaluated_tickets).toFixed(1) : "—";
}
function personaScore(p) {
  return p.last_review_score == null ? "—" : `${p.last_review_score}/5`;
}
function renderCoinsList(tb, body) {
  const rows = (state.leaderboard || []).filter((p) => {
    if (!state.coinsActiveOnly) return true;
    const st = personaStatusLabel(p.status);
    return st === "active" || st === "eligible";
  });
  tb.innerHTML = `
    <select id="coins-sort" aria-label="Rank personas by">
      <option value="coins" ${state.coinsSort !== "rating" ? "selected" : ""}>By Total Coins</option>
      <option value="rating" ${state.coinsSort === "rating" ? "selected" : ""}>By Rating</option>
    </select>
    <label class="muted" style="font-size:12px"><input id="coins-active" type="checkbox" ${state.coinsActiveOnly ? "checked" : ""}> Active/eligible</label>
    <input id="coins-search" placeholder="Search accomplishments…" value="${esc(state.coinsSearch || "")}" style="flex:1;min-width:110px">`;
  document.getElementById("coins-sort").onchange = async (e) => {
    state.coinsSort = e.target.value;
    await refreshData(true);
  };
  document.getElementById("coins-active").onchange = (e) => {
    state.coinsActiveOnly = e.target.checked;
    renderCoinsList(tb, body);
  };
  const searchIn = document.getElementById("coins-search");
  searchIn.onchange = async (e) => {
    const kw = (e.target.value || "").trim();
    state.coinsSearch = kw;
    if (!kw) {
      state.coinsSearchMatches = null;
      if (window.renderDetail) window.renderDetail();
      return;
    }
    try {
      const res = await apiAction("persona.dossier", { search: kw });
      state.coinsSearchMatches = (res.data && res.data.search_matches) || [];
      if (window.renderDetail) window.renderDetail();
    } catch (err) { toast(err.message, true); }
  };

  if (!state.selectedPersonaId && rows.length) {
    state.selectedPersonaId = rows[0].persona_id;
    if (!state.dossierCache[state.selectedPersonaId]) {
      setTimeout(() => selectPersona(state.selectedPersonaId), 0);
    }
  }
  body.innerHTML = rows.length ? rows.map((p, idx) => {
    const sel = p.persona_id === state.selectedPersonaId;
    return `<div class="row ${sel ? "selected" : ""}" data-persona="${esc(p.persona_id)}">
      <div class="row-top">
        <span class="row-id">#${idx + 1} ${esc(p.display_name || p.persona_id)}</span>
        <span class="coin-pill mono">Total Coins: ${esc(p.total_coins ?? 0)}</span>
      </div>
      <div class="row-meta">
        <span>Score: ${esc(personaScore(p))}</span><span>Rating: ${esc(personaRating(p))}</span>
        <span>${esc(p.evaluated_tickets ?? 0)} tickets</span>
        <span>${esc(p.reincarnations ?? 0)} reinc</span>
        ${fmtPersonaBadge(p.status)}
      </div>
    </div>`;
  }).join("") : `<div class="row muted">No agent personas recorded yet in this Backmux store.</div>`;

  body.querySelectorAll("[data-persona]").forEach((el) => {
    el.onclick = () => {
      state.coinsSearchMatches = null;
      selectPersona(el.getAttribute("data-persona"));
    };
  });
}

function renderCoinsDetail(root) {
  if (state.coinsSearch && Array.isArray(state.coinsSearchMatches)) {
    const hits = state.coinsSearchMatches;
    root.innerHTML = `<h2>Accomplishment Search · "${esc(state.coinsSearch)}"</h2>
      ${hits.length ? hits.map((h) => `<div class="prose-block">
        <div class="row-top">
          <button type="button" class="btn btn-sm btn-ghost mono" data-jump-persona="${esc(h.persona_id)}">${esc(h.display_name || h.persona_id)}</button>
          <span class="muted mono">${esc(h.project_label || "")}${h.issue_id ? ` · BM-${esc(h.issue_id)}` : ""} · ${esc(h.award_kind || "")}</span>
        </div>
        <div style="margin-top:4px">${esc(h.summary || "")}</div>
      </div>`).join("") : `<div class="muted">No matching accomplishments found.</div>`}`;
    root.querySelectorAll("[data-jump-persona]").forEach((b) => {
      b.onclick = () => {
        state.coinsSearch = "";
        state.coinsSearchMatches = null;
        selectPersona(b.getAttribute("data-jump-persona"));
      };
    });
    return;
  }

  const pid = state.selectedPersonaId;
  const fallback = (state.leaderboard || []).find((p) => p.persona_id === pid);
  const dos = (pid && state.dossierCache[pid]) || (fallback ? { persona: fallback, accomplishments: [], project_notes: [] } : null);
  if (!dos || !dos.persona) {
    root.innerHTML = `<div class="muted">Select an agent persona to inspect Score, Tickets, Rating, Total Coins, accomplishments, and project notes.</div>`;
    return;
  }
  const p = dos.persona;
  const accs = dos.accomplishments || [];
  const notes = dos.project_notes || [];
  root.innerHTML = `<div class="detail-header">
      <div class="row-actions" style="justify-content:space-between">
        <div class="row-actions">
          <span class="row-id">${esc(p.persona_id)}</span>
          ${fmtPersonaBadge(p.status)}
        </div>
        <span class="coin-pill mono">Total Coins: ${esc(p.total_coins ?? 0)}</span>
      </div>
      <h2 class="detail-title">${esc(p.display_name || p.persona_id)}</h2>
    </div>
    <dl class="kv-grid">
      <dt>Score</dt><dd class="mono">${esc(personaScore(p))}</dd>
      <dt>Tickets</dt><dd class="mono">${esc(p.evaluated_tickets ?? 0)}</dd>
      <dt>Rating</dt><dd class="mono">${esc(personaRating(p))}</dd>
      <dt>Total Coins</dt><dd class="mono">${esc(p.total_coins ?? 0)}</dd>
      <dt>Completed tickets</dt><dd class="mono">${esc(p.completed_tickets ?? 0)}</dd>
      <dt>Verified returns</dt><dd class="mono">${esc(p.reincarnations ?? 0)}</dd>
      <dt>Role</dt><dd>${esc(p.role_tier || "worker")}</dd>
      <dt>Review integrity</dt><dd class="mono">${esc(p.reviews_completed ?? 0)} reviewed · ${esc(p.defects_caught ?? 0)} caught · ${esc(p.escaped_defects ?? 0)} escaped</dd>
    </dl>
    <h3>Verified Supervisor Accomplishments (${accs.length})</h3>
    ${accs.length ? accs.map((a) => `<div class="prose-block">
      <div class="row-top">
        <span class="mono">${esc(a.project_label || "Project")}${a.issue_id ? ` · BM-${esc(a.issue_id)}` : ""}</span>
        <span class="muted mono">${esc(a.award_kind || "")} · by ${esc(a.supervisor_id || "supervisor")} · ${esc(fmtTime(a.created_ms))}</span>
      </div>
      <div style="margin-top:4px">${esc(a.summary || "")}</div>
    </div>`).join("") : `<div class="muted">No verified accomplishments recorded yet.</div>`}
    <h3>Notes to Future Self (${esc(state.project || "current project")})</h3>
    ${notes.length ? notes.map((n) => `<div class="prose-block"><div class="muted mono" style="margin-bottom:4px">${esc(fmtTime(n.created_ms))}</div>${esc(n.body || "")}</div>`).join("") : `<div class="muted">No self-notes recorded for project '${esc(state.project || "current")}'.</div>`}`;
}

function appendOpsEconomyCard(root) {
  if (!root || document.getElementById("ops-economy-card")) return;
  const rows = (state.leaderboard || []).slice(0, 6);
  const box = document.createElement("div");
  box.id = "ops-economy-card";
  box.innerHTML = `<div style="display:flex;align-items:center;justify-content:space-between;margin-top:10px">
      <h3 style="margin:0">Agent Honor &amp; Accomplishments</h3>
      <button id="btn-jump-coins" type="button" class="btn btn-sm">Open Agents &amp; Coins</button>
    </div>
    ${rows.length ? `<div class="prose-block" style="margin-top:8px">${rows.map((p, i) => `<div class="row-top" style="padding:3px 0">
      <span class="mono">#${i + 1} ${esc(p.display_name || p.persona_id)}</span>
      <span class="mono muted">Score: ${esc(personaScore(p))} · Tickets: ${esc(p.evaluated_tickets ?? 0)} · Rating: ${esc(personaRating(p))} · Total Coins: ${esc(p.total_coins ?? 0)} · ${esc(personaStatusLabel(p.status))}</span>
    </div>`).join("")}</div>` : `<div class="muted" style="margin-top:6px">No agent personas recorded yet.</div>`}`;
  root.appendChild(box);
  const btn = document.getElementById("btn-jump-coins");
  if (btn) btn.onclick = () => {
    const nav = document.querySelector('.nav-item[data-view="coins"]');
    if (nav) nav.click();
  };
}

let wiredMultiProject = false;
function wireMultiProjectAndCoins() {
  if (wiredMultiProject) return;
  wiredMultiProject = true;

  const switcher = document.getElementById("project-switcher");
  if (switcher) {
    switcher.onchange = (e) => BM.switchProject(e.target.value);
  }
  const addBtn = document.getElementById("btn-add-project");
  if (addBtn) {
    addBtn.onclick = openAddProjectModal;
  }

  const origList = window.renderList;
  const origDetail = window.renderDetail;
  if (typeof origList === "function" && typeof origDetail === "function") {
    window.renderList = () => {
      if (state.view === "coins") {
        renderCoinsList(document.getElementById("list-toolbar"), document.getElementById("list-body"));
      } else {
        origList();
      }
    };
    window.renderDetail = () => {
      const root = document.getElementById("detail-body");
      if (state.view === "coins") {
        renderCoinsDetail(root);
      } else {
        origDetail();
        if (state.view === "ops") appendOpsEconomyCard(root);
      }
    };
    window.renderAll = () => {
      window.renderList();
      window.renderDetail();
    };
  }

  document.querySelectorAll(".nav-item").forEach((b) => {
    const prev = b.onclick;
    b.onclick = (ev) => {
      if (b.getAttribute("data-view") === "coins") {
        document.querySelectorAll(".nav-item").forEach((x) => x.classList.remove("active"));
        b.classList.add("active");
        state.view = "coins";
        document.getElementById("app").classList.remove("mobile-detail");
        window.renderAll();
        return;
      }
      if (typeof prev === "function") prev(ev);
      if (state.view === "ops") appendOpsEconomyCard(document.getElementById("detail-body"));
    };
  });
}

window.BM_EXTRA = {
  loadSavedViews, saveViews, renderPinnedGrid,
  renderConversationTab, bindConversationTab, renderReplayTab, renderSearchResults,
  openAddProjectModal, selectPersona, wireMultiProjectAndCoins,
};
})();
"##;
