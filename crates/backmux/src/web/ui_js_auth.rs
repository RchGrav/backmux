//! Browser auth helpers for `/board`: `SPAKE2+` password login, WebAuthn
//! passkey sign-in & registration, OIDC SSO link, and `X-Backmux-Csrf` header injection.
pub(super) const JS_AUTH: &str = r##"(() => {
"use strict";
const b64uEnc = (buf) => {
  const bytes = buf instanceof Uint8Array ? buf : new Uint8Array(buf);
  let s = ""; for (let i = 0; i < bytes.length; i++) s += String.fromCharCode(bytes[i]);
  return btoa(s).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
};
const b64uDec = (s) => {
  const pad = "=".repeat((4 - (s.length % 4)) % 4);
  const bin = atob(s.replace(/-/g, "+").replace(/_/g, "/") + pad);
  const out = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i);
  return out;
};

function csrfHeaders(extra = {}) {
  const tok = window.BM && window.BM.state && window.BM.state.csrfToken;
  return tok ? { ...extra, "X-Backmux-Csrf": tok } : { ...extra };
}

async function loginWithPasskey() {
  if (!navigator.credentials || !navigator.credentials.get) {
    throw new Error("Passkeys are not supported by this browser.");
  }
  const r1 = await fetch("/api/auth/webauthn/login/start", { method: "POST", headers: csrfHeaders() });
  const opt = await r1.json().catch(() => ({}));
  if (!r1.ok) throw new Error(opt.error || "Passkey login unavailable.");
  const assertion = await navigator.credentials.get({
    publicKey: {
      challenge: b64uDec(opt.challenge),
      rpId: opt.rpId,
      allowCredentials: (opt.allowCredentials || []).map((c) => ({ type: c.type, id: b64uDec(c.id) })),
      userVerification: "preferred",
    },
  });
  const r2 = await fetch("/api/auth/webauthn/login/finish", {
    method: "POST",
    headers: csrfHeaders({ "Content-Type": "application/json" }),
    body: JSON.stringify({
      challenge: opt.challenge,
      credential_id: b64uEnc(assertion.rawId),
      client_data_json: b64uEnc(assertion.response.clientDataJSON),
      authenticator_data: b64uEnc(assertion.response.authenticatorData),
      signature: b64uEnc(assertion.response.signature),
    }),
  });
  const d2 = await r2.json().catch(() => ({}));
  if (!r2.ok) throw new Error(d2.error || "Passkey verification failed.");
  return d2;
}

async function registerPasskey(label) {
  if (!navigator.credentials || !navigator.credentials.create) {
    throw new Error("Passkeys are not supported by this browser.");
  }
  const r1 = await fetch("/api/auth/webauthn/register/start", {
    method: "POST",
    headers: csrfHeaders({ "Content-Type": "application/json" }),
    body: JSON.stringify({ label: label || "Browser Passkey" }),
  });
  const opt = await r1.json().catch(() => ({}));
  if (!r1.ok) throw new Error(opt.error || "Passkey registration requires verified sign-in.");
  const cred = await navigator.credentials.create({
    publicKey: {
      challenge: b64uDec(opt.challenge),
      rp: opt.rp,
      user: { ...opt.user, id: b64uDec(opt.user.id) },
      pubKeyCredParams: opt.pubKeyCredParams,
      authenticatorSelection: { userVerification: "preferred" },
      attestation: "none",
    },
  });
  const r2 = await fetch("/api/auth/webauthn/register/finish", {
    method: "POST",
    headers: csrfHeaders({ "Content-Type": "application/json" }),
    body: JSON.stringify({
      challenge: opt.challenge,
      client_data_json: b64uEnc(cred.response.clientDataJSON),
      attestation_object: b64uEnc(cred.response.attestationObject),
      label: label || "Browser Passkey",
    }),
  });
  const d2 = await r2.json().catch(() => ({}));
  if (!r2.ok) throw new Error(d2.error || "Failed to save passkey.");
  return d2;
}

async function wireAuthGate(BM) {
  const errFn = (msg) => BM.showAuthGate(msg);
  const methods = await fetch("/api/auth/methods").then((r) => r.ok ? r.json() : {}).catch(() => ({}));
  const pwForm = document.getElementById("spake2-form");
  const passBtn = document.getElementById("btn-passkey-login");
  const ssoLink = document.getElementById("btn-oidc-login");
  const addPkBtn = document.getElementById("btn-add-passkey");
  const tokenDetails = document.getElementById("token-fallback");

  if (pwForm) {
    pwForm.classList.toggle("hidden", !methods.password);
    pwForm.onsubmit = async (e) => {
      e.preventDefault();
      try {
        const pw = document.getElementById("auth-password").value;
        const body = await window.bmSpake2Client.login(pw, BM.state.csrfToken);
        BM.state.authenticated = true;
        BM.state.role = body.role;
        BM.state.csrfToken = body.csrf_token || BM.state.csrfToken;
        BM.state.authOrigin = body.auth_origin || "verified-operator";
        document.getElementById("auth-password").value = "";
        BM.showApp();
      } catch (err) {
        errFn(err.message || "Invalid password.");
      }
    };
  }
  if (passBtn) {
    passBtn.classList.toggle("hidden", !methods.passkey);
    passBtn.onclick = async () => {
      try {
        const body = await loginWithPasskey();
        BM.state.authenticated = true;
        BM.state.role = body.role;
        BM.state.csrfToken = body.csrf_token || BM.state.csrfToken;
        BM.state.authOrigin = body.auth_origin || "verified-operator";
        BM.showApp();
      } catch (err) {
        errFn(err.message || "Passkey login failed.");
      }
    };
  }
  if (ssoLink) {
    ssoLink.classList.toggle("hidden", !methods.oidc);
    ssoLink.href = "/api/auth/oauth/start?return_to=" + encodeURIComponent(location.pathname);
  }
  if (tokenDetails && !methods.password && !methods.passkey && !methods.oidc) {
    tokenDetails.open = true;
  }
  if (methods.require_2fa && methods.passkey) {
    errFn("Second factor required: click Sign in with Passkey to complete login.");
  }
  if (addPkBtn) {
    addPkBtn.onclick = async () => {
      try {
        await registerPasskey("Backmux Passkey");
        BM.toast("Passkey registered.");
      } catch (err) {
        BM.toast(err.message, true);
      }
    };
  }
}

window.BM_AUTH = { csrfHeaders, loginWithPasskey, registerPasskey, wireAuthGate };
})();
"##;
