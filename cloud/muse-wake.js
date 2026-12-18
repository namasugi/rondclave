// Optional launcher-only overlay. The existing V2 Connector owns content.
import { museTarget } from "./muse-web.js";
import { validOrigin } from "./passkeys.js";

export const WAKE_PATH = "/connectors/muse/wake/v1/";
export const WAKE_AUTH = "muse_wake_v1";
export const WAKE_OWNER = "muse_wake_owner_v1";
export const WAKE_TAG = "muse-wake-v1";
export const WAKE_ABI = "X-Rondclave-Muse-Wake-ABI";
export const WAKE_SOCKET = "https://hub.internal/muse-wake";
const hex = /^[a-f0-9]{64}$/u;

export function museWakeConfig(env) {
  if ((env.MAINTENANCE || "0") !== "0" || env.RCLV_MUSE_SERVICE !== "1" ||
      !validOrigin(env.RCLV_ORIGIN) || typeof env.OWNER_SECRET !== "string" || env.OWNER_SECRET.trim().length < 32 ||
      !hex.test(env.RCLV_MUSE_WAKE_SHA256 ?? "") || !hex.test(env.RCLV_MUSE_WAKE_CHAT_SHA256 ?? "")) return null;
  const target = museTarget(env);
  if (!target?.room) return null; // it is never a multi-room default
  return { ...target, digest:env.RCLV_MUSE_WAKE_SHA256, sidechat:env.RCLV_MUSE_WAKE_CHAT_SHA256 };
}

