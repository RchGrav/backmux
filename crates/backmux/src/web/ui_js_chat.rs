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
  recipient: "",
  machineFilter: "",
  channel: "",
  draft: "",
  loading: false,
};

function reachable(p) {
  return p.status === "running" && p.messaging === true;
}

function available(addr) {
  return addr === ":user" || chatState.peers.some((p) => p.address === addr && reachable(p));
}

async function refreshChat(applyDom = true) {
  if (!state.authenticated || chatState.loading) return;
  chatState.loading = true;
  try {
    const [pr, hi] = await Promise.all([
      apiAction("chat.peers", { agents_only: true }),
      apiAction("chat.history", { limit: 100 }),
    ]);
    chatState.peers = (pr.data && pr.data.peers) || [];
    chatState.machines = (pr.data && pr.data.machines) || [];
    chatState.messages = (hi.data && hi.data.messages) || [];
    const badge = document.getElementById("nav-agents-count");
    if (badge) {
      const live = chatState.peers.filter(reachable).length;
      badge.textContent = String(live);
      badge.classList.toggle("hidden", live === 0);
    }
    if (applyDom && state.view === "chat") {
      renderChatList(document.getElementById("list-toolbar"), document.getElementById("list-body"));
      const composer = document.getElementById("chat-compose-text");
      if (!composer || document.activeElement !== composer || !available(chatState.recipient)) {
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
  return chatState.peers.filter((p) => reachable(p) && (!chatState.machineFilter || p.machine === chatState.machineFilter));
}

// Store only the IDs already seen, never message bodies. Incoming messages
// can share the same second with the last hidden message.
function hiddenKey() {
  return "backmux.chat.hidden." + (state.storeScope || state.project);
}

function hiddenIds() {
  try { return new Set(JSON.parse(localStorage.getItem(hiddenKey()) || "[]")); }
  catch (_) { return new Set(); }
}

function setHidden(hide) {
  const ids = hiddenIds();
  for (const m of conversation()) {
    if (hide) ids.add(m.id);
    else ids.delete(m.id);
  }
  try {
    if (ids.size) localStorage.setItem(hiddenKey(), JSON.stringify([...ids]));
    else localStorage.removeItem(hiddenKey());
    updateChatFeed();
  } catch (_) {
    toast("Cannot save Chat preferences in this browser.", true);
  }
}

function conversation() {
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

  const peers = filteredPeers();
  let html = `<div class="row ${chatState.selectedAddr === "" ? "selected" : ""}" data-chat-addr="">
    <div class="row-top"><span class="row-id">All agents</span><span class="status-pill pill-info">${peers.length}</span></div>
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
    html += `<div class="row muted">No live agents found. Press Ctrl-Space / in Backmux to launch a native agent.</div>`;
  }
  body.innerHTML = html;
  body.querySelectorAll("[data-chat-addr]").forEach((el) => {
    el.onclick = () => {
      chatState.selectedAddr = el.getAttribute("data-chat-addr") || "";
      chatState.recipient = chatState.selectedAddr;
      renderChatList(tb, body);
      renderChatDetail(document.getElementById("detail-body"));
    };
  });
}

function renderFeedHtml() {
  const hidden = hiddenIds();
  const messages = conversation();
  const msgs = messages.filter((m) => !hidden.has(m.id));
  const hide = document.getElementById("chat-hide");
  const show = document.getElementById("chat-restore");
  if (hide) hide.disabled = !msgs.length;
  if (show) show.hidden = msgs.length === messages.length;
  if (!msgs.length && messages.length) return '<div class="muted">Earlier messages are hidden in this browser.</div>';
  if (!msgs.length) return `<div class="muted">No chat messages yet.</div>`;
  return msgs.map((m) => {
    const to = Array.isArray(m.to) ? m.to.join(", ") : "";
    return `<div class="prose-block" style="margin-bottom:8px">
      <div class="row-top"><span class="mono"><b>${esc(m.from || "?")}</b> → ${esc(to || ":user")}</span><span class="muted mono">${esc(fmtTime(m.ts_ms))}</span></div>
      <div style="white-space:pre-wrap">${esc(m.text || "")}</div>
      ${canWrite() ? `<button type="button" class="btn btn-sm btn-ghost" data-delete-chat="${esc(m.id)}" data-source="${esc(m.source)}">Delete message…</button>` : ""}
    </div>`;
  }).join("");
}

function updateChatFeed() {
  const box = document.getElementById("chat-feed-box");
  if (!box) return;
  box.innerHTML = renderFeedHtml();
  box.querySelectorAll("[data-delete-chat]").forEach((button) => {
    button.onclick = () => manageHistory({message: button.dataset.deleteChat, source: button.dataset.source});
  });
}

async function manageHistory(single) {
  async function request(args) {
    const hdrs = { "Content-Type": "application/json" };
    if (state.csrfToken) hdrs["X-Backmux-Csrf"] = state.csrfToken;
    const res = await fetch("/api/chat/history/manage", {
      method: "POST", headers: hdrs, body: JSON.stringify(args),
    });
    const body = await res.json();
    if (!res.ok) throw new Error(body.error || "Could not manage Chat history.");
    return body;
  }
  try {
    const { all, peers } = await request(single || {});
    if (single) {
      if (all.count !== 1) return toast("Message unavailable. Refresh Chat.", true);
      if (!window.confirm("Delete this message from Chat history on " + location.host +
        "? This cannot be undone. Other machines, inboxes and recordings are unchanged.")) return;
      await request({ ...single, confirm: all.revision });
      await refreshChat(true);
      return;
    }
    if (!all.count) return toast("No saved Chat history.");
    const dialog = document.createElement("dialog");
    dialog.className = "auth-card";
    dialog.style.color = "var(--text)";
    dialog.innerHTML = `<h1>Delete Chat history</h1>
      <span>All projects on ${esc(location.host)} · Includes hidden messages and local copies of linked chats.</span>
      <select aria-label="Conversation to delete">
        <option value="">Choose a conversation</option>
        ${peers.map((p, i) => `<option value="${i}">${esc(p.peer)} (${p.preview.count})</option>`).join("")}
        <option value="all">All conversations (${all.count})</option>
      </select>
      <span>Other machines, inboxes, and terminal recordings are unchanged. This cannot be undone.</span>
      <div class="row-actions"><button type="button" class="btn" autofocus>Cancel</button>
      <button type="button" class="btn" disabled>Delete messages</button></div>`;
    const select = dialog.querySelector("select");
    const [cancel, remove] = dialog.querySelectorAll("button");
    const current = () => select.value === "all" ? { peer: null, preview: all } : peers[Number(select.value)];
    select.onchange = () => {
      remove.disabled = !select.value;
      remove.textContent = select.value ? `Delete ${current().preview.count} messages` : "Delete messages";
    };
    cancel.onclick = () => dialog.close();
    dialog.onclose = () => dialog.remove();
    remove.onclick = async () => {
      if (!select.value) return;
      const { peer, preview } = current();
      remove.disabled = select.disabled = true;
      dialog.close();
      try {
        const { deleted } = await request({ peer, confirm: preview.revision });
        toast(`Deleted ${deleted} messages from this server.`);
      } catch (err) { toast(err.message, true); }
      await refreshChat(true);
    };
    document.body.appendChild(dialog);
    dialog.showModal();
  } catch (err) { toast(err.message, true); }
}

function renderChatDetail(root) {
  if (!root) return;
  const targetOptions = [":user", ...chatState.peers.filter(reachable).map((p) => p.address)];
  if (!chatState.recipient) chatState.recipient = chatState.selectedAddr || targetOptions[1] || ":user";
  const selectedTarget = chatState.recipient;
  const offline = !available(selectedTarget);
  root.innerHTML = `<div class="detail-header">
    <h2 class="detail-title">${chatState.selectedAddr ? `Chat · ${esc(chatState.selectedAddr)}` : "Unified Chat &amp; Agents"}</h2>
    <div class="detail-meta muted"><span>Chat history on this server spans projects and includes linked machines.</span></div>
  </div>
  ${readonlyHint()}
  <div class="row-actions">
    ${canWrite() ? '<button id="chat-manage" type="button" class="btn btn-sm btn-ghost">Delete history…</button>' : ""}
    <button id="chat-hide" type="button" class="btn btn-sm btn-ghost">Hide earlier messages</button>
    <button id="chat-restore" type="button" class="btn btn-sm btn-ghost" hidden>Show hidden messages</button>
    <span class="muted">This browser only · ${chatState.selectedAddr ? "Selected conversation" : "All conversations"}</span>
  </div>
  <div id="chat-feed-box" style="margin-bottom:12px"></div>
  <div class="action-bar">
    <div class="row-actions">
      <select id="chat-target" aria-label="Recipient">
        ${offline ? '<option value="" disabled selected>Recipient unavailable</option>' : ""}
        ${targetOptions.map((t) => `<option value="${esc(t)}" ${t === selectedTarget ? "selected" : ""}>${esc(t)}</option>`).join("")}
      </select>
      <input id="chat-channel" class="mono" placeholder="channel (opt)" value="${esc(chatState.channel)}" style="width:150px">
    </div>
    <textarea id="chat-compose-text" rows="2" placeholder="Send a message via backmux msg…">${esc(chatState.draft)}</textarea>
    <div class="row-actions">
      <button id="btn-chat-send" type="button" class="btn btn-primary" ${offline || !canWrite() ? "disabled" : ""}>Send</button>
    </div>
  </div>`;
  document.getElementById("chat-manage")?.addEventListener("click", () => manageHistory());
  document.getElementById("chat-hide").onclick = () => setHidden(true);
  document.getElementById("chat-restore").onclick = () => setHidden(false);
  updateChatFeed();
  const textEl = document.getElementById("chat-compose-text");
  document.getElementById("chat-target").onchange = (e) => {
    chatState.recipient = e.target.value;
    document.getElementById("btn-chat-send").disabled = !canWrite() || !available(chatState.recipient);
  };
  textEl.oninput = () => { chatState.draft = textEl.value; };
  document.getElementById("chat-channel").oninput = (e) => { chatState.channel = e.target.value.trim(); };
  document.getElementById("btn-chat-send").onclick = async () => {
    const target = document.getElementById("chat-target").value;
    if (!available(target)) return toast("Select an available recipient.", true);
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
