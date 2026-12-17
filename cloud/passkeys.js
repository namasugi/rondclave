// Trust only the server's challenge, stored credential and configured origin.
// No verifier state is serialized to the browser or accepted back from it.
import {
  generateAuthenticationOptions, generateRegistrationOptions,
  verifyAuthenticationResponse, verifyRegistrationResponse,
} from "@simplewebauthn/server";
import { decodeAttestationObject, decodeClientDataJSON, isoBase64URL } from "@simplewebauthn/server/helpers";

const encoder = new TextEncoder();
const algorithms = [-7, -257]; // ES256 and RS256 on both hosts
const denied = () => ({
  status: 401,
  data: { error: { code: "UNAUTHORIZED", message: "Passkey verification failed" } },
});

export function validOrigin(origin) {
  if (typeof origin !== "string" || origin.length > 300) return false;
  try {
    const url = new URL(origin);
    const host = url.hostname;
    return url.protocol === "https:" && url.port !== "0" && url.origin === origin && host.length <= 253
      && (host === "localhost" || host.includes("."))
      && !/^[0-9.]+$/.test(host)
      && host.split(".").every(label => /^[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?$/.test(label));
  } catch {
    return false;
  }
}

async function generate(origin, context) {
  const rpID = new URL(origin).hostname;
  if (context.user_id === null) {
    return generateAuthenticationOptions({ rpID, userVerification: "required", timeout: 120000 });
  }
  return generateRegistrationOptions({
    rpID, rpName: "Rondclave", timeout: 120000, attestationType: "none",
    userID: encoder.encode(context.user_id),
    userName: context.display_name, userDisplayName: context.display_name,
    excludeCredentials: context.credentials.map(id => ({ id })),
    supportedAlgorithmIDs: algorithms,
    authenticatorSelection: { userVerification: "required", residentKey: "required", requireResidentKey: true },
  });
}

async function verify(origin, context, response) {
  const client = decodeClientDataJSON(response.response.clientDataJSON);
  if (client.crossOrigin || client.topOrigin) return;
  const expected = {
    response, expectedChallenge: context.state.challenge,
    expectedOrigin: origin, expectedRPID: new URL(origin).hostname,
    requireUserVerification: true,
  };
  if (context.mode === "login") {
    const stored = context.credential;
    if (stored.id !== response.id ||
        response.response.userHandle !== isoBase64URL.fromBuffer(encoder.encode(context.user_id))) return;
    const result = await verifyAuthenticationResponse({
      ...expected,
      credential: { id: stored.id, publicKey: isoBase64URL.toBuffer(stored.publicKey), counter: stored.counter },
    });
    const info = result.authenticationInfo;
    if (result.verified && info.userVerified && info.credentialID === stored.id
        && info.credentialDeviceType === stored.deviceType) {
      return { ...stored, counter: info.newCounter };
    }
  } else {
    if (response.clientExtensionResults?.credProps?.rk === false) return;
    // Only privacy-preserving attestations are requested. Do not process
    // device certificate chains or perform external revocation lookups.
    const attestation = decodeAttestationObject(isoBase64URL.toBuffer(response.response.attestationObject));
    const fmt = attestation.get("fmt");
    const stmt = attestation.get("attStmt");
    if (fmt !== "none" && !(fmt === "packed" && !stmt.has("x5c") && !stmt.has("ecdaaKeyId"))) return;
    const result = await verifyRegistrationResponse({
      ...expected, requireUserPresence: true, supportedAlgorithmIDs: algorithms,
    });
    const info = result.registrationInfo;
    if (result.verified && info.userVerified && info.credential.id === response.id) {
      const { id, publicKey, counter } = info.credential;
      return { id, publicKey: isoBase64URL.fromBuffer(publicKey), counter, deviceType: info.credentialDeviceType };
    }
  }
}

// Every step calls the common synchronous Rust state machine in a fresh
// transaction. Never hold a transaction open across a WebCrypto await.
export async function ceremony({ origin, op, args }, step) {
  async function prepare(start, status) {
    if (start.status !== 200) return start;
    const { ticket } = start.data;
    const options = await generate(origin, start.data);
    const staged = step("auth_stage", { ticket, state: { challenge: options.challenge } });
    if (staged.status !== 200) return staged;
    const data = status ? { status, ticket, options } : { ticket, options };
    return { status: 200, data };
  }
  if (op === "begin") {
    const start = step("auth_begin", {
      mode: args?.mode, method: args?.method, token: args?.token,
      display_name: args?.display_name, locale: args?.locale,
    });
    return prepare(start);
  }
  if (op !== "finish") return denied();
  const { ticket, response } = args ?? {};
  const id = response?.id;
  if (typeof id !== "string" || id !== response.rawId || response.type !== "public-key") return denied();
  const record = step("auth_lookup", { ticket, id });
  if (record.status !== 200) return record;
  let credential;
  try {
    credential = await verify(origin, record.data, response);
  } catch {
    return denied();
  }
  if (!credential) return denied();
  const finished = step("auth_finish", { ticket, id, credential, stamp: record.data.stamp,
    lock_on_return: args?.lock_on_return === true });
  return finished.data?.status === "add_ready" ? prepare(finished, "add_ready") : finished;
}
