//! Live work, Issues, History, Operations, Recording Search, and event wiring.
pub(super) const JS_LIVE_ISSUES: &str = r##"(() => {
"use strict";
const BM = window.BM;
const { state, esc, safeUrl, fmtTime, fmtElapsed, fmtStateBadge, renderDiff, toast, canWrite, readonlyHint, apiAction, refreshData, selectIssue } = BM;

function renderLiveList(tb, body) {
  const runs = (state.status && state.status.running) || [];
  const cap = (state.status && state.status.supervisor && state.status.supervisor.max_concurrent_agents) || "—";
  tb.innerHTML = `<span class="mono">${runs.length} active / ${esc(cap)} slots</span>`;
  body.innerHTML = runs.length ? runs.map((r) => {
    const id = Number(r.issue_id);
    const pinned = state.pinnedRuns.includes(id);
    return `<div class="row ${id === state.selectedId ? "selected" : ""}" data-select="${esc(id)}">
      <div class="row-top"><span class="row-id">${esc(r.issue_identifier || `BM-${id}`)}</span><div class="row-actions">${fmtStateBadge(r.disconnected ? "disconnected" : "running")}<button type="button" class="btn btn-sm btn-ghost" data-pin="${esc(id)}">${pinned ? "Unpin" : "Pin"}</button></div></div>
      <div class="row-title">${esc(r.title || "Worker running")}</div>
      <div class="row-meta"><span class="mono">${esc(r.worker_host || "local")}</span><span>${esc(fmtElapsed(r.elapsed_ms))}</span></div>
    </div>`;
  }).join("") : `<div class="row muted">No active attempts running. Start a supervisor in Operations or queue work in Issues.</div>`;
  body.querySelectorAll("[data-pin]").forEach((btn) => {
    btn.onclick = (e) => {
      e.stopPropagation();
      const id = Number(btn.getAttribute("data-pin"));
      state.pinnedRuns = state.pinnedRuns.includes(id)
        ? state.pinnedRuns.filter((x) => x !== id)
        : state.pinnedRuns.concat([id]).slice(-4);
      renderAll();
    };
  });
}

