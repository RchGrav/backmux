//! Core client state, WebSocket event bus, safe DOM helpers, and auth lifecycle.
pub(super) const JS_CORE: &str = r##"(() => {
"use strict";

const TZ = Intl.DateTimeFormat().resolvedOptions().timeZone || "local";
const BASELINE_KEY = "backmux_todo_baseline_ms";
const VIEW_KEY = "backmux_todo_saved_views";
const SEEN_PROPOSALS_KEY = "backmux_seen_proposals_v1";

const state = {
  authenticated: false,
  role: null,
  authOrigin: null,
  csrfToken: "",
  project: "",
  integrationBranch: "dev",
  storeScope: "",
  view: document.querySelector('.nav-item[data-view="today"]') ? "today" : "live",
  selectedId: null,
  selectedTab: "overview",
  expanded: false,
  conn: "connecting",
  seq: 0,
  pendingUpdates: 0,
  ws: null,
  wsRetryMs: 1000,
  status: null,
  issues: [],
  issuesNext: null,
  runsCache: {},
  showCache: {},
  diffCache: {},
  pinnedRuns: [],
  drafts: {},
  partialRework: {},
  lastDecisionId: null,
  autoAdvance: true,
  searchHandle: null,
  searchState: null,
  recordingView: { target: null, run: null, atMs: 0, lines: [], viewingHistory: false },
  filters: { state: "open", priority: "", query: "", label: "", assignee: "", blockedOnly: false },
  baselineMs: Number(localStorage.getItem(BASELINE_KEY) || "0"),
  timeRangeMs: 0,
  busy: false,
  modalOpen: false,
};

