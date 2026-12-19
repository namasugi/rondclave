//! One synchronous call is exactly one SQLite write transaction on either host.
//! No network, timers, wall clock or RNG inside the critical section.
use serde_json::{json, Value as V};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

mod access;
mod browser_sync;
mod ceremony;
pub use ceremony::{SESSION_ABSOLUTE_MAX, SESSION_REFRESH_AFTER, SESSION_TTL};
mod chat;
mod features;
mod images;
mod inbox;
pub use inbox::{InboxHost, INBOX_SCHEMA};
pub mod live;
mod management;
pub mod mcp;
#[cfg(any(test, target_arch = "wasm32"))]
mod muse_web;
#[cfg(any(test, target_arch = "wasm32"))]
mod gadget_pilot;
#[cfg(not(target_arch = "wasm32"))]
pub mod native;
mod profile;
mod receipts;
mod room_key;
mod room_scope;
pub use room_key::is_room_key;
mod push;
mod rooms;
mod sso;
mod uploads;
#[cfg(target_arch = "wasm32")]
mod wasm;

pub const SCHEMA: &str = include_str!("schema.sql");
pub const OWNER: &str = "boss";
pub const MAX_BODY: usize = 96 * 1024;
pub const MAX_SEND: usize = 1792 * 1024;
pub type Result<T> = std::result::Result<T, Fault>;

