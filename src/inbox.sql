-- Hosted only. No copies of chat, images, bearer tokens or callback URLs.
CREATE TABLE IF NOT EXISTS inbox_agents (
  agent_id TEXT PRIMARY KEY REFERENCES membership(id),
  revision TEXT NOT NULL,
  ai_mentions INTEGER NOT NULL CHECK(ai_mentions IN (0,1)),
  mode TEXT NOT NULL CHECK(mode IN ('poll','notify')),
  max_per_minute INTEGER NOT NULL CHECK(max_per_minute BETWEEN 1 AND 60)
);
-- A missing timing row keeps the historical 20-second default, including on
-- older SQLite state and normal Muse-created Inbox subscriptions.
CREATE TABLE IF NOT EXISTS inbox_timing (
  agent_id TEXT PRIMARY KEY REFERENCES inbox_agents(agent_id) ON DELETE CASCADE,
  batch_delay_s INTEGER NOT NULL CHECK(batch_delay_s BETWEEN 0 AND 60)
) WITHOUT ROWID;
-- channel_id is an opaque route scoped to one uninterrupted room grant.
CREATE TABLE IF NOT EXISTS inbox_channels (
  channel_id TEXT PRIMARY KEY,
  agent_id TEXT NOT NULL REFERENCES inbox_agents(agent_id) ON DELETE CASCADE,
  room_id TEXT NOT NULL REFERENCES rooms(id),
  watch_epoch INTEGER, watch_id TEXT, watch_run TEXT,
  idle_until INTEGER NOT NULL DEFAULT 0,
  live_until INTEGER NOT NULL DEFAULT 0,
  UNIQUE(agent_id,room_id)
);
CREATE INDEX IF NOT EXISTS inbox_room ON inbox_channels(room_id);
-- Only policy changes cost a row. Re-reading a range must use the filter
-- effective when each post arrived, not today's setting or a copy of its body.
CREATE TABLE IF NOT EXISTS inbox_ai_policy (
  channel_id TEXT NOT NULL REFERENCES inbox_channels(channel_id) ON DELETE CASCADE,
  after_seq INTEGER NOT NULL,
  enabled INTEGER NOT NULL CHECK(enabled IN (0,1)),
  PRIMARY KEY(channel_id,after_seq)
) WITHOUT ROWID;
-- One mutable tail per channel and epoch. Claim freezes its range forever.
-- A null due time means a hint has been reserved, NOT that work is complete.
CREATE TABLE IF NOT EXISTS inbox_batches (
  batch_id TEXT PRIMARY KEY,
  channel_id TEXT NOT NULL REFERENCES inbox_channels(channel_id) ON DELETE CASCADE,
  epoch INTEGER NOT NULL,
  first_seq INTEGER NOT NULL, through_seq INTEGER NOT NULL,
  last_ms INTEGER NOT NULL, due_ms INTEGER, human_due_ms INTEGER,
  open INTEGER NOT NULL DEFAULT 1,
  attempt_id TEXT, attempts INTEGER NOT NULL DEFAULT 0,
  claim_id TEXT, run_id TEXT, claim_until INTEGER NOT NULL DEFAULT 0,
  provisional INTEGER NOT NULL DEFAULT 0,
  completion TEXT, reply_seq INTEGER
);
CREATE UNIQUE INDEX IF NOT EXISTS inbox_tail ON inbox_batches(channel_id,epoch) WHERE open=1;
CREATE INDEX IF NOT EXISTS inbox_pending ON inbox_batches(channel_id,epoch,first_seq) WHERE completion IS NULL;
CREATE INDEX IF NOT EXISTS inbox_batches_due ON inbox_batches(epoch,due_ms) WHERE completion IS NULL AND due_ms IS NOT NULL;
CREATE INDEX IF NOT EXISTS inbox_history ON inbox_batches(channel_id);
CREATE INDEX IF NOT EXISTS inbox_reply ON inbox_batches(reply_seq) WHERE reply_seq IS NOT NULL;
-- Keep previously charged attempts across configuration and permission changes.
CREATE TABLE IF NOT EXISTS inbox_slots (
  agent_id TEXT NOT NULL, sent_ms INTEGER NOT NULL, attempt_id TEXT PRIMARY KEY
);
CREATE INDEX IF NOT EXISTS inbox_slot_window ON inbox_slots(agent_id,sent_ms DESC);

