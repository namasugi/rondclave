//! One synchronous call is exactly one SQLite write transaction on either host.
//! No network, timers, wall clock or RNG inside the critical section.
use hmac::{Hmac, Mac};
use serde_json::{json, Value as V};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

mod chat;
pub mod mcp;
#[cfg(not(target_arch = "wasm32"))]
pub mod native;
#[cfg(target_arch = "wasm32")]
mod wasm;

pub const SCHEMA: &str = include_str!("schema.sql");
pub const OWNER: &str = "boss";
pub const MAX_BODY: usize = 96 * 1024;
pub type Result<T> = std::result::Result<T, Fault>;

#[derive(Debug)]
pub struct Fault(pub &'static str, pub &'static str);
impl Fault {
    pub fn val(&self) -> V {
        json!({"error":{"code":self.0,"message":self.1}})
    }
    pub fn status(&self) -> u16 {
        match self.0 {
            "UNAUTHORIZED" => 401,
            "FORBIDDEN" => 403,
            "NOT_FOUND" => 404,
            "RATE_LIMITED" => 429,
            "INTERNAL" | "UNAVAILABLE" => 503,
            "STORAGE_FULL" => 507,
            "CONFLICT" | "PAUSED" | "STALE_EPOCH" | "QUOTA_GUARD" => 409,
            _ => 400,
        }
    }
}
pub const STORAGE_FULL: Fault = Fault(
    "STORAGE_FULL",
    "Storage reserve reached. Export history before adding content.",
);
pub const DB: Fault = Fault("INTERNAL", "Storage unavailable");
const INVALID: Fault = Fault("INVALID_INPUT", "Check fields and lengths");
const UNAUTH: Fault = Fault("UNAUTHORIZED", "Sign in or replace credentials");
const NOT_FOUND: Fault = Fault("NOT_FOUND", "Record does not exist");
const CONFLICT: Fault = Fault("CONFLICT", "Idempotency key reused or state changed");

pub trait Store {
    /// Optional host-provided SQLite watermark in bytes; never read from request args.
    fn capacity(&self) -> Option<(i64, i64)> {
        None
    }

    /// Only positional parameters, strings / safe integers / null. No user SQL.
    fn query(&self, sql: &str, args: V) -> Result<Vec<V>>;
    fn one(&self, sql: &str, args: V) -> Result<V> {
        self.query(sql, args)?.into_iter().next().ok_or(NOT_FOUND)
    }
    fn run(&self, sql: &str, args: V) -> Result<()> {
        self.query(sql, args).map(drop)
    }
}