function renderIssuesList(tb, body) {
  const saved = window.BM_EXTRA.loadSavedViews();
  tb.innerHTML = `
    <select id="flt-state" aria-label="Filter by state">
      ${["open", "all", "Todo", "Backlog", "In Progress", "Agent Review", "Supervisor Review", "Human Review", "Rework", "Merging", "Done", "proposed"].map((s) => `<option value="${esc(s)}" ${state.filters.state === s ? "selected" : ""}>${esc(s)}</option>`).join("")}
    </select>
    <select id="flt-prio" aria-label="Filter by priority">
      ${[["", "Any priority"], ["critical", "critical"], ["high", "high"], ["normal", "normal"], ["low", "low"]].map(([v, l]) => `<option value="${esc(v)}" ${state.filters.priority === v ? "selected" : ""}>${esc(l)}</option>`).join("")}
    </select>
    <input id="flt-label" placeholder="label" value="${esc(state.filters.label)}" style="width:74px" aria-label="Filter by label">
    <input id="flt-assignee" placeholder="assignee" value="${esc(state.filters.assignee)}" style="width:82px" aria-label="Filter by assignee">
    <label class="muted" style="font-size:12px"><input id="flt-blocked" type="checkbox" ${state.filters.blockedOnly ? "checked" : ""}> Blocked</label>
    <button id="btn-save-view" type="button" class="btn btn-sm btn-ghost">Save view</button>
    ${saved.length ? `<select id="sel-saved-view" aria-label="Saved views"><option value="">Saved views…</option>${saved.map((v, i) => `<option value="${i}">${esc(v.name)}</option>`).join("")}</select>` : ""}`;
  document.getElementById("flt-state").onchange = (e) => { state.filters.state = e.target.value; refreshData(true); };
  document.getElementById("flt-prio").onchange = (e) => { state.filters.priority = e.target.value; refreshData(true); };
  document.getElementById("flt-label").onchange = (e) => { state.filters.label = e.target.value.trim(); renderList(); };
  document.getElementById("flt-assignee").onchange = (e) => { state.filters.assignee = e.target.value.trim(); refreshData(true); };
  document.getElementById("flt-blocked").onchange = (e) => { state.filters.blockedOnly = e.target.checked; renderList(); };
  document.getElementById("btn-save-view").onclick = () => {
    const name = `${state.filters.state}${state.filters.priority ? "/" + state.filters.priority : ""}${state.filters.label ? "#" + state.filters.label : ""}`;
    const list = window.BM_EXTRA.loadSavedViews().filter((x) => x.name !== name);
    list.push({ name, filters: { ...state.filters } });
    window.BM_EXTRA.saveViews(list);
    toast(`Saved view '${name}' locally.`);
    renderList();
  };
  const svSel = document.getElementById("sel-saved-view");
  if (svSel) svSel.onchange = (e) => {
    const idx = Number(e.target.value);
    const chosen = saved[idx];
    if (chosen) { state.filters = { ...state.filters, ...chosen.filters }; refreshData(true); }
  };
  const items = (state.issues || []).filter((i) => {
    if (state.filters.label && !(i.labels || []).some((l) => String(l).toLowerCase().includes(state.filters.label.toLowerCase()))) return false;
    if (state.filters.blockedOnly && !(i.blocked || (i.blocked_by && i.blocked_by.length))) return false;
    return true;
  });
  let html = items.map(window.BM_TODAY_REVIEW.renderIssueRow).join("");
  if (!items.length) html = `<div class="row muted">No issues match the current filters.</div>`;
  if (state.issuesNext != null) {
    html += `<div class="row"><button id="btn-load-more" type="button" class="btn btn-sm">Load more issues…</button></div>`;
  }
  body.innerHTML = html;
  const more = document.getElementById("btn-load-more");
  if (more) {
    more.onclick = async () => {
      const res = await apiAction("todo.list", { state: state.filters.state, after: state.issuesNext, limit: 50 });
      state.issues = state.issues.concat((res.data && res.data.issues) || []);
      state.issuesNext = res.data ? res.data.next : null;
      renderList();
    };
  }
}

function renderHistoryList(tb, body) {
  const changes = (state.status && state.status.changes) || [];
  tb.innerHTML = `<span class="mono muted">${changes.length} recent / ${(state.status && state.status.change_count) || 0} total</span>`;
  body.innerHTML = changes.length ? changes.map((c) => `
    <div class="row" data-select="${esc(c.id)}">
      <div class="row-top"><span class="row-id">BM-${esc(c.id)}</span><span class="mono muted">${esc(c.action)}</span></div>
      <div class="row-meta"><span>${esc(c.state || "")}</span><span>${esc(c.time_utc || fmtTime(c.time_ms))}</span></div>
    </div>`).join("") : `<div class="row muted">No recorded history events yet.</div>`;
}

