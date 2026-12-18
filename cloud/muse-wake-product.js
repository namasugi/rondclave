// The normal Muse connection has separate credentials/capabilities from the
// older test listener and from the provider's read/write V2 connector.
import { museRegularTarget, REGULAR_ROOT } from "./muse-web.js";
import { validOrigin } from "./passkeys.js";

export const PRODUCT_PATH = "/connectors/muse/wake/v2/";
export const PRODUCT_TAG = "muse-wake-v2";
export const PRODUCT_AUTH = "muse_wake_v2";
export const PRODUCT_OWNER = "muse_wake_owner_v2";
export const PRODUCT_TICKET = "muse_wake_ticket_v2";
export const PRODUCT_ABI = "X-Rondclave-Muse-Wake-ABI";
export const PRODUCT_SOCKET = "https://hub.internal/muse-wake-v2";
export const PRODUCT_PINS = "X-Rondclave-Wake-Routes";
const HEX = /^[a-f0-9]{64}$/u, ROOM = /^[a-f0-9]{32}$/u;

export function museProductConfig(env) {
  const target = museRegularTarget(env);
  if (env.RCLV_MUSE_WAKE_PRODUCT !== "1" ||
      (env.MAINTENANCE || "0") !== "0" || !validOrigin(env.RCLV_ORIGIN) ||
      typeof env.OWNER_SECRET !== "string" || env.OWNER_SECRET.trim().length < 32 ||
      !target || target.room !== null ||
      !HEX.test(env.RCLV_MUSE_WAKE_PRODUCT_SHA256 ?? "")) return null;
  return {agent:target.agent,digest:env.RCLV_MUSE_WAKE_PRODUCT_SHA256,lazy:env.RCLV_MUSE_WAKE_LAZY==="1"};
}

export function productPins(value) {
  if (typeof value!=="string" || !value || value.length>3135) return null;
  const seen=new Set(),chats=new Set(),tuples=value.split(",");
  if (tuples.length>16) return null;
  for (let i=0;i<tuples.length;i++) {
    const [channel_id,side_chat_hash,invite_id,...extra]=tuples[i].split(".");
    if (extra.length || ![channel_id,side_chat_hash,invite_id].every(v=>typeof v==="string"&&HEX.test(v)) ||
        seen.has(channel_id) || chats.has(side_chat_hash)) return null;
    seen.add(channel_id); chats.add(side_chat_hash);
    tuples[i]={channel_id,side_chat_hash,invite_id};
  }
  return tuples;
}

