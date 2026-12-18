// Zero-dependency helpers shared on the Worker hot path so non-auth cold starts
// do not evaluate @simplewebauthn/server or oauth4webapi.
export const callbackPath = "/auth/sso/callback";

let lastOriginKey;
let lastOriginValid = false;

export function validOrigin(origin) {
  if (typeof origin !== "string" || origin.length > 300) return false;
  if (origin === lastOriginKey) return lastOriginValid;
  let valid = false;
  try {
    const url = new URL(origin);
    const host = url.hostname;
    valid = url.protocol === "https:" && url.port !== "0" && url.origin === origin && host.length <= 253
      && (host === "localhost" || host.includes("."))
      && !/^[0-9.]+$/.test(host)
      && host.split(".").every(label => /^[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?$/.test(label));
  } catch {
    valid = false;
  }
  lastOriginKey = origin;
  lastOriginValid = valid;
  return valid;
}

export function callbackResult(headers, fragment = "error=sso") {
  return new Response(null, { status: 303, headers: { ...headers, Location: "/invite#" + fragment } });
}