function renderOpsDetail() {
  const sup = (state.status && state.status.supervisor) || {};
  const tots = (state.status && state.status.agent_totals) || {};
  let html = `<h2>Supervisor &amp; Operations</h2>${readonlyHint()}`;
  if (sup.workflow_error) html += `<div class="inline-err">Workflow error: ${esc(sup.workflow_error)}</div>`;
  html += `<dl class="kv-grid">
    <dt>Status</dt><dd>${sup.active ? fmtStateBadge("running") : fmtStateBadge("inactive")}</dd>
    <dt>Supervisor ID</dt><dd class="mono">${esc(sup.id || "none")}</dd>
    <dt>Integration branch</dt><dd class="mono">${esc(state.integrationBranch)}</dd>
    <dt>Aggregate tokens</dt><dd class="mono">in: ${esc(tots.input_tokens ?? "unknown")} · out: ${esc(tots.output_tokens ?? "unknown")} · total: ${esc(tots.total_tokens ?? "unknown")}</dd>
    <dt>Rate limits</dt><dd class="mono">${esc(JSON.stringify((state.status && state.status.rate_limits) || "none"))}</dd>
  </dl>
  <div class="inline-warn">Starting a supervisor covers the whole project. Concurrency limits do not cap total attempts or provider spending.</div>
  <div class="row-actions">
    <button id="btn-sup-start" type="button" class="btn btn-primary" ${!canWrite() ? "disabled" : ""}>Start supervisor</button>
    <button id="btn-sup-stop" type="button" class="btn btn-danger" ${!canWrite() ? "disabled" : ""}>Stop supervisor</button>
    <button id="btn-preview-skills" type="button" class="btn">Preview deployed skills</button>
    <button id="btn-tickets-export" type="button" class="btn" ${!canWrite() ? "disabled" : ""}>Export tickets (.backmux)</button>
    <button id="btn-tickets-import" type="button" class="btn" ${!canWrite() ? "disabled" : ""}>Import tickets (.backmux)</button>
  </div>
  <div id="ops-preview"></div>`;
  return html;
}

function bindOpsHandlers() {
  const start = document.getElementById("btn-sup-start");
  if (start) start.onclick = async () => {
    const out = document.getElementById("ops-preview");
    try {
      const res = await apiAction("todo.run", {}, true);
      toast("Requested supervisor start for this project.");
      if (res.data && res.data.id) {
        const op = await apiAction("operation.read", { id: res.data.id, wait_ms: 600 }).catch((e) => ({ status: "error", error: e.message }));
        const done = op && op.data && op.data.reply;
        const errObj = done && done.status === "error" ? done.error : (op && op.status === "error" ? op.error : null);
        if (errObj) {
          const msg = (typeof errObj === "object" ? errObj.message : errObj) || "Supervisor failed to start.";
          toast(msg, true);
          if (out) out.innerHTML = `<div class="inline-err">${esc(msg)}</div>`;
        }
      }
      refreshData(true);
    } catch (e) {
      toast(e.message, true);
      if (out) out.innerHTML = `<div class="inline-err">${esc(e.message)}</div>`;
    }
  };
  const stop = document.getElementById("btn-sup-stop");
  if (stop) stop.onclick = async () => {
    try {
      await apiAction("todo.stop", {});
      toast("Requested supervisor stop; active attempts will halt.");
      refreshData(true);
    } catch (e) { toast(e.message, true); }
  };
  const exp = document.getElementById("btn-tickets-export");
  if (exp) exp.onclick = async () => {
    try {
      const res = await apiAction("todo.export", {});
      toast(`Exported ${res.data.issues} issues (${res.data.events} events) to ${res.data.file}.`);
    } catch (e) { toast(e.message, true); }
  };
  const imp = document.getElementById("btn-tickets-import");
  if (imp) imp.onclick = async () => {
    try {
      const res = await apiAction("todo.import", {});
      toast(`Imported ${res.data.issues} issues (${res.data.events} events) from ${res.data.file}.`);
      refreshData(true);
    } catch (e) { toast(e.message, true); }
  };
  const sk = document.getElementById("btn-preview-skills");
  if (sk) sk.onclick = async () => {
    const out = document.getElementById("ops-preview");
    try {
      const res = await apiAction("todo.skills", {});
      out.innerHTML = `<pre class="code-block">${esc(JSON.stringify(res.data, null, 2))}</pre>`;
    } catch (e) { out.innerHTML = `<div class="inline-err">${esc(e.message)}</div>`; }
  };
}

function renderList() {
  const tb = document.getElementById("list-toolbar");
  const body = document.getElementById("list-body");
  if (state.view === "today") window.BM_TODAY_REVIEW.renderTodayList(tb, body);
  else if (state.view === "review") window.BM_TODAY_REVIEW.renderReviewList(tb, body);
  else if (state.view === "live") renderLiveList(tb, body);
  else if (state.view === "chat" && window.BM_CHAT) { window.BM_CHAT.renderChatList(tb, body); return; }
  else if (state.view === "issues") renderIssuesList(tb, body);
  else if (state.view === "history") renderHistoryList(tb, body);
  else { tb.innerHTML = `<span class="muted">Project operations</span>`; body.innerHTML = `<div class="row selected">Supervisor &amp; workflow settings</div>`; }

  body.querySelectorAll("[data-select]").forEach((el) => {
    el.onclick = () => selectIssue(el.getAttribute("data-select"));
  });
}

