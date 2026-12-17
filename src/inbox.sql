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
