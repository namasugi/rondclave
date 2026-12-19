import { onCleanup } from "solid-js";

const screenSetting = "rondclave.returnLock";
export const revision = /^[a-f0-9]{64}$/;
export const readErrors = new Set(["MUSE_ROLLOUT_PENDING", "UNAVAILABLE", "INTERNAL"]);
export const loginErrors = new Set(["UNAUTHORIZED", "SCREEN_LOCKED", "REAUTH_REQUIRED"]);

export const lockEnabled = () => {
  try { return localStorage.getItem(screenSetting) === "on"; }
  catch { return true; }
};

export function codeOf(error: unknown) {
  return error instanceof Error ? error.message : "UNAVAILABLE";
}

export function lifecycle(suspend: () => void, resume: () => void) {
  const show = (event: PageTransitionEvent) => { if (event.persisted && !document.hidden) resume(); };
  const visibility = () => { if (document.hidden) suspend(); else resume(); };
  window.addEventListener("pagehide", suspend);
  window.addEventListener("pageshow", show);
  document.addEventListener("visibilitychange", visibility);
  onCleanup(() => {
    window.removeEventListener("pagehide", suspend);
    window.removeEventListener("pageshow", show);
    document.removeEventListener("visibilitychange", visibility);
  });
}

type Json = Record<string, unknown>;
type Request = <T>(path: string, args: Json, timeout?: number) => Promise<T>;

export function ownerRequest(screen: () => string, version: 1 | 2): Request {
  return async <T,>(path: string, args: Json, timeout = version === 2 ? 12_000 : 0) => {
    const headers: Record<string, string> = {Accept: "application/json", "Content-Type": "application/json"};
    const key = screen();
    if (key) headers["X-Rondclave-Screen"] = key;
    const control = timeout ? new AbortController() : undefined;
    const timer = control ? setTimeout(() => control.abort(), timeout) : undefined;
    try {
      const response = await fetch(path, {
        method: "POST", credentials: "same-origin", cache: "no-store", redirect: "error",
        headers, body: JSON.stringify(args), signal: control?.signal,
      }).catch(() => { throw new Error("UNAVAILABLE"); });
      const data = await response.json().catch(() => null);
      if (!response.ok) {
        const fallback = new Map([[401, "UNAUTHORIZED"], [403, "FORBIDDEN"], [404, "NOT_FOUND"]])
          .get(response.status) || (response.status === 409 && version === 2 ? "CONFLICT" : "");
        throw new Error(data?.error?.code || fallback || (response.status >= 500 ? "UNAVAILABLE" : "INVALID_RESPONSE"));
      }
      if (data === null || (version === 2 && (!data || typeof data !== "object")))
        throw new Error(control?.signal.aborted ? "UNAVAILABLE" : "INVALID_RESPONSE");
      return data as T;
    } finally { clearTimeout(timer); }
  };
}

const uuid = /^[a-f0-9]{8}-[a-f0-9]{4}-[1-8][a-f0-9]{3}-[89ab][a-f0-9]{3}-[a-f0-9]{12}$/;
export function chatId(input: string, legacy = false) {
  if (uuid.test(input)) return input;
  try {
    const u = new URL(input);
    const id = u.pathname.slice("/thread/".length);
    const matches = legacy
      ? u.origin === "https://muse.ai" && u.pathname === "/thread/" + id &&
        !u.username && !u.password && !u.search && !u.hash
      : input === "https://muse.ai/thread/" + id;
    if (matches && uuid.test(id)) return id;
  } catch { /* Show a local validation message. */ }
  return null;
}

function b64(buffer: ArrayBuffer) {
  return btoa(String.fromCharCode(...new Uint8Array(buffer))).replace(/=+$/, "").replaceAll("+", "-").replaceAll("/", "_");
}

function decode(text: string): Uint8Array<ArrayBuffer> {
  if (typeof text !== "string" || !/^[A-Za-z0-9_-]{1,8192}$/.test(text)) throw new Error("INVALID_RESPONSE");
  return Uint8Array.from(atob(text.replaceAll("-", "+").replaceAll("_", "/")), c => c.charCodeAt(0));
}

export async function passkey(
  request: Request, current: () => boolean, useLock: () => boolean, signal?: AbortSignal,
) {
  const {ticket, options} = await request<{ticket: string; options: PublicKeyCredentialRequestOptionsJSON}>(
    "/auth/begin", {mode: "login"},
  );
  if (!current()) return;
  const publicKey: PublicKeyCredentialRequestOptions = PublicKeyCredential.parseRequestOptionsFromJSON
    ? PublicKeyCredential.parseRequestOptionsFromJSON(options)
    : {...options, challenge: decode(options.challenge),
      allowCredentials: options.allowCredentials?.map(x => ({...x, id: decode(x.id)}))} as PublicKeyCredentialRequestOptions;
  const credential = await navigator.credentials.get({publicKey, signal}) as PublicKeyCredential | null;
  if (!current()) return;
  if (!credential || credential.type !== "public-key") throw new Error("INVALID_RESPONSE");
  const r = credential.response as AuthenticatorAssertionResponse;
  const response = credential.toJSON ? credential.toJSON() : {
    id: credential.id, rawId: b64(credential.rawId), type: "public-key",
    authenticatorAttachment: credential.authenticatorAttachment,
    clientExtensionResults: credential.getClientExtensionResults(),
    response: {clientDataJSON: b64(r.clientDataJSON), signature: b64(r.signature),
      authenticatorData: b64(r.authenticatorData), userHandle: r.userHandle ? b64(r.userHandle) : null},
  };
  const lock = useLock();
  const checked = await request<{status: string; screen_key: string}>(
    "/auth/finish", {ticket, response, lock_on_return: lock},
  );
  if (!current()) return;
  if (checked.status !== "signed_in" || (lock && !revision.test(checked.screen_key))) {
    throw new Error("INVALID_RESPONSE");
  }
  return lock ? checked.screen_key : "";
}

export function ExpiryOptions(props: {
  hour: string; day: string; week: string; month: string; halfYear: string; noExpiry: string; selected: string;
}) {
  return <>
    <option value="3600" selected={props.selected === "3600"}>{props.hour}</option>
    <option value="86400" selected={props.selected === "86400"}>{props.day}</option>
    <option value="604800" selected={props.selected === "604800"}>{props.week}</option>
    <option value="2592000" selected={props.selected === "2592000"}>{props.month}</option>
    <option value="15552000" selected={props.selected === "15552000"}>{props.halfYear}</option>
    <option value="none" selected={props.selected === "none"}>{props.noExpiry}</option>
  </>;
}