function renderDetail() {
  const root = document.getElementById("detail-body");
  if (state.view === "ops") {
    root.innerHTML = renderOpsDetail();
    bindOpsHandlers();
    return;
  }
  if (state.view === "chat" && window.BM_CHAT) {
    window.BM_CHAT.renderChatDetail(root);
    return;
  }
  const id = state.selectedId;
  if (!id) {
    root.innerHTML = `<div class="muted">Select an issue, proposal, or active run to inspect its evidence.</div>`;
    return;
  }
  const show = state.showCache[id] || ((state.status && state.status.issues) || []).find((i) => i.id === id) || { id, title: `BM-${id}` };
  const iss = show.issue || show;
  const runs = state.runsCache[id] || [];
  const diffObj = state.diffCache[id];

  let html = `${state.view === "live" ? window.BM_EXTRA.renderPinnedGrid() : ""}<div class="detail-header">
    <div class="row-actions" style="justify-content:space-between">
      <div class="row-actions"><span class="row-id">BM-${esc(id)}</span>${fmtStateBadge(iss.state)}</div>
      <div class="row-actions">
        <button id="btn-toggle-expand" type="button" class="btn btn-sm">${state.expanded ? "Restore layout" : "Expand"}</button>
        <button id="btn-open-preview" type="button" class="btn btn-sm">Preview prompt</button>
      </div>
    </div>
    <h2 class="detail-title">${esc(iss.title || `BM-${id}`)}</h2>
    <div class="detail-meta muted"><span class="mono">${esc(state.project)} / ${esc(state.integrationBranch)}</span><span>${runs.length} attempt${runs.length === 1 ? "" : "s"}</span></div>
  </div>
  <div class="tabs" role="tablist">
    ${[["overview", "Overview"], ["changes", "Changes"], ["activity", "Activity"], ["replay", "Replay & Search"], ["conversation", "Conversation"], ["usage", "Usage"]].map(([k, l]) => `<button type="button" class="tab ${state.selectedTab === k ? "active" : ""}" data-tab="${k}" role="tab">${l}</button>`).join("")}
  </div>`;

  if (state.selectedTab === "overview") html += window.BM_TODAY_REVIEW.renderDetailOverview(show, runs);
  else if (state.selectedTab === "changes") {
    html += `<div><h3>Verified repository diff</h3>${diffObj ? `<div class="muted mono">${esc(diffObj.source)} · ${esc(diffObj.branch || "")} @ ${esc(diffObj.head || "")}</div>${renderDiff(diffObj.diff || diffObj.stat)}` : `<div class="muted">No workspace git diff available for this ticket yet.</div>`}</div>`;
  } else if (state.selectedTab === "activity") {
    const events = show.events || [];
    html += `<h3>Attempt history</h3>${runs.length ? runs.map((r) => `<div class="prose-block"><div class="row-actions" style="justify-content:space-between"><div class="mono">Attempt #${esc(r.attempt || 1)} · ${esc(r.status)} · ${esc(r.worker_host || "local")} · ${esc(r.session_id || "no session")}</div><button type="button" class="btn btn-sm" data-replay-run="${esc(r.run || "")}" data-replay-ms="${esc(r.finished_ms || r.started_ms || "")}">Replay @ time</button></div>${esc(r.final_message || r.reason || "")}</div>`).join("") : `<div class="muted">No attempts recorded yet.</div>`}`;
    html += `<h3>Ticket events</h3>${events.length ? events.map((e) => `<div class="row"><div class="row-top"><span class="mono">#${esc(e.seq)} ${esc(e.action)}</span><div class="row-actions"><span class="muted mono">${esc(fmtTime(e.time_ms))}</span><button type="button" class="btn btn-sm btn-ghost" data-replay-seq="${esc(e.seq || "")}" data-replay-ms="${esc(e.time_ms || "")}">Replay @ time</button></div></div><div class="row-meta"><span>${esc(e.state || "")}</span><span>${esc(e.note || "")}</span></div></div>`).join("") : `<div class="muted">No event entries loaded.</div>`}`;
  } else if (state.selectedTab === "replay") {
    html += window.BM_EXTRA.renderReplayTab(runs);
  } else if (state.selectedTab === "conversation") {
    html += window.BM_EXTRA.renderConversationTab(runs);
  } else if (state.selectedTab === "usage") {
    html += `<dl class="kv-grid">
      <dt>Per-run usage</dt><dd class="mono">${runs.length ? esc(JSON.stringify(runs[runs.length - 1].tokens || "unknown (harness reported none)")) : "unknown"}</dd>
      <dt>Aggregate</dt><dd class="mono">${esc(JSON.stringify((state.status && state.status.agent_totals) || "unknown"))}</dd>
      <dt>Rate limits</dt><dd class="mono">${esc(JSON.stringify((state.status && state.status.rate_limits) || "unknown"))}</dd>
    </dl>`;
  }

  root.innerHTML = html;
  root.querySelectorAll("[data-unpin]").forEach((b) => {
    b.onclick = () => {
      const pid = Number(b.getAttribute("data-unpin"));
      state.pinnedRuns = state.pinnedRuns.filter((x) => x !== pid);
      renderDetail();
    };
  });
  root.querySelectorAll("[data-tab]").forEach((b) => { b.onclick = () => { state.selectedTab = b.getAttribute("data-tab"); renderDetail(); }; });
  root.querySelectorAll("[data-select]").forEach((b) => { b.onclick = () => selectIssue(b.getAttribute("data-select")); });
  const expBtn = document.getElementById("btn-toggle-expand");
  if (expBtn) expBtn.onclick = () => {
    state.expanded = !state.expanded;
    document.getElementById("app").classList.toggle("expanded-evidence", state.expanded);
    renderDetail();
  };
  const prevBtn = document.getElementById("btn-open-preview");
  if (prevBtn) prevBtn.onclick = async () => {
    try {
      const p = await apiAction("todo.preview", { id });
      openModal(`Prompt preview · BM-${id}`, `<pre class="code-block">${esc(p.data.prompt || JSON.stringify(p.data, null, 2))}</pre>`);
    } catch (e) { toast(e.message, true); }
  };
  if (state.selectedTab === "overview") window.BM_TODAY_REVIEW.bindDecisionHandlers(show);
  if (state.selectedTab === "conversation") window.BM_EXTRA.bindConversationTab(runs);
  if (state.selectedTab === "activity") bindActivityReplay(id);
  if (state.selectedTab === "replay") bindReplaySearch();
}

