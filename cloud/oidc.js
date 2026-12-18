// Only the operator sets endpoint URLs and client credentials. No discovery,
// login hint, userinfo lookup, session issuance or account linking here.
import * as oauth from "oauth4webapi";
import { callbackPath, callbackResult } from "./origin.js";
export { callbackPath, callbackResult };

const bad = () => { throw new Error("SSO unavailable"); };
const limit = 256 * 1024;
const utf8 = new TextEncoder();
const loopback = host => ["localhost", "127.0.0.1", "[::1]"].includes(host);
const fields = ["id", "label", "issuer", "authorization_endpoint", "token_endpoint",
  "jwks_uri", "client_id", "client_secret"];
let cachedRaw, cachedOrigin, cachedProviders;

function providers(env) {
  const raw = env.RCLV_OIDC_PROVIDERS;
  if (!raw) return [];
  if (typeof raw === "string" && raw === cachedRaw && env.RCLV_ORIGIN === cachedOrigin) {
    return cachedProviders;
  }
  const list = typeof raw === "string" ? JSON.parse(raw) : raw;
  if (!Array.isArray(list) || list.length > 8) bad();
  const local = new URL(env.RCLV_ORIGIN).hostname === "localhost";
  const ids = new Set(), issuers = new Set();
  for (const p of list) {
    if (!p || fields.some(k => typeof p[k] !== "string" || !p[k].trim() ||
        utf8.encode(p[k]).length > 4096 || /\p{Cc}/u.test(p[k])) ||
        Object.keys(p).some(k => !fields.includes(k)) ||
        !/^[a-z][a-z0-9_-]{0,31}$/.test(p.id) || [...p.label].length > 64 ||
        /[\u202a-\u202e\u2066-\u2069]/u.test(p.label) || ids.has(p.id) || issuers.has(p.issuer)) bad();
    ids.add(p.id);
    issuers.add(p.issuer);
    for (const value of [p.issuer, p.authorization_endpoint, p.token_endpoint, p.jwks_uri]) {
      const url = new URL(value);
      if (value.length > 2048 || value.includes("?") || value.includes("#") || url.username ||
          url.password || url.port === "0" || (url.href !== value && url.origin !== value) ||
          (loopback(url.hostname) && !local) ||
          !(url.protocol === "https:" || (url.protocol === "http:" && local && loopback(url.hostname) && url.port))) bad();
    }
  }
  if (typeof raw === "string") {
    cachedRaw = raw;
    cachedOrigin = env.RCLV_ORIGIN;
    cachedProviders = list;
  }
  return list;
}

// Decorate only owner-authorized pending requests. Never expose or log
// provider configuration if it has changed since the invitation.
export function labelRequests(env, invites) {
  if (!invites.some(i => i.method === "sso")) return;
  let list;
  try { list = providers(env); }
  catch { return; }
  for (const invite of invites) {
    if (invite.method !== "sso") continue;
    const match = list.find(p => p.id === invite.sso.provider);
    if (match) invite.sso.provider_label = match.label.trim();
  }
}

// No redirect following. Fetch only the configured token and key endpoints;
// abort extremely slow or oversized replies and never forward error bodies.
async function boundedFetch(url, init) {
  const res = await fetch(url, { ...init, signal: AbortSignal.timeout(8000), redirect: "manual" });
  if (res.status !== 200 || !res.body || Number(res.headers.get("Content-Length")) > limit) bad();
  let used = 0;
  const chunks = [];
  const reader = res.body.getReader();
  for (;;) {
    const { done, value } = await reader.read();
    if (done) break;
    if (value.length + used > limit) { await reader.cancel(); bad(); }
    chunks.push(value);
    used += value.length;
  }
  let body;
  if (chunks.length === 1) {
    body = chunks[0];
  } else {
    body = new Uint8Array(used);
    let offset = 0;
    for (const chunk of chunks) { body.set(chunk, offset); offset += chunk.length; }
  }
  return new Response(body, {
    headers: { "Content-Type": res.headers.get("Content-Type") ?? "" },
  });
}

