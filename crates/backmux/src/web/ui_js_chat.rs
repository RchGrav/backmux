//! Unified multi-machine Chat & Agents view for the Backmux web UI.
//! Lists live local and linked `@<machine>` Agent Cards alongside a WebSocket-
//! updated structured A2A & user chat stream backed by `a2a.agents`, `a2a.history`,
//! and `a2a.send`.
pub(super) const JS_CHAT: &str = r##"(() => {
"use strict";
const BM = window.BM;
const { state, esc, fmtTime, toast, canWrite, readonlyHint, apiAction } = BM;

const chatState = {
  agents: [],
  machines: [],
  messages: [],
  selectedAddr: "",
  machineFilter: "",
  intent: "message",
  threadId: "",
  taskId: "",
  draft: "",
  loading: false,
};

async function refreshChat(applyDom = true) {
  if (!state.authenticated || chatState.loading) return;
  chatState.loading = true;
  try {
    const [ag, hi] = await Promise.all([
      apiAction("a2a.agents", {}),
      apiAction("a2a.history", { limit: 100 }),
    ]);
    chatState.agents = (ag.data && ag.data.agents) || [];
    chatState.machines = (ag.data && ag.data.machines) || [];
    chatState.messages = (hi.data && hi.data.messages) || [];
    const badge = document.getElementById("nav-agents-count");
    if (badge) {
      const live = chatState.agents.filter((a) => a.status === "running").length;
      badge.textContent = String(live);
      badge.classList.toggle("hidden", live === 0);
    }
    if (applyDom && state.view === "chat") {
      renderChatList(document.getElementById("list-toolbar"), document.getElementById("list-body"));
      const composer = document.getElementById("chat-compose-text");
      if (!composer || document.activeElement !== composer) {
        renderChatDetail(document.getElementById("detail-body"));
      } else {
        updateChatFeed();
      }
    }
  } catch (err) {
    if (state.view === "chat") toast(err.message || "Failed to load agents & chat", true);
  } finally {
    chatState.loading = false;
  }
}

function filteredAgents() {
  return chatState.agents.filter((a) => !chatState.machineFilter || a.machine === chatState.machineFilter);
}

function filteredMessages() {
  return chatState.messages.filter((m) => {
    if (!chatState.selectedAddr) return true;
    const addr = chatState.selectedAddr.toLowerCase();
    const from = String(m.from || "").toLowerCase();
    const to = Array.isArray(m.to) ? m.to.map((x) => String(x).toLowerCase()) : [];
    return from === addr || to.includes(addr);
  });
}

function renderChatList(tb, body) {
  if (!tb || !body) return;
  const machines = ["", "local"].concat(chatState.machines);
  tb.innerHTML = `<select id="chat-machine-flt" aria-label="Filter agents by machine">
    ${machines.map((m) => `<option value="${esc(m)}" ${chatState.machineFilter === m ? "selected" : ""}>${esc(m || "All machines")}</option>`).join("")}
  </select>
  <button id="btn-chat-refresh" type="button" class="btn btn-sm btn-ghost">Refresh</button>`;
  document.getElementById("chat-machine-flt").onchange = (e) => {
    chatState.machineFilter = e.target.value;
    renderChatList(tb, body);
  };
  document.getElementById("btn-chat-refresh").onclick = () => refreshChat(true);

  const agents = filteredAgents();
  let html = `<div class="row ${chatState.selectedAddr === "" ? "selected" : ""}" data-chat-addr="">
    <div class="row-top"><span class="row-id">All Agents</span><span class="status-pill pill-info">${chatState.agents.length}</span></div>
    <div class="row-title">Unified multi-machine A2A &amp; user chat</div>
  </div>`;
  html += agents.map((a) => {
    const caps = a.capabilities || {};
    const mPill = a.local ? `<span class="status-pill">local</span>` : `<span class="status-pill pill-info">@${esc(a.machine)}</span>`;
    return `<div class="row ${chatState.selectedAddr === a.address ? "selected" : ""}" data-chat-addr="${esc(a.address)}">
      <div class="row-top"><span class="row-id">${esc(a.address)}</span>${mPill}</div>
      <div class="row-title">${esc(a.harness || a.kind || "process")} · ${esc(a.status || "running")}</div>
      <div class="row-meta">
        ${caps.mcp ? `<span class="status-pill pill-live">MCP</span>` : ""}
        ${caps.a2a ? `<span class="status-pill pill-info">A2A</span>` : ""}
        ${a.cwd ? `<span class="mono muted">${esc(a.cwd)}</span>` : ""}
      </div>
    </div>`;
  }).join("");
  if (!agents.length) {
    html += `<div class="row muted">No live agents discovered yet. Press Ctrl-Space / in Backmux to launch a native agent.</div>`;
  }
  body.innerHTML = html;
  body.querySelectorAll("[data-chat-addr]").forEach((el) => {
    el.onclick = () => {
      chatState.selectedAddr = el.getAttribute("data-chat-addr") || "";
      renderChatList(tb, body);
      renderChatDetail(document.getElementById("detail-body"));
    };
  });
}

