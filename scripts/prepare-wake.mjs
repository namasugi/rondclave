// Offline: generate opt-in, local Wrangler configs. Never read secrets or deploy.
import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { parseArgs } from "node:util";
import { validAgent } from "../cloud/wake-routes.js";

const { values: { dots, muse } } = parseArgs({ options: {
  dots: { type: "string" }, muse: { type: "string" },
} });
if (dots === muse || [dots, muse].some(id => id !== undefined && !validAgent(id))) {
  throw new Error("Specify --dots <agent-id>, --muse <agent-id>, or both with distinct IDs.");
}
const hub = JSON.parse(readFileSync("wrangler.jsonc", "utf8"));
const relay = JSON.parse(readFileSync("wrangler.wake.jsonc", "utf8"));
if (relay.workers_dev !== false || relay.preview_urls !== false || relay.routes || relay.route ||
    relay.services || relay.vars || relay.name === hub.name ||
    hub.vars?.INBOX_WAKE_AGENTS !== undefined || hub.services?.some(s => s.binding === "INBOX_WAKE")) {
  throw new Error("Review existing routes and service bindings before connecting a relay.");
}
relay.vars = {};
if (dots) relay.vars.DOTS_AGENT = dots;
if (muse) {
  relay.vars.MUSE_AGENT = muse;
  relay.services = [{ binding: "MUSE_WAKE", service: "rondclave-muse", entrypoint: "MuseWake" }];
}
(hub.vars ??= {}).INBOX_WAKE_AGENTS = [dots, muse].filter(Boolean);
(hub.services ??= []).push({ binding: "INBOX_WAKE", service: relay.name, entrypoint: "InboxWake" });
const files = [["wrangler.local.wake.jsonc", relay], ["wrangler.local.hub.jsonc", hub]];
if (files.some(([path]) => existsSync(path))) throw new Error("Move your previous local configs first.");
for (const [path, config] of files) {
  writeFileSync(path, JSON.stringify(config, null, 2) + "\n", { flag: "wx", mode: 0o600 });
  console.log(path);
}
