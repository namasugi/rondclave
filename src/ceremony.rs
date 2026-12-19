//! Transaction boundaries around a platform WebAuthn verifier.
//!
//! Only trusted adapters submit stage/lookup/finish. Each ticket is scoped to an
//! origin and a single immutable purpose. Public HTTP parameters never select a
//! principal, supply a stored key, or replace a verifier's state.
use super::*;

pub(super) struct Context<'a> {
    pub bucket: &'a str,
    pub origin: &'a str,
    pub setup_hash: Option<&'a str>,
    pub setup_expires: i64,
    pub session: Option<&'a str>,
    pub browser: Option<&'a str>,
    pub owner_only: bool,
}

pub const SESSION_TTL: i64 = 90 * 86_400;
pub const SESSION_REFRESH_AFTER: i64 = 86_400;
pub const SESSION_ABSOLUTE_MAX: i64 = 365 * 86_400;
const RECENT: i64 = 300;
// Both steps are stored as session-bound additions. An older server sees a
// subject that cannot match a session hash, so a rollback rejects unfinished
// steps without changing the schema or any existing session or passkey.
const CONFIRM_ADD: &str = "confirm-add:";
const VERIFIED_ADD: &str = "verified-add:";
const REAUTH: Fault = Fault("REAUTH_REQUIRED", "Sign in again to manage passkeys");
const THROTTLE: Fault = Fault("RATE_LIMITED", "Try again later");

fn initial_owner_display(locale: &V) -> Result<V> {
    // Use the same labels as the UI for supported translations. The English
    // account name is deliberately lowercase, unlike the Owner role label.
    let labels: V =
        serde_json::from_str(include_str!("../frontend/src/i18n/owner-role-labels.json"))
            .map_err(|_| DB)?;
    Ok(locale
        .as_str()
        .filter(|tag| *tag != "en")
        .and_then(|tag| labels.get(tag))
        .cloned()
        .unwrap_or_else(|| json!(profile::OWNER_HANDLE)))
}

fn user_handle(seed: &str) -> String {
    // A fresh, opaque UUIDv4 per account. Do not derive it from the identity slug.
    let s = hash(&format!("handle:{seed}"));
    let nibble = (s.as_bytes()[16] as char).to_digit(16).unwrap_or_default();
    let variant = b"89ab"[(nibble & 3) as usize] as char;
    format!(
        "{}-{}-4{}-{}{}-{}",
        &s[..8],
        &s[8..12],
        &s[13..16],
        variant,
        &s[17..20],
        &s[20..32]
    )
}

fn key_id(a: &V) -> Result<&str> {
    let id = text(a, "id", 1366)?;
    if id
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
    {
        Ok(id)
    } else {
        Err(INVALID)
    }
}

fn encoded(v: &V) -> Result<String> {
    if v.is_null() {
        return Err(INVALID);
    }
    let value = v.to_string();
    if value.len() > 64 * 1024 {
        return Err(INVALID);
    }
    Ok(value)
}

fn decode(v: &V) -> Result<V> {
    serde_json::from_str(v.as_str().ok_or(DB)?).map_err(|_| DB)
}

// The adapter receives a fresh one-time receipt only after it takes the
// challenge. Its raw value never goes to a browser and is not stored in SQL.
struct Verified<'a> {
    id: &'a str,
    stamp: &'a str,
    credential: String,
}

impl<'a> Verified<'a> {
    fn from_adapter(a: &'a V) -> Result<Self> {
        Ok(Self {
            id: key_id(a)?,
            stamp: text(a, "stamp", 64)?,
            credential: encoded(&a["credential"])?,
        })
    }
}

fn receipt(stamp: &str, ticket: &V, id: &str, previous: &V) -> String {
    // All staged states are valid JSON. A receipt is deliberately not JSON
    // so a host cannot retrieve the verifier state for a second attempt.
    format!(
        "verified:{}",
        sign(
            stamp,
            json!([
                "verified",
                ticket["ticket_hash"],
                ticket["mode"],
                id,
                previous
            ])
        )
    )
}

