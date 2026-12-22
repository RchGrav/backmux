//! Today morning handoff and unified Review Inbox views for Backmux Todo web UI.
pub(super) const JS_TODAY_REVIEW: &str = r###"(() => {
"use strict";
const BM = window.BM;
const { state, esc, safeUrl, fmtTime, fmtElapsed, fmtStateBadge, renderDiff, toast, canWrite, readonlyHint, apiAction, refreshData, allKnownIssues, reviewItems, agentReviewItems, selectIssue } = BM;

function renderTodayList(tb, body) {
  const baseline = state.timeRangeMs > 0 ? Date.now() - state.timeRangeMs : state.baselineMs;
  tb.innerHTML = `
    <span class="muted mono">Since ${esc(fmtTime(baseline))} (local)</span>
    <select id="sel-range" aria-label="Time range">
      <option value="0" ${state.timeRangeMs === 0 ? "selected" : ""}>Last visit</option>
      <option value="${3600 * 1000}" ${state.timeRangeMs === 3600 * 1000 ? "selected" : ""}>Last 1h</option>
      <option value="${8 * 3600 * 1000}" ${state.timeRangeMs === 8 * 3600 * 1000 ? "selected" : ""}>Last 8h</option>
      <option value="${24 * 3600 * 1000}" ${state.timeRangeMs === 24 * 3600 * 1000 ? "selected" : ""}>Last 24h</option>
    </select>
    <button id="btn-mark-seen" type="button" class="btn btn-sm">Mark seen</button>`;
  document.getElementById("sel-range").onchange = (e) => {
    state.timeRangeMs = Number(e.target.value);
    renderAll();
  };
  document.getElementById("btn-mark-seen").onclick = () => {
    state.baselineMs = Date.now();
    state.timeRangeMs = 0;
    localStorage.setItem(BM.BASELINE_KEY, String(state.baselineMs));
    toast("Reading baseline updated locally in this browser.");
    renderAll();
  };

  const revs = reviewItems();
  const agentRevs = agentReviewItems();
  const running = (state.status && state.status.running) || [];
  const retrying = (state.status && state.status.retrying) || [];
  const allChanges = (state.status && state.status.changes) || [];
  const changes = allChanges.filter((c) => {
    const t = Number(c.time_ms || c.updated_ms || (c.time_utc ? Date.parse(c.time_utc) : 0));
    return t >= baseline;
  });
  let html = "";
  html += `<div class="section-hdr"><span>Needs you</span><span class="mono">${revs.length}</span></div>`;
  html += revs.length ? revs.map(renderIssueRow).join("") : `<div class="row muted">No proposals or fixes waiting for review.</div>`;
  if (agentRevs.length) {
    html += `<div class="section-hdr"><span>Agent review</span><span class="mono">${agentRevs.length}</span></div>`;
    html += agentRevs.map(renderIssueRow).join("");
  }

  html += `<div class="section-hdr"><span>Working</span><span class="mono">${running.length}</span></div>`;
  html += running.length ? running.map((r) => `
    <div class="row ${Number(r.issue_id) === state.selectedId ? "selected" : ""}" data-select="${esc(r.issue_id)}">
      <div class="row-top"><span class="row-id">${esc(r.issue_identifier || `BM-${r.issue_id}`)}</span>${fmtStateBadge("running")}</div>
      <div class="row-title">${esc(r.title || "Active attempt")}</div>
      <div class="row-meta"><span class="mono">${esc(r.worker_host || "local")}</span><span>attempt #${esc(r.attempt || 1)}</span><span>${esc(fmtElapsed(r.elapsed_ms))}</span></div>
    </div>`).join("") : `<div class="row muted">No active workers.</div>`;

  if (retrying.length) {
    const grouped = new Map();
    retrying.forEach((r) => {
      const key = r.issue_id || r.identifier || "unknown";
      const prev = grouped.get(key) || { r, count: 0 };
      prev.count += 1;
      prev.r = r;
      grouped.set(key, prev);
    });
    html += `<div class="section-hdr"><span>Retrying / Attention</span><span class="mono">${grouped.size} issue${grouped.size === 1 ? "" : "s"} · ${retrying.length} retr${retrying.length === 1 ? "y" : "ies"}</span></div>`;
    html += Array.from(grouped.values()).map(({ r, count }) => `
      <div class="row" data-select="${esc(r.issue_id)}">
        <div class="row-top"><span class="row-id">${esc(r.identifier || `BM-${r.issue_id}`)}</span>${fmtStateBadge("failed")}</div>
        <div class="row-title">${esc(r.error || "Waiting to retry")}</div>
        <div class="row-meta"><span>attempt #${esc(r.attempt || 1)}</span><span>${count} failure${count === 1 ? "" : "s"}</span><span>due ${esc(fmtTime(r.due_at_ms))}</span></div>
      </div>`).join("");
  }

  const doneCount = ((state.status && state.status.counts && state.status.counts.Done) || 0);
  const uniqueChanged = new Set(changes.map((c) => c.id)).size;
  html += `<div class="section-hdr"><span>Since last visit</span><span class="mono">${doneCount} done · ${uniqueChanged} issue${uniqueChanged === 1 ? "" : "s"} (${changes.length} events)</span></div>`;
  html += changes.length ? changes.slice(0, 12).map((c) => `
    <div class="row" data-select="${esc(c.id)}">
      <div class="row-top"><span class="row-id">BM-${esc(c.id)}</span><span class="muted mono">${esc(c.action)}</span></div>
      <div class="row-meta"><span>${esc(c.state || "")}</span><span>${esc(c.time_utc || fmtTime(c.time_ms))}</span></div>
    </div>`).join("") : `<div class="row muted">No new events since baseline (${allChanges.length} older event${allChanges.length === 1 ? "" : "s"}).</div>`;
  body.innerHTML = html;
}

