//! Embedded pure-JS RFC 9383 `SPAKE2+-P256-SHA256-HKDF-SHA256-HMAC-SHA256`
//! + RFC 8439 `ChaCha20-Poly1305` client (`GET /spake2.js`).
//!
//! Zero external CDN dependencies; works identically in browsers and Node tests.

#[cfg(test)]
pub(crate) const NODE_LOAD_EXPR: &str =
    "(() => { const m = { exports: {} }; (new Function('module', 'exports', require('fs').readFileSync(process.env.SPAKE2_JS_PATH || '/dev/stdin', 'utf8')))(m, m.exports); return m.exports; })()";

pub const SPAKE2P_JS: &str = r##"(function (root) {
"use strict";
const P = 0xffffffff00000001000000000000000000000000ffffffffffffffffffffffffn;
const N = 0xffffffff00000000ffffffffffffffffbce6faada7179e84f3b9cac2fc632551n;
const B = 0x5ac635d8aa3a93e7b3ebbd55769886bc651d06b0cc53b0f63bce3c3e27d2604bn;
const G = [
  0x6b17d1f2e12c4247f8bce6e563a440f277037d812deb33a0f4a13945d898c296n,
  0x4fe342e2fe1a7f9b8ee7eb4a7c0f9e162bce33576b315ececbb6406837bf51f5n,
  1n,
];
const INF = [0n, 1n, 0n];
const M_HEX = "02886e2f97ace46e55ba9dd7242579f2993b64e16ef3dcab95afd497333d8fa12f";
const N_HEX = "03d8bbd6c639c62937b04d997f38c3770719c629d7014d49a24b4f98baa1292b49";
const CTX = utf8("backmux-web-spake2p-v1");
const ID_P = utf8("backmux-web-client");
const ID_V = utf8("backmux-web-server");

function utf8(s) {
  return new TextEncoder().encode(s);
}
function mod(a, m) {
  const r = a % m;
  return r >= 0n ? r : r + m;
}
function powMod(b, e, m) {
  let r = 1n;
  b = mod(b, m);
  while (e > 0n) {
    if (e & 1n) r = (r * b) % m;
    b = (b * b) % m;
    e >>= 1n;
  }
  return r;
}
function invP(a) { return powMod(a, P - 2n, P); }
function hex(u8) { return Array.from(u8, (b) => b.toString(16).padStart(2, "0")).join(""); }
function unhex(s) {
  const out = new Uint8Array(s.length / 2);
  for (let i = 0; i < out.length; i++) out[i] = parseInt(s.slice(i * 2, i * 2 + 2), 16);
  return out;
}
function biToBe(n, len) {
  const h = n.toString(16).padStart(len * 2, "0");
  return unhex(h);
}
function beToBi(u8) { return BigInt("0x" + (hex(u8) || "0")); }
function cat(...arrs) {
  let len = 0; for (const a of arrs) len += a.length;
  const out = new Uint8Array(len); let o = 0;
  for (const a of arrs) { out.set(a, o); o += a.length; }
  return out;
}
function randBytes(n) {
  const out = new Uint8Array(n);
  if (globalThis.crypto && globalThis.crypto.getRandomValues) globalThis.crypto.getRandomValues(out);
  else {
    const c = require("crypto");
    out.set(c.randomBytes(n));
  }
  return out;
}
function ctEq(a, b) {
  if (a.length !== b.length) return false;
  let d = 0; for (let i = 0; i < a.length; i++) d |= a[i] ^ b[i];
  return d === 0;
}

