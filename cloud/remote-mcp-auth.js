const encoder = new TextEncoder();
const hex = b => Array.from(new Uint8Array(b), n => n.toString(16).padStart(2, "0")).join("");
const lifetime = 180 * 86_400;
const clockSkew = 300;
let cachedSecret, cachedKeyPromise;

function hmacKey(ownerSecret) {
  if (ownerSecret === cachedSecret && cachedKeyPromise) return cachedKeyPromise;
  cachedSecret = ownerSecret;
  const promise = (async () => {
    const ownerHash = hex(await crypto.subtle.digest("SHA-256", encoder.encode(ownerSecret)));
    return crypto.subtle.importKey("raw", encoder.encode(ownerHash),
      {name:"HMAC",hash:"SHA-256"}, false, ["verify"]);
  })().catch(e => {
    if (cachedKeyPromise === promise) { cachedSecret = undefined; cachedKeyPromise = undefined; }
    throw e;
  });
  cachedKeyPromise = promise;
  return promise;
}

// Verify the nonce and signed expiry before consuming a request in the Hub.
// Revocation and every capability check still require the current Hub row.
export async function verifyRemoteMcp(token, ownerSecret, now = Math.floor(Date.now() / 1000)) {
  if (!/^rm1_[0-9a-f]{140}$/.test(token)) return false;
  const expiry = Number.parseInt(token.slice(68, 80), 16);
  if (expiry <= now || expiry > now + lifetime + clockSkew) return false;
  try {
    const entropy = token.slice(4, 68);
    const signature = Uint8Array.from(token.slice(80).match(/../g), b => Number.parseInt(b, 16));
    const key = await hmacKey(ownerSecret);
    const payload = encoder.encode(JSON.stringify(["rondclave/remote-mcp/edge/v1", entropy, expiry]));
    return await crypto.subtle.verify("HMAC", key, signature, payload);
  } catch { return false; }
}
