CREATE TABLE IF NOT EXISTS control (
  singleton INTEGER PRIMARY KEY CHECK(singleton=1), manual INTEGER NOT NULL DEFAULT 0,
  epoch INTEGER NOT NULL DEFAULT 0, quota_day INTEGER NOT NULL DEFAULT -1,
  usage_day INTEGER NOT NULL DEFAULT -1, writes INTEGER NOT NULL DEFAULT 0
);
INSERT OR IGNORE INTO control(singleton) VALUES(1);
CREATE TABLE IF NOT EXISTS identities (
  id TEXT PRIMARY KEY, display_name TEXT NOT NULL, role TEXT NOT NULL CHECK(role IN ('owner','agent')),
  kind TEXT NOT NULL, token_hash TEXT UNIQUE, disabled INTEGER NOT NULL DEFAULT 0,
  cursor INTEGER NOT NULL DEFAULT 0, created_at INTEGER NOT NULL, last_seen_at INTEGER
);
INSERT OR IGNORE INTO identities(id,display_name,role,kind,created_at) VALUES('boss','オーナー','owner','human',0);
CREATE TABLE IF NOT EXISTS rooms (
  id TEXT PRIMARY KEY, name TEXT NOT NULL, topic TEXT NOT NULL,
  created_by TEXT NOT NULL REFERENCES identities(id), created_at INTEGER NOT NULL,
  client_room_id TEXT NOT NULL, archived INTEGER NOT NULL DEFAULT 0,
  UNIQUE(created_by,client_room_id)
);
CREATE TABLE IF NOT EXISTS messages (
  seq INTEGER PRIMARY KEY AUTOINCREMENT, room_id TEXT NOT NULL REFERENCES rooms(id),
  author_id TEXT NOT NULL REFERENCES identities(id), kind TEXT NOT NULL DEFAULT 'text',
  body TEXT NOT NULL, reply_to INTEGER REFERENCES messages(seq), client_msg_id TEXT NOT NULL,
  created_at INTEGER NOT NULL, UNIQUE(author_id,client_msg_id)
);
CREATE INDEX IF NOT EXISTS messages_room_seq ON messages(room_id,seq);
CREATE INDEX IF NOT EXISTS messages_author_room ON messages(author_id,room_id,seq);
CREATE TABLE IF NOT EXISTS owner_read(room_id TEXT PRIMARY KEY REFERENCES rooms(id), last_seq INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS sessions(hash TEXT PRIMARY KEY, expires INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS login_failures(bucket TEXT PRIMARY KEY, failures INTEGER NOT NULL, until_time INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS events (
  id INTEGER PRIMARY KEY AUTOINCREMENT, action TEXT NOT NULL, epoch INTEGER NOT NULL, created_at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS message_features (
  seq INTEGER PRIMARY KEY REFERENCES messages(seq),
  quote_of INTEGER REFERENCES messages(seq),
  mentions_json TEXT NOT NULL,
  files_json TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS attachment_data (
  id TEXT PRIMARY KEY,
  message_seq INTEGER NOT NULL REFERENCES messages(seq),
  data_base64 TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS attachments_by_message ON attachment_data(message_seq);
CREATE TABLE IF NOT EXISTS message_reactions (
  seq INTEGER PRIMARY KEY REFERENCES messages(seq),
  reactions_json TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS avatars (
  identity_id TEXT PRIMARY KEY REFERENCES identities(id),
  avatar_version TEXT NOT NULL CHECK(length(avatar_version)=64),
  mime TEXT NOT NULL CHECK(mime IN ('image/png','image/jpeg','image/webp')),
  data_base64 TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS attachment_thumbnails (
  id TEXT PRIMARY KEY REFERENCES attachment_data(id) ON DELETE CASCADE,
  message_seq INTEGER NOT NULL REFERENCES messages(seq),
  data_base64 TEXT NOT NULL CHECK(length(data_base64) BETWEEN 1 AND 43692)
);

-- Do not reinterpret existing rooms as open. Missing policy means private.
-- The legacy identities.role CHECK only distinguishes boss from other authors.
-- Membership, not the legacy column, is authoritative for all access decisions.
CREATE TABLE IF NOT EXISTS membership (
  id TEXT PRIMARY KEY REFERENCES identities(id),
  role TEXT NOT NULL CHECK(role IN ('owner','agent','member')),
  permission TEXT NOT NULL CHECK(permission IN ('read','write')),
  since_seq INTEGER NOT NULL CHECK(since_seq>=0),
  generation INTEGER NOT NULL DEFAULT 0,
  CHECK((role='owner')=(id='boss'))
);
CREATE TABLE IF NOT EXISTS owner_access (
  singleton INTEGER PRIMARY KEY CHECK(singleton=1),
  setup_hash TEXT, setup_expires INTEGER, setup_origin TEXT, recovery_hash TEXT
);
INSERT OR IGNORE INTO membership(id,role,permission,since_seq)
  SELECT id,role,'write',0 FROM identities
  WHERE NOT EXISTS (SELECT 1 FROM owner_access WHERE singleton=1);
INSERT OR IGNORE INTO owner_access(singleton) VALUES (1);
-- Old unsigned-principal sessions never qualify as browser sessions.
DELETE FROM sessions;
CREATE TABLE IF NOT EXISTS room_policy (
  room_id TEXT PRIMARY KEY REFERENCES rooms(id),
  visibility TEXT NOT NULL CHECK(visibility IN ('open','private'))
);
CREATE TABLE IF NOT EXISTS room_grants (
  room_id TEXT NOT NULL REFERENCES rooms(id),
  id TEXT NOT NULL REFERENCES membership(id),
  permission TEXT NOT NULL CHECK(permission IN ('read','write','none')),
  since_seq INTEGER NOT NULL CHECK(since_seq>=0),
  PRIMARY KEY(room_id,id)
);
CREATE INDEX IF NOT EXISTS room_grants_user ON room_grants(id);
CREATE TABLE IF NOT EXISTS member_read (
  id TEXT NOT NULL REFERENCES membership(id),
  room_id TEXT NOT NULL REFERENCES rooms(id), last_seq INTEGER NOT NULL,
  PRIMARY KEY(id,room_id)
);
CREATE TABLE IF NOT EXISTS room_lifecycle (
  room_id TEXT PRIMARY KEY REFERENCES rooms(id),
  version INTEGER NOT NULL CHECK(version>0),
  deleted INTEGER NOT NULL CHECK(deleted IN (0,1))
);
CREATE TABLE IF NOT EXISTS room_pins (
  viewer TEXT NOT NULL REFERENCES membership(id),
  room_id TEXT NOT NULL REFERENCES rooms(id),
  PRIMARY KEY(viewer,room_id)
);
CREATE INDEX IF NOT EXISTS room_pins_room ON room_pins(room_id);
CREATE INDEX IF NOT EXISTS member_read_room ON member_read(room_id);
CREATE TABLE IF NOT EXISTS room_purge (
  room_id TEXT PRIMARY KEY REFERENCES room_lifecycle(room_id),
  after_seq INTEGER NOT NULL CHECK(after_seq>=0)
);
-- One policy for all read/write paths, including remote references and blobs.
-- A grant can narrow open access or authorize a private room.
CREATE VIEW IF NOT EXISTS room_access AS
  SELECT r.id AS room_id, h.id AS viewer, h.role,
    COALESCE(p.visibility,'private') AS visibility,
    CASE WHEN h.role='owner' THEN 'write' ELSE COALESCE(g.permission,h.permission) END AS permission,
    CASE WHEN h.role='owner' THEN 0 ELSE max(h.since_seq,COALESCE(g.since_seq,0)) END AS since_seq
  FROM rooms r JOIN membership h ON 1=1 JOIN identities i ON i.id=h.id AND i.disabled=0
  LEFT JOIN room_policy p ON p.room_id=r.id
  LEFT JOIN room_grants g ON g.room_id=r.id AND g.id=h.id
  WHERE r.archived=0
    AND NOT EXISTS (SELECT 1 FROM room_lifecycle v WHERE v.room_id=r.id AND v.deleted=1)
    AND (h.role='owner' OR g.permission IN ('read','write')
      OR (g.permission IS NULL AND p.visibility='open'));
CREATE TABLE IF NOT EXISTS invitations (
  id TEXT PRIMARY KEY, token_hash TEXT NOT NULL UNIQUE,
  permission TEXT NOT NULL CHECK(permission IN ('read','write')),
  expires INTEGER NOT NULL, display_name TEXT, user_id TEXT,
  credential_id TEXT UNIQUE, credential TEXT, confirmation_hash TEXT, failures INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS invitation_expiry ON invitations(expires);
-- Only an unclaimed invitation can start a flow. State and browser secrets
-- are stored as digests, and PKCE/nonce are erased at the single lookup.
CREATE TABLE IF NOT EXISTS sso_flows (
  state_hash TEXT PRIMARY KEY,
  invite_id TEXT NOT NULL REFERENCES invitations(id) ON DELETE CASCADE,
  origin TEXT NOT NULL, browser_hash TEXT NOT NULL, bucket TEXT NOT NULL,
  provider TEXT NOT NULL, issuer TEXT NOT NULL, expires INTEGER NOT NULL,
  nonce TEXT, pkce TEXT, stamp_hash TEXT, handoff_hash TEXT UNIQUE,
  binding TEXT, email TEXT, email_verified INTEGER CHECK(email_verified IN (0,1))
);
CREATE INDEX IF NOT EXISTS sso_invite ON sso_flows(invite_id);
CREATE INDEX IF NOT EXISTS sso_expiry ON sso_flows(expires);
-- Temporary evidence for the owner's pending queue, never a login identity.
CREATE TABLE IF NOT EXISTS sso_pending (
  invite_id TEXT PRIMARY KEY REFERENCES invitations(id) ON DELETE CASCADE,
  credential_id TEXT NOT NULL, provider TEXT NOT NULL,
  binding TEXT NOT NULL CHECK(length(binding)=64),
  email TEXT, email_verified INTEGER CHECK(email_verified IN (0,1))
);
CREATE TABLE IF NOT EXISTS passkeys (
  id TEXT PRIMARY KEY, identity_id TEXT NOT NULL REFERENCES membership(id),
  user_id TEXT NOT NULL, credential TEXT NOT NULL,
  stamp TEXT NOT NULL, created_at INTEGER NOT NULL, last_used_at INTEGER
);
CREATE INDEX IF NOT EXISTS passkeys_identity ON passkeys(identity_id);
CREATE TABLE IF NOT EXISTS browser_sessions (
  hash TEXT PRIMARY KEY, passkey_id TEXT NOT NULL REFERENCES passkeys(id) ON DELETE CASCADE,
  created_at INTEGER NOT NULL, expires INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS browser_session_key ON browser_sessions(passkey_id);
CREATE INDEX IF NOT EXISTS browser_session_expiry ON browser_sessions(expires);
CREATE TABLE IF NOT EXISTS ceremonies (
  ticket_hash TEXT PRIMARY KEY, mode TEXT NOT NULL CHECK(mode IN ('setup','login','recover','invite','add')),
  origin TEXT NOT NULL, expires INTEGER NOT NULL, subject_hash TEXT,
  user_id TEXT, display_name TEXT, state TEXT, bucket TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS ceremony_expiry ON ceremonies(expires);
CREATE INDEX IF NOT EXISTS ceremony_bucket ON ceremonies(bucket,expires);