-- Web connector routes follow the uninterrupted room subscription. Only
-- hashes of provider chat IDs and bearer credentials remain at rest.
CREATE TABLE IF NOT EXISTS muse_web_bindings (
  channel_id TEXT PRIMARY KEY REFERENCES inbox_channels(channel_id) ON DELETE CASCADE,
  chat_hash TEXT NOT NULL UNIQUE,
  key_hash TEXT UNIQUE,
  identity_key TEXT NOT NULL,
  generation INTEGER NOT NULL DEFAULT 0,
  origin TEXT NOT NULL,
  permission TEXT NOT NULL CHECK(permission IN ('read','write')),
  expires INTEGER NOT NULL
);
-- No route, credential, or owner data remains after subscription removal.
-- A fingerprint prevents reopening a private chat for a different grant.
CREATE TABLE IF NOT EXISTS muse_web_used_chats (
  chat_hash TEXT PRIMARY KEY,
  channel_id TEXT NOT NULL
) WITHOUT ROWID;

-- One optional manual service identity. Registration itself issues no room
-- routes. Replacing the agent credential destroys the registration and routes.
CREATE TABLE IF NOT EXISTS muse_services (
  agent_id TEXT PRIMARY KEY REFERENCES inbox_agents(agent_id) ON DELETE CASCADE,
  key_hash TEXT NOT NULL UNIQUE,
  identity_key TEXT NOT NULL,
  origin TEXT NOT NULL,
  room_cap TEXT,
  expires INTEGER NOT NULL,
  revision TEXT NOT NULL
);
-- A route ends when either the subscription or the registration ends.
-- No chat URL, raw chat UUID, service key or issued route handle is retained.
CREATE TABLE IF NOT EXISTS muse_service_routes (
  channel_id TEXT PRIMARY KEY REFERENCES inbox_channels(channel_id) ON DELETE CASCADE,
  agent_id TEXT NOT NULL REFERENCES muse_services(agent_id) ON DELETE CASCADE,
  chat_hash TEXT NOT NULL UNIQUE,
  approval TEXT NOT NULL,
  permission TEXT NOT NULL CHECK(permission IN ('read','write')),
  after_seq INTEGER NOT NULL CHECK(after_seq>=0)
);
CREATE INDEX IF NOT EXISTS muse_service_agent ON muse_service_routes(agent_id);

-- Full room actions require separate consent. An existing reply-only route
-- is unchanged on migration. An older deployment changing a route changes
-- its approval revision too, so a rollback cannot revive stale consent.
CREATE TABLE IF NOT EXISTS muse_service_actions (
  channel_id TEXT PRIMARY KEY REFERENCES muse_service_routes(channel_id) ON DELETE CASCADE,
  approval TEXT NOT NULL
) WITHOUT ROWID;

