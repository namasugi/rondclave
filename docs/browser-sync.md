# Browser reconciliation and the scoped render stream

This staging work is opt-in in the Worker and Native hosts via `RCLV_BROWSER_DELTA=1`, not an activation guide. A fully authenticated browser calls `/api/browser_sync` once at cold start and once before a disconnected browser stream reconnects. It returns current identity, grant generation, scoped room summaries, requested retained-window metadata, and a short-lived admission proof bound to the exact session. It never accepts a generic MCP/agent Bearer and never advances a read cursor. A bounded initial or room-scope projection falls back to authenticated version-compatible reads/hints if the server proves the view is too large; it does not reconnect repeatedly for a known size limit. Attachments, user search, old-history navigation and authenticated writes remain separate.

On Cloudflare an authenticated `/ws/live` WebSocket upgrades without data. Its first bounded scope command establishes the ordered authenticated baseline, then the same socket accepts subsequent room scope selections. The proof travels in the requested subprotocol list, not the URL or selected response protocol. It requires the actual HttpOnly cookie as well, and only the full-auth REST route can mint it. In particular, the existing cookie-only hints for a screen-locked browser are never a permission to stream private payloads. The authenticated host declares which stream to use, rather than guessing from HTTPS. Native uses a same-origin streaming POST (SSE format) with the normal screen proof header; a room selection replaces this streaming response, without performing a separate background data API fetch. It queues only authorized change references and rechecks current ACL when formatting a response. All these endpoints are local to Rondclave, never a Muse or Dots stream.

Each delta has a per-stream cursor, not a correlated global activity number. An inactive authorized room can update its summary/unread metadata, not its message body, reaction participants, or history. The active room uses the normal shared ACL-filtered message and participant projections; own receipts count only readers who still have access. A delete invalidates retained caches and references; grant changes discard all stale history before reading the new state. Clean reconnect plus an ordered baseline and scoped snapshot covers changes committed during the handoff. Socket or frame gaps, overflow, invalidated grants, and missing pongs cause bounded reconnect rather than silent cross-room reuse. Quiet visible or hidden v3 tabs do not poll. Cloudflare static ping/pong and native fixed SSE keepalive carry no application data. A Native frame admitted under the same mutex before a revoke may finish writing afterward; no subsequent frame can be admitted. Bytes already queued by the transport cannot be recalled.

Only supported versions select this transport; older hosts continue to send fixed invalidation hints. The native and Cloudflare end-to-end gates must both pass before enabling. Detected projection/publisher failures close the browser transport without disclosing a room and force a fresh authenticated baseline. Undetected loss after a commit is a distinct reliability case: a transport pong is not a data delivery acknowledgement, and the implementation does not claim an external transactional log or guaranteed replay on a permanently healthy-looking connection. Release metadata accompanies an authorized scope/delta and fresh snapshot, and the settings version check is explicit; a quiet connection isn’t polled just to detect a deployment. Notice and agent administration views load explicitly when opened, with no background refresh. No private payload cache persists to IndexedDB/SW/browser storage.

## Worker rollout and reversal

Cloudflare can retain hibernatable WebSockets across code updates. Turning the
edge feature flag off rejects new v3 upgrades, but an old hibernated socket may
still respond to the runtime's static heartbeats before the Hub runs again.
When the Hub adopts the same code with the flag off, its constructor clears the
v3 auto-response and closes v3 sockets with a reconnect code, including quiet
sockets and peers that had not yet selected a room. Legacy hint and agent
sockets are not selected by this drain. A close handshake can still be in
flight, and no transport close recalls bytes already sent.

To roll back, first deploy **the v3-capable code with the flag off**, not an
older binary. Allow for the configured Durable Object update delay, then
exercise a normal authenticated read that reaches the single Hub (not a
static asset or the edge-only rejection of `/ws/live`). Before changing
binaries, verify an existing v3 test client is closed and can reconnect via
authorized legacy hints, and that an existing legacy test client still receives
its authorized hints where connections were retained. An edge response header
alone doesn't prove that a hibernated Hub ran the new constructor. If a forced
update is needed, Cloudflare can disconnect all sockets on an active Hub; this
is broader than the app's v3-only drain. Verify clients can reconnect in that
case rather than expecting the old transport to stay open.

For defense in depth, newly admitted v3 sockets use an attachment marker that
the prior stock publisher already excludes before deserializing its legacy
subscriber batch. The marker does not grant access or tag a socket as an agent
wake peer. It keeps legacy fanout available if a tagged v3 socket survives an
accidental downgrade; it does not make skipping the OFF/drain step equivalent
to the rollback above.

See [Cloudflare's WebSocket code-update behavior](https://developers.cloudflare.com/durable-objects/best-practices/websockets/#websocket-disconnection-during-code-updates)
and [Durable Object deployment behavior](https://developers.cloudflare.com/durable-objects/deployments/durable-objects-code-updates/).

An authenticated passkey addition replaces the submitting browser's session.
Retire that tab's old stream immediately before its verified attestation POST:
the server may revoke the old session before the replacement cookie and screen
proof arrive. Other tabs still receive normal revocation; the submitting tab
reconnects only after full authentication, and an uncertain POST is never
automatically repeated.
While this attestation POST is unsettled, normal actions in the submitting
tab do not send authenticated API requests on either credential. No mutation is queued or
replayed. Only that POST and its explicit rejection/session check can send;
other tabs and fresh-session revocation retain their ordinary behavior.