function renderIssueRow(i) {
  const sel = i.id === state.selectedId ? "selected" : "";
  const kind = i.state === "proposed" ? "Proposal" : i.state === "Agent Review" ? "Agent review" : i.state === "Supervisor Review" ? "Supervisor review" : i.state === "Human Review" ? "Review fix" : i.next_action || i.state;
  return `<div class="row ${sel}" role="option" aria-selected="${i.id === state.selectedId}" data-select="${esc(i.id)}">
    <div class="row-top"><span class="row-id">BM-${esc(i.id)}</span>${fmtStateBadge(i.state)}</div>
    <div class="row-title">${esc(i.title)}</div>
    <div class="row-meta"><span>${esc(kind)}</span><span>${esc(i.priority || "normal")}</span>${i.revision ? `<span class="mono">rev ${esc(i.revision)}</span>` : ""}</div>
  </div>`;
}

function renderReviewList(tb, body) {
  const revs = reviewItems();
  const proposals = revs.filter((i) => i.state === "proposed");
  const fixes = revs.filter((i) => i.state === "Human Review");
  const agentRevs = agentReviewItems();
  const supRevs = allKnownIssues().filter((i) => i.state === "Supervisor Review");
  tb.innerHTML = `
    <span class="mono muted">${proposals.length} proposals · ${fixes.length} fixes${agentRevs.length ? ` · ${agentRevs.length} agent` : ""}${supRevs.length ? ` · ${supRevs.length} supervisor` : ""}</span>
    <label class="muted" style="font-size:12px"><input id="chk-auto-adv" type="checkbox" ${state.autoAdvance ? "checked" : ""}> Auto-advance</label>`;
  document.getElementById("chk-auto-adv").onchange = (e) => { state.autoAdvance = e.target.checked; };
  let html = "";
  html += `<div class="section-hdr"><span>Review proposal</span><span class="mono">${proposals.length}</span></div>`;
  html += proposals.length ? proposals.map(renderIssueRow).join("") : `<div class="row muted">No manual proposals awaiting approval.</div>`;
  html += `<div class="section-hdr"><span>Review fix (Human Review)</span><span class="mono">${fixes.length}</span></div>`;
  html += fixes.length ? fixes.map(renderIssueRow).join("") : `<div class="row muted">No fixes waiting in Human Review.</div>`;
  html += `<div class="section-hdr"><span>Agent review</span><span class="mono">${agentRevs.length}</span></div>`;
  html += agentRevs.length ? agentRevs.map(renderIssueRow).join("") : `<div class="row muted">No items waiting in Agent Review.</div>`;
  html += `<div class="section-hdr"><span>Supervisor review</span><span class="mono">${supRevs.length}</span></div>`;
  html += supRevs.length ? supRevs.map(renderIssueRow).join("") : `<div class="row muted">No items waiting in Supervisor Review.</div>`;
  body.innerHTML = html;
}