// --- Pure-JS SHA-256, HMAC-SHA256, HKDF-SHA256, PBKDF2-HMAC-SHA256 ---
const K256 = new Uint32Array([
  0x428a2f98,0x71374491,0xb5c0fbcf,0xe9b5dba5,0x3956c25b,0x59f111f1,0x923f82a4,0xab1c5ed5,
  0xd807aa98,0x12835b01,0x243185be,0x550c7dc3,0x72be5d74,0x80deb1fe,0x9bdc06a7,0xc19bf174,
  0xe49b69c1,0xefbe4786,0x0fc19dc6,0x240ca1cc,0x2de92c6f,0x4a7484aa,0x5cb0a9dc,0x76f988da,
  0x983e5152,0xa831c66d,0xb00327c8,0xbf597fc7,0xc6e00bf3,0xd5a79147,0x06ca6351,0x14292967,
  0x27b70a85,0x2e1b2138,0x4d2c6dfc,0x53380d13,0x650a7354,0x766a0abb,0x81c2c92e,0x92722c85,
  0xa2bfe8a1,0xa81a664b,0xc24b8b70,0xc76c51a3,0xd192e819,0xd6990624,0xf40e3585,0x106aa070,
  0x19a4c116,0x1e376c08,0x2748774c,0x34b0bcb5,0x391c0cb3,0x4ed8aa4a,0x5b9cca4f,0x682e6ff3,
  0x748f82ee,0x78a5636f,0x84c87814,0x8cc70208,0x90befffa,0xa4506ceb,0xbef9a3f7,0xc67178f2,
]);
function rotr(x, n) { return (x >>> n) | (x << (32 - n)); }
function sha256(msg) {
  const l = msg.length;
  const padLen = ((l + 9 + 63) & ~63);
  const buf = new Uint8Array(padLen);
  buf.set(msg); buf[l] = 0x80;
  const dv = new DataView(buf.buffer);
  dv.setUint32(padLen - 8, Math.floor((l * 8) / 0x100000000));
  dv.setUint32(padLen - 4, (l * 8) >>> 0);
  let h0=0x6a09e667,h1=0xbb67ae85,h2=0x3c6ef372,h3=0xa54ff53a,h4=0x510e527f,h5=0x9b05688c,h6=0x1f83d9ab,h7=0x5be0cd19;
  const w = new Uint32Array(64);
  for (let off = 0; off < padLen; off += 64) {
    for (let i = 0; i < 16; i++) w[i] = dv.getUint32(off + i * 4);
    for (let i = 16; i < 64; i++) {
      const s0 = rotr(w[i-15],7) ^ rotr(w[i-15],18) ^ (w[i-15]>>>3);
      const s1 = rotr(w[i-2],17) ^ rotr(w[i-2],19) ^ (w[i-2]>>>10);
      w[i] = (w[i-16] + s0 + w[i-7] + s1) >>> 0;
    }
    let a=h0,b=h1,c=h2,d=h3,e=h4,f=h5,g=h6,h=h7;
    for (let i = 0; i < 64; i++) {
      const S1 = rotr(e,6)^rotr(e,11)^rotr(e,25), ch = (e&f)^((~e)&g);
      const t1 = (h + S1 + ch + K256[i] + w[i]) >>> 0;
      const S0 = rotr(a,2)^rotr(a,13)^rotr(a,22), maj = (a&b)^(a&c)^(b&c);
      const t2 = (S0 + maj) >>> 0;
      h=g;g=f;f=e;e=(d+t1)>>>0;d=c;c=b;b=a;a=(t1+t2)>>>0;
    }
    h0=(h0+a)>>>0;h1=(h1+b)>>>0;h2=(h2+c)>>>0;h3=(h3+d)>>>0;
    h4=(h4+e)>>>0;h5=(h5+f)>>>0;h6=(h6+g)>>>0;h7=(h7+h)>>>0;
  }
  const out = new Uint8Array(32); const ov = new DataView(out.buffer);
  [h0,h1,h2,h3,h4,h5,h6,h7].forEach((v, i) => ov.setUint32(i * 4, v));
  return out;
}
function hmacSha256(key, msg) {
  let k = key.length > 64 ? sha256(key) : key;
  const ipad = new Uint8Array(64), opad = new Uint8Array(64);
  for (let i = 0; i < 64; i++) { const b = k[i] || 0; ipad[i] = b ^ 0x36; opad[i] = b ^ 0x5c; }
  return sha256(cat(opad, sha256(cat(ipad, msg))));
}
function hkdfExpand(prk, info, len) {
  const out = new Uint8Array(len); let t = new Uint8Array(0), o = 0, ctr = 1;
  while (o < len) {
    t = hmacSha256(prk, cat(t, info, new Uint8Array([ctr++])));
    const take = Math.min(32, len - o); out.set(t.subarray(0, take), o); o += take;
  }
  return out;
}
function hkdfSha256(salt, ikm, info, len) {
  return hkdfExpand(hmacSha256(salt.length ? salt : new Uint8Array(32), ikm), info, len);
}
function pbkdf2Sync(pwBytes, salt, iters, dkLen) {
  const blocks = Math.ceil(dkLen / 32), out = new Uint8Array(blocks * 32);
  for (let b = 1; b <= blocks; b++) {
    const blk = new Uint8Array(4); new DataView(blk.buffer).setUint32(0, b);
    let u = hmacSha256(pwBytes, cat(salt, blk)), t = new Uint8Array(u);
    for (let i = 1; i < iters; i++) { u = hmacSha256(pwBytes, u); for (let j = 0; j < 32; j++) t[j] ^= u[j]; }
    out.set(t, (b - 1) * 32);
  }
  return out.subarray(0, dkLen);
}
async function pbkdf2Async(pwBytes, salt, iters, dkLen) {
  if (globalThis.crypto && globalThis.crypto.subtle) {
    const km = await globalThis.crypto.subtle.importKey("raw", pwBytes, "PBKDF2", false, ["deriveBits"]);
    const bits = await globalThis.crypto.subtle.deriveBits({ name: "PBKDF2", hash: "SHA-256", salt, iterations: iters }, km, dkLen * 8);
    return new Uint8Array(bits);
  }
  return pbkdf2Sync(pwBytes, salt, iters, dkLen);
}

