//! Embedded HTML shell for the Backmux web application.
// Show progress even while the external stylesheet or script is in flight.
// Start ordinary session checks alongside those downloads. A sign-in link
// must exchange its code first so the request includes the new cookie.
macro_rules! dashboard {
    ($body:literal) => {
        concat!(r##"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>Backmux</title>
<style>
body { margin:0; background:#121417; color:#e6ebf2 }
.hidden { display:none !important }
#startup { display:grid; min-height:100vh; place-content:center; gap:12px; font:16px system-ui }
#startup a { color:#39bfd6 }
</style>
</head>
<body>
<div id="startup">
  <strong>Backmux</strong>
  <span id="startup-status" role="status">Opening dashboard…</span>
  <a href="" id="startup-retry" hidden>Try again</a>
  <noscript>Enable JavaScript to open the dashboard.</noscript>
</div>
<script>
const startupStatus = document.getElementById("startup-status");
const startupRetry = document.getElementById("startup-retry");
const slowStartup = setTimeout(() => {
  startupStatus.textContent = "Still waiting for " + location.host + "…";
  startupRetry.hidden = false;
}, 3000);
window.dashboardStartup = {
  session: location.hash.startsWith("#login=") ? null :
    fetch("/api/auth/session").catch(() => null),
  finish(error) {
    clearTimeout(slowStartup);
    if (error) {
      startupStatus.textContent = "Could not load the dashboard from " + location.host + ".";
      startupRetry.hidden = false;
    } else {
      document.getElementById("startup").remove();
    }
  }
};
</script>
<link rel="stylesheet" href="/app.css">
"##, $body)
    };
}

#[cfg(feature = "ai")]
pub(super) const INDEX_HTML: &str = dashboard!(r##"<div id="auth-gate" class="auth-gate hidden" role="dialog" aria-labelledby="auth-title">
  <div class="auth-card">
    <h1 id="auth-title">Backmux</h1>
    <p id="auth-project" class="mono muted"></p>
    <form id="spake2-form" class="hidden">
      <p class="muted">Sign in with your Backmux password (zero-knowledge SPAKE2+).</p>
      <label for="auth-password">Password</label>
      <input id="auth-password" type="password" autocomplete="current-password" required placeholder="Password">
      <div class="row-actions"><button type="submit" class="btn btn-primary">Sign in</button></div>
    </form>
    <div class="row-actions" style="margin:8px 0">
      <button id="btn-passkey-login" type="button" class="btn btn-primary hidden">Sign in with Passkey</button>
      <a id="btn-oidc-login" class="btn btn-ghost hidden" style="text-decoration:none" href="/api/auth/oauth/start?return_to=/board">Continue with SSO</a>
    </div>
    <details id="token-fallback">
      <summary class="muted" style="font-size:12px;cursor:pointer;margin-bottom:6px">Access token</summary>
      <form id="auth-form">
        <p class="muted" style="font-size:12px">Run "backmux web open" (or "backmux web link" / "backmux web token" over SSH) to sign in.</p>
        <label for="auth-token">Access token</label>
        <input id="auth-token" type="password" autocomplete="current-password" required placeholder="Paste token">
        <div class="row-actions"><button type="submit" class="btn btn-primary">Sign in</button></div>
      </form>
    </details>
    <div id="auth-error" class="inline-err hidden" role="alert"></div>
  </div>
</div>

<div id="app" class="app-shell hidden">
  <header class="topbar" role="banner">
    <div class="topbar-left">
      <span class="brand">Backmux</span>
      <a href="/" class="btn btn-ghost btn-sm" style="text-decoration:none">Terminal</a>
      <select id="project-switcher" class="mono project-select" aria-label="Switch active project" title="Switch active project"></select>
      <button id="btn-add-project" type="button" class="btn btn-ghost btn-sm" title="Register a local project directory">+ Project</button>
      <span id="project-badge" class="mono project-badge">loading…</span>
      <span id="supervisor-badge" class="status-pill muted">Checking…</span>
      <button id="proposal-badge" type="button" class="status-pill pill-warn hidden" title="Review proposals awaiting approval"></button>
    </div>
    <div class="topbar-right">
      <span id="conn-badge" class="status-pill" aria-live="polite">○ Connecting</span>
      <span id="role-badge" class="status-pill muted"></span>
      <input id="global-search" type="search" class="top-search" placeholder="Search issues…" aria-label="Search issues">
      <button id="btn-new-issue" type="button" class="btn btn-primary btn-sm">+ Issue</button>
      <button id="btn-add-passkey" type="button" class="btn btn-ghost btn-sm" title="Register a FIDO2 passkey">+ Passkey</button>
      <button id="btn-logout" type="button" class="btn btn-ghost btn-sm" title="Sign out">Sign out</button>
    </div>
  </header>

  <div class="workspace">
    <nav class="nav-rail" aria-label="Primary views">
      <button type="button" class="nav-item active" data-view="today">Today</button>
      <button type="button" class="nav-item" data-view="review">Review <span id="nav-review-count" class="badge hidden">0</span></button>
      <button type="button" class="nav-item" data-view="live">Live <span id="nav-live-count" class="badge hidden">0</span></button>
      <button type="button" class="nav-item" data-view="chat">Chat &amp; Agents <span id="nav-agents-count" class="badge hidden">0</span></button>
      <button type="button" class="nav-item" data-view="issues">Todo issues</button>
      <button type="button" class="nav-item" data-view="coins">Agents &amp; Coins <span id="nav-coins-count" class="badge hidden">0</span></button>
      <button type="button" class="nav-item" data-view="history">History</button>
      <button type="button" class="nav-item" data-view="ops">Operations</button>
    </nav>

    <section class="list-pane" id="list-pane" aria-label="Work list">
      <div id="new-updates-bar" class="updates-bar hidden" role="status" aria-live="polite">
        <span id="new-updates-text"></span>
        <button id="btn-apply-updates" type="button" class="btn btn-sm btn-primary">Apply updates</button>
      </div>
      <div id="list-toolbar" class="list-toolbar"></div>
      <div id="list-body" class="list-body" role="listbox" aria-label="Items"></div>
    </section>

    <div class="resizer" id="pane-resizer" role="separator" aria-orientation="vertical" aria-label="Resize work list"></div>

    <main class="detail-pane" id="detail-pane" aria-label="Selected item details">
      <div class="mobile-back-bar">
        <button id="btn-mobile-back" type="button" class="btn btn-sm btn-ghost">← Back</button>
      </div>
      <div id="detail-body" class="detail-body"></div>
    </main>
  </div>
</div>

<div id="modal-root" class="modal-backdrop hidden" role="dialog" aria-modal="true"></div>
<div id="toast-root" class="toast-root" aria-live="polite"></div>
<script src="/spake2.js"></script>
<script src="/app.js"></script>
</body>
</html>
"##);

#[cfg(not(feature = "ai"))]
pub(super) const INDEX_HTML: &str = dashboard!(r##"<div id="auth-gate" class="auth-gate hidden" role="dialog" aria-labelledby="auth-title">
  <form id="auth-form" class="auth-card">
    <h1 id="auth-title">Backmux</h1>
    <p class="muted">Enter your operator or read-only viewer token to inspect terminals and recordings.</p>
    <p class="muted" style="font-size:12px">Run "backmux web open" (or "backmux web link" / "backmux web token" over SSH) to sign in.</p>
    <p id="auth-project" class="mono muted"></p>
    <label for="auth-token">Access token</label>
    <input id="auth-token" type="password" autocomplete="current-password" required placeholder="Paste token">
    <div id="auth-error" class="inline-err hidden" role="alert"></div>
    <div class="row-actions">
      <button type="submit" class="btn btn-primary">Sign in</button>
    </div>
  </form>
</div>

<div id="app" class="app-shell hidden">
  <header class="topbar" role="banner">
    <div class="topbar-left">
      <span class="brand">Backmux</span>
      <a href="/" class="btn btn-ghost btn-sm" style="text-decoration:none">Terminal</a>
      <select id="project-switcher" class="mono project-select" aria-label="Switch active project" title="Switch active project"></select>
      <button id="btn-add-project" type="button" class="btn btn-ghost btn-sm" title="Register a local project directory">+ Project</button>
      <span id="project-badge" class="mono project-badge">loading…</span>
    </div>
    <div class="topbar-right">
      <span id="conn-badge" class="status-pill" aria-live="polite">○ Connecting</span>
      <span id="role-badge" class="status-pill muted"></span>
      <button id="btn-logout" type="button" class="btn btn-ghost btn-sm" title="Sign out">Sign out</button>
    </div>
  </header>

  <div class="workspace">
    <nav class="nav-rail" aria-label="Primary views">
      <button type="button" class="nav-item active" data-view="live">Terminals <span id="nav-live-count" class="badge hidden">0</span></button>
      <button type="button" class="nav-item" data-view="history">History</button>
      <button type="button" class="nav-item" data-view="ops">Server</button>
    </nav>

    <section class="list-pane" id="list-pane" aria-label="Terminal list">
      <div id="new-updates-bar" class="updates-bar hidden" role="status" aria-live="polite">
        <span id="new-updates-text"></span>
        <button id="btn-apply-updates" type="button" class="btn btn-sm btn-primary">Apply updates</button>
      </div>
      <div id="list-toolbar" class="list-toolbar"></div>
      <div id="list-body" class="list-body" role="listbox" aria-label="Items"></div>
    </section>

    <div class="resizer" id="pane-resizer" role="separator" aria-orientation="vertical" aria-label="Resize list"></div>

    <main class="detail-pane" id="detail-pane" aria-label="Selected item details">
      <div class="mobile-back-bar">
        <button id="btn-mobile-back" type="button" class="btn btn-sm btn-ghost">← Back</button>
      </div>
      <div id="detail-body" class="detail-body"></div>
    </main>
  </div>
</div>

<div id="modal-root" class="modal-backdrop hidden" role="dialog" aria-modal="true"></div>
<div id="toast-root" class="toast-root" aria-live="polite"></div>
<script src="/app.js"></script>
</body>
</html>
"##);
