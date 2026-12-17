import http from "node:http";
import { Readable } from "node:stream";
import { INGRESS_PATH } from "./bridge-protocol.mjs";
import { webhookIngress } from "./ingress.mjs";

const port=Number(process.env.RCLV_EGRESS_PORT ?? 4329);
if (!Number.isInteger(port) || port<1024 || port>65535) throw new Error("Invalid loopback port");
const route=await webhookIngress(process.env.RCLV_EGRESS_HMAC_KEY);
const server=http.createServer({requestTimeout:5000,headersTimeout:4500,keepAliveTimeout:1000,maxHeaderSize:8192},
  async (incoming,out)=>{
    const signal=new AbortController();
    out.once("close",()=>signal.abort());
    const timeout=setTimeout(()=>{ signal.abort(); if(!out.writableEnded) out.destroy(); },4300);
    try {
      if (incoming.method!=="POST" || incoming.url!==INGRESS_PATH) { out.writeHead(404).end(); return; }
      // The externally configured HTTPS origin never comes from Host/forwarded headers.
      const req=new Request("http://127.0.0.1"+INGRESS_PATH,{
        method:"POST",headers:incoming.headers,body:Readable.toWeb(incoming),duplex:"half",signal:signal.signal,
      });
      const answer=await route(req);
      if (out.destroyed) return;
      out.writeHead(answer.status,Object.fromEntries(answer.headers)).end();
    } catch { if (!out.destroyed) out.writeHead(502).end(); }
    finally { clearTimeout(timeout); }
  });
server.maxConnections=32;
server.listen(port,"127.0.0.1",()=>console.log("Rondclave private egress listening on loopback"));