function renderFeedHtml() {
  const msgs = filteredMessages();
  if (!msgs.length) return `<div class="muted">No structured A2A or chat messages yet.</div>`;
  return msgs.map((m) => {
    const to = Array.isArray(m.to) ? m.to.join(", ") : "";
    const meta = [m.intent || "message", m.thread_id ? `thread:${m.thread_id}` : "", m.task_id ? `task:${m.task_id}` : ""].filter(Boolean).join(" · ");
    return `<div class="prose-block" style="margin-bottom:8px">
      <div class="row-top"><span class="mono"><b>${esc(m.from || "?")}</b> → ${esc(to || ":user")}</span><span class="muted mono">${esc(fmtTime(m.ts_ms))}</span></div>
      <div class="muted mono" style="font-size:11.5px;margin-bottom:4px">${esc(meta)}</div>
      <div style="white-space:pre-wrap">${esc(m.text || "")}</div>
    </div>`;
  }).join("");
}

function updateChatFeed() {
  const box = document.getElementById("chat-feed-box");
  if (box) box.innerHTML = renderFeedHtml();
}

function renderChatDetail(root) {
  if (!root) return;
  const targetOptions = [":user"].concat(chatState.agents.filter((a) => a.status !== "ended").map((a) => a.address));
  const selectedTarget = chatState.selectedAddr && targetOptions.includes(chatState.selectedAddr) ? chatState.selectedAddr : (targetOptions[1] || ":user");
  root.innerHTML = `<div class="detail-header">
    <h2 class="detail-title">${chatState.selectedAddr ? `Chat · ${esc(chatState.selectedAddr)}` : "Unified Chat &amp; Agents"}</h2>
    <div class="detail-meta muted"><span>Structured A2A bus across local and linked @machine agents (zero raw PTY collision)</span></div>
  </div>
  ${readonlyHint()}
  <div id="chat-feed-box" style="margin-bottom:12px">${renderFeedHtml()}</div>
  <div class="action-bar">
    <div class="row-actions">
      <select id="chat-target" aria-label="Recipient">
        ${targetOptions.map((t) => `<option value="${esc(t)}" ${t === selectedTarget ? "selected" : ""}>${esc(t)}</option>`).join("")}
      </select>
      <select id="chat-intent" aria-label="Intent">
        ${["message", "request", "response", "handoff", "status"].map((i) => `<option value="${i}" ${chatState.intent === i ? "selected" : ""}>${i}</option>`).join("")}
      </select>
      <input id="chat-thread" class="mono" placeholder="thread_id (opt)" value="${esc(chatState.threadId)}" style="width:130px">
      <input id="chat-task" class="mono" placeholder="task_id (opt)" value="${esc(chatState.taskId)}" style="width:110px">
    </div>
    <textarea id="chat-compose-text" rows="2" placeholder="Send a structured A2A message…">${esc(chatState.draft)}</textarea>
    <div class="row-actions">
      <button id="btn-chat-send" type="button" class="btn btn-primary" ${!canWrite() ? "disabled" : ""}>Send</button>
    </div>
  </div>`;
  const textEl = document.getElementById("chat-compose-text");
  textEl.oninput = () => { chatState.draft = textEl.value; };
  document.getElementById("chat-intent").onchange = (e) => { chatState.intent = e.target.value; };
  document.getElementById("chat-thread").oninput = (e) => { chatState.threadId = e.target.value.trim(); };
  document.getElementById("chat-task").oninput = (e) => { chatState.taskId = e.target.value.trim(); };
  document.getElementById("btn-chat-send").onclick = async () => {
    const target = document.getElementById("chat-target").value;
    const text = (textEl.value || "").trim();
    if (!text) return toast("Enter a message first.", true);
    try {
      await apiAction("a2a.send", {
        target,
        text,
        intent: chatState.intent,
        thread_id: chatState.threadId || undefined,
        task_id: chatState.taskId || undefined,
      });
      chatState.draft = "";
      textEl.value = "";
      toast(`Sent to ${target}.`);
      await refreshChat(true);
    } catch (err) {
      toast(err.message, true);
    }
  };
}

window.BM_CHAT = { refreshChat, renderChatList, renderChatDetail };
})();
"##;