function renderDetailOverview(show, runs) {
  const iss = show.issue || show;
  const rev = show.revision || iss.revision || 0;
  const comments = show.comments || [];
  const workpad = comments.find((c) => c.workpad && !c.resolved) || comments.find((c) => String(c.body || "").includes("## Codex Workpad"));
  const attachments = show.attachments || [];
  const blockedBy = show.blocked_by || iss.blocked_by || [];
  const draftKey = `reason-${iss.id}`;
  const draft = state.drafts[draftKey] || "";
  const partial = state.partialRework[iss.id];

  let html = `${readonlyHint()}`;
  html += `<dl class="kv-grid">
    <dt>State</dt><dd>${fmtStateBadge(iss.state)} <span class="muted mono">next: ${esc(show.next_action || iss.next_action || "—")}</span></dd>
    <dt>Priority</dt><dd>${esc(iss.priority || "normal")}</dd>
    <dt>Integration branch</dt><dd class="mono">${esc(state.integrationBranch)}</dd>
    <dt>Blocked by</dt><dd>${blockedBy.length ? blockedBy.map((b) => `<button type="button" class="btn btn-sm btn-ghost" data-select="${esc(b)}">BM-${esc(b)}</button>`).join(" ") : "None"}</dd>
    <dt>Labels</dt><dd>${(iss.labels || []).length ? (iss.labels || []).map((l) => `<span class="status-pill">${esc(l)}</span>`).join(" ") : "None"}</dd>
  </dl>`;

  const latest = show.latest || {};
  const createEv = (show.events || []).find((e) => e.action === "create");
  const description = show.description || iss.note || (createEv && createEv.note) || "";
  const investigation = latest.investigate || show.investigation || "";
  const proposal = latest.propose || show.proposal || "";
  const verification = latest.verify || "";
  if (description) {
    html += `<div><h3>Problem &amp; Evidence</h3><div class="prose-block">${esc(description)}</div></div>`;
  }
  if (investigation) {
    html += `<div><h3>Latest Investigation</h3><div class="prose-block">${esc(investigation)}</div></div>`;
  }
  if (proposal) {
    html += `<div><h3>Proposal (Revision ${esc(rev)})</h3><div class="prose-block">${esc(proposal)}</div></div>`;
  }
  if (verification) {
    html += `<div><h3>Verification</h3><div class="prose-block">${esc(verification)}</div></div>`;
  }
  if (workpad) {
    html += `<div><h3>Workpad</h3><div class="prose-block">${esc(workpad.body)}</div></div>`;
  }
  if (attachments.length) {
    html += `<div><h3>Attachments &amp; PRs</h3><div class="row-actions">${attachments.map((a) => {
      const href = safeUrl(a.url);
      return href ? `<a class="btn btn-sm" href="${esc(href)}" target="_blank" rel="noopener noreferrer">${esc(a.title || a.url)}</a>` : `<span class="status-pill">${esc(a.title || a.url)}</span>`;
    }).join("")}</div></div>`;
  }

  // Decision controls.
  if (iss.state === "proposed") {
    html += `<div class="action-bar">
      <div class="inline-warn">Approval binds to revision ${esc(rev)}. A running supervisor may claim approved work immediately.</div>
      <textarea id="decision-note" rows="3" placeholder="Feedback or reason (required for Request changes, Ask for details, Reject, Defer)">${esc(draft)}</textarea>
      <div class="row-actions">
        <button type="button" class="btn btn-approve" data-proposal-act="approve" ${!canWrite() ? "disabled" : ""}>✓ Approve work (rev ${esc(rev)})</button>
        <button type="button" class="btn" data-proposal-act="revise" ${!canWrite() ? "disabled" : ""}>Request changes</button>
        <button type="button" class="btn" data-proposal-act="needs-info" ${!canWrite() ? "disabled" : ""}>Ask for details</button>
        <button type="button" class="btn" data-proposal-act="defer" ${!canWrite() ? "disabled" : ""}>Defer</button>
        <button type="button" class="btn btn-danger" data-proposal-act="reject" ${!canWrite() ? "disabled" : ""}>Reject</button>
        <button type="button" class="btn btn-ghost" id="btn-skip-review">Skip</button>
      </div>
    </div>`;
  } else if (iss.state === "Human Review" || iss.state === "Agent Review" || iss.state === "Supervisor Review") {
    const isAgentReview = iss.state === "Agent Review";
    const isSupervisorReview = iss.state === "Supervisor Review";
    const canEscalate = isAgentReview || isSupervisorReview;
    const banner = isSupervisorReview
      ? `<div class="inline-warn">Supervisor Review active. Override below to approve merge, escalate to Human Review, or request rework.</div>`
      : isAgentReview
      ? `<div class="inline-warn">Autonomous Agent Review active. Override below to approve merge, escalate to Human Review, or request rework.</div>`
      : `<div class="muted" style="font-size:12.5px">Approving merge sets state to <b>Merging</b> so a worker handles landing. The state alone does not establish a merged PR.</div>`;
    html += `<div class="action-bar">
      ${banner}
      ${partial ? `<div class="inline-warn">Feedback was already recorded. Complete the state change to Rework below.</div>` : ""}
      <textarea id="decision-note" rows="3" placeholder="Feedback when requesting rework (preserved if the state change fails)">${esc(draft)}</textarea>
      <div class="row-actions">
        <button type="button" class="btn btn-approve" id="btn-approve-merge" ${!canWrite() ? "disabled" : ""}>✓ Approve merge</button>
        ${canEscalate ? `<button type="button" class="btn" id="btn-escalate-human" ${!canWrite() ? "disabled" : ""}>Escalate to Human Review</button>` : ""}
        <button type="button" class="btn btn-danger" id="btn-request-rework" ${!canWrite() ? "disabled" : ""}>${partial ? "Retry move to Rework" : "Request changes (Rework)"}</button>
        <button type="button" class="btn btn-ghost" id="btn-skip-review">Skip</button>
      </div>
    </div>`;
  } else if (runs.length) {
    const lr = runs[runs.length - 1];
    html += `<div class="prose-block"><div class="mono muted">Latest run · ${esc(lr.status || "unknown")} · ${esc(lr.worker_host || "local")}</div>${esc(lr.final_message || lr.reason || "No final message recorded.")}</div>`;
  }
  return html;
}