function bindActivityReplay(id) {
  document.querySelectorAll("[data-replay-run],[data-replay-seq]").forEach((btn) => {
    btn.onclick = async () => {
      const args = { id, format: "json", cols: 100, rows: 28 };
      const run = btn.getAttribute("data-replay-run");
      const seq = btn.getAttribute("data-replay-seq");
      const ms = btn.getAttribute("data-replay-ms");
      if (run) args.run = Number(run);
      if (seq) args.event_seq = Number(seq);
      if (ms) args.time_ms = Number(ms);
      try {
        const res = await apiAction("todo.replay", args);
        const d = res.data || {};
        if (!d.available) {
          toast(d.reason || "No recording available for this event.", true);
          return;
        }
        state.recordingView = {
          target: d.target,
          run: d.run,
          atMs: d.elapsed_ms || 0,
          lines: d.lines || [],
          header: `Event ${fmtTime(d.event_time_ms)} · frame ${fmtTime(d.frame_time_ms)} (elapsed ${d.elapsed_ms || 0} ms${d.clamped ? ", clamped" : ""}) · ${d.target} run ${d.run}`,
          viewingHistory: true,
        };
        state.selectedTab = "replay";
        renderDetail();
      } catch (e) { toast(e.message, true); }
    };
  });
}

function bindReplaySearch() {
  const go = document.getElementById("btn-rec-search");
  const out = document.getElementById("rec-results");
  if (!go || !out) return;
  go.onclick = async () => {
    const target = document.getElementById("rec-target").value.trim();
    const query = document.getElementById("rec-query").value.trim();
    const regRaw = (document.getElementById("rec-region").value || "").trim();
    if (!target || !query) { toast("Provide both a target ID and search text.", true); return; }
    const openArgs = { target, query, height: 24 };
    if (regRaw.includes(",")) {
      const [row, col] = regRaw.split(",").map((x) => Number(x.trim()));
      if (!isNaN(row) && !isNaN(col)) openArgs.region = { row, col };
    }
    try {
      const opened = await apiAction("recording.search.open", openArgs);
      state.searchHandle = opened.data.id;
      const read = await apiAction("recording.search.read", { id: state.searchHandle, cursor: "0", wait_ms: 2000, until: "complete" });
      window.BM_EXTRA.renderSearchResults(read.data, out);
    } catch (e) { out.innerHTML = `<div class="inline-err">${esc(e.message)}</div>`; }
  };
  const hideBtn = document.getElementById("btn-rec-hide");
  if (hideBtn) hideBtn.onclick = async () => {
    if (!state.searchHandle) return;
    await apiAction("recording.search.edit", { id: state.searchHandle, command: "exclude" });
    const read = await apiAction("recording.search.read", { id: state.searchHandle, cursor: "0", wait_ms: 1500 });
    window.BM_EXTRA.renderSearchResults(read.data, out);
  };
  const undoBtn = document.getElementById("btn-rec-undo");
  if (undoBtn) undoBtn.onclick = async () => {
    if (!state.searchHandle) return;
    await apiAction("recording.search.edit", { id: state.searchHandle, command: "undo" });
    const read = await apiAction("recording.search.read", { id: state.searchHandle, cursor: "0", wait_ms: 1500 });
    window.BM_EXTRA.renderSearchResults(read.data, out);
  };
  const liveBtn = document.getElementById("btn-rec-live");
  if (liveBtn) liveBtn.onclick = () => {
    state.recordingView.viewingHistory = false;
    renderDetail();
  };
}

