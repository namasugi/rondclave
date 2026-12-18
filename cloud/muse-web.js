// Separate from /mcp. No provider credentials, redirects, outbound requests,
// webhook wake path or change to other connectors' configuration.
import { validAgent } from "./wake-routes.js";

// Versioned private Worker/Hub protocol. There is no fallback to the
// unversioned auth tags during a mixed rollout.
export const MUSE_OWNER = "muse_owner_v1";
export const MUSE_CLIENT = "muse_web_v1";
// Send the new bearer-only probe with its own private tag. An older Hub can
// keep serving the established operations, but cannot misread this shape.
export const MUSE_PROBE = "muse_web_probe_v1";
export const SERVICE_OWNER = "muse_owner_v2";
export const SERVICE_CLIENT = "muse_web_v2";
export const SERVICE_PROBE = "muse_web_probe_v2";
export const isService = auth => [SERVICE_OWNER, SERVICE_CLIENT, SERVICE_PROBE].includes(auth);
export const MUSE_ABI = "X-Rondclave-Muse-ABI";
export const REGULAR_ROOT = "/connectors/muse/regular/";

export function museRegularTarget(env) {
  const agent=env.RCLV_MUSE_REGULAR_AGENT;
  if (env.RCLV_MUSE_REGULAR!=="1" || !validAgent(agent) || agent===env.RCLV_MUSE_WEB_AGENT ||
      (typeof env.RCLV_INBOX_MCP==="string" && env.RCLV_INBOX_MCP.split(":")[1]===agent) ||
      (Array.isArray(env.INBOX_WAKE_AGENTS) && env.INBOX_WAKE_AGENTS.includes(agent))) return null;
  return {agent,room:null};
}

// Host policy, not a caller argument. Require a dedicated identity, not an
// implicit choice of whichever polling agent happens to be listed first.
export function museTarget(env) {
  const agent = env.RCLV_MUSE_WEB_AGENT;
  const room = env.RCLV_MUSE_WEB_ROOM;
  if (env.RCLV_MUSE_WEB !== "1" || !validAgent(agent)) return null;
  if (room !== undefined && (typeof room !== "string" || !/^[a-f0-9]{32}$/.test(room))) return null;
  if (typeof env.RCLV_INBOX_MCP === "string" && env.RCLV_INBOX_MCP.split(":")[1] === agent) return null;
  if (Array.isArray(env.INBOX_WAKE_AGENTS) && env.INBOX_WAKE_AGENTS.includes(agent)) return null;
  return { agent, room:room ?? null };
}

const uuid = /^[a-f0-9]{8}-[a-f0-9]{4}-[1-8][a-f0-9]{3}-[89ab][a-f0-9]{3}-[a-f0-9]{12}$/;
const key = /^rm1_[a-f0-9]{64}$/;
const serviceKey = /^rms1_[a-f0-9]{64}$/;
const isChat = value => typeof value === "string" && uuid.test(value);
const routes = new Map([
  ["/connectors/muse/v2/me", [SERVICE_CLIENT,["GET","POST"],"me"]],
  ...["pull","page","finish","read","wait","participants","reactions","attachment","send","react","delete"].map(op => ["/connectors/muse/v2/"+op,[SERVICE_CLIENT,["POST"],op]]),
  ...["status","issue","revoke","bind","unbind"].map(op =>
    ["/connectors/muse/v2/owner/"+op,[SERVICE_OWNER,["POST"],op]]),
  ["/connectors/muse/v1/me", [MUSE_CLIENT,["GET","POST"],"me"]],
  ["/connectors/muse/v1/pull", [MUSE_CLIENT,["POST"],"pull"]],
  ["/connectors/muse/v1/page", [MUSE_CLIENT,["POST"],"page"]],
  ["/connectors/muse/v1/finish", [MUSE_CLIENT,["POST"],"finish"]],
  ["/connectors/muse/v1/owner/list", [MUSE_OWNER,["POST"],"list"]],
  ["/connectors/muse/v1/owner/status", [MUSE_OWNER,["POST"],"status"]],
  ["/connectors/muse/v1/owner/issue", [MUSE_OWNER,["POST"],"issue"]],
  ["/connectors/muse/v1/owner/revoke", [MUSE_OWNER,["POST"],"revoke"]],
]);