async function exchange(origin, p, record, params, verifiedState, requireIssuer) {
  const server = {
    issuer: p.issuer, token_endpoint: p.token_endpoint, jwks_uri: p.jwks_uri,
    authorization_response_iss_parameter_supported: requireIssuer,
  };
  const client = { client_id: p.client_id, id_token_signed_response_alg: "RS256", [oauth.clockTolerance]: 0 };
  const options = {
    [oauth.customFetch]: boundedFetch,
    // Only an actual loopback fixture may be plain HTTP, even in local dev.
    [oauth.allowInsecureRequests]: new URL(origin).hostname === "localhost" &&
      [p.token_endpoint, p.jwks_uri].every(s => loopback(new URL(s).hostname)),
  };
  // The Hub has already consumed the browser-bound state before this request.
  const checked = oauth.validateAuthResponse(server, client, params, verifiedState);
  const response = await oauth.authorizationCodeGrantRequest(server, client, oauth.ClientSecretPost(p.client_secret),
    checked, origin + callbackPath, record.pkce, options);
  const result = await oauth.processAuthorizationCodeResponse(server, client, response,
    { expectedNonce: record.nonce, requireIdToken: true });
  await oauth.validateApplicationLevelSignature(server, response, options);
  const claims = oauth.getValidatedIdTokenClaims(result);
  const now = Math.floor(Date.now() / 1000);
  if (!claims || (Array.isArray(claims.aud) && claims.aud.length !== 1) ||
      (claims.azp !== undefined && claims.azp !== client.client_id) ||
      claims.iat < now - 600 || claims.iat > now + 60 || claims.exp <= claims.iat) bad();
  return {
    issuer: p.issuer, subject: claims.sub,
    email: typeof claims.email === "string" ? claims.email : null,
    email_verified: claims.email_verified === true,
  };
}

export async function handleSSO(env, input, step, headers, random) {
  const { args, op, origin } = input;
  const send = (reply, cookie) => Response.json(reply.data, {
    status: reply.status, headers: cookie ? { ...headers, "Set-Cookie": cookie } : headers,
  });
  if (op === "callback") {
    try {
      if (!input.browser || args.query.length > 16384) bad();
      const params = new URLSearchParams(args.query);
      const state = params.get("state");
      const code = params.get("code");
      if (!state || !code || code.length > 8192 || [...params.keys()].length !== new Set(params.keys()).size ||
          ["error", "access_token", "id_token", "response"].some(key => params.has(key))) bad();
      const record = step("sso_lookup", { state });
      if (record.status !== 200) bad();
      const list = providers(env);
      const p = list.find(p => p.id === record.data.provider && p.issuer === record.data.issuer);
      if (!p || (params.has("iss") && params.get("iss") !== p.issuer)) bad();
      // Google advertises RFC 9207 even when it is the sole issuer.
      const requireIssuer = list.length > 1 || p.issuer === "https://accounts.google.com";
      const proof = await exchange(origin, p, record.data, params, state, requireIssuer);
      const out = step("sso_finish", { state, stamp: record.data.stamp, ...proof });
      if (out.status !== 200 || !/^[a-f0-9]{64}$/.test(out.data.handoff)) bad();
      return callbackResult(headers, "handoff=" + out.data.handoff);
    } catch {
      return callbackResult(headers);
    }
  }
  if (op === "providers") {
    const reply = step("sso_providers", { token: args?.token });
    if (reply.status === 200) {
      reply.data = { providers: providers(env).map(p => ({
        id: p.id, label: p.label, authorization_origin: new URL(p.authorization_endpoint).origin,
      })) };
    }
    return send(reply);
  }
  if (op !== "start") bad();
  const p = providers(env).find(p => p.id === args?.provider);
  if (!p) return send({ status: 401, data: { error: { code: "UNAUTHORIZED", message: "SSO unavailable" } } });
  const state = random(), nonce = random(), pkce = random();
  const url = new URL(p.authorization_endpoint);
  url.search = new URLSearchParams({
    client_id: p.client_id, redirect_uri: origin + callbackPath, response_type: "code",
    scope: "openid email", state, nonce, code_challenge_method: "S256",
    code_challenge: await oauth.calculatePKCECodeChallenge(pkce),
  }).toString();
  const reply = step("sso_begin", { token: args?.token, issuer: p.issuer, provider: p.id, state, nonce, pkce });
  if (reply.status !== 200) return send(reply);
  return send({ status: 200, data: { url: url.href } },
    "__Host-rondclave-sso=" + input.browser + "; Path=/; Max-Age=600; HttpOnly; Secure; SameSite=Lax");
}
