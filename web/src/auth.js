import { $, el, button } from './ui'

const encode = (b) =>
  btoa(String.fromCharCode(...new Uint8Array(b)))
    .replaceAll('+', '-')
    .replaceAll('/', '_')
    .replace(/=+$/, '')
const decode = (s) =>
  Uint8Array.from(atob(s.replaceAll('-', '+').replaceAll('_', '/')), (c) => c.charCodeAt(0))

async function passkey(api) {
  const challenge = await api.auth('webauthn/login/start', {})
  const result = await navigator.credentials.get({
    publicKey: {
      challenge: decode(challenge.challenge),
      rpId: challenge.rpId,
      allowCredentials: (challenge.allowCredentials || []).map((c) => ({ type: c.type, id: decode(c.id) })),
    },
  })
  const response = result?.response
  if (!response) throw Error('Passkey sign-in was cancelled.')
  await api.auth('webauthn/login/finish', {
    challenge: challenge.challenge,
    credential_id: encode(result.rawId),
    client_data_json: encode(response.clientDataJSON),
    authenticator_data: encode(response.authenticatorData),
    signature: encode(response.signature),
  })
}

export async function authenticate(api) {
  const code = new URLSearchParams(location.hash.slice(1)).get('login')
  if (code) {
    history.replaceState(null, '', location.pathname + location.search)
    try {
      await api.auth('exchange', { code })
    } catch (error) {
      return login(api, 'The sign-in link failed. Request a new link or sign in below. ' + error.message)
    }
  }
  const session = await api.session()
  if (session.authenticated) return session
  await login(api)
}

async function login(api, reason = '') {
  const root = $('#desktop')
  root.innerHTML = `<section class="intro login">
    <div class="mark">›_</div><h1>Sign in to Backmux</h1>
    <p role="alert"></p>
    <form id="spake2-form" hidden><label>Password<input type="password" autocomplete="current-password" required></label>
      <button class="primary">Sign in</button></form>
    <button id="passkey" hidden>Use a passkey</button>
    <a hidden>Continue with SSO</a>
    <details><summary>Access token</summary>
      <form id="auth-form"><label>Token<input type="password" autocomplete="off" required></label>
      <button>Connect</button></form>
    </details>
    <p>On the server, run <code>backmux web open</code> to open a signed-in browser or <code>backmux web link</code> for a one-time link. Keep that link private.</p>
  </section>`
  const notice = $('[role=alert]')
  notice.textContent = reason
  const run = async (node, task) => {
    if (node.disabled) return
    node.disabled = true
    notice.textContent = 'Signing in…'
    try {
      await task()
      location.reload()
    } catch (error) {
      notice.textContent = error.message || 'Sign-in failed. Try again.'
    } finally {
      node.disabled = false
    }
  }
  for (const id of ['#auth-form', '#spake2-form']) {
    const form = $(id)
    form.onsubmit = (event) => {
      event.preventDefault()
      const value = $('input', form).value
      $('input', form).value = ''
      run($('button', form), () =>
        id === '#auth-form' ? api.auth('login', { token: value }) : window.bmSpake2Client.login(value, ''),
      )
    }
  }
  try {
    const methods = await api.auth('methods')
    $('#spake2-form').hidden = !methods.password
    $('#passkey').hidden = !methods.passkey || !navigator.credentials
    $('#passkey').onclick = () => run($('#passkey'), () => passkey(api))
    $('.login a').href = api.sso
    $('.login a').hidden = !methods.oidc
    $('details').open = !methods.password && $('#passkey').hidden && !methods.oidc
    if (methods.require_2fa) notice.textContent = 'Use your passkey to complete sign-in.'
  } catch (error) {
    notice.textContent = error.message
    notice.after(button('Retry', () => location.reload()))
  }
}

export function startupError(error) {
  const root = $('#desktop')
  const card = el('section', undefined, 'intro')
  card.append(
    el('h1', 'Could not open Backmux'),
    el('p', error.message),
    button('Retry', () => location.reload()),
  )
  root.replaceChildren(card)
}