const esc=s=>s.replace(/[&<>"']/gu,c=>({"&":"&amp;","<":"&lt;",">":"&gt;",'"':"&quot;","'":"&#39;"})[c]);
function control(op,label,fields={}) {
  const inputs=Object.entries(fields).map(([k,v])=>
    '<input type="hidden" name="'+esc(k)+'" value="'+esc(v)+'">').join("");
  return '<form method="post" action="'+PRODUCT_PATH+op+'">'+inputs+'<button>'+label+'</button></form>';
}

function page(headers,status,data) {
  let main="";
  if (status===200 && typeof data?.active==="boolean") {
    if (!data.registered) main='<p><a href="'+REGULAR_ROOT+'service">最初のMuse登録を続ける</a></p>';
    else if (!data.active) main=(data.paused?'<p>Rondclaveが一時停止中です。自動起動の登録は残っています。</p>':
      !data.ready?'<p>自動起動は停止中です。登録は残っています。連携キーの期限と接続を確認してください。</p>':
      '<p>自動起動は停止中です。登録は残っています。端末の接続設定を確認してください。</p>')+
      '<p><a href="'+REGULAR_ROOT+'service">Museの連携キーと設定を確認</a></p>'+
      control("stop","自動起動の登録を解除")+'<p>既に付けた部屋の権限や、Museからの手動の閲覧・返信は削除しません。</p>';
    if (data.active) {
      const rows=Array.isArray(data.rows)?data.rows:[];
      const rendered=rows.flatMap(r=>{
        if (!ROOM.test(r?.room_id??"") || typeof r?.name!=="string" ||
            !["read","write","none"].includes(r.permission)) return [];
        if (typeof r.invite_id==="string" && HEX.test(r.invite_id)) {
          const waiting=typeof r.channel_id==="string" && HEX.test(r.channel_id)? "招待済み": "紐づけ待ち。既存チャットならMuseの連携設定で確認できます。";
          return ['<li><h2>'+esc(r.name)+'</h2><p>'+waiting+'</p>'+
            control("cancel","Museの招待を取り消す",{room_id:r.room_id,invite_id:r.invite_id})+'</li>'];
        }
        const button=(permission,label)=>control("invite",label,{room_id:r.room_id,permission,expected_permission:r.permission});
        const grant=r.permission==="none"?button("read","Museを招待（閲覧）")+button("write","Museを招待（閲覧・投稿）"):
          button(r.permission,"Museを招待");
        return ['<li><h2>'+esc(r.name)+'</h2>'+grant+'</li>'];
      });
      main='<p>Museを招待した部屋だけで、自動起動を許可します。</p>'+
        '<ul>'+rendered.join("")+'</ul>'+
        (data.has_more?'<p>ここには先頭128部屋を表示しています。</p>':'')+control("stop","Museの自動起動を停止")+'<p>既に付けた部屋の権限や、Museからの手動の閲覧・返信は削除しません。</p>';
    }
  } else {
    const reason=status===401||data?.error?.code==="REAUTH_REQUIRED"||data?.error?.code==="SCREEN_LOCKED"?
      "Rondclaveにパスキーでログインしてから、設定を開き直してください。":"設定を変更できませんでした。";
    main='<p role="alert">'+reason+'</p><p><a href="'+PRODUCT_PATH+'settings">自動起動の設定に戻る</a></p>';
  }
  return new Response('<!doctype html><html lang="ja"><head><meta charset="utf-8">'+
    '<meta name="viewport" content="width=device-width,initial-scale=1"><title>Museの自動起動</title>'+
    '<link rel="stylesheet" href="'+REGULAR_ROOT+'service.css"></head><body><main><h1>Museの自動起動</h1>'+
    main+'<p><a href="'+REGULAR_ROOT+'service">Museの連携設定</a></p></main></body></html>',
    {status,headers:{...headers,"Content-Type":"text/html; charset=utf-8","Referrer-Policy":"same-origin"}});
}

function validOwnerArgs(op,values) {
  if (!values || typeof values!=="object" || Array.isArray(values) ||
      !ROOM.test(values.room_id??"")) return false;
  const shape=Object.keys(values).sort().join(",");
  if (op==="invite") return shape==="expected_permission,permission,room_id" &&
    ["read","write","none"].includes(values.expected_permission) && ["read","write"].includes(values.permission);
  return op==="cancel" && shape==="invite_id,room_id" && HEX.test(values.invite_id??"");
}

async function parseForm(req,op) {
  if (!/^application\/x-www-form-urlencoded(?:;\s*charset=utf-8)?$/iu.test(req.headers.get("Content-Type")||"") ||
      Number(req.headers.get("Content-Length"))>1024) return null;
  let raw="";
  if (req.body) {
    const reader=req.body.getReader(), buffer=new Uint8Array(1024);
    let n=0;
    for (;;) {
      const {done,value}=await reader.read();
      if (done) break;
      if (value.length+n>1024) { await reader.cancel(); return null; }
      buffer.set(value,n); n+=value.length;
    }
    raw=new TextDecoder("utf-8",{fatal:true}).decode(buffer.subarray(0,n));
  }
  if (op==="stop") return raw===""?{}:null;
  const entries=Array.from(new URLSearchParams(raw));
  const values=Object.fromEntries(entries);
  return entries.length===Object.keys(values).length && validOwnerArgs(op,values) ? values : null;
}

async function productVerifyTicket(token,ownerSecret,digest) {
  if (!/^rmp2_[a-f0-9]{140}$/u.test(token)) return false;
  const stamp=Number.parseInt(token.slice(69,81),16),now=Math.floor(Date.now()/1000);
  if (stamp<=now || stamp-now>183) return false;
  const encoder=new TextEncoder();
  const keyHash=Array.from(new Uint8Array(await crypto.subtle.digest("SHA-256",encoder.encode(ownerSecret))),
    n=>n.toString(16).padStart(2,"0")).join("");
  const key=await crypto.subtle.importKey("raw",encoder.encode(keyHash),{name:"HMAC",hash:"SHA-256"},false,["verify"]);
  const mac=Uint8Array.from(token.slice(81).match(/../gu),v=>Number.parseInt(v,16));
  const data=encoder.encode(JSON.stringify(["rondclave/muse-provision/ticket/v1",digest,token.slice(5,69),stamp]));
  return crypto.subtle.verify("HMAC",key,mac,data);
}

async function productProvisionEdge(req,op,cfg,env,{parse,send,digest,fail,headers}) {
  if (!cfg?.lazy || !["jobs","claim","authorize","receipt"].includes(op) ||
      req.method!==(op==="jobs"?"GET":"POST") || req.headers.has("Content-Encoding") ||
      ["Origin","Cookie","Upgrade","Sec-WebSocket-Protocol",PRODUCT_PINS].some(h=>req.headers.has(h)))
    return fail(404,"NOT_FOUND");
  const token=/^Bearer ([a-z0-9_]+)$/u.exec(req.headers.get("Authorization")||"")?.[1]??"";
  const needsTicket=op==="authorize" || op==="receipt";
  try {
    if (needsTicket ? !await productVerifyTicket(token,env.OWNER_SECRET,cfg.digest) :
      !/^rmw2_[a-f0-9]{64}$/u.test(token) || await digest(token)!==cfg.digest)
      return fail(401,"UNAUTHORIZED");
    let args={};
    if (op==="jobs") {
      if (req.body) return fail(400,"INVALID_INPUT");
    } else {
      if (req.headers.get("Content-Type")?.split(";")[0]!=="application/json") return fail(400,"INVALID_INPUT");
      try { args=await parse(req,"gadget_pilot"); }
      catch(e) { return fail(e instanceof RangeError?413:400,"INVALID_INPUT"); }
      if (!args || typeof args.invite_id!=="string" || !HEX.test(args.invite_id) ||
          Object.keys(args).sort().join(",")!==(needsTicket?"attempt_id,invite_id,session_id":"invite_id") ||
          (needsTicket && (typeof args.attempt_id!=="string" || !HEX.test(args.attempt_id) ||
            typeof args.session_id!=="string" ||
            !/^[a-f0-9]{8}-[a-f0-9]{4}-4[a-f0-9]{3}-[89ab][a-f0-9]{3}-[a-f0-9]{12}$/u.test(args.session_id))))
        return fail(400,"INVALID_INPUT");
    }
    const reply=await send({auth:needsTicket?PRODUCT_TICKET:PRODUCT_AUTH,token,op,args,product_expected:cfg});
    if (reply.headers.get(PRODUCT_ABI)!=="2") return fail(503,"UNAVAILABLE");
    return new Response(reply.body,{status:reply.status,headers:{...headers,"Content-Type":"application/json"}});
  } catch { return fail(503,"UNAVAILABLE"); }
}

export async function museProductEdge(req,url,env,{parse,send,socket,digest,fail,cookie,headers}) {
  const cfg=museProductConfig(env), op=url.pathname.slice(PRODUCT_PATH.length);
  if (!url.search && op.startsWith("provision/"))
    return productProvisionEdge(req,op.slice(10),cfg,env,{parse,send,digest,fail,headers});
  const owner=["settings","invite","cancel","stop"].includes(op);
  if (!cfg || url.search || (!owner&&!["listen","routes","match","authorize"].includes(op)) ||
      req.method!==( ["settings","listen","routes","match"].includes(op)?"GET":"POST") ||
      req.headers.has("Content-Encoding")) return fail(404,"NOT_FOUND");
  try {
    if (owner) {
      if (req.headers.has("Authorization") || (op!=="settings"&&req.headers.get("Origin")!==url.origin))
        return fail(403,"FORBIDDEN");
      const json=["invite","cancel"].includes(op) &&
        req.headers.get("Content-Type")?.split(";")[0].trim().toLowerCase()==="application/json";
      let token=cookie(req);
      if (!token) return json ? fail(401,"UNAUTHORIZED") : page(headers,401,null);
      const screen=req.headers.get("X-Rondclave-Screen");
      if (screen!==null) {
        if (!HEX.test(screen)) return json ? fail(401,"UNAUTHORIZED") : page(headers,401,null);
        token+=screen;
      }
      let args;
      if (json) {
        try { args=await parse(req,"gadget_pilot"); }
        catch (e) { return fail(e instanceof RangeError?413:400,"INVALID_INPUT"); }
        if (!validOwnerArgs(op,args)) return fail(400,"INVALID_INPUT");
      } else args=op==="settings" ? (req.body?null:{}) : await parseForm(req,op);
      if (!args) return fail(400,"INVALID_INPUT");
      const reply=await send({auth:PRODUCT_OWNER,token,op,args,product_expected:cfg});
      if (reply.headers.get(PRODUCT_ABI)!=="2") return fail(503,"UNAVAILABLE");
      if (json) return new Response(reply.body,{status:reply.status,headers:{...headers,"Content-Type":"application/json"}});
      if (op!=="settings" && reply.status===200)
        return new Response(null,{status:303,headers:{...headers,Location:PRODUCT_PATH+"settings"}});
      return page(headers,reply.status,await reply.json());
    }
    const token=/^Bearer (rmw2_[a-f0-9]{64})$/u.exec(req.headers.get("Authorization")||"")?.[1];
    if (!token || await digest(token)!==cfg.digest) return fail(401,"UNAUTHORIZED");
    if (["Origin","Cookie","Sec-WebSocket-Protocol","X-Rondclave-Screen"].some(h=>req.headers.has(h)))
      return fail(404,"NOT_FOUND");
    const socketHeader=req.headers.get(PRODUCT_PINS);
    const channel_id=req.headers.get("X-Rondclave-Wake-Channel");
    const side_chat_hash=req.headers.get("X-Rondclave-Wake-Chat");
    if (op==="listen") {
      const pins=productPins(socketHeader);
      if (!pins || req.body || channel_id!==null || side_chat_hash!==null ||
          req.headers.get("Upgrade")?.toLowerCase()!=="websocket") return fail(400,"INVALID_INPUT");
      return await socket(cfg,pins);
    }
    if (req.headers.has("Upgrade") || socketHeader!==null ||
        (op!=="match"&&(side_chat_hash!==null||channel_id!==null))) return fail(400,"INVALID_INPUT");
    let args={};
    if (op==="match") {
      if (req.body || !HEX.test(channel_id??"") || !HEX.test(side_chat_hash??"")) return fail(400,"INVALID_INPUT");
      args={channel_id,side_chat_hash};
    } else if (op==="authorize") {
      if (req.headers.get("Content-Type")?.split(";")[0]!=="application/json") return fail(400,"INVALID_INPUT");
      try { args=await parse(req,"gadget_pilot"); }
      catch(e) { return fail(e instanceof RangeError?413:400,"INVALID_INPUT"); }
      if (!args || Object.keys(args).sort().join(",")!=="batch_id,channel_id,invite_id" ||
          ![args.batch_id,args.channel_id,args.invite_id].every(v=>typeof v==="string"&&HEX.test(v))) return fail(400,"INVALID_INPUT");
    } else if (req.body) return fail(400,"INVALID_INPUT");
    const reply=await send({auth:PRODUCT_AUTH,token,op,args,product_expected:cfg});
    if (reply.headers.get(PRODUCT_ABI)!=="2") return fail(503,"UNAVAILABLE");
    return new Response(reply.body,{status:reply.status,headers:{...headers,"Content-Type":"application/json"}});
  } catch { return fail(503,"UNAVAILABLE"); }
}