function openModal(title, innerHtml) {
  const root = document.getElementById("modal-root");
  state.modalOpen = true;
  root.classList.remove("hidden");
  root.innerHTML = `<div class="modal"><div class="row-actions" style="justify-content:space-between"><h2>${esc(title)}</h2><button id="modal-close" type="button" class="btn btn-sm btn-ghost">×</button></div>${innerHtml}</div>`;
  document.getElementById("modal-close").onclick = closeModal;
}

function closeModal() {
  state.modalOpen = false;
  const root = document.getElementById("modal-root");
  root.classList.add("hidden");
  root.innerHTML = "";
}

function openNewIssueModal() {
  openModal("Report finding or queue work", `
    <div class="field"><label for="ni-title">Title</label><input id="ni-title" placeholder="Short description of defect"></div>
    <div id="ni-dups" class="muted" style="font-size:12px">Type to check for matching tickets…</div>
    <div class="field"><label for="ni-note">Evidence, reproduction, expected behavior &amp; verification</label><textarea id="ni-note" rows="4"></textarea></div>
    <div class="row-actions">
      <select id="ni-prio"><option value="normal">normal</option><option value="high">high</option><option value="critical">critical</option><option value="low">low</option></select>
      <input id="ni-blocked" class="mono" placeholder="blockedBy ID (optional)" style="width:170px">
      <select id="ni-dest"><option value="Todo">Queue for work (Todo)</option><option value="Backlog">Save to backlog (Backlog)</option><option value="issue">Manual proposal (issue.create)</option></select>
    </div>
    <div class="inline-warn">A running supervisor can claim <b>Todo</b> tickets immediately.</div>
    <div class="row-actions">
      <button id="ni-submit" type="button" class="btn btn-primary" ${!canWrite() ? "disabled" : ""}>Create ticket</button>
      <button id="ni-cancel" type="button" class="btn btn-ghost">Cancel</button>
    </div>`);
  document.getElementById("ni-cancel").onclick = closeModal;
  document.getElementById("ni-title").oninput = async (e) => {
    const q = e.target.value.trim();
    const box = document.getElementById("ni-dups");
    if (q.length < 3) { box.textContent = "Type to check for matching tickets…"; return; }
    try {
      const m = await apiAction("todo.list", { state: "all", query: q, limit: 5 });
      const hits = (m.data && m.data.issues) || [];
      box.innerHTML = hits.length ? hits.map((h) => `<div class="row-actions" style="margin-top:4px"><span class="mono">BM-${esc(h.id)} ${esc(h.title)}</span><button type="button" class="btn btn-sm" data-add-ev="${esc(h.id)}" ${!canWrite() ? "disabled" : ""}>Add evidence</button></div>`).join("") : "No matching tickets found.";
      box.querySelectorAll("[data-add-ev]").forEach((btn) => {
        btn.onclick = async () => {
          const id = Number(btn.getAttribute("data-add-ev"));
          const note = document.getElementById("ni-note").value.trim() || document.getElementById("ni-title").value.trim();
          if (!note) return toast("Enter evidence first.", true);
          try {
            await apiAction("todo.update", { id, action: "comment", note });
            closeModal();
            toast(`Added evidence to BM-${id}.`);
            await refreshData(true);
            selectIssue(id, "activity");
          } catch (err) { toast(err.message, true); }
        };
      });
    } catch (_) {}
  };
  document.getElementById("ni-submit").onclick = async () => {
    const title = document.getElementById("ni-title").value.trim();
    const note = document.getElementById("ni-note").value.trim();
    const priority = document.getElementById("ni-prio").value;
    const targetState = document.getElementById("ni-dest").value;
    const blockedRaw = document.getElementById("ni-blocked").value.trim();
    if (!title) { toast("Provide a title.", true); return; }
    try {
      let res;
      if (targetState === "issue") {
        const args = { title, priority };
        if (note) args.note = note;
        res = await apiAction("issue.create", args);
      } else {
        const args = { title, priority, state: targetState };
        if (note) args.note = note;
        if (blockedRaw) args.blockedBy = Number(blockedRaw);
        res = await apiAction("todo.create", args);
      }
      closeModal();
      const createdId = (res.data && res.data.issue && res.data.issue.id) || (res.data && res.data.id);
      toast(`Created BM-${createdId} in ${targetState}.`);
      await refreshData(true);
      if (createdId) selectIssue(createdId, "overview");
    } catch (err) { toast(err.message, true); }
  };
}

