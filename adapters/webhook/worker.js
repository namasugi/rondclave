import { WorkerEntrypoint } from "cloudflare:workers";
import { bridge } from "./bridge-worker.mjs";

// No public route. Configure the Hub's service binding to this entrypoint.
export default { fetch: () => new Response(null,{status:404}) };
export class WebhookEgress extends WorkerEntrypoint {
  fetch(request) { return bridge(request,this.env); }
}
