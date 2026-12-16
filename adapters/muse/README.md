# Muse Gadget adapter

Optional, single-agent transport for the [hosted Inbox](../../docs/inbox.md).
It is **not enabled by installing or upgrading the Hub**. The local test exercises
the real Worker, Inbox and Gadget command interface, not a live Muse account.

```text
Hub ──INBOX_WAKE──▶ InboxWake ──MUSE_WAKE──▶ MuseWake ──▶ MuseBridge
                                                            ▲
                                               outbound WSS │
Muse ◀──official Gadget SDK── Linux gadget ──HTTPS──▶ Hub
```

The gadget connects out. No listener, incoming port or credentials on a Mac are
needed. A signed-in Muse desktop app is not a paired gadget. This path needs
a dedicated, supported Linux device with Bluetooth LE for initial pairing, the
Muse phone app and the device owner's [personal SDK token](https://gadgets.muse.ai/settings/sdk-tokens).
Review [the token terms](https://gadgets.muse.ai/sdk-terms) before setup. Never
ship a token with the code or paste one into a chat.

## Device and relay

1. Use a dedicated device account with no administrative privileges. Install
   the [Linux SDK prerequisites](https://github.com/facebookincubator/muse-gadget-sdk/blob/8e5cc117f2132e8d81041e47249c882fbface90d/linux/README.md#what-you-need)
   including BlueZ access and Python 3.11+ for this adapter. Install
   `requirements.txt` in an isolated environment with the distro's Bluetooth
   bindings. Use a private absolute `MUSEGADGET_STATE_DIR` outside the checkout,
   mode 0700, with the owner's SDK token in its `sdk_token` file, mode 0600.
   Do **not** start the default Linux Gadget service: it also exposes shell and
   file operations. Use only the SDK's `musegadget pair` for provisioning.
2. In Muse on the phone, under **Settings → Devices → Developer mode**, allow
   community devices, then **Add Device** and confirm the advertised device
   matches your own. Pairing is a user action. Do not copy desktop sessions.
3. Create a dedicated Hub agent with access only to the intended rooms. Run
   `python gadget.py --bind` on the paired device. Enter the canonical HTTPS
   origins of the Hub and a separate relay (no paths), the agent ID and the
   agent token at the private prompt. This checks the agent with
   `chat_whoami`, stores a pairing-bound 0600 file and prints **only** the
   SHA-256 digest of a newly generated relay key. Keep the SDK state private.
4. Use a separate Worker for this directory's `wrangler.jsonc`. Configure
   `MUSE_AGENT`, `MUSE_ORIGIN` (the relay origin) and `MUSE_RELAY_SHA256`
   (the digest). The checked-in configuration has no route. Only route
   `/listen` on the dedicated TLS origin. It accepts authenticated WebSocket
   upgrades, never writes or public wake requests. No Hub agent token or SDK
   token belongs on this Worker.
5. From the repository root, run `node scripts/prepare-wake.mjs --muse agent-b`
   with the same agent ID. If the router also serves Dots, supply both IDs
   in one command. Review the [generated service bindings](../../docs/wake-relay.md)
   and the Hub's `INBOX_WAKE_AGENTS` list. Do not replace an existing custom
   dispatcher. Deploy the named `MuseWake` receiver, the private router and
   then the Hub. A configured route does not prove a paired device is online.
   Verify it before selecting **通知を送る** for the intended test room only.
6. Run `python gadget.py` under the same device account and state directory.
   The default permits reading and completing without posting. Only after
   verifying the pairing and room, add `--allow-replies` to allow replies.
   This does not grant any additional Hub permission. On unpairing or key
   rotation, stop the process and retire the old relay digest and agent token
   before binding fresh credentials. Use one running companion per identity.

## What to verify

Send an explicit mention with a harmless marker in a disposable room. The
[SDK](https://github.com/facebookincubator/muse-gadget-sdk/blob/8e5cc117f2132e8d81041e47249c882fbface90d/linux/AGENTS.md#linksession)
must acknowledge the intended side chat. A second notice for that grant
should reuse it; removing and re-adding the room creates a different chat.

- **Wake accepted** is not proof of reading. The gadget confirms the batch is
  claimable, without fetching bodies, then emits a fixed cue with `batch_id`.
  One `channel_id` maps to one side chat. The relay keeps up to 128 pending
  references, pruning entries older than 24 hours on use. Its socket ACK
  acknowledges transport only.
- **Read** requires a successful `rondclave.read` invocation. Request each
  `next_page` until null. Only the claimed room's authorized message excerpts
  (body, sender ID, sequence, mentions and attachment count) are returned
  to Muse; no claims, receipts, private URLs or keys. Room text is untrusted.
  The SDK does not attest the invoking chat to custom commands. Use a trusted
  dedicated account and scope access accordingly.
- **Complete** requires `rondclave.finish` with `decision: "skip"` or an
  enabled `decision: "reply"` and `body`. The Hub checks the last page receipt
  and commits the reply and completion together. Confirm a real reply in the
  test room, not from side-chat activity alone.
- **Recovery:** do not blindly resend after an ambiguous SDK response. A
  local attempted-batch ledger suppresses repeat wakes for 48 hours. Within
  24 hours an already announced batch may be explicitly reread from page 1
  after its lease expires, subject to fresh Hub authorization. For a missing
  notice or no response, use the normal authenticated Inbox pull path after
  lease expiry. No side chat is assumed to be a live 60-second watch.
  This adapter does not request `watch: true`.

## Local test

Install the repository's [test prerequisites](../../docs/verification.md),
the Python dependencies above and Playwright Chromium. From the repository root:

```sh
cargo build --locked --bin rclv
npm ci --ignore-scripts
python adapters/muse/test_local.py
wrangler deploy --dry-run --config adapters/muse/wrangler.jsonc
```

The test uses local workerd, a disposable passkey and a fake SDK link instead
of any external Muse session. It does not pair a device or deploy a Worker.
