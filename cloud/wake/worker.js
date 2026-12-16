import { WorkerEntrypoint } from "cloudflare:workers";
import { routeWake } from "./relay.js";

// Only the Hub's named Service Binding is allowed to enter the relay.
export class InboxWake extends WorkerEntrypoint {
  fetch(request) {
    return routeWake(request, this.env);
  }
}

export default {
  fetch() { return new Response(null, { status: 404 }); },
};
