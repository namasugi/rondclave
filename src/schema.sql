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