-- Generic callbacks are independent of the legacy ID-only Dots/Muse transports.
-- Only a sealed receiver URL and opaque ranges are persisted, never preview text.
CREATE TABLE IF NOT EXISTS inbox_webhooks (
  agent_id TEXT PRIMARY KEY REFERENCES inbox_agents(agent_id) ON DELETE CASCADE,
  generation TEXT NOT NULL,
  sealed_receiver TEXT NOT NULL,
  receiver_origin TEXT NOT NULL,
  after_seq INTEGER NOT NULL,
  last_probe_ms INTEGER NOT NULL DEFAULT 0,
  last_probe_id TEXT,
  verified INTEGER NOT NULL DEFAULT 0,
  scope_revision TEXT NOT NULL,
  agent_kind TEXT NOT NULL CHECK(agent_kind IN ('claude_code','codex','other'))
);
CREATE TABLE IF NOT EXISTS inbox_webhook_channels (
  channel_id TEXT PRIMARY KEY REFERENCES inbox_channels(channel_id) ON DELETE CASCADE,
  generation TEXT NOT NULL,
  after_seq INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS inbox_webhook_windows (
  event_id TEXT PRIMARY KEY,
  generation TEXT NOT NULL,
  channel_id TEXT NOT NULL REFERENCES inbox_channels(channel_id) ON DELETE CASCADE,
  epoch INTEGER NOT NULL,
  first_seq INTEGER NOT NULL,
  through_seq INTEGER NOT NULL,
  expires_ms INTEGER NOT NULL,
  due_ms INTEGER,
  open INTEGER NOT NULL DEFAULT 1,
  attempt_id TEXT,
  attempts INTEGER NOT NULL DEFAULT 0
);
CREATE UNIQUE INDEX IF NOT EXISTS inbox_webhook_tail ON inbox_webhook_windows(channel_id,generation,epoch) WHERE open=1;
CREATE INDEX IF NOT EXISTS inbox_webhook_history ON inbox_webhook_windows(channel_id,generation,epoch,first_seq);
CREATE INDEX IF NOT EXISTS inbox_webhook_due ON inbox_webhook_windows(epoch,due_ms);

-- An explicit, temporary Gadget pilot seat. Preserve the pinned generation
-- even when the normal Inbox channel is deleted: a regrant never rearms it.
CREATE TABLE IF NOT EXISTS gadget_pilot_seats (
  agent_id TEXT PRIMARY KEY REFERENCES membership(id),
  room_id TEXT NOT NULL,
  channel_id TEXT NOT NULL UNIQUE,
  grant_generation INTEGER NOT NULL,
  inbox_revision TEXT NOT NULL,
  after_seq INTEGER NOT NULL CHECK(after_seq>=0),
  marker_hash TEXT NOT NULL,
  side_chat_hash TEXT NOT NULL,
  key_hash TEXT NOT NULL,
  expires INTEGER NOT NULL,
  attempted_batch TEXT
) WITHOUT ROWID;

-- Independent launcher consent inherits only the one explicit V2 route.
-- Deleting the V2 route invalidates it without inspecting the wake binding.
CREATE TABLE IF NOT EXISTS muse_wake_routes (
  channel_id TEXT PRIMARY KEY REFERENCES muse_service_routes(channel_id) ON DELETE CASCADE,
  approval TEXT NOT NULL,
  grant_generation INTEGER NOT NULL,
  inbox_revision TEXT NOT NULL,
  key_hash TEXT NOT NULL,
  generation TEXT NOT NULL,
  after_seq INTEGER NOT NULL,
  last_seq INTEGER NOT NULL,
  last_batch TEXT
) WITHOUT ROWID;

-- General Muse wake consent remains separate from the historical pilot.
-- App registration never creates a room grant or mirrors all V2 routes.
CREATE TABLE IF NOT EXISTS muse_wake_installs (
  agent_id TEXT PRIMARY KEY REFERENCES muse_services(agent_id) ON DELETE CASCADE,
  generation TEXT NOT NULL,
  key_hash TEXT NOT NULL,
  origin TEXT NOT NULL,
  created_at INTEGER NOT NULL
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS muse_wake_room_invites (
  agent_id TEXT NOT NULL REFERENCES muse_wake_installs(agent_id) ON DELETE CASCADE,
  room_id TEXT NOT NULL REFERENCES rooms(id),
  generation TEXT NOT NULL,
  after_seq INTEGER NOT NULL CHECK(after_seq>=0),
  permission TEXT NOT NULL CHECK(permission IN ('read','write')),
  grant_owned INTEGER NOT NULL CHECK(grant_owned IN (0,1)),
  channel_id TEXT REFERENCES muse_service_routes(channel_id) ON DELETE CASCADE,
  approval TEXT,
  chat_hash TEXT,
  last_seq INTEGER NOT NULL DEFAULT 0 CHECK(last_seq>=0),
  last_batch TEXT,
  PRIMARY KEY(agent_id,room_id),
  CHECK((channel_id IS NULL AND approval IS NULL AND chat_hash IS NULL) OR
        (channel_id IS NOT NULL AND approval IS NOT NULL AND chat_hash IS NOT NULL))
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS muse_wake_invites_room ON muse_wake_room_invites(room_id);
CREATE INDEX IF NOT EXISTS muse_wake_invites_channel ON muse_wake_room_invites(channel_id) WHERE channel_id IS NOT NULL;

-- Whether assigned manually or proposed by this app, a previously used room
-- never looks fresh again. This tombstone carries no provider chat ID.
CREATE TABLE IF NOT EXISTS muse_wake_room_history (
  agent_id TEXT NOT NULL REFERENCES identities(id),
  room_id TEXT NOT NULL REFERENCES rooms(id),
  PRIMARY KEY(agent_id,room_id)
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS muse_wake_provision_jobs (
  invite_id TEXT PRIMARY KEY,
  agent_id TEXT NOT NULL,
  room_id TEXT NOT NULL,
  install_id TEXT NOT NULL,
  channel_id TEXT NOT NULL REFERENCES inbox_channels(channel_id) ON DELETE CASCADE,
  candidate_hash TEXT NOT NULL UNIQUE,
  attempt_id TEXT,
  challenge_hash TEXT,
  claim_epoch INTEGER,
  first_batch TEXT,
  trigger_seq INTEGER,
  expires_at INTEGER,
  permitted_at INTEGER,
  provider_ack INTEGER NOT NULL DEFAULT 0 CHECK(provider_ack IN (0,1)),
  connector_confirm INTEGER NOT NULL DEFAULT 0 CHECK(connector_confirm IN (0,1)),
  done INTEGER NOT NULL DEFAULT 0 CHECK(done IN (0,1)),
  UNIQUE(agent_id,room_id),
  FOREIGN KEY(agent_id,room_id) REFERENCES muse_wake_room_invites(agent_id,room_id) ON DELETE CASCADE
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS inbox_notification_state (
  agent_id TEXT PRIMARY KEY REFERENCES inbox_agents(agent_id) ON DELETE CASCADE,
  enabled INTEGER NOT NULL CHECK(enabled IN (0,1))
) WITHOUT ROWID;
