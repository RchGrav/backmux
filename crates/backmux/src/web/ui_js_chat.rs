//! Unified multi-machine Chat & Agents view for the Backmux web UI.
//! Wired directly to native `chat.peers` (`process.list` + linked discovery),
//! `chat.history` (`<store>/chat/*.log` + `<store>/links/chat-*.log`), and
//! `message.send` (`backmux msg`).
pub(super) const JS_CHAT: &str = r##"(() => {
"use strict";
const BM = window.BM;
const { state, esc, fmtTime, toast, canWrite, readonlyHint, apiAction } = BM;

const chatState = {
  peers: [],
  machines: [],
  messages: [],
  selectedAddr: "",
  machineFilter: "",
  showEnded: false,
  channel: "",
  draft: "",
  loading: false,
};

async function refreshChat(applyDom = true) {
  if (!state.authenticated || chatState.loading) return;
  chatState.loading = true;
  try {
    const [pr, hi] = await Promise.all([
      apiAction("chat.peers", {}),
      apiAction("chat.history", { limit: 100 }),
    ]);
    chatState.peers = (pr.data && pr.data.peers) || [];
    chatState.machines = (pr.data && pr.data.machines) || [];
    chatState.messages = (hi.data && hi.data.messages) || [];
    const badge = document.getElementById("nav-agents-count");
    if (badge) {
      const live = chatState.peers.filter((p) => p.status === "running").length;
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

function filteredPeers() {
  return chatState.peers.filter((p) => {
    if (!chatState.showEnded && p.status === "ended") return false;
    if (chatState.machineFilter && p.machine !== chatState.machineFilter) return false;
    return true;
  });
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
  tb.innerHTML = `<select id="chat-machine-flt" aria-label="Filter peers by machine">
    ${machines.map((m) => `<option value="${esc(m)}" ${chatState.machineFilter === m ? "selected" : ""}>${esc(m || "All machines")}</option>`).join("")}
  </select>
  <label class="muted" style="font-size:12px"><input id="chat-show-ended" type="checkbox" ${chatState.showEnded ? "checked" : ""}> Show ended</label>
  <button id="btn-chat-refresh" type="button" class="btn btn-sm btn-ghost">Refresh</button>`;
  document.getElementById("chat-machine-flt").onchange = (e) => {
    chatState.machineFilter = e.target.value;
    renderChatList(tb, body);
  };
  document.getElementById("chat-show-ended").onchange = (e) => {
    chatState.showEnded = e.target.checked;
    renderChatList(tb, body);
  };
  document.getElementById("btn-chat-refresh").onclick = () => refreshChat(true);

  const peers = filteredPeers();
  const liveCount = chatState.peers.filter((p) => p.status !== "ended").length;
  let html = `<div class="row ${chatState.selectedAddr === "" ? "selected" : ""}" data-chat-addr="">
    <div class="row-top"><span class="row-id">All Peers</span><span class="status-pill pill-info">${liveCount} live</span></div>
    <div class="row-title">Native Backmux messaging across local &amp; linked machines</div>
  </div>`;
  html += peers.map((p) => {
    const mPill = p.local ? `<span class="status-pill">local</span>` : `<span class="status-pill pill-info">@${esc(p.machine)}</span>`;
    return `<div class="row ${chatState.selectedAddr === p.address ? "selected" : ""}" data-chat-addr="${esc(p.address)}">
      <div class="row-top"><span class="row-id">${esc(p.address)}</span>${mPill}</div>
      <div class="row-title">${esc(p.harness || p.kind || "process")} · ${esc(p.status || "running")}</div>
      <div class="row-meta">
        ${p.messaging ? `<span class="status-pill pill-live">msg</span>` : ""}
        ${p.cwd ? `<span class="mono muted">${esc(p.cwd)}</span>` : ""}
      </div>
    </div>`;
  }).join("");
  if (!peers.length) {
    html += `<div class="row muted">No live agents or processes discovered yet. Press Ctrl-Space / in Backmux to launch a native agent.</div>`;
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
  if (!msgs.length) return `<div class="muted">No chat messages yet.</div>`;
  return msgs.map((m) => {
    const to = Array.isArray(m.to) ? m.to.join(", ") : "";
    return `<div class="prose-block" style="margin-bottom:8px">
      <div class="row-top"><span class="mono"><b>${esc(m.from || "?")}</b> → ${esc(to || ":user")}</span><span class="muted mono">${esc(fmtTime(m.ts_ms))}</span></div>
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
  const targetOptions = [":user"].concat(chatState.peers.filter((p) => p.status !== "ended").map((p) => p.address));
  const unavailable = Boolean(chatState.selectedAddr && !targetOptions.includes(chatState.selectedAddr));
  const selectedTarget = unavailable ? "" : (chatState.selectedAddr || targetOptions[1] || ":user");
  const endedOpt = unavailable ? `<option value="" selected disabled>${esc(chatState.selectedAddr)} (ended)</option>` : "";
  const endedWarn = unavailable
    ? `<div class="inline-warn">Selected peer ${esc(chatState.selectedAddr)} has ended. Choose an active recipient below before sending.</div>`
    : "";
  root.innerHTML = `<div class="detail-header">
    <h2 class="detail-title">${chatState.selectedAddr ? `Chat · ${esc(chatState.selectedAddr)}` : "Unified Chat &amp; Agents"}</h2>
    <div class="detail-meta muted"><span>Direct native backmux msg across local and linked @machine peers</span></div>
  </div>
  ${readonlyHint()}
  <div id="chat-feed-box" style="margin-bottom:12px">${renderFeedHtml()}</div>
  <div class="action-bar">
    ${endedWarn}
    <div class="row-actions">
      <select id="chat-target" aria-label="Recipient">
        ${endedOpt}${targetOptions.map((t) => `<option value="${esc(t)}" ${t === selectedTarget ? "selected" : ""}>${esc(t)}</option>`).join("")}
      </select>
      <input id="chat-channel" class="mono" placeholder="channel (opt)" value="${esc(chatState.channel)}" style="width:150px">
    </div>
    <textarea id="chat-compose-text" rows="2" placeholder="Send a message via backmux msg…">${esc(chatState.draft)}</textarea>
    <div class="row-actions">
      <button id="btn-chat-send" type="button" class="btn btn-primary" ${!canWrite() || !selectedTarget ? "disabled" : ""}>Send</button>
    </div>
  </div>`;
  const textEl = document.getElementById("chat-compose-text");
  const targetEl = document.getElementById("chat-target");
  const sendBtn = document.getElementById("btn-chat-send");
  textEl.oninput = () => { chatState.draft = textEl.value; };
  targetEl.onchange = () => { sendBtn.disabled = !canWrite() || !targetEl.value; };
  document.getElementById("chat-channel").oninput = (e) => { chatState.channel = e.target.value.trim(); };
  sendBtn.onclick = async () => {
    const target = targetEl.value;
    if (!target) return toast("Select an active recipient first.", true);
    const text = (textEl.value || "").trim();
    if (!text) return toast("Enter a message first.", true);
    try {
      const args = { target, text };
      if (chatState.channel) {
        args.targets = [target];
        delete args.target;
        args.channel = chatState.channel;
      }
      await apiAction("message.send", args);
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