function renderAll() {
  renderList();
  renderDetail();
}
window.renderAll = renderAll;
window.renderList = renderList;
window.renderDetail = renderDetail;

async function boot() {
  document.querySelectorAll(".nav-item").forEach((b) => {
    b.onclick = () => {
      document.querySelectorAll(".nav-item").forEach((x) => x.classList.remove("active"));
      b.classList.add("active");
      state.view = b.getAttribute("data-view");
      document.getElementById("app").classList.remove("mobile-detail");
      if (state.view === "chat" && window.BM_CHAT) window.BM_CHAT.refreshChat(true);
      renderAll();
    };
  });
  document.getElementById("btn-mobile-back").onclick = () => document.getElementById("app").classList.remove("mobile-detail");
  document.getElementById("btn-new-issue").onclick = openNewIssueModal;
  document.getElementById("btn-apply-updates").onclick = () => refreshData(true);
  document.getElementById("global-search").oninput = (e) => { state.filters.query = e.target.value; refreshData(true); };
  document.getElementById("btn-logout").onclick = async () => {
    const hdrs = state.csrfToken ? { "X-Backmux-Csrf": state.csrfToken } : {};
    await fetch("/api/auth/logout", { method: "POST", headers: hdrs });
    state.authenticated = false;
    state.role = null;
    state.csrfToken = "";
    if (state.ws) state.ws.close();
    BM.showAuthGate("");
  };
  if (window.BM_AUTH) window.BM_AUTH.wireAuthGate(BM);
  document.getElementById("auth-form").onsubmit = async (e) => {
    e.preventDefault();
    const token = document.getElementById("auth-token").value;
    const res = await fetch("/api/auth/login", { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ token }) });
    const body = await res.json().catch(() => ({}));
    if (!res.ok) { BM.showAuthGate(body.error || "Sign-in failed."); return; }
    state.authenticated = true;
    state.role = body.role;
    document.getElementById("auth-token").value = "";
    BM.showApp();
  };
  document.addEventListener("keydown", (e) => {
    if (e.repeat) return; // Prevent held keys from approving multiple items.
    if (["INPUT", "TEXTAREA", "SELECT"].includes(e.target.tagName) || state.modalOpen) return;
    if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      const rows = Array.from(document.querySelectorAll("#list-body [data-select]"));
      if (!rows.length) return;
      e.preventDefault();
      const idx = rows.findIndex((r) => Number(r.getAttribute("data-select")) === state.selectedId);
      const next = e.key === "ArrowDown" ? Math.min(rows.length - 1, idx + 1) : Math.max(0, idx - 1);
      selectIssue(rows[next].getAttribute("data-select"));
    } else if (e.key === "/") {
      e.preventDefault();
      document.getElementById("global-search").focus();
    } else if (e.key === "Escape" && state.expanded) {
      state.expanded = false;
      document.getElementById("app").classList.remove("expanded-evidence");
      renderDetail();
    }
  });
  const resizer = document.getElementById("pane-resizer");
  const listPane = document.getElementById("list-pane");
  resizer.onmousedown = (ev) => {
    const startX = ev.clientX;
    const startW = listPane.getBoundingClientRect().width;
    const move = (m) => { listPane.style.width = `${Math.max(220, Math.min(window.innerWidth * 0.6, startW + (m.clientX - startX)))}px`; };
    const up = () => { window.removeEventListener("mousemove", move); window.removeEventListener("mouseup", up); };
    window.addEventListener("mousemove", move);
    window.addEventListener("mouseup", up);
  };

  try {
    let authErr = "";
    const hash = window.location.hash || "";
    if (hash.startsWith("#login=")) {
      const code = hash.slice(7);
      window.history.replaceState(null, "", window.location.pathname + window.location.search);
      if (code) {
        const ex = await fetch("/api/auth/exchange", {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({ code }),
        });
        if (!ex.ok) {
          const eb = await ex.json().catch(() => ({}));
          authErr = eb.error || "One-time sign-in link expired or was already used.";
        }
      }
    }
    const response = await (window.dashboardStartup.session || fetch("/api/auth/session"));
    if (!response || !response.ok) throw new Error("Session check failed");
    const s = await response.json();
    state.project = s.project || "project";
    state.integrationBranch = s.integration_branch || "dev";
    state.storeScope = s.store_scope || "";
    state.csrfToken = s.csrf_token || "";
    state.authOrigin = s.auth_origin || null;
    state.seq = s.seq || 0;
    if (s.authenticated) {
      state.authenticated = true;
      state.role = s.role;
      BM.showApp();
      const view = new URLSearchParams(location.search).get("view");
      if (view) Array.from(document.querySelectorAll(".nav-item")).find(b => b.dataset.view === view)?.click();
    } else {
      BM.showAuthGate(authErr);
    }
    window.dashboardStartup.finish(false);
  } catch (_) {
    window.dashboardStartup.finish(true);
  }
}

boot();
})();
"##;