fn text<'a>(obj: &'a V, k: &str, max: usize) -> Result<&'a str> {
    let s = obj[k].as_str().ok_or(INVALID)?;
    if s.trim().is_empty() || s.contains('\0') {
        return Err(INVALID);
    }
    if s.chars().count() > max {
        return Err(Fault("TOO_LONG", "Field too long"));
    }
    Ok(s)
}
fn number(v: &V) -> Result<i64> {
    v.as_i64()
        .filter(|n| (0..=9_007_199_254_740_991).contains(n))
        .ok_or(INVALID)
}
fn hex(data: &[u8]) -> String {
    use std::fmt::Write;
    let mut out = String::with_capacity(data.len() * 2);
    for b in data {
        let _ = write!(out, "{b:02x}");
    }
    out
}
pub fn hash(value: &str) -> String {
    hex(&Sha256::digest(value.as_bytes()))
}
fn eq(a: &str, b: &str) -> bool {
    bool::from(a.as_bytes().ct_eq(b.as_bytes()))
}
fn sign(key: &str, payload: V) -> String {
    let mut mac = Hmac::<Sha256>::new_from_slice(key.as_bytes()).expect("arbitrary HMAC key");
    mac.update(payload.to_string().as_bytes());
    hex(&mac.finalize().into_bytes())
}
fn iso(ts: i64) -> Result<String> {
    time::OffsetDateTime::from_unix_timestamp(ts)
        .map_err(|_| DB)?
        .format(&time::format_description::well_known::Rfc3339)
        .map_err(|_| DB)
}
/// Context constructed by trusted adapters, never deserialized from HTTP directly.
pub struct Call<'a> {
    pub db: &'a dyn Store,
    pub now: i64,
    pub random: &'a str,
    pub owner_hash: &'a str,
    pub guard: i64,
}
/// Credentials supplied separately; owner privilege never comes from a tool argument.
#[derive(Clone, Copy)]
pub enum Auth<'a> {
    Login(&'a str),
    Session(&'a str),
    Agent(&'a str),
    LocalAdmin,
}
pub struct Reply {
    pub status: u16,
    pub data: V,
    /// Transport hint, not an API field. Notify only after a successful commit.
    pub wake: bool,
}
impl Reply {
    fn ok(data: V) -> Self {
        Self {
            status: 200,
            data,
            wake: false,
        }
    }
    pub fn error(f: Fault) -> Self {
        Self {
            status: f.status(),
            data: f.val(),
            wake: false,
        }
    }
}
impl Call<'_> {
    pub fn execute(&self, auth: Auth, op: &str, a: &V) -> Result<Reply> {
        if !a.is_object() {
            return Err(INVALID);
        }
        if self.owner_hash.len() != 64 || self.random.len() != 64 {
            return Err(Fault("UNAVAILABLE", "Configuration missing"));
        }
        let mut presence_due = false;
        let (id, session) = match auth {
            Auth::Login(bucket) if op == "login" => return self.login(bucket, a),
            Auth::Login(_) => return Err(UNAUTH),
            Auth::LocalAdmin => (OWNER.to_owned(), None),
            Auth::Session(tok) => {
                let key = sign(self.owner_hash, json!(["session", tok]));
                if self
                    .db
                    .query(
                        "SELECT 1 AS ok FROM sessions WHERE hash=? AND expires>?",
                        json!([key, self.now]),
                    )?
                    .is_empty()
                {
                    return Err(UNAUTH);
                }
                (OWNER.to_owned(), Some(key))
            }
            Auth::Agent(tok) => {
                if tok.len() != 64 {
                    return Err(UNAUTH);
                }
                let row=self.db.query(
                    "SELECT id,last_seen_at FROM identities WHERE token_hash=? AND role='agent' AND disabled=0",
                    json!([hash(tok)]),
                )?.into_iter().next().ok_or(UNAUTH)?;
                let id = row["id"].as_str().ok_or(DB)?.to_string();
                presence_due = row["last_seen_at"].as_i64().unwrap_or(0) < self.now - 300;
                (id, None)
            }
        };
        let owner = id == OWNER;
        let state = self.state()?;
        let mut cost = 0;
        let out = match op {
            "chat_whoami" => {
                let mut who = self.db.one(
                    "SELECT id,display_name,kind,role,cursor FROM identities WHERE id=?",
                    json!([id]),
                )?;
                who.as_object_mut().ok_or(DB)?.extend(state.as_object().ok_or(DB)?.clone());
                who
            }
            "chat_list_rooms" => self.rooms(&id,a)?,
            "chat_create_room" => self.create(&id,a,&state,&mut cost)?,
            "chat_read" => self.read(&id,a,false,&state)?,
            "chat_read_updates" => self.updates(&id,a,&state)?,
            "chat_wait" => self.read(&id,a,true,&state)?,
            "chat_send" => self.send(&id,a,&state,&mut cost)?,
            "chat_mark_read" if !owner => self.mark(&id,a,&mut cost)?,
            _ if !owner => return Err(Fault("FORBIDDEN","Chat tools only")),
            "owner_mark" => self.owner_mark(a)?,
            "admin_control" => self.control(a,&state)?,
            "admin_agents" => V::Array(self.db.query(
                "SELECT id,display_name,kind,disabled,created_at,last_seen_at FROM identities WHERE role='agent' ORDER BY id",
                json!([]),
            )?),
            "admin_add" | "admin_revoke" | "admin_rotate" => self.agent(op,a)?,
            "admin_export" => self.export(a)?,
            "admin_search" => self.search(a)?,
            "logout" => {
                self.db.run("DELETE FROM sessions WHERE hash=?",json!([session]))?;
                json!({"ok":true})
            }
            _ => return Err(NOT_FOUND),
        };
        // A replay must remain a pure read, even when the DB cannot accept new writes.
        if cost > 0 && presence_due {
            self.db.run(
                "UPDATE identities SET last_seen_at=? WHERE id=?",
                json!([self.now, id]),
            )?;
            cost += 1;
        }
        let quota_changed = cost > 0 && self.guard > 0 && self.meter(cost + 1)?;
        let mut reply = Reply::ok(out);
        reply.wake = quota_changed
            || match op {
                "chat_send" => cost > 0,
                "admin_control" => reply.data["epoch"] != state["epoch"],
                "admin_revoke" | "admin_rotate" | "logout" => true,
                _ => false,
            };
        Ok(reply)
    }
    fn login(&self, bucket: &str, a: &V) -> Result<Reply> {
        let bucket = hash(bucket);
        let failures = self
            .db
            .query(
                "SELECT failures FROM login_failures WHERE bucket=? AND until_time>?",
                json!([bucket, self.now]),
            )?
            .first()
            .and_then(|v| v["failures"].as_i64())
            .unwrap_or(0);
        if failures >= 5 {
            return Err(Fault("RATE_LIMITED", "Try again after 15 minutes"));
        }
        let secret = a["secret"].as_str().unwrap_or_default();
        if !eq(&hash(secret), self.owner_hash) {
            self.db.run(
                "INSERT OR REPLACE INTO login_failures VALUES(?,?,?)",
                json!([bucket, failures + 1, self.now + 900]),
            )?;
            // Persist the failed attempt. All other errors roll back.
            return Ok(Reply::error(UNAUTH));
        }
        self.db.run(
            "DELETE FROM login_failures WHERE bucket=? OR until_time<=?",
            json!([bucket, self.now]),
        )?;
        self.db
            .run("DELETE FROM sessions WHERE expires<=?", json!([self.now]))?;
        self.db.run(
            "INSERT INTO sessions VALUES(?,?)",
            json!([
                sign(self.owner_hash, json!(["session", self.random])),
                self.now + 43200
            ]),
        )?;
        Ok(Reply::ok(json!({"session":self.random})))
    }
    fn state(&self) -> Result<V> {
        let row = self
            .db
            .one("SELECT * FROM control WHERE singleton=1", json!([]))?;
        let manual = row["manual"] == 1;
        let day = self.now / 86400;
        let last_quota_day = row["quota_day"].as_i64().ok_or(DB)?;
        let quota = last_quota_day >= day;
        // An automatic resume is also a generation boundary. Account for it without
        // charging read-only requests a write. The next transition materializes it.
        let resumed = last_quota_day >= 0 && last_quota_day < day;
        let epoch = number(&row["epoch"])? + i64::from(resumed);
        let writes = if row["usage_day"] == day {
            number(&row["writes"])?
        } else {
            0
        };
        let (bytes, limit) = self.db.capacity().unzip();
        let storage_full = matches!((bytes,limit),(Some(n),Some(max)) if n>=max);
        Ok(json!({
            "manual":manual, "quota":quota, "paused":manual||quota||storage_full,
            "epoch":epoch, "estimated_writes":writes, "guard":self.guard,
            "storage_full":storage_full, "storage_bytes":bytes, "storage_limit":limit,
        }))
    }
    fn check_write(&self, id: &str, a: &V, state: &V) -> Result<()> {
        if state["storage_full"] == true {
            return Err(STORAGE_FULL);
        }
        if id == OWNER {
            return Ok(());
        }
        if state["manual"] == true {
            return Err(Fault("PAUSED", "Wait for the owner"));
        }
        if state["quota"] == true {
            return Err(Fault("QUOTA_GUARD", "Read only until 00:00 UTC"));
        }
        if number(&a["epoch"])? != number(&state["epoch"])? {
            return Err(Fault("STALE_EPOCH", "Reread before sending"));
        }
        Ok(())
    }
    fn event(&self, action: &str) -> Result<()> {
        let state = self.state()?;
        self.db.run(
            "INSERT INTO events(action,epoch,created_at) VALUES(?,?,?)",
            json!([action, state["epoch"], self.now]),
        )
    }
    fn control(&self, a: &V, state: &V) -> Result<V> {
        let pause = a["paused"].as_bool().ok_or(INVALID)?;
        // Emergency stop always wins. A stale tab cannot clear a newer stop.
        if !pause && a["epoch"] != state["epoch"] {
            return Err(CONFLICT);
        }
        if state["manual"] != pause {
            self.db.run(
                "UPDATE control SET manual=?,epoch=?,quota_day=CASE WHEN quota_day<? THEN -1 ELSE quota_day END WHERE singleton=1",
                json!([pause as i64, number(&state["epoch"])?+1,self.now/86400]),
            )?;
            self.event(if pause { "pause" } else { "resume" })?;
        }
        self.state()
    }
    fn meter(&self, cost: i64) -> Result<bool> {
        let day = self.now / 86400;
        self.db.run("UPDATE control SET writes=CASE WHEN usage_day=? THEN writes+? ELSE ? END, usage_day=? WHERE singleton=1",json!([day,cost,cost,day]))?;
        let state = self.state()?;
        if number(&state["estimated_writes"])? >= self.guard && state["quota"] != true {
            self.db.run(
                "UPDATE control SET quota_day=?,epoch=? WHERE singleton=1",
                json!([day, number(&state["epoch"])? + 1]),
            )?;
            self.event("quota")?;
            return Ok(true);
        }
        Ok(false)
    }
    fn agent(&self, op: &str, a: &V) -> Result<V> {
        let id = text(a, "id", 48)?;
        if id == OWNER
            || !id
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
        {
            return Err(INVALID);
        }
        let token = hash(self.random);
        if op == "admin_add" {
            let display = text(a, "display_name", 80)?;
            let kind = if a["kind"].is_null() {
                "other"
            } else {
                text(a, "kind", 32)?
            };
            if !self
                .db
                .query("SELECT id FROM identities WHERE id=?", json!([id]))?
                .is_empty()
            {
                return Err(CONFLICT);
            }
            self.db.run("INSERT INTO identities(id,display_name,role,kind,token_hash,created_at) VALUES(?,?,'agent',?,?,?)",json!([id,display,kind,token,self.now]))?;
        } else {
            self.db.one(
                "SELECT id FROM identities WHERE id=? AND role='agent'",
                json!([id]),
            )?;
            if op == "admin_revoke" {
                self.db.run(
                    "UPDATE identities SET disabled=1,token_hash=NULL WHERE id=?",
                    json!([id]),
                )?;
                self.event(&format!("revoke:{id}"))?;
                return Ok(json!({"id":id,"disabled":true}));
            }
            self.db.run(
                "UPDATE identities SET disabled=0,token_hash=? WHERE id=?",
                json!([token, id]),
            )?;
        }
        self.event(&format!("{op}:{id}"))?;
        Ok(json!({"id":id,"token":self.random}))
    }
}