// --- P-256 Jacobian arithmetic ---
function ptDouble(pt) {
  const [X, Y, Z] = pt; if (Z === 0n || Y === 0n) return INF;
  const Z2 = (Z * Z) % P, M = mod(3n * (X - Z2) * (X + Z2), P);
  const Y2 = (Y * Y) % P, S = mod(4n * X * Y2, P);
  const X3 = mod(M * M - 2n * S, P);
  const Y3 = mod(M * (S - X3) - 8n * Y2 * Y2, P);
  const Z3 = mod(2n * Y * Z, P);
  return [X3, Y3, Z3];
}
function ptAdd(p1, p2) {
  if (p1[2] === 0n) return p2; if (p2[2] === 0n) return p1;
  const z1z1 = (p1[2]*p1[2])%P, z2z2 = (p2[2]*p2[2])%P;
  const u1 = (p1[0]*z2z2)%P, u2 = (p2[0]*z1z1)%P;
  const s1 = (p1[1]*p2[2]%P*z2z2)%P, s2 = (p2[1]*p1[2]%P*z1z1)%P;
  if (u1 === u2) return s1 === s2 ? ptDouble(p1) : INF;
  const h = mod(u2 - u1, P), h2 = (h*h)%P, h3 = (h*h2)%P, r = mod(s2 - s1, P);
  const v = (u1*h2)%P;
  const x3 = mod(r*r - h3 - 2n*v, P);
  const y3 = mod(r*(v - x3) - s1*h3, P);
  const z3 = (p1[2]*p2[2]%P*h)%P;
  return [x3, y3, z3];
}
function ptNeg(p) { return p[2] === 0n ? INF : [p[0], mod(-p[1], P), p[2]]; }
function ptMul(k, pt) {
  let r0 = INF, r1 = pt;
  for (let i = 255; i >= 0; i--) {
    if (((k >> BigInt(i)) & 1n) === 0n) { r1 = ptAdd(r0, r1); r0 = ptDouble(r0); }
    else { r0 = ptAdd(r0, r1); r1 = ptDouble(r1); }
  }
  return r0;
}
function encUncomp(pt) {
  const zi = invP(pt[2]), zi2 = (zi*zi)%P, zi3 = (zi2*zi)%P;
  return cat(new Uint8Array([4]), biToBe((pt[0]*zi2)%P, 32), biToBe((pt[1]*zi3)%P, 32));
}
function decSec1(bytes) {
  if (bytes.length === 65 && bytes[0] === 4) {
    const x = beToBi(bytes.subarray(1, 33)), y = beToBi(bytes.subarray(33, 65));
    if (x >= P || y >= P || mod(y*y, P) !== mod(x*x*x - 3n*x + B, P)) throw new Error("invalid point");
    return [x, y, 1n];
  }
  if (bytes.length === 33 && (bytes[0] === 2 || bytes[0] === 3)) {
    const x = beToBi(bytes.subarray(1, 33)); if (x >= P) throw new Error("invalid x");
    const rhs = mod(x*x*x - 3n*x + B, P); let y = powMod(rhs, (P + 1n) / 4n, P);
    if (mod(y*y, P) !== rhs) throw new Error("not on curve");
    if ((y & 1n) !== BigInt(bytes[0] === 3 ? 1 : 0)) y = mod(-y, P);
    return [x, y, 1n];
  }
  throw new Error("unsupported SEC1");
}

