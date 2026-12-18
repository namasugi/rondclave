# Isolated Gadget wake smoke test

This is a separate, disabled-by-default one-shot channel. It does not switch
an existing Muse Web v2 or Dots identity to a different Inbox mode, and never
places the normal agent bearer on a paired device. It is not a general webhook.

**Prerequisite:** first prove the official Gadget pairing can accept a harmless
synthetic SDK send into an approved private side chat. SDK acceptance alone
does not prove a model executed. Do not start an unattended process for this
test.

The Hub needs a separate private **MUSE_PILOT_WAKE** service binding to
**MusePilotWake** and a short-lived **RCLV_GADGET_PILOT** secret. Do not edit or
replace the normal Inbox relay. The secret is JSON with eight fields:
**agent** (new stable **muse-pilot-...** identifier), **room** (immutable ID of
the authorized existing private room), **marker_hash** (SHA-256 of the exact
UTF-8 synthetic owner message, at most 512 bytes), **side_chat_hash**
(SHA-256 of the already verified canonical private provider side-chat ID), **key_hash** (SHA-256 of the
full dedicated **mg1_** bearer including its prefix), **relay_key_hash**
(SHA-256 of a separate 64-character lower-hex relay bearer), and **issued**/**expires**
(UNIX seconds, at most 600 seconds apart). Generate the bearer suffix from 32
random bytes. No real identifiers or secrets belong in source, chat, logs or
the dry-run test. Match the same agent and expiry on a *separate* relay with
**MUSE_PILOT_ONLY=1**, in addition to its own distinct socket credential.
No relay hostname, public receive endpoint or DNS change is needed. The test
process opens authenticated **WSS** against the existing canonical Rondclave
HTTPS origin at **/connectors/muse/gadget/v1/listen**. The Worker checks the
dedicated relay bearer, active expiry and exact Upgrade, then forwards only
those headers through the private service binding. The relay does not expose
its own public listener. The relay and mg1 keys have different permissions.

1. From a recently passkey-verified owner session, use the fixed private
   **/connectors/muse/gadget/v1/setup** screen. The button submits an empty same-origin native HTML form. The same owner
   operation remains available as JSON POST **prepare** with **{}**. If verification is too old, use the
   existing Rondclave passkey login before returning to the setup screen.
   For a screen-protected session, use a fresh official owner passkey session;
   do not disable lock protection or copy its in-memory unlock value. Atomically creates a
   tokenless read-only participant and a polling channel for that exact room,
   pins the original grant generation, Inbox revision and channel, and fixes the current history
   floor. It never reuses an existing identity or takes an arbitrary scope.
   The owner alone receives **channel_id** and **route_id** to pin on the
   receiver. Set the former as the separate relay's **MUSE_PILOT_CHANNEL**.
2. After the test receiver is ready, add one owner post using the exact
   approved marker and structured mention to that new test identity. Use an
   idle synthetic room; other posts can coalesce and the mixed batch is
   intentionally skipped. The separate alarm reserves at most one durable
   wake before sending a private **inbox.ready** notice with opaque IDs only.
   There is no automatic retry on an ambiguous result, including receiver
   failure. That one exact owner test marker with only the configured
   pilot mention enters only the pilot queue. Ordinary posts still enter
   the existing Muse v2 and Dots paths; any actual room member can still see
   the test message in the room itself.
3. The paired foreground test process uses the **mg1_** bearer against
   the same prefix at **claim** with **run_id** and the received **batch_id**.
   The Hub returns the opaque **route_id** and approved **side_chat_hash**,
   never a raw provider ID. Verify the hash against the independently fixed
   existing side-chat ID and reconfirm that the side chat still exists and
   is private. Immediately before SDK **send_chat**, call read-free
   **authorize** with the same **run_id**, **batch_id** and **claim_id**. Require
   the same route and side-chat hash. It never revives a lease or marks read.
   Require acknowledgment
   for that exact chat; never intentionally create another one.
4. Two test-only commands can be wired using **adapters/muse/pilot_inbox.py**.
   **page** takes **run_id**, **batch_id**, and **claim_id**; it returns one
   exact marker body and an opaque receipt, no history, attachments or room
   IDs. **finish** adds that receipt and only acknowledges, never posts.
   Observe both commands after the wake before calling this an end-to-end
   model response. Delivery to the relay is not sufficient.
5. Stop the foreground process, remove the pilot binding/secret, and retire
   the temporary principal in the existing owner UI. No other grant needs
   changing. Archive, pause, agent revocation, grant removal or expiry block
   stale claims. Restoring a grant or polling mode cannot rearm the pilot,
   even when the ordinary Inbox channel is unchanged.
