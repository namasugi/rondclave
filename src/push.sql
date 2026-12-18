-- Human device authorizations, separate from AI wake/inbox/webhooks.
CREATE TABLE IF NOT EXISTS push_preferences (
  actor TEXT PRIMARY KEY REFERENCES membership(id) ON DELETE CASCADE,
  categories INTEGER NOT NULL,
  revision TEXT NOT NULL,
  device_revision TEXT NOT NULL DEFAULT ''
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS push_muted_tables (
  actor TEXT NOT NULL REFERENCES membership(id) ON DELETE CASCADE,
  room_id TEXT NOT NULL REFERENCES rooms(id) ON DELETE CASCADE,
  PRIMARY KEY(actor,room_id)
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS push_devices (
  id TEXT PRIMARY KEY,
  actor TEXT NOT NULL REFERENCES membership(id) ON DELETE CASCADE,
  passkey_id TEXT NOT NULL REFERENCES passkeys(id) ON DELETE CASCADE,
  last_session TEXT NOT NULL,
  endpoint_hash TEXT NOT NULL UNIQUE,
  sealed TEXT NOT NULL,
  revision TEXT NOT NULL,
  expires INTEGER NOT NULL,
  last_attempt INTEGER NOT NULL DEFAULT 0
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS push_device_actor ON push_devices(actor);
CREATE INDEX IF NOT EXISTS push_device_session ON push_devices(last_session);
CREATE INDEX IF NOT EXISTS push_device_passkey ON push_devices(passkey_id);
CREATE INDEX IF NOT EXISTS push_device_expires ON push_devices(expires);
CREATE TABLE IF NOT EXISTS push_jobs (
  ticket TEXT PRIMARY KEY,
  device TEXT NOT NULL REFERENCES push_devices(id) ON DELETE CASCADE,
  device_revision TEXT NOT NULL,
  actor_generation INTEGER NOT NULL,
  room_id TEXT REFERENCES rooms(id) ON DELETE CASCADE,
  seq INTEGER,
  categories INTEGER NOT NULL,
  invite_id TEXT REFERENCES invitations(id) ON DELETE CASCADE,
  management_id TEXT REFERENCES management_requests(id) ON DELETE CASCADE,
  created INTEGER NOT NULL,
  attempted INTEGER NOT NULL DEFAULT 0
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS push_pending ON push_jobs(attempted,created);
CREATE INDEX IF NOT EXISTS push_device_jobs ON push_jobs(device,created);
CREATE INDEX IF NOT EXISTS push_jobs_table ON push_jobs(room_id);
CREATE INDEX IF NOT EXISTS push_jobs_invite ON push_jobs(invite_id) WHERE invite_id IS NOT NULL;
CREATE INDEX IF NOT EXISTS push_jobs_mgmt ON push_jobs(management_id) WHERE management_id IS NOT NULL;