// --- Pure-JS RFC 8439 ChaCha20-Poly1305 AEAD seal ---
function rotl(x, n) { return ((x << n) | (x >>> (32 - n))) >>> 0; }
function qr(s, a, b, c, d) {
  s[a]=(s[a]+s[b])>>>0; s[d]=rotl(s[d]^s[a],16);
  s[c]=(s[c]+s[d])>>>0; s[b]=rotl(s[b]^s[c],12);
  s[a]=(s[a]+s[b])>>>0; s[d]=rotl(s[d]^s[a],8);
  s[c]=(s[c]+s[d])>>>0; s[b]=rotl(s[b]^s[c],7);
}
function chachaBlock(key, counter, nonce) {
  const s = new Uint32Array(16), kv = new DataView(key.buffer, key.byteOffset, 32), nv = new DataView(nonce.buffer, nonce.byteOffset, 12);
  s[0]=0x61707865; s[1]=0x3320646e; s[2]=0x79622d32; s[3]=0x6b206574;
  for (let i=0;i<8;i++) s[4+i]=kv.getUint32(i*4,true);
  s[12]=counter>>>0; s[13]=nv.getUint32(0,true); s[14]=nv.getUint32(4,true); s[15]=nv.getUint32(8,true);
  const w = new Uint32Array(s);
  for (let i=0;i<10;i++) {
    qr(w,0,4,8,12); qr(w,1,5,9,13); qr(w,2,6,10,14); qr(w,3,7,11,15);
    qr(w,0,5,10,15); qr(w,1,6,11,12); qr(w,2,7,8,13); qr(w,3,4,9,14);
  }
  const out = new Uint8Array(64), ov = new DataView(out.buffer);
  for (let i=0;i<16;i++) ov.setUint32(i*4, (w[i]+s[i])>>>0, true);
  return out;
}
function leBi(u8) { let v = 0n; for (let i = u8.length - 1; i >= 0; i--) v = (v << 8n) | BigInt(u8[i]); return v; }
function biLe(v, n) { const o = new Uint8Array(n); for (let i = 0; i < n; i++) { o[i] = Number(v & 255n); v >>= 8n; } return o; }
function poly1305(msg, otk) {
  const rBytes = new Uint8Array(otk.subarray(0, 16));
  rBytes[3]&=15; rBytes[7]&=15; rBytes[11]&=15; rBytes[15]&=15;
  rBytes[4]&=252; rBytes[8]&=252; rBytes[12]&=252;
  const r = leBi(rBytes), s = leBi(otk.subarray(16, 32)), p = (1n << 130n) - 5n;
  let a = 0n;
  for (let i = 0; i < msg.length; i += 16) {
    const chunk = msg.subarray(i, Math.min(i + 16, msg.length));
    a = ((a + leBi(chunk) + (1n << BigInt(chunk.length * 8))) * r) % p;
  }
  return biLe((a + s) & ((1n << 128n) - 1n), 16);
}
function chacha20Poly1305Seal(key, nonce, pt) {
  const otk = chachaBlock(key, 0, nonce).subarray(0, 32);
  const ct = new Uint8Array(pt.length);
  for (let i = 0; i < pt.length; i += 64) {
    const ks = chachaBlock(key, 1 + (i >> 6), nonce);
    for (let j = 0; j < 64 && i + j < pt.length; j++) ct[i + j] = pt[i + j] ^ ks[j];
  }
  const padCt = (16 - (ct.length % 16)) % 16;
  const lens = new Uint8Array(16), lv = new DataView(lens.buffer);
  lv.setUint32(0, 0, true); lv.setUint32(4, 0, true); lv.setUint32(8, ct.length, true); lv.setUint32(12, 0, true);
  const tag = poly1305(cat(ct, new Uint8Array(padCt), lens), otk);
  return cat(ct, tag);
}