const escape = s => s.replace(/[&<>"']/gu,c=>({"&":"&amp;","<":"&lt;",">":"&gt;",'"':"&quot;","'":"&#39;"})[c]);

function ownerHTML(headers, responseStatus, data) {
  let notice = "";
  if (responseStatus === 200) {
    if (typeof data?.active !== "boolean") return new Response(null,{status:503,headers});
    notice = data.active ? "自動起動は有効です。" :
      data.ready === false ? "先に既存の非公開の部屋とMuseを紐づけてください。" : "自動起動は無効です。";
  } else if (data?.error?.code === "REAUTH_REQUIRED" || responseStatus === 401) {
    notice = "Rondclaveにパスキーでログインしてから、もう一度この画面を開いてください。";
  } else {
    notice = "自動起動の設定を変更できませんでした。";
  }
  const button = (op,label) => '<form method="post" action="'+WAKE_PATH+op+'"><button>'+label+'</button></form>';
  const form = responseStatus === 200 ?
    (data.active ? button("revoke","自動起動をオフ") :
      data.ready === false ? "" : button("register","この部屋で自動起動を許可")) : "";
  return new Response('<!doctype html><html lang="ja"><head><meta charset="utf-8">'+
    '<meta name="viewport" content="width=device-width,initial-scale=1"><title>Museの自動起動</title>'+
    '</head><body><main><h1>Museの自動起動</h1><p role="status">'+notice+'</p>'+
    (responseStatus === 200 && typeof data?.room_name === "string" ? '<p>対象の部屋：'+escape(data.room_name)+'</p>' : '')+
    (responseStatus === 200 && typeof data?.channel_id === "string" && hex.test(data.channel_id) ?
      '<p>通知チャネル：<code id="wake-channel-id">'+data.channel_id+'</code></p>' : '')+
    '<p>紐づけ済みの非公開の部屋だけが対象です。起動通知には会話の本文やファイルを含めません。</p>'+
    form+'<p><a href="/connectors/muse/service">Museの連携設定</a></p></main></body></html>',
    {status:responseStatus,headers:{...headers,"Content-Type":"text/html; charset=utf-8",
      "Referrer-Policy":"same-origin"}});
}

async function emptyForm(req) {
  if (!/^application\/x-www-form-urlencoded(?:;\s*charset=utf-8)?$/iu.test(req.headers.get("Content-Type")||"") ||
      ![null,"0"].includes(req.headers.get("Content-Length"))) return false;
  if (!req.body) return true;
  const reader=req.body.getReader();
  const first=await reader.read();
  if (first.done) return true;
  await reader.cancel().catch(()=>{});
  return false;
}

export async function museWakeEdge(req,url,env,{parse,send,socket,digest,fail,cookie,headers}) {
  const cfg = museWakeConfig(env);
  const op = url.pathname.slice(WAKE_PATH.length);
  const owner = ["settings","register","revoke"].includes(op);
  if (!cfg || url.search || !["listen","authorize","match","settings","register","revoke"].includes(op) ||
      req.method !== (["settings","listen","match"].includes(op) ? "GET" : "POST") ||
      req.headers.has("Content-Encoding")) return fail(404,"NOT_FOUND");
  try {
    if (owner) {
      if (req.headers.has("Authorization") || (op !== "settings" && req.headers.get("Origin") !== url.origin))
        return fail(403,"FORBIDDEN");
      let token = cookie(req);
      if (!token) return ownerHTML(headers,401,null);
      const unlock = req.headers.get("X-Rondclave-Screen");
      if (unlock !== null) {
        if (!hex.test(unlock)) return ownerHTML(headers,401,null);
        token += unlock;
      }
      if (!(op === "settings" ? !req.body : await emptyForm(req))) return fail(400,"INVALID_INPUT");
      const res=await send({auth:WAKE_OWNER,token,op,args:{},wake_expected:cfg});
      if (res.headers.get(WAKE_ABI) !== "1") return fail(503,"UNAVAILABLE");
      return ownerHTML(headers,res.status,await res.json());
    }
    if (["Origin","Cookie","Sec-WebSocket-Protocol","X-Rondclave-Screen"].some(h=>req.headers.has(h)))
      return fail(404,"NOT_FOUND");
    const key = /^Bearer (rmw1_[a-f0-9]{64})$/u.exec(req.headers.get("Authorization")||"")?.[1];
    if (!key || await digest(key) !== cfg.digest) return fail(401,"UNAUTHORIZED");
    if (op === "listen") {
      if (req.body || req.headers.get("Upgrade")?.toLowerCase() !== "websocket") return fail(404,"NOT_FOUND");
      return await socket(cfg);
    }
    let args={};
    if (op === "match") {
      if (req.body || req.headers.has("Upgrade")) return fail(400,"INVALID_INPUT");
      const channel_id=req.headers.get("X-Rondclave-Wake-Channel");
      const side_chat_hash=req.headers.get("X-Rondclave-Wake-Chat");
      if (!hex.test(channel_id??"") || !hex.test(side_chat_hash??"") ||
          side_chat_hash !== cfg.sidechat) return fail(401,"UNAUTHORIZED");
      args={channel_id,side_chat_hash};
    } else {
      if (req.headers.has("X-Rondclave-Wake-Channel") || req.headers.has("X-Rondclave-Wake-Chat"))
        return fail(400,"INVALID_INPUT");
      if (req.headers.get("Content-Type")?.split(";")[0] !== "application/json") return fail(400,"INVALID_INPUT");
      try { args=await parse(req,"gadget_pilot"); }
      catch (e) { return fail(e instanceof RangeError?413:400,"INVALID_INPUT"); }
      if (!args || Object.keys(args).sort().join(",") !== "batch_id,channel_id" ||
          ![args.batch_id,args.channel_id].every(s=>typeof s==="string"&&hex.test(s))) return fail(400,"INVALID_INPUT");
    }
    const res=await send({auth:WAKE_AUTH,token:key,op,args,wake_expected:cfg});
    if (res.headers.get(WAKE_ABI) !== "1") return fail(503,"UNAVAILABLE");
    return new Response(res.body,{status:res.status,headers:{...headers,"Content-Type":"application/json"}});
  } catch { return fail(503,"UNAVAILABLE"); }
}
