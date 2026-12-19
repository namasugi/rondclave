//! SQLite adapter for the native binary; no domain decisions here.
use super::*;
use rusqlite::{
    params_from_iter,
    types::{Value, ValueRef},
    Connection, TransactionBehavior,
};
use std::{
    fs::File,
    io::Read,
    path::Path,
    sync::OnceLock,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

pub fn random() -> Result<String> {
    static URANDOM: OnceLock<File> = OnceLock::new();
    let mut bytes = [0_u8; 32];
    let mut file = match URANDOM.get() {
        Some(f) => f,
        None => {
            let opened = File::open("/dev/urandom").map_err(|_| DB)?;
            let _ = URANDOM.set(opened);
            URANDOM.get().ok_or(DB)?
        }
    };
    file.read_exact(&mut bytes).map_err(|_| DB)?;
    Ok(hex(&bytes))
}
pub fn now() -> Result<i64> {
    Ok(SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| DB)?
        .as_secs() as i64)
}
fn storage_error(err: rusqlite::Error) -> Fault {
    if err.sqlite_error_code() == Some(rusqlite::ErrorCode::DiskFull) {
        STORAGE_FULL
    } else {
        DB
    }
}
pub fn open(path: &Path) -> Result<Connection> {
    let mut conn = Connection::open(path).map_err(storage_error)?;
    conn.busy_timeout(Duration::from_secs(5))
        .map_err(storage_error)?;
    conn.execute_batch(
        "PRAGMA foreign_keys=ON; PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL; PRAGMA temp_store=MEMORY;",
    )
    .map_err(storage_error)?;
    // Treat additive schema changes as one upgrade on both native and DO hosts.
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(storage_error)?;
    // CREATE VIEW IF NOT EXISTS alone leaves the pre-archive access policy
    // in place on an existing installation. Upgrade it once, atomically.
    if tx
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE name='room_lifecycle' AND type='table'",
            [],
            |r| r.get::<_, i64>(0),
        )
        .map_err(storage_error)?
        == 0
    {
        tx.execute_batch("DROP VIEW IF EXISTS room_access")
            .map_err(storage_error)?;
    }
    tx.execute_batch(SCHEMA).map_err(storage_error)?;
    let has_edited_at = tx
        .query_row(
            "SELECT COUNT(*) FROM pragma_table_info('messages') WHERE name='edited_at'",
            [],
            |r| r.get::<_, i64>(0),
        )
        .map_err(storage_error)?
        > 0;
    if !has_edited_at {
        tx.execute_batch("ALTER TABLE messages ADD COLUMN edited_at INTEGER")
            .map_err(storage_error)?;
    }
    tx.commit().map_err(storage_error)?;
    Ok(conn)
}
fn into_params(args: V) -> Result<Vec<Value>> {
    let V::Array(items) = args else {
        return Err(DB);
    };
    let mut params = Vec::with_capacity(items.len());
    for p in items {
        params.push(match p {
            V::Number(n) => Value::Integer(n.as_i64().ok_or(DB)?),
            V::String(s) => Value::Text(s),
            V::Null => Value::Null,
            _ => return Err(DB),
        });
    }
    Ok(params)
}
impl Store for Connection {
    fn query(&self, sql: &str, args: V) -> Result<Vec<V>> {
        let params = into_params(args)?;
        let mut stmt = self.prepare_cached(sql).map_err(storage_error)?;
        let cols: Vec<String> = stmt.column_names().iter().map(|c| c.to_string()).collect();
        let mut rows = stmt
            .query(params_from_iter(params))
            .map_err(storage_error)?;
        let mut out = vec![];
        while let Some(row) = rows.next().map_err(storage_error)? {
            let mut map = serde_json::Map::with_capacity(cols.len());
            for (idx, name) in cols.iter().enumerate() {
                map.insert(
                    name.clone(),
                    match row.get_ref(idx).map_err(storage_error)? {
                        ValueRef::Null => V::Null,
                        ValueRef::Integer(i) => json!(i),
                        ValueRef::Text(s) => json!(std::str::from_utf8(s).map_err(|_| DB)?),
                        _ => return Err(DB),
                    },
                );
            }
            out.push(V::Object(map));
        }
        Ok(out)
    }
    fn run(&self, sql: &str, args: V) -> Result<()> {
        let params = into_params(args)?;
        let mut stmt = self.prepare_cached(sql).map_err(storage_error)?;
        stmt.execute(params_from_iter(params))
            .map_err(storage_error)?;
        Ok(())
    }
}

pub struct Hub {
    pub conn: Connection,
    pub owner_hash: String,
    pub guard: i64,
}
impl Hub {
    pub fn call(&mut self, auth: Auth, op: &str, args: &V) -> Result<Reply> {
        self.at(auth, op, args, now()?)
    }
    pub fn at(&mut self, auth: Auth, op: &str, args: &V, now: i64) -> Result<Reply> {
        let entropy = random()?;
        let behavior = match op {
            "chat_whoami"
            | "chat_read"
            | "chat_read_updates"
            | "chat_wait"
            | "chat_list_rooms"
            | "chat_avatar"
            | "chat_attachment"
            | "chat_participants"
            | "chat_reactions"
            | "chat_presence"
            | "manage_overview"
            | "manage_room_agents"
            | "manage_archived_rooms"
            | "admin_management"
            | "admin_room_key_rooms"
            | "admin_room_key"
            | "admin_agents"
            | "admin_search"
            | "admin_export"
            | "admin_archived_rooms"
            | "admin_read_archived_room" => TransactionBehavior::Deferred,
            _ => TransactionBehavior::Immediate,
        };
        let tx = self
            .conn
            .transaction_with_behavior(behavior)
            .map_err(storage_error)?;
        let out = Call {
            db: &*tx,
            owner_hash: &self.owner_hash,
            guard: self.guard,
            now,
            random: &entropy,
        }
        .execute(auth, op, args)?;
        tx.commit().map_err(storage_error)?;
        Ok(out)
    }

    /// Read-only observer context. Never used for mutations or entropy.
    pub fn observer(&self, now: i64) -> Call<'_> {
        Call {
            db: &self.conn,
            owner_hash: &self.owner_hash,
            guard: self.guard,
            now,
            random: "",
        }
    }
}