function lp(b) {
  const len = new Uint8Array(8), dv = new DataView(len.buffer);
  dv.setUint32(0, b.length, true); dv.setUint32(4, 0, true);
  return cat(len, b);
}
function deriveKeys(mB, nB, xB, yB, zB, vB, w0B) {
  const tt = cat(lp(CTX), lp(ID_P), lp(ID_V), lp(mB), lp(nB), lp(xB), lp(yB), lp(zB), lp(vB), lp(w0B));
  const kMain = sha256(tt), ke = kMain.subarray(0, 16), ka = kMain.subarray(16, 32);
  const kc = hkdfSha256(new Uint8Array(0), ka, utf8("ConfirmationKeys"), 64);
  const aeadKey = hkdfSha256(new Uint8Array(0), ke, utf8("backmux-spake2p-chacha20"), 32);
  return { kca: kc.subarray(0, 32), kcb: kc.subarray(32, 64), aeadKey };
}
function makeStartState(dk) {
  const w0 = mod(beToBi(dk.subarray(0, 40)), N) || 1n;
  const w1 = mod(beToBi(dk.subarray(40, 80)), N) || 1n;
  const x = (beToBi(randBytes(40)) % (N - 1n)) + 1n;
  const pA = ptAdd(ptMul(x, G), ptMul(w0, decSec1(unhex(M_HEX))));
  return { w0: hex(biToBe(w0, 32)), w1: hex(biToBe(w1, 32)), x: hex(biToBe(x, 32)), share_p: hex(encUncomp(pA)) };
}
function finishCalc(w0Hex, w1Hex, xHex, sharePHex, shareVHex, serverMacHex, challengeId) {
  const w0 = beToBi(unhex(w0Hex)), w1 = beToBi(unhex(w1Hex)), x = beToBi(unhex(xHex));
  const pA = decSec1(unhex(sharePHex)), pB = decSec1(unhex(shareVHex));
  const mPt = decSec1(unhex(M_HEX)), nPt = decSec1(unhex(N_HEX));
  const diff = ptAdd(pB, ptNeg(ptMul(w0, nPt)));
  const xB = encUncomp(pA), yB = encUncomp(pB);
  const { kca, kcb, aeadKey } = deriveKeys(encUncomp(mPt), encUncomp(nPt), xB, yB, encUncomp(ptMul(x, diff)), encUncomp(ptMul(w1, diff)), biToBe(w0, 32));
  if (!ctEq(hmacSha256(kcb, xB), unhex(serverMacHex))) throw new Error("Invalid password.");
  const nonce = randBytes(12);
  const ct = chacha20Poly1305Seal(aeadKey, nonce, utf8(challengeId));
  return { client_mac: hex(hmacSha256(kca, yB)), aead_nonce: hex(nonce), aead_ct: hex(ct) };
}
const api = {
  start(pw, saltHex, iters) { return makeStartState(pbkdf2Sync(utf8(pw), unhex(saltHex), iters, 80)); },
  finish(w0, w1, x, sp, sv, sm, cid) { return finishCalc(w0, w1, x, sp, sv, sm, cid); },
  async login(pw, csrfToken) {
    const sr = await fetch("/api/auth/spake2/start", {
      method: "POST",
      headers: { "Content-Type": "application/json", ...(csrfToken ? { "X-Backmux-Csrf": csrfToken } : {}) },
      body: JSON.stringify({}),
    });
    const sj = await sr.json().catch(() => ({}));
    if (!sr.ok) throw new Error(sj.error || "Sign-in unavailable.");
    const dk = await pbkdf2Async(utf8(pw), unhex(sj.salt_hex), sj.pbkdf2_iters, 80);
    const st = makeStartState(dk);
    const r1 = await fetch("/api/auth/spake2/start", {
      method: "POST",
      headers: { "Content-Type": "application/json", ...(csrfToken ? { "X-Backmux-Csrf": csrfToken } : {}) },
      body: JSON.stringify({ share_p: st.share_p }),
    });
    const s1 = await r1.json().catch(() => ({}));
    if (!r1.ok) throw new Error(s1.error || "Sign-in failed.");
    const proof = finishCalc(st.w0, st.w1, st.x, st.share_p, s1.share_v, s1.server_mac, s1.challenge_id);
    const r2 = await fetch("/api/auth/spake2/finish", {
      method: "POST",
      headers: { "Content-Type": "application/json", ...(csrfToken ? { "X-Backmux-Csrf": csrfToken } : {}) },
      body: JSON.stringify({ challenge_id: s1.challenge_id, ...proof }),
    });
    const s2 = await r2.json().catch(() => ({}));
    if (!r2.ok) throw new Error(s2.error || "Invalid password.");
    return s2;
  },
};
if (typeof module !== "undefined" && module.exports) module.exports = api;
root.bmSpake2Client = api;
})(typeof globalThis !== "undefined" ? globalThis : this);
"##;
