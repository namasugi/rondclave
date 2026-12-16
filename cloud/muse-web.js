// Separate from /mcp. No provider credentials, redirects, outbound requests,
// webhook wake path or change to other connectors' configuration.
import { validAgent } from "./wake-routes.js";

// Private Worker/Hub protocol. The previous Hub does not recognize these
// auth tags and cannot perform a write during a mixed rollout.
export const MUSE_OWNER = "muse_owner_v1";
export const MUSE_CLIENT = "muse_web_v1";
export const MUSE_ABI = "X-Rondclave-Muse-ABI";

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
const routes = new Map([
  ["/connectors/muse/v1/me", [MUSE_CLIENT,"GET","me"]],
  ["/connectors/muse/v1/pull", [MUSE_CLIENT,"POST","pull"]],
  ["/connectors/muse/v1/page", [MUSE_CLIENT,"POST","page"]],
  ["/connectors/muse/v1/finish", [MUSE_CLIENT,"POST","finish"]],
  ["/connectors/muse/v1/owner/list", [MUSE_OWNER,"POST","list"]],
  ["/connectors/muse/v1/owner/status", [MUSE_OWNER,"POST","status"]],
  ["/connectors/muse/v1/owner/issue", [MUSE_OWNER,"POST","issue"]],
  ["/connectors/muse/v1/owner/revoke", [MUSE_OWNER,"POST","revoke"]],
]);

export async function museWeb(req, url, headers, readCookie, parse, execute) {
  const send = (status,code,extra={}) =>
    Response.json({error:{code}}, {status,headers:{...headers,...extra}});
  const route=routes.get(url.pathname);
  if (!route) return send(404,"NOT_FOUND");
  const [auth,method,op]=route;
  if (req.method!==method) return send(405,"METHOD_NOT_ALLOWED",{Allow:method});
  if (url.search || (method==="GET" && req.body)) return send(400,"INVALID_INPUT");
  const origin=req.headers.get("Origin");
  const authorization=req.headers.get("Authorization");
  let token, chat_id;
  if (auth===MUSE_OWNER) {
    if (origin!==url.origin || authorization!==null) return send(403,"FORBIDDEN");
    token=readCookie(req);
    const screen=req.headers.get("X-Rondclave-Screen");
    if(!token || (screen!==null && !/^[a-f0-9]{64}$/.test(screen)))return send(401,"UNAUTHORIZED");
    if(screen!==null)token+=screen;
  } else {
    if(req.headers.has("Cookie") || req.headers.has("X-Rondclave-Screen") || (origin!==null && origin!==url.origin))
      return send(403,"FORBIDDEN");
    chat_id=req.headers.get("X-Rondclave-Chat");
    if(!uuid.test(chat_id??"") || !/^Bearer rm1_[a-f0-9]{64}$/.test(authorization??""))
      return send(401,"UNAUTHORIZED",{"WWW-Authenticate":'Bearer realm="Rondclave Muse"'});
    token=authorization.slice(7);
  }
  let args={};
  if(method==="POST") {
    if(req.headers.get("Content-Type")?.split(";")[0].trim().toLowerCase()!=="application/json")
      return send(415,"INVALID_INPUT");
    try { args=await parse(req); }
    catch(e) { return e instanceof RangeError?send(413,"TOO_LONG"):send(400,"INVALID_INPUT"); }
  }
  try { return await execute({auth,chat_id,token,op,args}); }
  catch { return send(503,"UNAVAILABLE"); }
}