impl Call<'_> {
    fn session_key(&self, token: &str) -> String {
        sign(self.owner_hash, json!(["browser-session", token]))
    }

    // Only the adapters can append an in-memory screen key to an HttpOnly
    // cookie. A plain cookie never resolves to an API session while locked,
    // even when a backgrounded client has no network to send a logout.
    pub(super) fn session(
        &self,
        token: &str,
        recent: bool,
        viewer: Option<&V>,
    ) -> Result<(String, String)> {
        let (id, key, _, _) = self.session_with_expiry(token, recent, viewer)?;
        Ok((id, key))
    }

    pub(super) fn session_with_expiry(
        &self,
        token: &str,
        recent: bool,
        viewer: Option<&V>,
    ) -> Result<(String, String, i64, i64)> {
        if !matches!(token.len(), 64 | 128) || !token.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(UNAUTH);
        }
        let key = self.session_key(token);
        let (id, created_at, expires) = self.verify_session(&key, recent, viewer)?;
        Ok((id, key, created_at, expires))
    }

    pub(super) fn hint_session(&self, cookie: &str) -> Result<(String, String)> {
        if cookie.len() != 64 {
            return Err(UNAUTH);
        }
        let cookie_key = self.session_key(cookie);
        let key = self
            .db
            .query(
                "SELECT session_key FROM browser_stream_keys WHERE cookie_key=?",
                json!([cookie_key]),
            )?
            .first()
            .and_then(|r| r["session_key"].as_str())
            .unwrap_or(&cookie_key)
            .to_owned();
        Ok((self.session_by_key(&key, false)?, key))
    }

    // Rekey just this browser. Do not extend expiry, grant recent verification,
    // or touch another device's sessions. Existing consumers cannot use the
    // old lookup key after the transaction commits.
    pub(super) fn set_screen_lock(&self, token: &str, enabled: bool) -> Result<V> {
        let cookie = token.get(..64).ok_or(UNAUTH)?;
        if enabled == (token.len() == 128) {
            return Err(CONFLICT);
        }
        let old = self.session_key(token);
        let cookie_key = self.session_key(cookie);
        let screen_key = if enabled {
            sign(self.random, json!(["tab", old]))
        } else {
            String::new()
        };
        let new = self.session_key(&format!("{cookie}{screen_key}"));
        self.db.run(
            "DELETE FROM browser_stream_keys WHERE session_key=?",
            json!([old]),
        )?;
        // Pending chunks belong to the pre-lock session only. Never move
        // them across a key change or let a failed send block the setting.
        self.db.run(
            "DELETE FROM attachment_uploads WHERE session_hash=? AND file_id IS NULL",
            json!([old]),
        )?;
        self.db.run(
            "UPDATE browser_sessions SET hash=? WHERE hash=?",
            json!([new, old]),
        )?;
        self.push_rekey(&old,&new)?;
        let mut answer = json!({"locked":enabled});
        if self.db.inbox_host().is_some() { answer["push_session"] = json!(self.push_session(&new)); }
        if enabled {
            self.db.run(
                "INSERT INTO browser_stream_keys(cookie_key,session_key) VALUES(?,?)",
                json!([cookie_key, new]),
            )?;
            answer["screen_key"] = json!(screen_key);
        }
        Ok(answer)
    }

    pub(super) fn session_by_key(&self, key: &str, recent: bool) -> Result<String> {
        Ok(self.verify_session(key, recent, None)?.0)
    }

    fn verify_session(&self, key: &str, recent: bool, viewer: Option<&V>) -> Result<(String, i64, i64)> {
        let row=self.db.query(
            "SELECT h.id,h.role,h.generation,s.created_at,s.expires FROM browser_sessions s JOIN passkeys p ON p.id=s.passkey_id
             JOIN membership h ON h.id=p.identity_id JOIN identities i ON i.id=h.id
             WHERE s.hash=? AND s.expires>? AND h.role IN ('member','owner') AND i.disabled=0",
            json!([key,self.now]))?.into_iter().next().ok_or(UNAUTH)?;
        // A shared cookie can be replaced in another tab, or a private grant
        // revoked and reissued under the same room id, between two reads.
        if let Some(expected) = viewer {
            if expected["id"] != row["id"] || expected["role"] != row["role"] {
                return Err(UNAUTH);
            }
            if expected["generation"] != row["generation"] {
                return Err(Fault("ACCESS_CHANGED", "Refresh room permissions"));
            }
        }
        let created_at = number(&row["created_at"])?;
        if recent && created_at + RECENT <= self.now {
            return Err(REAUTH);
        }
        Ok((
            row["id"].as_str().ok_or(DB)?.into(),
            created_at,
            number(&row["expires"])?,
        ))
    }

    fn session_handle(&self, actor: &str, session_hash: &str) -> String {
        sign(
            self.owner_hash,
            json!(["rclv.session.id.v1", actor, session_hash]),
        )
    }

    pub(super) fn my_sessions(&self, id: &str, session: &str, a: &V) -> Result<V> {
        rooms::fields(a, &[])?;
        let push_col = if self.db.inbox_host().is_some() {
            "EXISTS(SELECT 1 FROM push_devices d WHERE d.last_session=s.hash AND d.expires>?3) AS push_active"
        } else {
            "0 AS push_active"
        };
        let sql = format!(
            "SELECT s.hash,s.passkey_id,s.created_at,s.expires,
                    p.created_at AS passkey_created_at,p.last_used_at AS passkey_last_used_at,
                    (s.hash=?1) AS current,
                    EXISTS(SELECT 1 FROM browser_stream_keys k WHERE k.session_key=s.hash) AS screen_locked,
                    {push_col}
             FROM browser_sessions s
             JOIN passkeys p ON p.id=s.passkey_id
             WHERE p.identity_id=?2 AND s.expires>?3
             ORDER BY current DESC,s.created_at DESC,s.hash
             LIMIT 100"
        );
        let rows = self.db.query(&sql, json!([session, id, self.now]))?;
        let mut sessions = Vec::with_capacity(rows.len());
        for row in rows {
            let row_hash = text(&row, "hash", 64)?;
            sessions.push(json!({
                "id": self.session_handle(id, row_hash),
                "passkey_id": row["passkey_id"],
                "passkey_created_at": row["passkey_created_at"],
                "passkey_last_used_at": row["passkey_last_used_at"],
                "created_at": row["created_at"],
                "expires": row["expires"],
                "current": row["current"] == 1,
                "screen_locked": row["screen_locked"] == 1,
                "push_active": row["push_active"] == 1,
            }));
        }
        Ok(json!({"sessions": sessions}))
    }

    pub(super) fn revoke_session(&self, id: &str, session: &str, a: &V) -> Result<V> {
        rooms::fields(a, &["id"])?;
        let target_id = a["id"].as_str().ok_or(INVALID)?;
        if target_id.len() != 64
            || !target_id
                .bytes()
                .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        {
            return Err(INVALID);
        }
        let rows = self.db.query(
            "SELECT s.hash, (s.hash=?1) AS current FROM browser_sessions s
             JOIN passkeys p ON p.id=s.passkey_id
             WHERE p.identity_id=?2 AND s.expires>?3
             ORDER BY current DESC,s.created_at DESC,s.hash
             LIMIT 100",
            json!([session, id, self.now]),
        )?;
        let mut matched: Option<String> = None;
        for row in rows {
            let row_hash = text(&row, "hash", 64)?;
            if eq(&self.session_handle(id, row_hash), target_id) {
                matched = Some(row_hash.to_owned());
                break;
            }
        }
        let row_hash = matched.ok_or(NOT_FOUND)?;
        if eq(&row_hash, session) {
            return Err(CONFLICT);
        }
        self.push_revoke_session(&row_hash)?;
        self.db
            .run("DELETE FROM browser_sessions WHERE hash=?", json!([row_hash]))?;
        Ok(json!({"ok": true}))
    }

    pub(super) fn revoke_other_sessions(&self, id: &str, session: &str, a: &V) -> Result<V> {
        rooms::fields(a, &[])?;
        self.push_revoke_other_sessions(id, session)?;
        let removed = self.db.query(
            "DELETE FROM browser_sessions
             WHERE hash<>?1 AND passkey_id IN (SELECT id FROM passkeys WHERE identity_id=?2)
             RETURNING 1 AS removed",
            json!([session, id]),
        )?;
        Ok(json!({"ok": true, "revoked": removed.len()}))
    }

    pub(super) fn key_action(&self, id: &str, session: &str, op: &str, a: &V) -> Result<V> {
        if op == "logout" {
            if a.get("push_device").is_some() && a["viewer"]["push_session"] != self.push_session(session) {
                return Err(UNAUTH);
            }
            self.push_sign_out(id,session,a)?;
            self.db.run(
                "DELETE FROM browser_sessions WHERE hash=?",
                json!([session]),
            )?;
            return Ok(json!({"ok":true}));
        }
        let mut keys = self.db.query(
            "SELECT p.id,p.created_at,p.last_used_at,(p.id=s.passkey_id) AS current
             FROM passkeys p JOIN browser_sessions s ON s.hash=? WHERE p.identity_id=?
             ORDER BY p.created_at,p.id",
            json!([session, id]),
        )?;
        for k in &mut keys {
            k["current"] = json!(k["current"] == 1);
        }
        if op == "my_passkeys" {
            return Ok(V::Array(keys));
        }
        let key = key_id(a)?;
        let target = keys.iter().find(|k| k["id"] == key).ok_or(NOT_FOUND)?;
        if keys.len() < 2 || target["current"] == true {
            return Err(CONFLICT);
        }
        let created = self.db.one(
            "SELECT created_at FROM browser_sessions WHERE hash=?",
            json!([session]),
        )?;
        if number(&created["created_at"])? + RECENT <= self.now {
            return Err(REAUTH);
        }
        self.push_revoke_other_sessions(id, session)?;
        self.db.run(
            "DELETE FROM browser_sessions WHERE hash<>? AND passkey_id IN
            (SELECT id FROM passkeys WHERE identity_id=?)",
            json!([session, id]),
        )?;
        self.db.run(
            "DELETE FROM passkeys WHERE identity_id=? AND id=?",
            json!([id, key]),
        )?;
        Ok(json!({"ok":true}))
    }

    pub(super) fn admin_setup(&self, a: &V) -> Result<Reply> {
        let origin = text(a, "origin", 512)?;
        if self.db.one(
            "SELECT recovery_hash FROM owner_access WHERE singleton=1",
            json!([]),
        )?["recovery_hash"]
            .is_string()
        {
            return Err(CONFLICT);
        }
        let expires = self.now + 600;
        self.db.run(
            "UPDATE owner_access SET setup_hash=?,setup_expires=?,setup_origin=? WHERE singleton=1",
            json!([hash(self.random), expires, origin]),
        )?;
        Ok(Reply::ok(json!({"token":self.random,"expires":expires})))
    }

    fn check_owner_token(&self, c: &Context, mode: &str, subject: &str) -> Result<()> {
        let row=self.db.one("SELECT setup_hash,setup_expires,setup_origin,recovery_hash FROM owner_access WHERE singleton=1",json!([]))?;
        let valid = if mode == "recover" {
            row["recovery_hash"]
                .as_str()
                .is_some_and(|h| eq(h, subject))
        } else if !row["recovery_hash"].is_null() {
            false
        } else if let Some(h) = row["setup_hash"].as_str() {
            row["setup_origin"] == c.origin
                && number(&row["setup_expires"])? > self.now
                && eq(h, subject)
        } else {
            c.setup_expires > self.now
                && c.setup_expires <= self.now + 600
                && c.setup_hash.is_some_and(|h| eq(h, subject))
        };
        if !valid {
            return Err(UNAUTH);
        }
        Ok(())
    }

    fn invitation(&self, c: &Context, subject: &str) -> Result<V> {
        if c.owner_only {
            return Err(FORBIDDEN);
        }
        if let Some(digest) = subject.strip_prefix("sso:") {
            return self.handoff(c, digest);
        }
        self.db.query("SELECT id FROM invitations WHERE token_hash=? AND credential_id IS NULL AND expires>?",
            json!([subject,self.now]))?.into_iter().next().ok_or(UNAUTH)
    }

    fn add_subject(&self, c: &Context, recent: bool) -> Result<(String, String)> {
        let (id, key) = self.session(c.session.ok_or(UNAUTH)?, recent, None)?;
        if id != OWNER && c.owner_only {
            return Err(FORBIDDEN);
        }
        Ok((id, key))
    }

    fn bound_add_subject(
        &self,
        c: &Context,
        subject: &str,
        recent: bool,
    ) -> Result<(String, String)> {
        let (id, key) = self.add_subject(c, recent)?;
        if !eq(&key, subject) {
            return Err(UNAUTH);
        }
        Ok((id, key))
    }

    fn addition_options(&self, id: &str) -> Result<(V, V, Vec<V>)> {
        let existing = self.db.query(
            "SELECT p.user_id,p.id,i.display_name FROM passkeys p JOIN identities i ON i.id=p.identity_id WHERE p.identity_id=?",
            json!([id]),
        )?;
        let first = existing.first().ok_or(UNAUTH)?;
        Ok((
            first["user_id"].clone(),
            first["display_name"].clone(),
            existing.iter().map(|p| p["id"].clone()).collect(),
        ))
    }

    fn begin(&self, c: &Context, a: &V, bucket: &str) -> Result<V> {
        let mode = text(a, "mode", 16)?;
        let mut user_id = json!(user_handle(self.random));
        let mut display = V::Null;
        let mut keys = vec![];
        let subject = match mode {
            "login" => {
                user_id = V::Null;
                V::Null
            }
            "confirm_add" => {
                let (_, key) = self.add_subject(c, false)?;
                user_id = V::Null;
                json!(format!("{CONFIRM_ADD}{key}"))
            }
            "add" => {
                let (id, key) = self.add_subject(c, true)?;
                (user_id, display, keys) = self.addition_options(&id)?;
                json!(key)
            }
            "setup" | "recover" | "invite" => {
                let mut subject = hash(text(a, "token", 128)?);
                if mode == "invite" {
                    // An ordinary link cannot stand in for an OIDC handoff or
                    // vice versa. Keep the method immutable across the ceremony.
                    if a["method"] == "sso" {
                        subject.insert_str(0, "sso:");
                    } else if !a["method"].is_null() && a["method"] != "code" {
                        return Err(INVALID);
                    }
                    self.invitation(c, &subject)?;
                    let name = text(a, "display_name", 80)?.trim();
                    if name.chars().any(|c| {
                        c.is_control()
                            || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
                    }) {
                        return Err(INVALID);
                    }
                    display = json!(name);
                } else {
                    self.check_owner_token(c, mode, &subject)?;
                    display = if mode == "setup" {
                        if a["display_name"].is_null() {
                            // Older clients omit the name. Locale is used
                            // only as a key into the fixed fallback catalog.
                            initial_owner_display(&a["locale"])?
                        } else {
                            json!(profile::label(text(a, "display_name", 80)?)?)
                        }
                    } else {
                        self.db.one(
                            "SELECT display_name FROM identities WHERE id=?",
                            json!([OWNER]),
                        )?["display_name"]
                            .clone()
                    };
                }
                json!(subject)
            }
            _ => return Err(INVALID),
        };
        let outstanding=self.db.one(
            "SELECT COUNT(*) AS total,COUNT(CASE WHEN bucket=? THEN 1 END) AS own FROM ceremonies WHERE expires>?",
            json!([bucket,self.now]))?;
        if number(&outstanding["own"])? >= 20 || number(&outstanding["total"])? >= 128 {
            return Err(THROTTLE);
        }
        self.db
            .run("DELETE FROM ceremonies WHERE expires<=?", json!([self.now]))?;
        self.db.run(
            "DELETE FROM login_failures WHERE until_time<=?",
            json!([self.now]),
        )?;
        self.db.run("INSERT INTO ceremonies(ticket_hash,mode,origin,expires,subject_hash,user_id,display_name,bucket)
                       VALUES(?,?,?,?,?,?,?,?)",
            json!([hash(self.random),if mode == "confirm_add" { "add" } else { mode },
                c.origin,self.now+RECENT,subject,user_id,display,bucket]))?;
        Ok(
            json!({"ticket":self.random,"user_id":user_id,"display_name":display,"credentials":keys}),
        )
    }

    // Repeat all capability checks on either side of the async verifier. Reissuing
    // a setup ticket, canceling an invite or logging out makes old proofs useless.
    fn ticket(&self, c: &Context, a: &V) -> Result<V> {
        let digest = hash(text(a, "ticket", 64)?);
        let t = self
            .db
            .query(
                "SELECT ticket_hash,mode,user_id,subject_hash,display_name,state,bucket FROM ceremonies
             WHERE ticket_hash=? AND origin=? AND expires>?",
                json!([digest, c.origin, self.now]),
            )?
            .into_iter()
            .next()
            .ok_or(UNAUTH)?;
        let subject = t["subject_hash"].as_str().unwrap_or_default();
        match t["mode"].as_str().ok_or(DB)? {
            mode @ ("setup" | "recover") => self.check_owner_token(c, mode, subject)?,
            "invite" => {
                self.invitation(c, subject)?;
            }
            "add" => {
                if let Some(bound) = subject
                    .strip_prefix(CONFIRM_ADD)
                    .or_else(|| subject.strip_prefix(VERIFIED_ADD))
                {
                    self.bound_add_subject(c, bound, false)?;
                } else {
                    self.bound_add_subject(c, subject, true)?;
                }
            }
            "login" => {}
            _ => return Err(UNAUTH),
        }
        Ok(t)
    }

    fn stored_key(&self, c: &Context, id: &str) -> Result<V> {
        let row = self
            .db
            .query(
                "SELECT p.user_id,p.identity_id,p.stamp,p.credential FROM passkeys p
             JOIN identities i ON i.id=p.identity_id JOIN membership h ON h.id=p.identity_id
             WHERE p.id=? AND i.disabled=0 AND h.role IN ('owner','member')",
                json!([id]),
            )?
            .into_iter()
            .next()
            .ok_or(UNAUTH)?;
        if c.owner_only && row["identity_id"] != OWNER {
            return Err(FORBIDDEN);
        }
        Ok(row)
    }

    fn confirmed_addition(&self, c: &Context, ticket: &V, key: &str, id: &str) -> Result<Reply> {
        let (user_id, display, credentials) = self.addition_options(id)?;
        let next = sign(self.random, json!(["confirmed-passkey-addition"]));
        self.db.run(
            "INSERT INTO ceremonies(ticket_hash,mode,origin,expires,subject_hash,user_id,display_name,bucket)
             VALUES(?,?,?,?,?,?,?,?)",
            json!([hash(&next),"add",c.origin,self.now+RECENT,
                format!("{VERIFIED_ADD}{key}"),user_id,display,ticket["bucket"]]),
        )?;
        Ok(Reply::ok(
            json!({"status":"add_ready","ticket":next,"user_id":user_id,
            "display_name":display,"credentials":credentials}),
        ))
    }

    pub(super) fn ceremony(&self, c: &Context, op: &str, a: &V) -> Result<Reply> {
        if c.origin.is_empty() || c.origin.len() > 512 || c.bucket.is_empty() {
            return Err(UNAUTH);
        }
        if op == "auth_begin" {
            self.expire_enrollments()?;
            let bucket = hash(c.bucket);
            let failures = self
                .db
                .query(
                    "SELECT failures FROM login_failures WHERE bucket=? AND until_time>?",
                    json!([bucket, self.now]),
                )?
                .first()
                .and_then(|v| v["failures"].as_i64())
                .unwrap_or(0);
            if failures >= 5 && a["mode"] != "login" {
                return Err(THROTTLE);
            }
            return match self.begin(c, a, &bucket) {
                Err(f) if f.0 == "UNAUTHORIZED" => {
                    self.db.run(
                        "INSERT OR REPLACE INTO login_failures VALUES(?,?,?)",
                        json!([bucket, failures + 1, self.now + 900]),
                    )?;
                    Ok(Reply::error(f))
                }
                other => other.map(Reply::ok),
            };
        }
        let t = self.ticket(c, a)?;
        let confirmation = t["subject_hash"]
            .as_str()
            .and_then(|s| s.strip_prefix(CONFIRM_ADD));
        let out = match op {
            "auth_stage" if t["state"].is_null() => {
                self.db.run(
                    "UPDATE ceremonies SET state=? WHERE ticket_hash=?",
                    json!([encoded(&a["state"])?, t["ticket_hash"]]),
                )?;
                json!({"ok":true})
            }
            "auth_lookup" if t["state"].is_string() => {
                if t["state"].as_str().ok_or(DB)?.starts_with("verified:") {
                    return Err(UNAUTH);
                }
                let id = key_id(a)?;
                let mut prior = V::Null;
                let assertion = t["mode"] == "login" || confirmation.is_some();
                let mut out = json!({"mode":if assertion { json!("login") } else { t["mode"].clone() },
                    "user_id":t["user_id"],"state":decode(&t["state"])?,"stamp":self.random,"credential":null});
                if assertion {
                    let saved = match self.stored_key(c, id) {
                        Ok(row) => row,
                        Err(f) if matches!(f.0, "UNAUTHORIZED" | "FORBIDDEN") => {
                            self.db.run(
                                "DELETE FROM ceremonies WHERE ticket_hash=?",
                                json!([t["ticket_hash"]]),
                            )?;
                            return Ok(Reply::error(f));
                        }
                        Err(f) => return Err(f),
                    };
                    if let Some(bound) = confirmation {
                        let (actor, _) = self.bound_add_subject(c, bound, false)?;
                        if saved["identity_id"] != actor {
                            self.db.run(
                                "DELETE FROM ceremonies WHERE ticket_hash=?",
                                json!([t["ticket_hash"]]),
                            )?;
                            return Ok(Reply::error(FORBIDDEN));
                        }
                    }
                    out["user_id"] = saved["user_id"].clone();
                    out["credential"] = decode(&saved["credential"])?;
                    prior = saved["stamp"].clone();
                }
                self.db.run(
                    "UPDATE ceremonies SET state=? WHERE ticket_hash=?",
                    json!([receipt(self.random, &t, id, &prior), t["ticket_hash"]]),
                )?;
                out
            }
            "auth_finish" if t["state"].is_string() => {
                return self.finish(
                    c,
                    &t,
                    Verified::from_adapter(a)?,
                    a["lock_on_return"] == true,
                )
            }
            _ => return Err(UNAUTH),
        };
        Ok(Reply::ok(out))
    }

    fn finish(&self, c: &Context, t: &V, proof: Verified<'_>, lock: bool) -> Result<Reply> {
        let Verified {
            id,
            stamp: verification,
            credential,
        } = proof;
        let mode = t["mode"].as_str().ok_or(DB)?;
        let subject = t["subject_hash"].as_str().unwrap_or_default();
        let confirmed = subject.strip_prefix(CONFIRM_ADD);
        let assertion = mode == "login" || confirmed.is_some();
        let mut addition = None;
        let previous = if assertion {
            let saved = self.stored_key(c, id)?;
            if let Some(bound) = confirmed {
                let (actor, key) = self.bound_add_subject(c, bound, false)?;
                if saved["identity_id"] != actor {
                    return Err(FORBIDDEN);
                }
                addition = Some((actor, key));
            }
            saved["stamp"].clone()
        } else {
            V::Null
        };
        if !eq(
            &receipt(verification, t, id, &previous),
            t["state"].as_str().ok_or(DB)?,
        ) {
            return Err(UNAUTH);
        }
        let mut answer = json!({"status":"signed_in"});
        let stamp = sign(self.random, json!(["credential", id]));
        self.db.run(
            "DELETE FROM ceremonies WHERE ticket_hash=?",
            json!([t["ticket_hash"]]),
        )?;
        if assertion {
            self.db.run(
                "UPDATE passkeys SET credential=?,stamp=?,last_used_at=? WHERE id=?",
                json!([credential, stamp, self.now, id]),
            )?;
            // Refresh only this one addition, not the live session's recency
            // (which is also used for other privileged operations).
            if let Some((actor, key)) = addition {
                return self.confirmed_addition(c, t, &key, &actor);
            }
        } else {
            if !self
                .db
                .query(
                    "SELECT id FROM passkeys WHERE id=? UNION ALL SELECT id FROM invitations
                WHERE credential_id=? AND expires>?",
                    json!([id, id, self.now]),
                )?
                .is_empty()
            {
                return Err(CONFLICT);
            }
            if mode == "invite" {
                let invitation = self.invitation(c, t["subject_hash"].as_str().ok_or(DB)?)?;
                let mut result = json!({"status":"pending"});
                let digest = if invitation["sso_state"].is_string() {
                    // Keep provider metadata in SQL throughout the passkey steps.
                    // Only the owner's pending queue needs to read the address.
                    self.db.run(
                        "INSERT INTO sso_pending(invite_id,credential_id,provider,binding,email,email_verified)
                         SELECT invite_id,?,provider,binding,email,email_verified FROM sso_flows
                         WHERE state_hash=? AND invite_id=? AND binding IS NOT NULL",
                        json!([id,invitation["sso_state"],invitation["id"]]),
                    )?;
                    result["method"] = json!("sso");
                    None
                } else {
                    let code = format!(
                        "{:06}",
                        u64::from_str_radix(&self.random[..15], 16).map_err(|_| DB)? % 1_000_000
                    );
                    result["method"] = json!("code");
                    result["confirmation"] = json!(code);
                    Some(sign(
                        self.owner_hash,
                        json!(["confirmation", invitation["id"], code]),
                    ))
                };
                self.db.run("UPDATE invitations SET display_name=?,user_id=?,credential_id=?,credential=?,confirmation_hash=?
                    WHERE id=?",json!([t["display_name"],t["user_id"],id,credential,digest,invitation["id"]]))?;
                // Whichever registration commits first retires all other flows.
                self.db.run(
                    "DELETE FROM sso_flows WHERE invite_id=?",
                    json!([invitation["id"]]),
                )?;
                let mut pending = Reply::ok(result);
                pending.change = Some(live::Change::Owner);
                let mut push_cost=0;
                self.push_approval(&invitation["id"],true,&mut push_cost)?;
                pending.human_push = push_cost > 0;
                return Ok(pending);
            }
            let actor = match mode {
                "setup" | "recover" => {
                    if mode == "setup" {
                        // Persist the server-selected name on this ticket, not
                        // any finish parameters. The profile, WebAuthn key,
                        // recovery capability and session commit together.
                        self.db.run(
                            "UPDATE identities SET display_name=? WHERE id=?",
                            json!([t["display_name"], OWNER]),
                        )?;
                        // Keep legacy IDs and all previous alias reservations.
                        // A conflict leaves the owner's existing handle intact.
                        self.db.run(
                            "INSERT OR IGNORE INTO user_handles(handle,identity_id,active)
                             SELECT ?,?,1 WHERE NOT EXISTS(SELECT 1 FROM identities WHERE id=?)",
                            json!([profile::OWNER_HANDLE, OWNER, profile::OWNER_HANDLE]),
                        )?;
                    }
                    // Deleting the old keys cascades to all their sessions. The
                    // new code and session are independent even with one host nonce.
                    self.db
                        .run("DELETE FROM passkeys WHERE identity_id=?", json!([OWNER]))?;
                    let recovery = sign(self.random, json!(["recovery"]));
                    self.db.run("UPDATE owner_access SET recovery_hash=?,setup_hash=NULL,setup_expires=NULL,setup_origin=NULL WHERE singleton=1",
                        json!([hash(&recovery)]))?;
                    answer["recovery_code"] = json!(recovery);
                    OWNER.to_owned()
                }
                "add" => {
                    let verified = subject.strip_prefix(VERIFIED_ADD);
                    self.bound_add_subject(c, verified.unwrap_or(subject), verified.is_none())?
                        .0
                }
                _ => return Err(UNAUTH),
            };
            self.db.run("INSERT INTO passkeys(id,identity_id,user_id,credential,stamp,created_at,last_used_at)
                VALUES(?,?,?,?,?,?,?)",json!([id,actor,t["user_id"],credential,stamp,self.now,self.now]))?;
        }
        let token = sign(self.random, json!(["session"]));
        if mode == "add" {
            let prior = subject.strip_prefix(VERIFIED_ADD).unwrap_or(subject);
            self.push_revoke_session(prior)?;
            self.db.run("DELETE FROM browser_sessions WHERE hash=?", json!([prior]))?;
        }
        if mode == "login" {
            if let Some(cookie) = c.session.and_then(|s| s.get(..64)) {
                self.push_revoke_cookie_slot(&self.session_key(cookie))?;
            }
        }
        // Quiet cookie expiry does not revoke a previously opted-in device.
        self.db.run(
            "DELETE FROM browser_sessions WHERE expires<=?",
            json!([self.now]),
        )?;
        self.db.run(
            "INSERT INTO browser_sessions(hash,passkey_id,created_at,expires) VALUES(?,?,?,?)",
            json!([self.session_key(&token), id, self.now, self.now + SESSION_TTL]),
        )?;
        let protected = lock || (mode == "add" && c.session.is_some_and(|s| s.len() == 128));
        if protected {
            answer["screen_key"] = self.set_screen_lock(&token, true)?["screen_key"].take();
        }
        let mut replaced = false;
        if mode == "login" {
            // Replace only the prior session (locked or unlocked) previously occupying
            // this browser's cookie slot. Other devices and passkeys stay valid.
            if let Some(cookie) = c.session.and_then(|s| s.get(..64)) {
                let cookie_key = self.session_key(cookie);
                replaced = !self
                    .db
                    .query(
                        "DELETE FROM browser_sessions
                         WHERE hash=?1
                            OR hash IN (SELECT session_key FROM browser_stream_keys WHERE cookie_key=?1)
                         RETURNING 1 AS deleted",
                        json!([cookie_key]),
                    )?
                    .is_empty();
            }
        }
        answer["session"] = json!(token);
        let mut result = Reply::ok(answer);
        result.wake = replaced || matches!(mode, "recover" | "add");
        if result.wake {
            result.change = Some(live::Change::Sessions);
        }
        Ok(result)
    }
}