#[derive(Debug)]
pub struct Fault(pub &'static str, pub &'static str);
impl Fault {
    pub fn val(&self) -> V {
        json!({"error":{"code":self.0,"message":self.1}})
    }
    pub fn status(&self) -> u16 {
        match self.0 {
            "UNAUTHORIZED" | "SCREEN_LOCKED" => 401,
            "FORBIDDEN" | "REAUTH_REQUIRED" => 403,
            "NOT_FOUND" => 404,
            "RATE_LIMITED" => 429,
            "BROWSER_STREAM_OVERFLOW" => 413,
            "INTERNAL" | "UNAVAILABLE" | "MUSE_ROLLOUT_PENDING" => 503,
            "STORAGE_FULL" => 507,
            "CONFLICT" | "HANDLE_TAKEN" | "PAUSED" | "STALE_EPOCH" | "QUOTA_GUARD"
            | "ACCESS_CHANGED" => 409,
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
const FORBIDDEN: Fault = Fault("FORBIDDEN", "Insufficient permission");
const UNAUTH: Fault = Fault("UNAUTHORIZED", "Sign in or replace credentials");
const NOT_FOUND: Fault = Fault("NOT_FOUND", "Record does not exist");
const CONFLICT: Fault = Fault("CONFLICT", "Idempotency key reused or state changed");

pub trait Store {
    /// Supplied only by the hosted runtime and its deterministic test harness.
    fn inbox_host(&self) -> Option<InboxHost> {
        None
    }

    /// Human Web Push is available only when configured by the trusted host.
    fn push_available(&self) -> bool { false }

    /// Optional host-provided SQLite watermark in bytes; never read from request args.
    #[cfg(any(test, target_arch = "wasm32"))]
    fn gadget_send_scope(&self) -> Option<&V> { None }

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
pub fn hex(data: &[u8]) -> String {
    const LUT: &[u8; 16] = b"0123456789abcdef";
    let mut out = vec![0u8; data.len() * 2];
    for (i, &b) in data.iter().enumerate() {
        out[i * 2] = LUT[(b >> 4) as usize];
        out[i * 2 + 1] = LUT[(b & 0x0f) as usize];
    }
    String::from_utf8(out).expect("ASCII hex")
}
pub fn hash(value: &str) -> String {
    hex(&Sha256::digest(value.as_bytes()))
}
fn eq(a: &str, b: &str) -> bool {
    bool::from(a.as_bytes().ct_eq(b.as_bytes()))
}

struct ByteCounter(usize);
impl std::io::Write for ByteCounter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0 += buf.len();
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
pub(crate) fn json_byte_len<T: serde::Serialize>(value: &T) -> usize {
    let mut counter = ByteCounter(0);
    serde_json::to_writer(&mut counter, value).expect("JSON serialization is infallible");
    counter.0
}

struct Sha256Writer(Sha256);
impl std::io::Write for Sha256Writer {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.update(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
pub(crate) fn hash_json(value: &V) -> String {
    let mut writer = Sha256Writer(Sha256::new());
    serde_json::to_writer(&mut writer, value).expect("Value serialization is infallible");
    hex(&writer.0.finalize())
}

pub(crate) struct HmacSha256 {
    inner: Sha256,
    opad: [u8; 64],
}
impl HmacSha256 {
    pub(crate) fn new(key: &[u8]) -> Self {
        let mut block = [0u8; 64];
        if key.len() > 64 {
            let digest = Sha256::digest(key);
            block[..32].copy_from_slice(&digest);
        } else {
            block[..key.len()].copy_from_slice(key);
        }
        let mut ipad = [0u8; 64];
        let mut opad = [0u8; 64];
        for i in 0..64 {
            ipad[i] = block[i] ^ 0x36;
            opad[i] = block[i] ^ 0x5c;
        }
        let mut inner = Sha256::new();
        inner.update(ipad);
        Self { inner, opad }
    }
    pub(crate) fn update(&mut self, data: &[u8]) {
        self.inner.update(data);
    }
    pub(crate) fn finalize(self) -> [u8; 32] {
        let inner_digest = self.inner.finalize();
        let mut outer = Sha256::new();
        outer.update(self.opad);
        outer.update(inner_digest);
        outer.finalize().into()
    }
}
impl std::io::Write for HmacSha256 {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.update(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

pub fn hmac_sha256(key: &[u8], data: &[u8]) -> [u8; 32] {
    let mut mac = HmacSha256::new(key);
    mac.update(data);
    mac.finalize()
}

fn sign(key: &str, payload: V) -> String {
    let mut mac = HmacSha256::new(key.as_bytes());
    serde_json::to_writer(&mut mac, &payload).expect("Value serialization is infallible");
    hex(&mac.finalize())
}
pub fn iso(ts: i64) -> Result<String> {
    let days = ts.div_euclid(86_400);
    let secs = ts.rem_euclid(86_400) as u32;
    let z = days.checked_add(719_468).ok_or(DB)?;
    let era = z.div_euclid(146_097);
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = (if mp < 10 { mp + 3 } else { mp - 9 }) as u32;
    let year = y + i64::from(m <= 2);
    if !(0..=9999).contains(&year) {
        return Err(DB);
    }
    let h = secs / 3600;
    let min = (secs % 3600) / 60;
    let s = secs % 60;
    let mut buf = [0u8; 20];
    let y = year as u32;
    buf[0] = b'0' + (y / 1000) as u8;
    buf[1] = b'0' + ((y / 100) % 10) as u8;
    buf[2] = b'0' + ((y / 10) % 10) as u8;
    buf[3] = b'0' + (y % 10) as u8;
    buf[4] = b'-';
    buf[5] = b'0' + (m / 10) as u8;
    buf[6] = b'0' + (m % 10) as u8;
    buf[7] = b'-';
    buf[8] = b'0' + (d / 10) as u8;
    buf[9] = b'0' + (d % 10) as u8;
    buf[10] = b'T';
    buf[11] = b'0' + (h / 10) as u8;
    buf[12] = b'0' + (h % 10) as u8;
    buf[13] = b':';
    buf[14] = b'0' + (min / 10) as u8;
    buf[15] = b'0' + (min % 10) as u8;
    buf[16] = b':';
    buf[17] = b'0' + (s / 10) as u8;
    buf[18] = b'0' + (s % 10) as u8;
    buf[19] = b'Z';
    Ok(String::from_utf8(buf.to_vec()).expect("ASCII RFC3339"))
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
    /// Only the configured OIDC verifier enters this branch. The browser
    /// secret is an HttpOnly flow cookie, never a request-body field.
    Sso {
        bucket: &'a str,
        origin: &'a str,
        browser: &'a str,
        session: Option<&'a str>,
    },
    /// Only a trusted WebAuthn adapter can stage state or provide a verified credential.
    /// Neither the ops nor their arguments are forwarded from public API requests.
    Ceremony {
        bucket: &'a str,
        origin: &'a str,
        setup_hash: Option<&'a str>,
        setup_expires: i64,
        session: Option<&'a str>,
        browser: Option<&'a str>,
        owner_only: bool,
    },
    OwnerSession(&'a str),
    Session(&'a str),
    Agent(&'a str),
    RoomAgent(&'a str),
    // Only the authenticated HTTP adapter uses this branch, never REST.
    #[cfg(any(target_arch = "wasm32", test))]
    RemoteMcp(&'a str),
    LocalAdmin,
}
// Constructed only after verifying the credential in this transaction.
struct Actor {
    id: String,
    session: Option<String>,
    agent: bool,
    management_allowed: bool,
    // Effective history floor for a scoped send's duplicate decision.
    // Never decoded from the JSON sent by the caller.
    send_floor: i64,
    presence_due: bool,
}

pub struct Reply {
    pub status: u16,
    pub data: V,
    /// Transport hint, not an API field. Notify only after a successful commit.
    pub wake: bool,
    /// Separate post-commit human Web Push hint; not a public API field.
    human_push: bool,
    /// Private browser invalidation scope. Never part of the response body.
    pub change: Option<live::Change>,
    /// Transport hint set when a sliding session refresh extended expiry.
    pub session_refresh_ttl: Option<i64>,
    /// Private ephemeral presence update. Never part of the response body.
    pub presence: Option<live::PresenceEvent>,
}
impl Reply {
    fn ok(data: V) -> Self {
        Self {
            status: 200,
            data,
            wake: false,
            human_push: false,
            change: None,
            session_refresh_ttl: None,
            presence: None,
        }
    }
    pub fn error(f: Fault) -> Self {
        Self {
            status: f.status(),
            data: f.val(),
            wake: false,
            human_push: false,
            change: None,
            session_refresh_ttl: None,
            presence: None,
        }
    }
}
impl Call<'_> {
    fn validate_input(&self, a: &V) -> Result<()> {
        if !a.is_object() {
            return Err(INVALID);
        }
        if self.owner_hash.len() != 64
            || self.random.len() != 64
            || !self.random.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err(Fault("UNAVAILABLE", "Configuration missing"));
        }
        Ok(())
    }

    pub fn execute(&self, auth: Auth, op: &str, a: &V) -> Result<Reply> {
        self.validate_input(a)?;
        let mut presence_due = false;
        let mut session_refreshed = None;
        let (id, session) = match auth {
            Auth::Sso {
                bucket,
                origin,
                browser,
                session,
            } => {
                return self.sso(bucket, origin, browser, session, op, a);
            }
            Auth::Ceremony {
                bucket,
                origin,
                setup_hash,
                setup_expires,
                session,
                browser,
                owner_only,
            } => {
                return self.ceremony(
                    &ceremony::Context {
                        bucket,
                        origin,
                        setup_hash,
                        setup_expires,
                        session,
                        browser,
                        owner_only,
                    },
                    op,
                    a,
                );
            }
            Auth::LocalAdmin if op == "admin_setup" => return self.admin_setup(a),
            Auth::LocalAdmin => (OWNER.to_owned(), None),
            Auth::Session(tok) | Auth::OwnerSession(tok) => {
                let viewer = match op {
                    "chat_read" | "chat_attachment" => a.get("cache"),
                    "chat_seen" => Some(a.get("cache").ok_or(INVALID)?),
                    "chat_send" | "chat_edit" => a.get("viewer"),
                    "chat_list_rooms" if a.get("viewer").is_some() => {
                        let scope = &a["viewer"];
                        rooms::fields(a, &["viewer"])?;
                        rooms::fields(scope, &["id", "role", "generation"])?;
                        text(scope, "id", 48)?;
                        text(scope, "role", 8)?;
                        number(&scope["generation"])?;
                        Some(scope)
                    }
                    "logout" if a.get("push_device").is_some() => Some(a.get("viewer").ok_or(INVALID)?),
                    "chat_upload" | "session_lock" | "my_profile" |
                    "push_settings" | "push_preferences" | "push_table" |
                    "push_subscribe" | "push_disconnect" | "push_open" => {
                        Some(a.get("viewer").ok_or(INVALID)?)
                    }
                    _ => None,
                };
                let (id, key, created_at, expires) = self.session_with_expiry(tok, false, viewer)?;
                if matches!(auth, Auth::OwnerSession(_)) && id != OWNER {
                    return Err(FORBIDDEN);
                }
                if op == "session_lock" {
                    let mut reply = Reply::ok(
                        self.set_screen_lock(tok, a["enabled"].as_bool().ok_or(INVALID)?)?,
                    );
                    reply.change = Some(live::Change::Sessions);
                    reply.wake = true;
                    return Ok(reply);
                }
                let storage_full = self.db.capacity().is_some_and(|(used, max)| used >= max);
                let new_expires = (self.now + ceremony::SESSION_TTL)
                    .min(created_at + ceremony::SESSION_ABSOLUTE_MAX);
                let refresh_threshold =
                    self.now + ceremony::SESSION_TTL - ceremony::SESSION_REFRESH_AFTER;
                if op != "logout"
                    && !storage_full
                    && expires < new_expires
                    && expires <= refresh_threshold
                {
                    self.db.run(
                        "UPDATE browser_sessions SET expires=?1 WHERE hash=?2 AND expires<?1 AND expires<=?3",
                        json!([new_expires, key, refresh_threshold]),
                    )?;
                    self.push_extend_session(&key)?;
                    session_refreshed = Some(new_expires - self.now);
                }
                (id, Some(key))
            }
            Auth::RoomAgent(tok) => return self.room_key_api(tok, op, a),
            #[cfg(any(target_arch = "wasm32", test))]
            Auth::RemoteMcp(tok) => return self.remote_mcp(tok, a),
            Auth::Agent(tok) => {
                if tok.len() != 64 {
                    return Err(UNAUTH);
                }
                let row=self.db.query(
                    "SELECT i.id,i.last_seen_at FROM identities i JOIN membership h ON h.id=i.id WHERE i.token_hash=? AND h.role='agent' AND i.disabled=0",
                    json!([hash(tok)]),
                )?.into_iter().next().ok_or(UNAUTH)?;
                let id = row["id"].as_str().ok_or(DB)?.to_string();
                presence_due = row["last_seen_at"].as_i64().unwrap_or(0) < self.now - 300;
                (id, None)
            }
        };
        let mut reply = self.execute_as(
            Actor {
                id,
                session,
                agent: matches!(auth, Auth::Agent(_)),
                management_allowed: matches!(auth, Auth::Agent(_)),
                send_floor: 0,
                presence_due,
            },
            op,
            a,
        )?;
        if let Some(ttl) = session_refreshed {
            if reply.status == 200 {
                reply.session_refresh_ttl = Some(ttl);
            }
        }
        Ok(reply)
    }

    fn execute_as(&self, actor: Actor, op: &str, a: &V) -> Result<Reply> {
        let Actor {
            id,
            session,
            agent,
            management_allowed,
            send_floor,
            presence_due,
        } = actor;
        let owner = id == OWNER;
        let state = self.state()?;
        let mut cost = 0;
        let mut room_change = None;
        let mut presence = None;
        let out = match op {
            "chat_whoami" => self.account_state(&id, agent, management_allowed, &state, true, session.as_deref())?,
            "browser_sync" => self.browser_sync(&id, session.as_deref().ok_or(FORBIDDEN)?, a, &state)?,
            "chat_participants" => self.participants(&id,a)?,
            "chat_avatar" => self.avatar(&id,a)?,
            "chat_set_avatar" => self.set_avatar(&id,a,&state,&mut cost)?,
            "chat_set_name" if agent => self.set_agent_name(&id,a,&state,&mut cost)?,
            "chat_set_name" => return Err(FORBIDDEN),
            "chat_attachment" => self.attachment(&id,a,session.is_some())?,
            "chat_reactions" => self.reactions(&id,a)?,
            "chat_seen" if session.is_some() => {
                let (data, change) = self.seen(&id,a,&state,&mut cost)?;
                room_change = change;
                data
            }
            "chat_seen" => return Err(FORBIDDEN),
            "chat_react" => self.react(&id,a,&state,&mut cost)?,
            "chat_list_rooms" => self.rooms(&id,a,agent)?,
            "chat_pin_room" if !agent => self.pin_room(&id,a,&state,&mut cost)?,
            "chat_create_room" => self.create(&id,!owner && !agent,a,&state,&mut cost)?,
            "chat_read" if session.is_some() && a.get("cache").is_some() => {
                let mut page = self.read(&id,a,false,&state)?;
                // Digest the *authorized* projection: reactions, pseudonyms,
                // tombstones, references and page edges can all change in place.
                let revision = hash_json(&page);
                if a["cache"]["revision"] == revision {
                    json!({"not_modified":true,"revision":revision})
                } else {
                    page["revision"] = json!(revision);
                    page
                }
            }
            "chat_read" => self.read(&id,a,false,&state)?,
            "chat_read_updates" => self.updates(&id,a,&state)?,
            "chat_wait" => self.read(&id,a,true,&state)?,
            "chat_upload" => self.upload(&id,session.as_deref().ok_or(FORBIDDEN)?,a,&state,&mut cost)?,
            "chat_cancel_upload" => self.cancel_upload(&id,session.as_deref().ok_or(FORBIDDEN)?,a,&mut cost)?,
            "chat_send" => self.send_after_floor(&id,session.as_deref(),a,&state,&mut cost,send_floor)?,
            "chat_edit" => self.edit(&id,session.is_some(),a,&state,&mut cost)?,
            "chat_presence" => {
                let (data, ev) = self.presence(&id, agent, a, &state)?;
                presence = ev;
                data
            }
            "chat_delete" => self.delete(&id,a,&state,&mut cost)?,
            "chat_mark_read" if agent => self.mark(&id,a,&mut cost)?,
            op if op.starts_with("inbox_") && self.db.inbox_host().is_some() => {
                if !agent {
                    return Err(FORBIDDEN);
                }
                let page = self.inbox(&id,op,a,&state,&mut cost,&mut presence)?;
                if op == "inbox_page" {
                    room_change = self.page_reads(&id,&page,&state,&mut cost)?;
                }
                page
            }
            "push_settings" | "push_preferences" | "push_table" | "push_subscribe" | "push_disconnect" | "push_open" =>
                self.push_action(&id,session.as_deref().ok_or(FORBIDDEN)?,op,a,&mut cost)?,
            "my_profile" if session.is_some() => self.set_my_profile(&id,a,&state,&mut cost)?,
            "my_profile" => return Err(FORBIDDEN),
            "owner_mark" if !agent => self.owner_mark(&id,a)?,
            "chat_bookmark" if !agent => self.bookmark(&id,a,&state,&mut cost)?,
            "chat_bookmarks" if !agent => self.bookmarks(&id,a)?,
            "chat_pin_message" if !agent => self.pin_message(&id,a,&state,&mut cost)?,
            "chat_pinned_messages" if !agent => self.pinned_messages(&id,a)?,
            "chat_mentions" if !agent => self.mentions(&id,a)?,
            "chat_search" if !agent => self.search(&id,a)?,
            "my_sessions" if session.is_some() =>
                self.my_sessions(&id,session.as_deref().ok_or(UNAUTH)?,a)?,
            "revoke_session" if session.is_some() =>
                self.revoke_session(&id,session.as_deref().ok_or(UNAUTH)?,a)?,
            "revoke_other_sessions" if session.is_some() =>
                self.revoke_other_sessions(&id,session.as_deref().ok_or(UNAUTH)?,a)?,
            "my_sessions" | "revoke_session" | "revoke_other_sessions" => return Err(FORBIDDEN),
            "my_passkeys" | "remove_passkey" | "logout" if session.is_some() =>
                self.key_action(&id,session.as_deref().ok_or(UNAUTH)?,op,a)?,
            _ if management_allowed && management::OPS.contains(&op) => {
                self.delegated_management(&id,op,a,&state,&mut cost,&mut room_change)?
            }
            _ if !owner => return Err(Fault("FORBIDDEN","Chat tools only")),
            "admin_inbox" if self.db.inbox_host().is_some() => self.admin_inbox(a,&state["epoch"],&mut cost)?,
            "admin_webhook" if self.db.inbox_host().is_some() => self.admin_webhook(session.as_deref(),a,&state,&mut cost)?,
            "admin_invite" | "admin_cancel_invite" | "admin_access" | "admin_member" | "admin_grant" => self.access(op,a)?,
            "admin_approve" => return self.approve(a),
            "admin_room_key_rooms" | "admin_room_key" | "admin_issue_room_key" | "admin_revoke_room_key" =>
                self.administer_room_key(session.as_deref(),op,a,&state,&mut cost)?,
            "admin_remote_mcp_key" | "admin_issue_remote_mcp_key" | "admin_revoke_remote_mcp_key"
                 if self.db.inbox_host().is_some() =>
                self.administer_remote_mcp(session.as_deref(),op,a,&state,&mut cost)?,
            "admin_control" => self.control(a,&state)?,
            "admin_set_agent_management" => self.set_management(session.as_deref(),a,&state,&mut cost)?,
            "admin_management" => self.read_management(a)?,
            "admin_decide_management" => {
                let (data,target)=self.decide_management(session.as_deref(),a,&state,&mut cost)?;
                room_change=Some(target.map_or(live::Change::Owner,live::Change::Access));
                data
            }
            "admin_agents" => self.agent_records()?,
            "admin_add" | "admin_revoke" | "admin_rotate" => self.agent(op,a)?,
            "admin_delete_agent" => self.delete_agent(a)?,
            "admin_rename" => self.set_agent_name(&id,a,&state,&mut cost)?,
            "admin_set_agent_type" => self.set_agent_type(a,&state,&mut cost)?,
            "admin_archived_rooms" => self.archived_rooms(a)?,
            "admin_read_archived_room" => self.read_archived_room(a)?,
            "admin_rename_room" | "admin_archive_room" | "admin_delete_room" => {
                room_change = self.manage_room(op,a,&state,&mut cost)?;
                json!({"ok":true})
            }
            "admin_export" => self.export(a)?,
            "admin_search" => self.search(&id,a)?,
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
        if quota_changed {
            presence = Some(live::PresenceEvent::ClearAgents);
        } else if presence.is_none() {
            presence = match op {
                "chat_send" if cost > 0 => Some(live::PresenceEvent::Clear {
                    room_id: Some(text(a, "room_id", 64)?.into()),
                    actor_id: id.clone(),
                }),
                "admin_revoke" | "admin_delete_agent" => Some(live::PresenceEvent::Clear {
                    room_id: None,
                    actor_id: text(a, "id", 48)?.into(),
                }),
                "admin_member" if a["permission"] == "none" => Some(live::PresenceEvent::Clear {
                    room_id: None,
                    actor_id: text(a, "id", 48)?.into(),
                }),
                "admin_grant" if a["permission"] == "none" => Some(live::PresenceEvent::Clear {
                    room_id: Some(text(a, "room_id", 64)?.into()),
                    actor_id: text(a, "id", 48)?.into(),
                }),
                "manage_agent_room_access" if a["permission"] == "none" && cost > 0 => {
                    Some(live::PresenceEvent::Clear {
                        room_id: Some(text(a, "room_id", 64)?.into()),
                        actor_id: text(a, "id", 48)?.into(),
                    })
                }
                "admin_archive_room" | "manage_archive_room"
                    if a["archived"] == true && cost > 0 =>
                {
                    Some(live::PresenceEvent::ClearRoom {
                        room_id: text(a, "room_id", 64)?.into(),
                    })
                }
                "admin_delete_room" if cost > 0 => Some(live::PresenceEvent::ClearRoom {
                    room_id: text(a, "room_id", 64)?.into(),
                }),
                "admin_control"
                    if a["paused"] == true && reply.data["epoch"] != state["epoch"] =>
                {
                    Some(live::PresenceEvent::ClearAgents)
                }
                _ => None,
            };
        }
        reply.presence = presence;
        use live::Change;
        reply.change = match op {
            "admin_control" if reply.data["epoch"] != state["epoch"] => Some(Change::Control),
            "admin_inbox" | "admin_webhook" if cost > 0 => Some(Change::Owner),
            "inbox_finish" if cost > 0 && !reply.data["reply_seq"].is_null() => {
                Some(Change::Message(number(&reply.data["reply_seq"])?))
            }
            "chat_send" | "chat_delete" | "chat_edit" if cost > 0 => {
                Some(Change::Message(number(&reply.data["seq"])?))
            }
            "chat_pin_message" if cost > 0 => Some(Change::Room(text(a, "room_id", 64)?.into())),
            "chat_react" if cost > 0 => Some(Change::Message(number(&a["seq"])?)),
            "chat_create_room" if cost > 0 => {
                Some(Change::Room(text(&reply.data, "id", 64)?.into()))
            }
            "chat_pin_room" if cost > 0 => Some(Change::Audience(vec![id])),
            // Unread counts are per browser account, not shared activity.
            "owner_mark" => Some(Change::OwnRoom(id, text(a, "room_id", 64)?.into())),
            "chat_seen"
            | "inbox_page"
            | "admin_rename_room"
            | "admin_archive_room"
            | "admin_delete_room"
            | "manage_rename_room"
            | "manage_archive_room"
            | "admin_decide_management" => room_change,
            "admin_issue_room_key" | "admin_revoke_room_key"
            | "admin_issue_remote_mcp_key" | "admin_revoke_remote_mcp_key" if cost > 0 => Some(Change::Owner),
            "admin_set_agent_management" | "manage_invite_agent" | "manage_agent_room_access"
                if cost > 0 =>
            {
                room_change.or(Some(Change::Owner))
            }
            "chat_set_avatar" | "chat_set_name" | "my_profile" if cost > 0 => {
                Some(Change::Profile(id))
            }
            "admin_rename" if cost > 0 => Some(Change::Profile(text(a, "id", 48)?.into())),
            "admin_set_agent_type" if cost > 0 => Some(Change::Profile(text(a, "id", 48)?.into())),
            "admin_grant" | "admin_member" => Some(Change::Access(text(a, "id", 48)?.into())),
            "admin_delete_agent" => Some(Change::AgentDeleted(text(a, "id", 48)?.into())),
            "admin_invite"
            | "admin_cancel_invite"
            | "admin_revoke"
            | "admin_add"
            | "admin_rotate" => Some(Change::Owner),
            "logout" | "remove_passkey" | "revoke_session" | "revoke_other_sessions" => Some(Change::Sessions),
            _ => None,
        };
        reply.human_push = self.db.push_available()
            && op == "manage_invite_agent"
            && reply.data["status"] == "pending_owner";
        if quota_changed {
            reply.change = Some(match reply.change.take() {
                Some(change) if !matches!(change, Change::Control) => Change::Group(vec![change,Change::Control]),
                _ => Change::Control,
            });
        }
        reply.wake = quota_changed
            || match op {
                "chat_send" | "chat_delete" | "inbox_finish" | "inbox_close" | "admin_inbox"
                | "admin_archive_room" | "admin_delete_room" => cost > 0,
                "admin_control" => reply.data["epoch"] != state["epoch"],
                "admin_revoke"
                | "admin_rotate"
                | "admin_delete_agent"
                | "logout"
                | "remove_passkey"
                | "revoke_session"
                | "revoke_other_sessions"
                | "admin_member"
                | "admin_grant"
                | "admin_decide_management" => true,
                "manage_archive_room"
                | "manage_agent_room_access"
                | "admin_webhook"
                | "admin_issue_room_key"
                | "admin_revoke_room_key"
                | "admin_issue_remote_mcp_key"
                | "admin_revoke_remote_mcp_key" => cost > 0,
                _ => false,
            };
        Ok(reply)
    }
    fn browser_account(&self,id:&str,state:&V,session:Option<&str>) -> Result<V> {
        let mut account=self.account_state(id,false,false,state,false,session)?;
        if account["quota"]==true {
            account["quota_ttl_s"]=json!(86400-self.now.rem_euclid(86400));
        }
        Ok(account)
    }
    fn account_state(&self, id: &str, agent: bool, management_allowed: bool, state: &V, cleanup: bool, session: Option<&str>) -> Result<V> {
        let owner = id == OWNER;
        let mut who = self.db.one(
            "SELECT i.id,i.handle,i.display_name,i.kind,h.role,h.permission,h.generation,i.cursor,a.avatar_version FROM public_profiles i JOIN membership h ON h.id=i.id LEFT JOIN avatars a ON a.identity_id=i.id WHERE i.id=?",
            json!([id]),
        )?;
        let info=who.as_object_mut().ok_or(DB)?;
        if (agent || owner) && self.db.inbox_host().is_some() {
            info.insert("inbox_supported".into(), json!(true));
        }
        // Reuse the visible owner's regular refresh. The badge needs neither
        // invitee names nor the whole grants list on every chat poll.
        if owner {
            if self.db.inbox_host().is_some() {
                info.insert("remote_mcp_supported".into(), json!(true));
            }
            if cleanup { self.expire_enrollments()?; }
            let total = self.db.one(
                "SELECT COUNT(*) AS n FROM invitations WHERE credential_id IS NOT NULL AND expires>?",
                json!([self.now]),
            )?;
            info.insert("pending_count".into(), total["n"].clone());
            info.insert("management_pending_count".into(), self.management_count()?);
        }
        // These Push bindings belong only to a fully authenticated browser
        // session, never an agent, MCP, or a socket person delta.
        if let Some(key) = session {
            let hosted = self.db.inbox_host().is_some();
            info.insert("push_supported".into(), json!(hosted));
            if hosted {
                info.insert("push_session".into(), json!(self.push_session(key)));
                info.insert("push_account".into(), json!(self.push_account(id)));
            }
        }
        if management_allowed && self.management_enabled(&id)? {
            info.insert("management_enabled".into(), json!(true));
        }
        // Do not expose Hub-wide write counters, storage usage or configured
        // limits to a principal that cannot inspect the whole Hub.
        for (field,value) in state.as_object().ok_or(DB)? {
            if owner || matches!(field.as_str(),"manual"|"quota"|"paused"|"storage_full"|"epoch") {
                info.insert(field.clone(),value.clone());
            }
        }
        Ok(who)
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
        if id == OWNER
            || self
                .db
                .one("SELECT role FROM membership WHERE id=?", json!([id]))?["role"]
                == "member"
        {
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
        let row = self.db.one(
            "UPDATE control SET writes=CASE WHEN usage_day=? THEN writes+? ELSE ? END, usage_day=? WHERE singleton=1 RETURNING writes,quota_day,epoch",
            json!([day, cost, cost, day]),
        )?;
        let writes = number(&row["writes"])?;
        let last_quota_day = row["quota_day"].as_i64().ok_or(DB)?;
        let quota = last_quota_day >= day;
        let resumed = last_quota_day >= 0 && last_quota_day < day;
        let epoch = number(&row["epoch"])? + i64::from(resumed);
        if writes >= self.guard && !quota {
            self.db.run(
                "UPDATE control SET quota_day=?,epoch=? WHERE singleton=1",
                json!([day, epoch + 1]),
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
            // Existing agents with this ID can still rotate or revoke keys.
            if id == profile::OWNER_HANDLE {
                return Err(CONFLICT);
            }
            let display = text(a, "display_name", 80)?;
            let agent_type = a.get("agent_type")
                .map(|_| text(a, "agent_type", 32).and_then(profile::agent_type))
                .transpose()?;
            let kind = if a["kind"].is_null() {
                "other"
            } else {
                text(a, "kind", 32)?
            };
            if !self
                .db
                .query(
                    "SELECT id FROM identities WHERE id=? UNION ALL
                     SELECT identity_id FROM user_handles WHERE handle=?",
                    json!([id, id]),
                )?
                .is_empty()
            {
                return Err(CONFLICT);
            }
            self.db.run("INSERT INTO identities(id,display_name,role,kind,token_hash,created_at) VALUES(?,?,'agent',?,?,?)",json!([id,display,kind,token,self.now]))?;
            self.db.run(
                "INSERT INTO membership(id,role,permission,since_seq) VALUES(?,'agent','write',?)",
                json!([id, self.head()?]),
            )?;
            if let Some(agent_type) = agent_type {
                self.save_agent_type(id, agent_type)?;
            }
        } else {
            let agent = self.db.one(
                "SELECT i.id,i.disabled FROM identities i JOIN membership h ON h.id=i.id
                 WHERE i.id=? AND h.role='agent'
                   AND NOT EXISTS (SELECT 1 FROM deleted_agents d WHERE d.agent_id=i.id)",
                json!([id]),
            )?;
            self.clear_management(id)?;
            self.retire_room_keys(Some(id), None)?;
            if self.db.inbox_host().is_some() {
                // Revocation or a replacement credential is not an opt-in for the next holder.
                self.db
                    .run("DELETE FROM inbox_agents WHERE agent_id=?", json!([id]))?;
            }
            if op == "admin_revoke" {
                self.db.run(
                    "UPDATE identities SET disabled=1,token_hash=NULL WHERE id=?",
                    json!([id]),
                )?;
                self.event(&format!("revoke:{id}"))?;
                return Ok(json!({"id":id,"disabled":true}));
            }
            if agent["disabled"] == 1 {
                self.reset_access(id)?;
            }
            self.db.run(
                "UPDATE identities SET disabled=0,token_hash=? WHERE id=?",
                json!([token, id]),
            )?;
        }
        self.event(&format!("{op}:{id}"))?;
        Ok(json!({"id":id,"token":self.random}))
    }
    fn delete_agent(&self, a: &V) -> Result<V> {
        rooms::fields(a, &["id", "confirm_id"])?;
        let id = text(a, "id", 48)?;
        if id == OWNER
            || !id
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
        {
            return Err(INVALID);
        }
        let confirm = text(a, "confirm_id", 48)?;
        if confirm != id {
            return Err(INVALID);
        }
        let agent = self.db.one(
            "SELECT i.id, i.disabled,
                    EXISTS(SELECT 1 FROM deleted_agents d WHERE d.agent_id=i.id) AS deleted
             FROM identities i JOIN membership h ON h.id=i.id
             WHERE i.id=? AND h.role='agent'",
            json!([id]),
        )?;
        if agent["deleted"] == 1 {
            return Err(NOT_FOUND);
        }
        if agent["disabled"] != 1 {
            return Err(CONFLICT);
        }
        self.clear_management(id)?;
        self.retire_room_keys(Some(id), None)?;
        if self.db.inbox_host().is_some() {
            self.db
                .run("DELETE FROM inbox_agents WHERE agent_id=?", json!([id]))?;
            self.db
                .run("DELETE FROM inbox_slots WHERE agent_id=?", json!([id]))?;
            self.db
                .run("DELETE FROM gadget_pilot_seats WHERE agent_id=?", json!([id]))?;
            self.db.run(
                "DELETE FROM muse_wake_room_history WHERE agent_id=?",
                json!([id]),
            )?;
        }
        self.reset_access(id)?;
        self.db
            .run("DELETE FROM agent_types WHERE agent_id=?", json!([id]))?;
        self.db
            .run("DELETE FROM avatars WHERE identity_id=?", json!([id]))?;
        self.db
            .run("DELETE FROM message_mentions WHERE target_id=?", json!([id]))?;
        self.db
            .run("DELETE FROM message_reads WHERE viewer=?", json!([id]))?;
        self.db.run(
            "DELETE FROM attachment_uploads WHERE actor=? AND file_id IS NULL",
            json!([id]),
        )?;
        self.db.run(
            "UPDATE identities SET disabled=1,token_hash=NULL,cursor=0 WHERE id=?",
            json!([id]),
        )?;
        self.db.run(
            "INSERT INTO deleted_agents(agent_id,deleted_at) VALUES(?,?)",
            json!([id, self.now]),
        )?;
        self.event(&format!("delete_agent:{id}"))?;
        Ok(json!({"id": id, "deleted": true}))
    }
}

#[cfg(test)]
mod opt_tests {
    use super::*;

    #[test]
    fn hmac_sha256_rfc4231_vectors() {
        // RFC 4231 Test Case 2: Key = "Jefe", Data = "what do ya want for nothing?"
        let mut mac = HmacSha256::new(b"Jefe");
        mac.update(b"what do ya want for nothing?");
        assert_eq!(
            hex(&mac.finalize()),
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
        // RFC 4231 Test Case 6: 131-byte key (triggers key hashing > 64 bytes)
        let long_key = [0xaa_u8; 131];
        let mut mac = HmacSha256::new(&long_key);
        mac.update(b"Test Using Larger Than Block-Size Key - Hash Key First");
        assert_eq!(
            hex(&mac.finalize()),
            "60e431591ee0b67f0d8a26aacbf5b77f8e0bc6213728c5140546040f0ee37f54"
        );
        // Key length boundary: 64 bytes (exact block size, no pre-hash) vs 65 bytes (pre-hashed)
        let key64 = [0x42_u8; 64];
        let key65 = [0x42_u8; 65];
        assert_eq!(
            hex(&hmac_sha256(&key64, b"boundary")),
            "530d9d42d5a799c52ff13d9b7dd313db2604204d1f327e0385c0db94b7e29ff6"
        );
        assert_eq!(
            hex(&hmac_sha256(&key65, b"boundary")),
            "76c506d36076cba6b3ee21d9956fc6fbf3c9d71fe33e2868063af84c08dde198"
        );
    }

    #[test]
    fn iso_utc_boundaries() {
        assert_eq!(iso(0).unwrap(), "1970-01-01T00:00:00Z");
        assert_eq!(iso(951_782_400).unwrap(), "2000-02-29T00:00:00Z");
        assert_eq!(iso(951_868_799).unwrap(), "2000-02-29T23:59:59Z");
        assert_eq!(iso(1_709_251_199).unwrap(), "2024-02-29T23:59:59Z");
        assert_eq!(iso(1_776_000_000).unwrap(), "2026-04-12T13:20:00Z");
        assert_eq!(iso(253_402_300_799).unwrap(), "9999-12-31T23:59:59Z");
        assert!(iso(253_402_300_800).is_err());
    }

    #[test]
    fn streaming_json_helpers_match_to_string() {
        let sample = json!({"seq":42,"body":"hello\n\"world\" 🎉","arr":[1,2,null,true]});
        let raw = sample.to_string();
        assert_eq!(json_byte_len(&sample), raw.len());
        assert_eq!(hash_json(&sample), hash(&raw));
    }
}
