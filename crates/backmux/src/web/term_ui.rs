//! Default full-screen two-way interactive browser terminal page (`GET /`).
//!
//! Renders the one unified `crates/libth` player `<section data-th-recording ...>`
//! via `th::pinot::web_server::write_live_player_section` in both `PLAYER=1` and
//! `PLAYER=0` builds, wrapped in a thin Backmux auth/session/export host shell.

use super::api::WebState;
use super::auth::Role;
use super::sessions::list_session_json;
use axum::extract::{Query, State};
use axum::http::{header, HeaderMap};
use axum::response::{Html, IntoResponse};
use serde::Deserialize;
use serde_json::Value;

#[derive(Deserialize, Default)]
pub(super) struct TermIndexQuery {
    #[serde(default)]
    session: Option<String>,
}

/// Serves the full-screen unified Pinot live terminal player (`GET /`).
/// Side-effect-free: never spawns a PTY during `GET`.
pub(super) async fn serve_terminal_index(
    State(state): State<WebState>,
    headers: HeaderMap,
    Query(q): Query<TermIndexQuery>,
) -> impl IntoResponse {
    let role = state.auth.session_role(&headers);
    let authed = role.is_some();
    let is_control = role == Some(Role::Operator);
    let sessions: Vec<Value> = if authed {
        let store = state.store_dir.clone();
        let cords = state.cords.clone();
        tokio::task::spawn_blocking(move || list_session_json(&store, &cords.list()))
            .await
            .unwrap_or_default()
    } else {
        Vec::new()
    };

    let active = q
        .session
        .as_deref()
        .and_then(|want| sessions.iter().find(|t| t["id"].as_str() == Some(want)))
        .or_else(|| sessions.iter().find(|t| t["rewind"].as_bool() == Some(true)))
        .or_else(|| sessions.first());
    let active_id = active.and_then(|t| t["id"].as_str()).unwrap_or("").to_owned();
    let legacy_broker = active
        .and_then(|t| t["legacy_broker"].as_bool())
        .unwrap_or(false);
    let linked_remote = active.and_then(|t| t["kind"].as_str()) == Some("linked-remote");
    let ws_url = if authed && !active_id.is_empty() && !legacy_broker && !linked_remote {
        format!("/ws/terminal/{active_id}")
    } else {
        String::new()
    };
    let is_resize_owner = is_control
        && !active_id.is_empty()
        && !state.terms.has_resize_owner(&active_id)
        && !state.cords.has_resize_owner(&active_id);

    let mut player_buf = Vec::new();
    let _ = th::pinot::web_server::write_live_player_section(
        &mut player_buf,
        &ws_url,
        is_control,
        is_resize_owner,
        cfg!(feature = "player"),
    );
    let player_section = String::from_utf8_lossy(&player_buf);

    let sessions_json = serde_json::to_string(&sessions)
        .unwrap_or_else(|_| "[]".into())
        .replace("</", "<\\/");
    let active_id_json = serde_json::to_string(&active_id).unwrap_or_else(|_| "\"\"".into());
    let board_link = if cfg!(feature = "ai") {
        r#"<a href="/board" class="bm-pill-link">Board</a>"#
    } else {
        ""
    };
    let new_shell_btn = if is_control {
        r#"<button id="bm-new-shell" type="button">+ Shell</button>"#
    } else {
        ""
    };
    let auth_hidden = if authed { " hidden" } else { "" };
    let legacy_hidden = if legacy_broker { "" } else { " hidden" };
    let bar_hidden = if authed { "" } else { " hidden" };

    let html = format!(
        r##"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>Backmux Terminal</title>
<style>
@font-face{{font-family:BackmuxMono;src:url(/assets/mono.ttf?v=2) format("truetype");font-display:swap}}
html,body{{margin:0;padding:0;width:100vw;height:100dvh;overflow:hidden;background:#080a0c;color:#e6edf3;font-family:BackmuxMono,ui-monospace,SFMono-Regular,Menlo,Consolas,monospace}}
body>[data-th-recording]{{width:100vw;height:100dvh;max-height:none}}
#auth-gate{{position:fixed;inset:0;display:flex;align-items:center;justify-content:center;background:#080a0c;z-index:40}}
#auth-gate.hidden,#bm-host-bar.hidden,#legacy-banner.hidden{{display:none}}
.auth-card{{width:min(380px,92vw);background:#121721;border:1px solid #2b3545;border-radius:12px;padding:24px;box-shadow:0 16px 40px rgba(0,0,0,.5)}}
.auth-card h1{{margin:0 0 8px;font-size:18px}}
.auth-card p{{margin:0 0 14px;font-size:13px;color:#9fb0c6}}
.auth-card input{{width:100%;box-sizing:border-box;padding:9px 11px;border-radius:7px;border:1px solid #334155;background:#080a0c;color:#e6edf3;font:inherit;margin-bottom:12px}}
.auth-card button{{background:#2563eb;color:#fff;border:0;border-radius:7px;padding:8px 16px;font:inherit;cursor:pointer}}
.err{{color:#f87171;font-size:12px;margin-bottom:10px}}
#bm-host-bar{{position:fixed;top:8px;right:10px;z-index:30;display:flex;gap:6px;align-items:center;background:rgba(12,16,23,.82);border:1px solid rgba(148,163,184,.28);border-radius:8px;padding:4px 6px;backdrop-filter:blur(6px);font-size:12px}}
#bm-host-bar select,#bm-host-bar button,.bm-pill-link{{background:#161d29;color:#e6edf3;border:1px solid #334155;border-radius:5px;padding:3px 7px;font:inherit;font-size:11px;cursor:pointer;text-decoration:none}}
#legacy-banner{{position:fixed;left:50%;top:48px;transform:translateX(-50%);z-index:35;background:#3b2608;color:#fde68a;border:1px solid #92400e;border-radius:8px;padding:10px 16px;font-size:12px;max-width:min(560px,90vw);text-align:center}}
</style>
</head>
<body data-th-standalone>
<div id="auth-gate" class="{auth_hidden}" role="dialog" aria-labelledby="auth-title">
  <form id="auth-form" class="auth-card">
    <h1 id="auth-title">Backmux Terminal</h1>
    <p>Enter your operator or viewer token to connect to live terminals.</p>
    <p style="font-size:11px;color:#7f92ab">Run "backmux web open" (or "backmux web link" / "backmux web token" over SSH) to sign in.</p>
    <input id="auth-token" type="password" autocomplete="current-password" required placeholder="Access token">
    <div id="auth-error" class="err"></div>
    <button type="submit">Connect</button>
  </form>
</div>
<div id="bm-host-bar" class="{bar_hidden}">
  <select id="bm-sessions" aria-label="Session"></select>
  {new_shell_btn}
  <select id="bm-export" aria-label="Export"><option value="">Export…</option></select>
  {board_link}
</div>
<div id="legacy-banner" class="{legacy_hidden}">This session runs on a pre-upgrade broker without a live Pinot observer socket (rewind and browser attach unavailable). Start a new shell with + Shell.</div>
{player_section}
<script>
(() => {{
  const authed = {authed};
  const isControl = {is_control};
  const sessions = {sessions_json};
  const activeId = {active_id_json};
  const sel = document.getElementById('bm-sessions');
  const expSel = document.getElementById('bm-export');
  const newBtn = document.getElementById('bm-new-shell');
  const errEl = document.getElementById('auth-error');

  const m = location.hash.match(/login=([^&]+)/);
  if (m) {{
    history.replaceState(null, '', location.pathname + location.search);
    fetch('/api/auth/exchange', {{
      method: 'POST', headers: {{ 'Content-Type': 'application/json' }},
      body: JSON.stringify({{ code: decodeURIComponent(m[1]) }}),
    }}).then(async (r) => {{
      if (r.ok) {{ location.reload(); return; }}
      const d = await r.json().catch(() => ({{}}));
      errEl.textContent = d.error || 'Sign-in link expired. Run "backmux web open" or paste token.';
    }}).catch(() => {{
      errEl.textContent = 'Cannot reach Backmux web server.';
    }});
    return;
  }}

  const form = document.getElementById('auth-form');
  if (form) {{
    form.onsubmit = async (e) => {{
      e.preventDefault(); errEl.textContent = '';
      const token = document.getElementById('auth-token').value;
      const r = await fetch('/api/auth/login', {{
        method: 'POST', headers: {{ 'Content-Type': 'application/json' }},
        body: JSON.stringify({{ token }}),
      }});
      if (!r.ok) {{ errEl.textContent = 'Invalid access token.'; return; }}
      location.reload();
    }};
  }}

  if (!authed) return;

  for (const s of sessions) {{
    const opt = document.createElement('option');
    opt.value = s.id;
    opt.textContent = (s.legacy_broker ? '[legacy] ' : '') + (s.name || s.id);
    if (s.id === activeId) opt.selected = true;
    sel.appendChild(opt);
  }}
  sel.onchange = () => {{
    if (sel.value) location.href = '/?session=' + encodeURIComponent(sel.value);
  }};

  async function spawnShell() {{
    const r = await fetch('/api/terminals', {{
      method: 'POST', headers: {{ 'Content-Type': 'application/json' }},
      body: JSON.stringify({{ rows: 30, cols: 120 }}),
    }});
    const d = await r.json().catch(() => ({{}}));
    if (d.session_id) location.href = '/?session=' + encodeURIComponent(d.session_id);
  }}
  if (newBtn) newBtn.onclick = spawnShell;
  if (sessions.length === 0 && isControl) {{ spawnShell(); return; }}

  if (activeId) {{
    fetch('/api/terminal/' + encodeURIComponent(activeId) + '/export?format=capabilities')
      .then((r) => r.ok ? r.json() : null)
      .then((caps) => {{
        if (!caps) return;
        for (const [k, label] of [['pinot','Pinot (.pinot)'],['archive','Archive'],['log','Output Log (.log)'],['text','Plain Text (.txt)'],['html','HTML Player'],['video','Video (MP4)']]) {{
          if (caps[k]) {{
            const o = document.createElement('option');
            o.value = k; o.textContent = label;
            expSel.appendChild(o);
          }}
        }}
      }}).catch(() => {{}});
    expSel.onchange = () => {{
      const fmt = expSel.value; expSel.value = '';
      if (fmt) location.href = '/api/terminal/' + encodeURIComponent(activeId) + '/export?format=' + encodeURIComponent(fmt);
    }};
  }}
}})();
</script>
</body>
</html>
"##
    );
    (
        [
            (header::CACHE_CONTROL, "no-store"),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
            (header::X_FRAME_OPTIONS, "SAMEORIGIN"),
        ],
        Html(html),
    )
}
