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
-- Owner-selected presentation only. Existing provider/transport identity,
-- credentials, permission generations, room grants and subscriptions stay separate.
CREATE TABLE IF NOT EXISTS agent_types (
  agent_id TEXT PRIMARY KEY REFERENCES identities(id) ON DELETE CASCADE,
  agent_type TEXT NOT NULL CHECK(agent_type IN
    ('dots','codex','claude_duet','claude_code','muse','grokbot','gemini','other'))
) WITHOUT ROWID;
-- An identity's original ID stays reserved in identities. Changed handles
-- belong permanently to the same identity, even when no longer displayed.
CREATE TABLE IF NOT EXISTS user_handles (
  handle TEXT PRIMARY KEY,
  identity_id TEXT NOT NULL REFERENCES identities(id),
  active INTEGER NOT NULL CHECK(active IN (0,1))
);
CREATE UNIQUE INDEX IF NOT EXISTS current_handle ON user_handles(identity_id) WHERE active=1;
CREATE VIEW IF NOT EXISTS public_profiles AS
  SELECT i.id,i.display_name,i.kind,i.disabled,i.created_at,i.cursor,
         COALESCE((SELECT handle FROM user_handles WHERE identity_id=i.id AND active=1),i.id) AS handle
  FROM identities i;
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
  created_at INTEGER NOT NULL, edited_at INTEGER, UNIQUE(author_id,client_msg_id)
);
DROP INDEX IF EXISTS messages_room_seq;
CREATE INDEX IF NOT EXISTS messages_room_seq_meta ON messages(room_id,seq,kind,author_id);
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
-- Snapshot only non-default handles. Mentions themselves still target stable IDs.
CREATE TABLE IF NOT EXISTS message_handles (
  seq INTEGER PRIMARY KEY REFERENCES message_features(seq) ON DELETE CASCADE,
  handles_json TEXT NOT NULL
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
-- A reader is counted once, regardless of tabs, devices or Inbox retries.
CREATE TABLE IF NOT EXISTS message_reads (
  seq INTEGER NOT NULL REFERENCES messages(seq),
  viewer TEXT NOT NULL REFERENCES membership(id),
  PRIMARY KEY(seq,viewer)
) WITHOUT ROWID;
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
-- Staged bytes have no attachment ID. Linking a completed upload to a
-- message and detaching its short-lived session happen in the same commit.
CREATE TABLE IF NOT EXISTS attachment_uploads (
  id TEXT PRIMARY KEY,
  actor TEXT NOT NULL REFERENCES identities(id),
  room_id TEXT NOT NULL REFERENCES rooms(id),
  batch TEXT NOT NULL,
  slot INTEGER NOT NULL CHECK(slot BETWEEN 0 AND 3),
  generation INTEGER NOT NULL,
  session_hash TEXT REFERENCES browser_sessions(hash) ON DELETE CASCADE,
  file_id TEXT UNIQUE REFERENCES attachment_data(id) ON DELETE CASCADE,
  size INTEGER NOT NULL CHECK(size BETWEEN 1 AND 20971520),
  received INTEGER NOT NULL CHECK(received BETWEEN 0 AND size),
  expires INTEGER,
  digest TEXT,
  suffix TEXT,
  raster TEXT,
  sha256 TEXT,
  UNIQUE(batch,slot),
  CHECK((file_id IS NULL AND session_hash IS NOT NULL AND expires IS NOT NULL)
     OR (file_id IS NOT NULL AND session_hash IS NULL AND expires IS NULL AND received=size AND sha256 IS NOT NULL))
);
CREATE INDEX IF NOT EXISTS uploads_by_session ON attachment_uploads(session_hash) WHERE session_hash IS NOT NULL;
CREATE INDEX IF NOT EXISTS pending_uploads ON attachment_uploads(expires) WHERE file_id IS NULL;
CREATE TABLE IF NOT EXISTS attachment_parts (
  upload_id TEXT NOT NULL REFERENCES attachment_uploads(id) ON DELETE CASCADE,
  part INTEGER NOT NULL CHECK(part BETWEEN 0 AND 26),
  data_base64 TEXT NOT NULL CHECK(length(data_base64) BETWEEN 1 AND 1048576),
  PRIMARY KEY(upload_id,part)
) WITHOUT ROWID;
-- A protected tab loses its second factor on hide. Cookie-only lookup is
-- deliberately limited to activity hints and detecting an existing login.
CREATE TABLE IF NOT EXISTS browser_stream_keys (
  cookie_key TEXT PRIMARY KEY,
  session_key TEXT UNIQUE NOT NULL REFERENCES browser_sessions(hash) ON DELETE CASCADE
);
CREATE TABLE IF NOT EXISTS ceremonies (
  ticket_hash TEXT PRIMARY KEY, mode TEXT NOT NULL CHECK(mode IN ('setup','login','recover','invite','add')),
  origin TEXT NOT NULL, expires INTEGER NOT NULL, subject_hash TEXT,
  user_id TEXT, display_name TEXT, state TEXT, bucket TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS ceremony_expiry ON ceremonies(expires);
CREATE INDEX IF NOT EXISTS ceremony_bucket ON ceremonies(bucket,expires);

-- Management is delegated separately from the owner's identity and room access.
CREATE TABLE IF NOT EXISTS agent_management (
  agent_id TEXT PRIMARY KEY REFERENCES membership(id)
);
CREATE TABLE IF NOT EXISTS managed_archive_access (
  room_id TEXT NOT NULL REFERENCES rooms(id),
  agent_id TEXT NOT NULL REFERENCES agent_management(agent_id) ON DELETE CASCADE,
  PRIMARY KEY(room_id, agent_id)
);
CREATE INDEX IF NOT EXISTS managed_archive_agent ON managed_archive_access(agent_id,room_id);
CREATE TABLE IF NOT EXISTS management_requests (
  id TEXT PRIMARY KEY,
  agent_id TEXT NOT NULL REFERENCES agent_management(agent_id) ON DELETE CASCADE,
  action TEXT NOT NULL CHECK(action IN ('invite_agent','room_access')),
  args TEXT NOT NULL,
  expires INTEGER NOT NULL,
  UNIQUE(agent_id,action,args)
);
CREATE INDEX IF NOT EXISTS management_requests_agent ON management_requests(agent_id,expires);
CREATE INDEX IF NOT EXISTS management_requests_expiry ON management_requests(expires);
CREATE TABLE IF NOT EXISTS management_audit (
  seq INTEGER PRIMARY KEY,
  actor_id TEXT NOT NULL,
  action TEXT NOT NULL,
  target TEXT NOT NULL,
  created_at INTEGER NOT NULL
);

-- Dedicated credentials never create membership or a room permission.
CREATE TABLE IF NOT EXISTS room_agent_keys (
  agent_id TEXT NOT NULL REFERENCES membership(id),
  room_id TEXT NOT NULL REFERENCES rooms(id),
  key_id TEXT NOT NULL UNIQUE,
  token_hash TEXT NOT NULL UNIQUE,
  agent_generation INTEGER NOT NULL,
  parent_token_hash TEXT NOT NULL,
  permission TEXT NOT NULL CHECK(permission IN ('read','write')),
  after_seq INTEGER NOT NULL CHECK(after_seq>=0),
  created_at INTEGER NOT NULL,
  PRIMARY KEY(agent_id,room_id)
);
CREATE INDEX IF NOT EXISTS room_agent_keys_room ON room_agent_keys(room_id);

-- Separate, revocable MCP credentials. Neither a room API key nor a CLI
-- credential can be offered at the remote transport.
CREATE TABLE IF NOT EXISTS remote_mcp_keys (
  agent_id TEXT PRIMARY KEY REFERENCES membership(id),
  key_id TEXT NOT NULL UNIQUE,
  token_hash TEXT NOT NULL UNIQUE,
  parent_token_hash TEXT NOT NULL,
  edge_generation TEXT NOT NULL,
  profile TEXT NOT NULL CHECK(profile IN ('room','chat','inbox')),
  room_id TEXT REFERENCES rooms(id),
  permission TEXT CHECK(permission IN ('read','write')),
  agent_generation INTEGER,
  after_seq INTEGER NOT NULL CHECK(after_seq>=0),
  created_at INTEGER NOT NULL,
  expires_at INTEGER NOT NULL CHECK(expires_at>created_at),
  CHECK((profile='room' AND room_id IS NOT NULL AND permission IS NOT NULL AND agent_generation IS NOT NULL)
     OR (profile<>'room' AND room_id IS NULL AND permission IS NULL AND agent_generation IS NULL))
);
CREATE INDEX IF NOT EXISTS remote_mcp_keys_room ON remote_mcp_keys(room_id);
CREATE TABLE IF NOT EXISTS message_bookmarks (
  viewer TEXT NOT NULL REFERENCES membership(id) ON DELETE CASCADE,
  seq INTEGER NOT NULL REFERENCES messages(seq) ON DELETE CASCADE,
  created_at INTEGER NOT NULL,
  PRIMARY KEY(viewer,seq)
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS message_bookmarks_viewer ON message_bookmarks(viewer,created_at DESC,seq DESC);
CREATE INDEX IF NOT EXISTS message_bookmarks_seq ON message_bookmarks(seq);
CREATE TABLE IF NOT EXISTS room_pinned_messages (
  room_id TEXT NOT NULL REFERENCES rooms(id) ON DELETE CASCADE,
  seq INTEGER NOT NULL REFERENCES messages(seq) ON DELETE CASCADE,
  pinned_by TEXT NOT NULL REFERENCES membership(id),
  pinned_at INTEGER NOT NULL,
  PRIMARY KEY(room_id,seq)
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS room_pinned_messages_order ON room_pinned_messages(room_id,pinned_at DESC,seq DESC);
CREATE INDEX IF NOT EXISTS room_pinned_messages_seq ON room_pinned_messages(seq);
CREATE TABLE IF NOT EXISTS message_mentions (
  target_id TEXT NOT NULL REFERENCES membership(id) ON DELETE CASCADE,
  seq INTEGER NOT NULL REFERENCES messages(seq) ON DELETE CASCADE,
  PRIMARY KEY(target_id,seq)
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS message_mentions_seq ON message_mentions(seq);
CREATE TABLE IF NOT EXISTS deleted_agents (
  agent_id TEXT PRIMARY KEY REFERENCES identities(id),
  deleted_at INTEGER NOT NULL
) WITHOUT ROWID;
UPDATE identities SET disabled=1,token_hash=NULL
 WHERE id IN (SELECT agent_id FROM deleted_agents)
   AND (disabled=0 OR token_hash IS NOT NULL);
INSERT OR IGNORE INTO message_mentions(target_id,seq)
  SELECT j.value,f.seq FROM message_features f
  JOIN messages m ON m.seq=f.seq AND m.kind='text'
  JOIN json_each(f.mentions_json) j
  JOIN membership h ON h.id=j.value
  WHERE f.mentions_json<>'[]'
    AND f.seq>COALESCE((SELECT MAX(seq) FROM message_mentions),0)
    AND NOT EXISTS (SELECT 1 FROM deleted_agents d WHERE d.agent_id=j.value);