function esc(v) {
  return String(v == null ? "" : v)
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;")
    .replace(/'/g, "&#39;");
}

function safeUrl(raw) {
  if (!raw) return null;
  try {
    const u = new URL(String(raw), window.location.href);
    if (["http:", "https:", "backmux:"].includes(u.protocol)) return u.href;
  } catch (_) {}
  return null;
}

function fmtTime(ms) {
  if (!ms) return "unknown";
  const d = new Date(Number(ms));
  if (isNaN(d.getTime())) return String(ms);
  return `${d.toLocaleString(undefined, { month: "short", day: "numeric", hour: "2-digit", minute: "2-digit", second: "2-digit" })} ${TZ}`;
}

function fmtElapsed(ms) {
  if (ms == null) return "—";
  const s = Math.max(0, Math.floor(ms / 1000));
  const h = Math.floor(s / 3600);
  const m = Math.floor((s % 3600) / 60);
  const r = s % 60;
  return h > 0 ? `${h}h ${m}m` : m > 0 ? `${m}m ${r}s` : `${r}s`;
}

function fmtStateBadge(s) {
  const v = String(s || "unknown");
  const lower = v.toLowerCase();
  if (["done", "closed", "verified", "valid"].includes(lower)) return `<span class="status-pill pill-live">✓ ${esc(v)}</span>`;
  if (["human review", "proposed", "needs-info", "rework", "merging"].includes(lower)) return `<span class="status-pill pill-warn">▲ ${esc(v)}</span>`;
  if (["failed", "rejected", "blocked", "disconnected"].includes(lower)) return `<span class="status-pill pill-err">✕ ${esc(v)}</span>`;
  if (["in progress", "running", "todo", "supervisor review"].includes(lower)) return `<span class="status-pill pill-info">● ${esc(v)}</span>`;
  return `<span class="status-pill">○ ${esc(v)}</span>`;
}

function renderDiff(raw) {
  if (!raw) return `<div class="muted">No diff lines reported.</div>`;
  const lines = String(raw).split("\n").map((line) => {
    if (line.startsWith("+++") || line.startsWith("---")) return `<span class="diff-hunk">${esc(line)}</span>`;
    if (line.startsWith("@@")) return `<span class="diff-hunk">${esc(line)}</span>`;
    if (line.startsWith("+")) return `<span class="diff-add">${esc(line)}</span>`;
    if (line.startsWith("-")) return `<span class="diff-del">${esc(line)}</span>`;
    return esc(line);
  });
  return `<pre class="diff-block">${lines.join("\n")}</pre>`;
}

function toast(msg, isErr, onClick) {
  const root = document.getElementById("toast-root");
  const el = document.createElement("div");
  el.className = `toast ${isErr ? "inline-err" : ""}`;
  el.textContent = msg;
  if (typeof onClick === "function") {
    el.style.cursor = "pointer";
    el.onclick = () => { el.remove(); onClick(); };
  }
  root.appendChild(el);
  setTimeout(() => el.remove(), 4200);
}

function canWrite() {
  return state.role === "operator";
}

function readonlyHint() {
  return canWrite() ? "" : `<div class="inline-warn">Read-only viewer session: sign in with an operator token or use the local Backmux terminal to make changes.</div>`;
}

function setConn(kind) {
  state.conn = kind;
  const el = document.getElementById("conn-badge");
  if (!el) return;
  if (kind === "live") { el.className = "status-pill pill-live"; el.textContent = "● Live"; }
  else if (kind === "reconnecting") { el.className = "status-pill pill-warn"; el.textContent = "▲ Reconnecting"; }
  else if (kind === "last") { el.className = "status-pill pill-warn"; el.textContent = "▲ Last known"; }
  else { el.className = "status-pill pill-err"; el.textContent = "○ Offline"; }
}

async function apiAction(action, args = {}, background = false) {
  const hdrs = { "Content-Type": "application/json" };
  if (state.csrfToken) hdrs["X-Backmux-Csrf"] = state.csrfToken;
  const res = await fetch("/api/action", {
    method: "POST",
    headers: hdrs,
    body: JSON.stringify({ action, arguments: args, background }),
  });
  const body = await res.json().catch(() => ({ status: "error", error: `HTTP ${res.status}` }));
  if (res.status === 401) {
    state.authenticated = false;
    showAuthGate("Session expired. Sign in again.");
    throw new Error("Sign in required.");
  }
  if (!res.ok || body.status === "error") {
    const errText = (body.error && typeof body.error === "object" ? body.error.message : body.error) || body.message || `Action ${action} failed`;
    throw new Error(errText);
  }
  return body;
}

async function refreshData(applyImmediately = true) {
  if (!state.authenticated) return;
  if (!applyImmediately && (document.activeElement && ["INPUT", "TEXTAREA", "SELECT"].includes(document.activeElement.tagName))) {
    state.pendingUpdates += 1;
    updateNewUpdatesBar();
    return;
  }
  try {
    const [st, ls] = await Promise.all([
      apiAction("todo.status", { limit: 50 }),
      apiAction("todo.list", {
        state: state.filters.state || "open",
        query: state.filters.query || undefined,
        priority: state.filters.priority || undefined,
        assignee: state.filters.assignee || undefined,
        limit: 50,
      }),
    ]);
    state.status = st.data || {};
    state.issues = (ls.data && ls.data.issues) || [];
    state.issuesNext = ls.data ? ls.data.next : null;
    if (!state.baselineMs) {
      const saved = Number(localStorage.getItem(BASELINE_KEY) || "0");
      state.baselineMs = saved || (Date.now() - 24 * 3600 * 1000);
    }
    state.pendingUpdates = 0;
    updateNewUpdatesBar();
    updateChrome();
    ensureDefaultSelection();
    renderAll();
  } catch (err) {
    setConn("last");
    toast(err.message || "Failed to refresh project data", true);
  }
}

function updateNewUpdatesBar() {
  const bar = document.getElementById("new-updates-bar");
  const txt = document.getElementById("new-updates-text");
  if (!bar || !txt) return;
  if (state.pendingUpdates > 0) {
    bar.classList.remove("hidden");
    txt.textContent = `${state.pendingUpdates} new update${state.pendingUpdates === 1 ? "" : "s"}`;
  } else {
    bar.classList.add("hidden");
  }
}

function updateChrome() {
  document.getElementById("project-badge").textContent = `${state.project} / ${state.integrationBranch}`;
  document.getElementById("role-badge").textContent = state.role === "operator" ? "Operator" : "Viewer (read-only)";
  const sup = (state.status && state.status.supervisor) || {};
  const supEl = document.getElementById("supervisor-badge");
  if (sup.workflow_error) {
    supEl.className = "status-pill pill-err";
    supEl.textContent = "✕ Workflow error";
  } else if (sup.active) {
    const running = (state.status.running || []).length;
    supEl.className = "status-pill pill-live";
    supEl.textContent = `● Supervisor running · ${running} active`;
  } else {
    supEl.className = "status-pill";
    supEl.textContent = "○ Supervisor inactive";
  }
  const revCount = reviewItems().length;
  const props = proposalItems();
  const liveCount = ((state.status && state.status.running) || []).length;
  const rBadge = document.getElementById("nav-review-count");
  const lBadge = document.getElementById("nav-live-count");
  const pBadge = document.getElementById("proposal-badge");
  rBadge.textContent = String(revCount);
  rBadge.classList.toggle("hidden", revCount === 0);
  lBadge.textContent = String(liveCount);
  lBadge.classList.toggle("hidden", liveCount === 0);
  if (pBadge) {
    pBadge.textContent = `Proposals: ${props.length}`;
    pBadge.classList.toggle("hidden", props.length === 0);
    pBadge.onclick = () => openProposalReview(props[0]);
  }
  notifyProposalsOnce(props);
}

function allKnownIssues() {
  const seen = new Set();
  const out = [];
  for (const src of [(state.status && state.status.issues) || [], state.issues || []]) {
    for (const i of src) {
      if (i && !seen.has(i.id)) { seen.add(i.id); out.push(i); }
    }
  }
  return out;
}

function proposalItems() {
  return allKnownIssues().filter((i) => i.state === "proposed");
}

function openProposalReview(item) {
  state.view = "review";
  document.querySelectorAll(".nav-item").forEach((x) => {
    x.classList.toggle("active", x.getAttribute("data-view") === "review");
  });
  if (item && item.id) selectIssue(item.id, "overview");
  else if (typeof window.renderAll === "function") window.renderAll();
}

function notifyProposalsOnce(props) {
  if (!props.length) return;
  const scope = state.storeScope || state.project || "default";
  let seen = {};
  try { seen = JSON.parse(sessionStorage.getItem(SEEN_PROPOSALS_KEY) || "{}"); } catch (_) {}
  const fresh = [];
  for (const p of props) {
    const key = `${scope}:${p.id}:${p.revision || 0}`;
    if (!seen[key]) {
      seen[key] = true;
      fresh.push(p);
    }
  }
  if (!fresh.length) return;
  try { sessionStorage.setItem(SEEN_PROPOSALS_KEY, JSON.stringify(seen)); } catch (_) {}
  const msg = fresh.length === 1
    ? `Proposal ready: BM-${fresh[0].id} (rev ${fresh[0].revision || 0}) — click to review`
    : `${fresh.length} proposals ready for review — click to open Review`;
  toast(msg, false, () => openProposalReview(fresh[0]));
}

function reviewItems() {
  return allKnownIssues().filter((i) => i.state === "proposed" || i.state === "Human Review");
}

function agentReviewItems() {
  return allKnownIssues().filter((i) => i.state === "Agent Review");
}

function ensureDefaultSelection() {
  const hashMatch = window.location.hash.match(/BM-(\d+)/i);
  if (hashMatch && !state.selectedId) {
    state.selectedId = Number(hashMatch[1]);
    return;
  }
  const all = (state.status && state.status.issues) || [];
  if (state.selectedId && all.some((i) => i.id === state.selectedId)) return;
  const revs = reviewItems();
  if (revs.length) { state.selectedId = revs[0].id; return; }
  const active = ((state.status && state.status.running) || [])[0];
  if (active && active.issue_id) { state.selectedId = Number(active.issue_id); return; }
  if (all.length) state.selectedId = all[0].id;
}

function connectWs() {
  if (state.ws) { try { state.ws.close(); } catch (_) {} }
  const proto = window.location.protocol === "https:" ? "wss:" : "ws:";
  const ws = new WebSocket(`${proto}//${window.location.host}/ws`);
  state.ws = ws;
  ws.onopen = () => {
    state.wsRetryMs = 1000;
    setConn("live");
    ws.send(JSON.stringify({ type: "ping", payload: "hello" }));
  };
  ws.onmessage = (ev) => {
    try {
      const msg = JSON.parse(ev.data);
      if (msg.type === "hello") {
        state.seq = msg.seq || state.seq;
        setConn("live");
      } else if (msg.type === "change" || msg.type === "resync") {
        state.seq = msg.seq || state.seq;
        if (msg.kind === "chat" && window.BM_CHAT) {
          window.BM_CHAT.refreshChat(true);
        }
        if (state.modalOpen || (document.activeElement && ["INPUT", "TEXTAREA", "SELECT"].includes(document.activeElement.tagName))) {
          state.pendingUpdates += 1;
          updateNewUpdatesBar();
        } else {
          refreshData(true);
        }
      }
    } catch (_) {}
  };
  ws.onclose = () => {
    if (!state.authenticated) { setConn("offline"); return; }
    setConn("reconnecting");
    setTimeout(connectWs, state.wsRetryMs);
    state.wsRetryMs = Math.min(state.wsRetryMs * 2, 15000);
  };
  ws.onerror = () => setConn("reconnecting");
}

function showAuthGate(errMsg) {
  document.getElementById("app").classList.add("hidden");
  document.getElementById("auth-gate").classList.remove("hidden");
  document.getElementById("auth-project").textContent = `${state.project} (${state.integrationBranch})`;
  const errEl = document.getElementById("auth-error");
  if (errMsg) { errEl.textContent = errMsg; errEl.classList.remove("hidden"); }
  else errEl.classList.add("hidden");
}

function showApp() {
  document.getElementById("auth-gate").classList.add("hidden");
  document.getElementById("app").classList.remove("hidden");
  connectWs();
  refreshData(true);
  if (window.BM_CHAT) window.BM_CHAT.refreshChat(false);
}

async function selectIssue(id, tab) {
  state.selectedId = Number(id);
  if (tab) state.selectedTab = tab;
  window.history.replaceState(null, "", `#BM-${state.selectedId}`);
  document.getElementById("app").classList.add("mobile-detail");
  renderAll();
  try {
    const [showRes, runsRes] = await Promise.all([
      apiAction("todo.show", { id: state.selectedId }),
      apiAction("todo.runs", { id: state.selectedId }),
    ]);
    state.showCache[state.selectedId] = showRes.data;
    state.runsCache[state.selectedId] = (runsRes.data && runsRes.data.runs) || [];
    const latestRun = state.runsCache[state.selectedId][state.runsCache[state.selectedId].length - 1];
    if (latestRun && latestRun.workspace && !state.diffCache[state.selectedId]) {
      const dr = await fetch(`/api/git/diff?workspace=${encodeURIComponent(latestRun.workspace)}&base=${encodeURIComponent(state.integrationBranch)}`);
      if (dr.ok) state.diffCache[state.selectedId] = await dr.json();
    }
    renderDetail();
  } catch (err) {
    toast(err.message, true);
  }
}

window.BM = {
  state, TZ, BASELINE_KEY, VIEW_KEY, esc, safeUrl, fmtTime, fmtElapsed, fmtStateBadge,
  renderDiff, toast, canWrite, readonlyHint, apiAction, refreshData, updateNewUpdatesBar,
  allKnownIssues, reviewItems, agentReviewItems, proposalItems, selectIssue, setConn, showApp, showAuthGate,
};
})();
"##;