function bindDecisionHandlers(show) {
  const iss = show.issue || show;
  const rev = show.revision || iss.revision || 0;
  const noteEl = document.getElementById("decision-note");
  const draftKey = `reason-${iss.id}`;
  if (noteEl) {
    noteEl.oninput = () => { state.drafts[draftKey] = noteEl.value; };
  }
  document.querySelectorAll("[data-proposal-act]").forEach((btn) => {
    btn.onclick = async () => {
      if (state.busy) return;
      const act = btn.getAttribute("data-proposal-act");
      const note = (noteEl ? noteEl.value : "").trim();
      if (act !== "approve" && !note) { toast("Enter a short reason before submitting.", true); return; }
      state.busy = true;
      try {
        // Revalidate latest revision before submitting to prevent approving a stale proposal.
        const fresh = await apiAction("issue.show", { id: iss.id });
        const freshRev = (fresh.data && fresh.data.issue && fresh.data.issue.revision) || (fresh.data && fresh.data.revision) || 0;
        if (freshRev !== rev) {
          toast(`Proposal changed on disk (rev ${rev} → rev ${freshRev}). Review the new revision first; your draft is preserved.`, true);
          state.showCache[iss.id] = fresh.data;
          window.renderDetail();
          return;
        }
        await apiAction("issue.update", {
          id: iss.id,
          action: act,
          revision: rev,
          note: note || undefined,
        });
        delete state.drafts[draftKey];
        state.lastDecisionId = iss.id;
        toast(`Recorded '${act}' on BM-${iss.id} (rev ${rev}).`);
        advanceAfterDecision(iss.id);
      } catch (err) {
        toast(err.message, true);
      } finally {
        state.busy = false;
      }
    };
  });
  const approveMerge = document.getElementById("btn-approve-merge");
  if (approveMerge) {
    approveMerge.onclick = async () => {
      if (state.busy) return;
      state.busy = true;
      try {
        await apiAction("todo.update", { id: iss.id, action: "state", state: "Merging" });
        state.lastDecisionId = iss.id;
        toast(`Moved BM-${iss.id} to Merging.`);
        advanceAfterDecision(iss.id);
      } catch (err) {
        toast(err.message, true);
      } finally {
        state.busy = false;
      }
    };
  }
  const escalateHuman = document.getElementById("btn-escalate-human");
  if (escalateHuman) {
    escalateHuman.onclick = async () => {
      if (state.busy) return;
      state.busy = true;
      try {
        await apiAction("todo.update", { id: iss.id, action: "state", state: "Human Review" });
        state.lastDecisionId = iss.id;
        toast(`Moved BM-${iss.id} to Human Review.`);
        advanceAfterDecision(iss.id);
      } catch (err) {
        toast(err.message, true);
      } finally {
        state.busy = false;
      }
    };
  }
  const reqRework = document.getElementById("btn-request-rework");
  if (reqRework) {
    reqRework.onclick = async () => {
      if (state.busy) return;
      const note = (noteEl ? noteEl.value : "").trim();
      if (!state.partialRework[iss.id] && !note) { toast("Enter feedback before requesting rework.", true); return; }
      state.busy = true;
      try {
        if (!state.partialRework[iss.id]) {
          await apiAction("todo.update", { id: iss.id, action: "comment", note });
          state.partialRework[iss.id] = true;
        }
        await apiAction("todo.update", { id: iss.id, action: "state", state: "Rework" });
        delete state.partialRework[iss.id];
        delete state.drafts[draftKey];
        state.lastDecisionId = iss.id;
        toast(`Requested rework on BM-${iss.id}.`);
        advanceAfterDecision(iss.id);
      } catch (err) {
        toast(err.message + (state.partialRework[iss.id] ? " Feedback was saved; retry moves the ticket to Rework." : ""), true);
        window.renderDetail();
      } finally {
        state.busy = false;
      }
    };
  }
  const skipBtn = document.getElementById("btn-skip-review");
  if (skipBtn) skipBtn.onclick = () => advanceAfterDecision(iss.id, true);
}

function advanceAfterDecision(currentId, skipOnly = false) {
  const finish = () => {
    if (state.autoAdvance) {
      const next = reviewItems().find((i) => i.id !== currentId);
      if (next) { selectIssue(next.id, "overview"); return; }
    }
    window.renderAll();
  };
  if (skipOnly) finish();
  else refreshData(true).then(finish);
}

window.BM_TODAY_REVIEW = { renderTodayList, renderReviewList, renderIssueRow, renderDetailOverview, bindDecisionHandlers };
})();
"###;