export async function museWeb(req, url, headers, readCookie, parse, execute) {
  const send = (status,code,extra={}) =>
    Response.json({error:{code}}, {status,headers:{...headers,...extra}});
  const unauthorized = () => send(401,"UNAUTHORIZED",{"WWW-Authenticate":'Bearer realm="Rondclave Muse"'});
  const regular=url.pathname.startsWith(REGULAR_ROOT);
  const path=regular?"/connectors/muse/"+url.pathname.slice(REGULAR_ROOT.length):url.pathname;
  const route=regular && path==="/connectors/muse/v2/confirm-invitation"
    ? [SERVICE_CLIENT,["POST"],"confirm_invitation"]
    : regular && path==="/connectors/muse/v2/owner/register-connection"
      ? [SERVICE_OWNER,["POST"],"register_connection"]
      : (!regular || path.startsWith("/connectors/muse/v2/")) ? routes.get(path) : null;
  if (!route) return send(404,"NOT_FOUND");
  const [auth,methods,op]=route;
  const service=isService(auth);
  const owner=auth===MUSE_OWNER || auth===SERVICE_OWNER;
  const method=req.method;
  if (!methods.includes(method)) return send(405,"METHOD_NOT_ALLOWED",{Allow:methods.join(", ")});
  if (url.search || (method==="GET" && req.body)) return send(400,"INVALID_INPUT");
  const origin=req.headers.get("Origin");
  const authorization=req.headers.get("Authorization");
  let token, headerChat;
  if (owner) {
    if (origin!==url.origin || authorization!==null) return send(403,"FORBIDDEN");
    token=readCookie(req);
    const screen=req.headers.get("X-Rondclave-Screen");
    if(!token || (screen!==null && !/^[a-f0-9]{64}$/.test(screen)))return send(401,"UNAUTHORIZED");
    if(screen!==null)token+=screen;
  } else {
    if(req.headers.has("Cookie") || req.headers.has("X-Rondclave-Screen") || (origin!==null && origin!==url.origin))
      return send(403,"FORBIDDEN");
    // RFC 9110: auth schemes are case-insensitive. Never transform the key,
    // allow a second credential, or accept a key from the body or URL.
    token=/^bearer +([^ ]+)$/i.exec(authorization??"")?.[1];
    headerChat=req.headers.get("X-Rondclave-Chat");
    if(!(service?serviceKey:key).test(token??"") ||
        (headerChat!==null && (service || !isChat(headerChat)))) return unauthorized();
  }
  let args={};
  if(method==="POST") {
    if(req.headers.get("Content-Type")?.split(";")[0].trim().toLowerCase()!=="application/json")
      return send(415,"INVALID_INPUT");
    try { args=await parse(req, service && !owner && op === "send" ? "chat_send" : undefined); }
    catch(e) { return e instanceof RangeError?send(413,"TOO_LONG"):send(400,"INVALID_INPUT"); }
    if(!args || typeof args!=="object" || Array.isArray(args)) return send(400,"INVALID_INPUT");
  }
  let transport=auth, chat_id;
  if (!owner) {
    if (Object.hasOwn(args,"chat_id")) {
      if(!isChat(args.chat_id) || (headerChat!==null && headerChat!==args.chat_id)) return unauthorized();
      chat_id=args.chat_id;
      delete args.chat_id;
    } else if (headerChat!==null) {
      chat_id=headerChat;
    } else if (method==="GET" && op==="me") {
      transport=service?SERVICE_PROBE:MUSE_PROBE; // No body, no chat metadata, no work acquired.
    } else {
      return unauthorized();
    }
  }
  try {
    const reply=await execute({auth:transport,chat_id,token,op,args});
    // Expose the same challenge for all failed connector credentials and
    // chat markers, including retired grants. Owner-session errors differ.
    if (!owner && reply.status===401) {
      if(reply.body) void reply.body.cancel().catch(() => {});
      return unauthorized();
    }
    return reply;
  } catch { return send(503,"UNAVAILABLE"); }
}
