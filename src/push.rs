//! Human device notifications. No browser subscription can widen the identity,
//! table or history available to its authenticated account.
use super::*;
use aes_gcm::{
    aead::{Aead, Payload},
    Aes256Gcm, KeyInit, Nonce,
};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};

const UNAVAILABLE: Fault = Fault("UNAVAILABLE", "Device push is unavailable");
const MENTION: i64 = 1;
const REPLY: i64 = 2;
const POSTS: i64 = 4;
const APPROVAL: i64 = 8;
const DEVICE_TTL: i64 = 30 * 86_400;
const TICKET_TTL: i64 = 86_400;
const DELIVERY_TTL: i64 = 120;
// Separate lanes: high message traffic cannot occupy approval slots, and
// recently displayed click tickets cannot exhaust the live delivery queue.
const CHAT_PENDING: i64 = 64;
const APPROVAL_PENDING: i64 = 32;
const CHAT_TICKETS: i64 = 384;
const APPROVAL_TICKETS: i64 = 128;

fn fixed_hex<'a>(a: &'a V, k: &str, len: usize) -> Result<&'a str> {
    let s = a[k].as_str().ok_or(INVALID)?;
    if s.len() != len
        || !s
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(INVALID);
    }
    Ok(s)
}
fn bool_arg(a: &V, k: &str) -> Result<bool> {
    a[k].as_bool().ok_or(INVALID)
}
fn default_prefs(id: &str) -> i64 {
    MENTION | if id == OWNER { APPROVAL } else { 0 }
}
fn verify_subscription(s: &V) -> Result<&str> {
    crate::rooms::fields(s, &["endpoint", "p256dh", "auth", "expires"])?;
    let url = text(s, "endpoint", 1700)?;
    let tails = [
        ("https://web.push.apple.com/", false),
        ("https://fcm.googleapis.com/fcm/send/", true),
        ("https://fcm.googleapis.com/wp/", true),
        ("https://updates.push.services.mozilla.com/wpush/v2/", false),
    ];
    if !tails.iter().any(|(prefix, chrome)| {
        url.strip_prefix(prefix).is_some_and(|tail| {
            (16..=1500).contains(&tail.len())
                && tail.bytes().all(|b| {
                    b.is_ascii_alphanumeric()
                        || matches!(b, b'_' | b'-')
                        || *chrome && matches!(b, b':' | b'.')
                })
        })
    }) {
        return Err(INVALID);
    }
    let p = URL_SAFE_NO_PAD
        .decode(text(s, "p256dh", 90)?)
        .map_err(|_| INVALID)?;
    let k = URL_SAFE_NO_PAD
        .decode(text(s, "auth", 25)?)
        .map_err(|_| INVALID)?;
    if p.len() != 65 || p[0] != 4 || k.len() != 16 {
        return Err(INVALID);
    }
    Ok(url)
}

// Both delivery and click resolution re-evaluate all current permissions.
// A pending confirmation/key rotation/room closure can't reveal its former data.
const VALID:&str="
FROM push_jobs j JOIN push_devices d ON d.id=j.device AND d.revision=j.device_revision
JOIN membership h ON h.id=d.actor AND h.role IN ('owner','member') AND h.generation=j.actor_generation
JOIN identities i ON i.id=h.id AND i.disabled=0
LEFT JOIN push_preferences p ON p.actor=h.id
LEFT JOIN push_muted_tables mute ON mute.room_id=j.room_id AND mute.actor=h.id
LEFT JOIN invitations inv ON inv.id=j.invite_id AND inv.expires>?1 AND inv.credential_id IS NOT NULL
LEFT JOIN management_requests req ON req.id=j.management_id AND req.expires>?1
WHERE d.expires>?1 AND j.created>?1-86400
AND (j.categories & COALESCE(p.categories,CASE WHEN h.role='owner' THEN 9 ELSE 1 END))<>0
AND ((j.room_id IS NOT NULL AND mute.actor IS NULL
       AND EXISTS(SELECT 1 FROM room_access a WHERE a.room_id=j.room_id AND a.viewer=h.id AND j.seq>a.since_seq)
       AND EXISTS(SELECT 1 FROM messages m WHERE m.seq=j.seq AND m.room_id=j.room_id AND m.kind='text'))
     OR (h.role='owner' AND (inv.id IS NOT NULL OR req.id IS NOT NULL)))";

impl Call<'_> {
    // Browser requests echo a proof from the exact authenticated UI snapshot.
    // It cannot authenticate as the cookie or retrieve the internal session key.
    pub(super) fn push_session(&self, session: &str) -> String {
        sign(self.owner_hash, json!(["rclv.push.session.v1", session]))
    }
    // A pseudonymous local consent marker, not a credential or public profile field.
    pub(super) fn push_account(&self, actor: &str) -> String {
        sign(self.owner_hash, json!(["rclv.push.account.v1", actor]))
    }
    fn push_device_revision(&self, id: &str) -> Result<V> {
        Ok(self
            .db
            .query(
                "SELECT device_revision FROM push_preferences WHERE actor=?",
                json!([id]),
            )?
            .first()
            .map_or(json!(""), |r| r["device_revision"].clone()))
    }
    fn push_advance_device_revision(&self, id: &str) -> Result<()> {
        self.db.run("INSERT INTO push_preferences(actor,categories,revision,device_revision)
            VALUES(?,?,'',?) ON CONFLICT(actor) DO UPDATE SET device_revision=excluded.device_revision",
            json!([id,default_prefs(id),self.random]))
    }
    fn push_cipher(&self) -> Result<Aes256Gcm> {
        let mut mac = HmacSha256::new(self.owner_hash.as_bytes());
        mac.update(b"rondclave.human-web-push.subscription.v1");
        Aes256Gcm::new_from_slice(&mac.finalize()).map_err(|_| DB)
    }
    fn push_seal(&self, id: &str, s: &V) -> Result<String> {
        let digest = Sha256::digest(format!("rclv.push.nonce.v1:{}", self.random).as_bytes());
        let nonce = Nonce::from(<[u8; 12]>::try_from(&digest[..12]).map_err(|_| DB)?);
        let encrypted = self
            .push_cipher()?
            .encrypt(
                &nonce,
                Payload {
                    msg: s.to_string().as_bytes(),
                    aad: id.as_bytes(),
                },
            )
            .map_err(|_| DB)?;
        let mut envelope = nonce.to_vec();
        envelope.extend(encrypted);
        Ok(URL_SAFE_NO_PAD.encode(envelope))
    }
    fn push_unseal(&self, id: &str, s: &str) -> Result<V> {
        let raw = URL_SAFE_NO_PAD.decode(s).map_err(|_| DB)?;
        let nonce = Nonce::from(<[u8; 12]>::try_from(raw.get(..12).ok_or(DB)?).map_err(|_| DB)?);
        let text = self
            .push_cipher()?
            .decrypt(
                &nonce,
                Payload {
                    msg: raw.get(12..).ok_or(DB)?,
                    aad: id.as_bytes(),
                },
            )
            .map_err(|_| UNAVAILABLE)?;
        serde_json::from_slice(&text).map_err(|_| DB)
    }
    fn push_prefs_all(&self, id: &str) -> Result<(i64, V, V)> {
        let row = self.db.query(
            "SELECT categories,revision,device_revision FROM push_preferences WHERE actor=?",
            json!([id]),
        )?;
        Ok(row.first().map_or((default_prefs(id), V::Null, json!("")), |r| {
            (
                r["categories"].as_i64().unwrap_or(default_prefs(id)),
                r["revision"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .map_or(V::Null, |s| json!(s)),
                r["device_revision"].clone(),
            )
        }))
    }
    fn push_prefs(&self, id: &str) -> Result<(i64, V)> {
        let (prefs, revision, _) = self.push_prefs_all(id)?;
        Ok((prefs, revision))
    }
    fn push_config_view(&self, id: &str, device: Option<&str>) -> Result<V> {
        let (prefs, revision, device_revision) = self.push_prefs_all(id)?;
        let expires = if let Some(key) = device {
            self.db
                .query(
                    "SELECT expires FROM push_devices WHERE id=? AND actor=? AND expires>?",
                    json!([hash(key), id, self.now]),
                )?
                .first()
                .and_then(|v| v["expires"].as_i64())
        } else {
            None
        };
        Ok(
            json!({"available":self.db.push_available(),"device_active":expires.is_some(),"device_expires":expires,
            "revision":revision,"device_revision":device_revision,"mentions":prefs&MENTION!=0,"replies":prefs&REPLY!=0,"posts":prefs&POSTS!=0,
            "approvals":id==OWNER && prefs&APPROVAL!=0,"can_approve":id==OWNER}),
        )
    }
    pub(super) fn push_action(
        &self,
        id: &str,
        session: &str,
        op: &str,
        a: &V,
        cost: &mut i64,
    ) -> Result<V> {
        if self.db.inbox_host().is_none() {
            return Err(NOT_FOUND);
        }
        if a["viewer"]["push_session"] != self.push_session(session) {
            return Err(UNAUTH);
        }
        match op {
            "push_settings" => {
                crate::rooms::fields(a, &["viewer", "device"])?;
                self.push_config_view(
                    id,
                    a.get("device")
                        .map(|_| fixed_hex(a, "device", 32))
                        .transpose()?,
                )
            }
            "push_preferences" => {
                crate::rooms::fields(
                    a,
                    &[
                        "viewer",
                        "revision",
                        "mentions",
                        "replies",
                        "posts",
                        "approvals",
                    ],
                )?;
                let (current, rev) = self.push_prefs(id)?;
                if !a.as_object().is_some_and(|x| x.contains_key("revision"))
                    || a["revision"] != rev
                {
                    return Err(CONFLICT);
                }
                let (mention, replies, posts, approvals) = (
                    bool_arg(a, "mentions")?,
                    bool_arg(a, "replies")?,
                    bool_arg(a, "posts")?,
                    bool_arg(a, "approvals")?,
                );
                if approvals && id != OWNER {
                    return Err(FORBIDDEN);
                }
                let mask = (mention as i64) * MENTION
                    + (replies as i64) * REPLY
                    + (posts as i64) * POSTS
                    + (approvals as i64) * APPROVAL;
                if mask != current {
                    self.db.run("INSERT INTO push_preferences(actor,categories,revision) VALUES(?,?,?) ON CONFLICT(actor) DO UPDATE SET categories=excluded.categories,revision=excluded.revision",
                        json!([id,mask,self.random]))?;
                    // Invalidate a reserved ticket as well as queued jobs.
                    // Otherwise an off/on edit during encryption could revive
                    // a notification from the previous consent state.
                    self.db.run("DELETE FROM push_jobs WHERE device IN (SELECT id FROM push_devices WHERE actor=?)",json!([id]))?;
                    *cost += 3;
                }
                self.push_config_view(id, None)
            }
            "push_table" => {
                crate::rooms::fields(a, &["viewer", "room_id", "enabled", "expected_enabled"])?;
                let room = text(a, "room_id", 64)?;
                self.room_access(id, room, false)?;
                let was_enabled = self
                    .db
                    .query(
                        "SELECT 1 FROM push_muted_tables WHERE actor=? AND room_id=?",
                        json!([id, room]),
                    )?
                    .is_empty();
                if let Some(enabled) = a.get("enabled") {
                    if a["expected_enabled"] != was_enabled {
                        return Err(CONFLICT);
                    }
                    let enabled = enabled.as_bool().ok_or(INVALID)?;
                    if enabled {
                        self.db.run(
                            "DELETE FROM push_muted_tables WHERE actor=? AND room_id=?",
                            json!([id, room]),
                        )?;
                    } else {
                        self.db.run(
                            "INSERT OR IGNORE INTO push_muted_tables VALUES(?,?)",
                            json!([id, room]),
                        )?;
                        // If turned back on quickly, don't revive a pre-mute ticket.
                        self.db.run("DELETE FROM push_jobs WHERE room_id=? AND device IN (SELECT id FROM push_devices WHERE actor=?)",
                            json!([room,id]))?;
                    }
                    *cost += 2;
                }
                Ok(json!({"enabled":a.get("enabled").cloned().unwrap_or(json!(was_enabled))}))
            }
            "push_subscribe" => {
                crate::rooms::fields(
                    a,
                    &[
                        "viewer",
                        "device",
                        "device_revision",
                        "subscription",
                        "vapid_key",
                    ],
                )?;
                if !self.db.push_available() {
                    return Err(UNAVAILABLE);
                }
                if a["device_revision"] != self.push_device_revision(id)? {
                    return Err(CONFLICT);
                }
                let device = hash(fixed_hex(a, "device", 32)?);
                let s = &a["subscription"];
                let endpoint = hash(verify_subscription(s)?);
                let expires = self.now + DEVICE_TTL;
                let expires = if s["expires"].is_null() {
                    expires
                } else {
                    expires.min(number(&s["expires"])? / 1000)
                };
                if expires <= self.now {
                    return Err(INVALID);
                }
                let p = self.db.one(
                    "SELECT passkey_id FROM browser_sessions WHERE hash=? AND expires>?",
                    json!([session, self.now]),
                )?;
                self.db.run(
                    "DELETE FROM push_devices WHERE expires<=?",
                    json!([self.now]),
                )?;
                let prior = self.db.query(
                    "SELECT id,actor FROM push_devices WHERE endpoint_hash=? OR id=?",
                    json!([endpoint, device]),
                )?;
                if prior.iter().any(|r| r["id"] != device || r["actor"] != id) {
                    return Err(CONFLICT);
                }
                let count=self.db.one("SELECT COUNT(CASE WHEN actor=? AND id<>? THEN 1 END) AS mine,COUNT(CASE WHEN id<>? THEN 1 END) AS total FROM push_devices",json!([id,device,device]))?;
                if number(&count["mine"])? >= 5 || number(&count["total"])? >= 128 {
                    return Err(Fault("RATE_LIMITED", "Too many devices"));
                }
                self.db
                    .run("DELETE FROM push_jobs WHERE device=?", json!([device]))?;
                self.db.run("INSERT INTO push_devices(id,actor,passkey_id,last_session,endpoint_hash,sealed,revision,expires) VALUES(?,?,?,?,?,?,?,?)
                    ON CONFLICT(id) DO UPDATE SET passkey_id=excluded.passkey_id,last_session=excluded.last_session,
                     endpoint_hash=excluded.endpoint_hash,sealed=excluded.sealed,revision=excluded.revision,expires=excluded.expires",
                    json!([device,id,p["passkey_id"],session,endpoint,self.push_seal(&device,s)?,self.random,expires]))?;
                self.push_advance_device_revision(id)?;
                *cost += 5;
                Ok(json!({"ok":true,"expires":expires}))
            }
            "push_disconnect" => {
                crate::rooms::fields(a, &["viewer", "device"])?;
                let device = hash(fixed_hex(a, "device", 32)?);
                self.db.run(
                    "DELETE FROM push_devices WHERE actor=? AND (id=? OR last_session=?)",
                    json!([id, device, session]),
                )?;
                self.push_advance_device_revision(id)?;
                *cost += 3;
                Ok(json!({"ok":true}))
            }
            "push_open" => {
                crate::rooms::fields(a, &["viewer", "ticket"])?;
                let ticket = fixed_hex(a, "ticket", 64)?;
                let q = format!(
                    "SELECT j.room_id,j.seq {VALID} AND j.ticket=?2 AND h.id=?3 AND j.attempted=1"
                );
                let j = self.db.one(&q, json!([self.now, ticket, id]))?;
                if j["room_id"].is_string() {
                    Ok(json!({"page":"table","room_id":j["room_id"],"seq":j["seq"]}))
                } else {
                    Ok(json!({"page":"notices"}))
                }
            }
            _ => Err(NOT_FOUND),
        }
    }

    pub(crate) fn push_retire_table(&self, room: &str) -> Result<i64> {
        let jobs = self.db.query(
            "DELETE FROM push_jobs WHERE room_id=? RETURNING 1",
            json!([room]),
        )?;
        Ok(jobs.len() as i64)
    }

    pub(crate) fn push_revoke_other_sessions(&self, actor: &str, keep: &str) -> Result<()> {
        if self.db.inbox_host().is_none() {
            return Ok(());
        }
        self.db.run(
            "DELETE FROM push_devices WHERE actor=? AND last_session<>?",
            json!([actor, keep]),
        )
    }

    pub(crate) fn push_revoke_session(&self, key: &str) -> Result<()> {
        if self.db.inbox_host().is_none() {
            return Ok(());
        }
        self.db.run(
            "DELETE FROM push_devices WHERE last_session=?",
            json!([key]),
        )
    }

    pub(crate) fn push_revoke_cookie_slot(&self, cookie_key: &str) -> Result<()> {
        if self.db.inbox_host().is_none() {
            return Ok(());
        }
        self.db.run(
            "DELETE FROM push_devices WHERE last_session=?1 OR last_session IN
            (SELECT session_key FROM browser_stream_keys WHERE cookie_key=?1)",
            json!([cookie_key]),
        )
    }

    pub(crate) fn push_sign_out(&self, id: &str, session: &str, a: &V) -> Result<()> {
        if self.db.inbox_host().is_none() {
            return Ok(());
        }
        let device = fixed_hex(a, "push_device", 32).ok().map(hash);
        self.db.run(
            "DELETE FROM push_devices WHERE actor=? AND (last_session=? OR id=?)",
            json!([id, session, device]),
        )
    }

    pub(crate) fn push_rekey(&self, old: &str, new: &str) -> Result<()> {
        if self.db.inbox_host().is_none() {
            return Ok(());
        }
        self.db.run(
            "UPDATE push_devices SET last_session=? WHERE last_session=?",
            json!([new, old]),
        )
    }

    pub(crate) fn push_extend_session(&self, session: &str) -> Result<()> {
        if self.db.inbox_host().is_none() {
            return Ok(());
        }
        self.db.run(
            "UPDATE push_devices SET expires=MAX(expires,?1) WHERE last_session=?2 AND expires>?3",
            json!([self.now + DEVICE_TTL, session, self.now]),
        )
    }

    pub(crate) fn push_message(&self, msg: &V, cost: &mut i64) -> Result<()> {
        if !self.db.push_available() || msg["kind"] != "text" {
            return Ok(());
        }
        let has_mentions = i64::from(msg["mentions"].as_array().is_some_and(|m| !m.is_empty()));
        let rows=self.db.query(
            "SELECT id,revision,generation,reasons FROM (
              SELECT d.id,d.revision,h.generation,
                COALESCE(cfg.categories,CASE WHEN h.role='owner' THEN 9 ELSE 1 END) AS cats,
                (CASE WHEN ?3=1 AND EXISTS(SELECT 1 FROM json_each(f.mentions_json) WHERE value=h.id) THEN 1 ELSE 0 END
                | CASE WHEN p.author_id=h.id AND p.seq>a.since_seq AND p.kind='text' THEN 2 ELSE 0 END
                | CASE WHEN sender.role IN ('owner','member') THEN 4 ELSE 0 END) AS reasons
               FROM messages m JOIN membership sender ON sender.id=m.author_id
               JOIN room_access a ON a.room_id=m.room_id AND a.since_seq<m.seq AND a.viewer<>m.author_id
               JOIN membership h ON h.id=a.viewer AND h.role IN ('owner','member')
               JOIN push_devices d ON d.actor=h.id AND d.expires>?2
               LEFT JOIN push_preferences cfg ON cfg.actor=h.id
               LEFT JOIN push_muted_tables mute ON mute.actor=h.id AND mute.room_id=a.room_id
               LEFT JOIN message_features f ON f.seq=m.seq
               LEFT JOIN messages p ON p.seq=m.reply_to AND p.room_id=m.room_id
               WHERE m.seq=?1 AND mute.actor IS NULL
             ) WHERE (reasons & cats)<>0
             ORDER BY id LIMIT 64",json!([msg["seq"],self.now,has_mentions]))?;
        self.push_jobs(
            &rows,
            msg["room_id"].clone(),
            msg["seq"].clone(),
            V::Null,
            V::Null,
            cost,
        )
    }

    pub(crate) fn push_approval(&self, id: &V, invite: bool, cost: &mut i64) -> Result<()> {
        if !self.db.push_available() {
            return Ok(());
        }
        let rows = self.db.query(
            "SELECT d.id,d.revision,h.generation,8 AS reasons
            FROM push_devices d JOIN membership h ON h.id=d.actor AND h.role='owner'
            LEFT JOIN push_preferences p ON p.actor=d.actor
            WHERE d.expires>? AND (COALESCE(p.categories,9)&8)<>0",
            json!([self.now]),
        )?;
        let keys = if invite {
            (id.clone(), V::Null)
        } else {
            (V::Null, id.clone())
        };
        self.push_jobs(&rows, V::Null, V::Null, keys.0, keys.1, cost)
    }

    fn push_jobs(&self, rows: &[V], room: V, seq: V, inv: V, req: V, cost: &mut i64) -> Result<()> {
        if rows.is_empty() {
            return Ok(());
        }
        self.db.run(
            "DELETE FROM push_jobs WHERE attempted=1 AND created<=?",
            json!([self.now - TICKET_TTL]),
        )?;
        self.db.run(
            "DELETE FROM push_jobs WHERE attempted=0 AND created<=?",
            json!([self.now - DELIVERY_TTL.min(TICKET_TTL)]),
        )?;
        let approval = room.is_null();
        let max = if approval {
            APPROVAL_PENDING
        } else {
            CHAT_PENDING
        };
        let n = number(
            &self.db.one(
                "SELECT COUNT(*) AS n FROM push_jobs
            WHERE attempted=0 AND (room_id IS NULL)=?",
                json!([approval as i64]),
            )?["n"],
        )?;
        for r in rows.iter().take((max - n).max(0) as usize) {
            let ticket = sign(
                self.owner_hash,
                json!([
                    "rclv.web-push.ticket.v1",
                    r["id"],
                    r["revision"],
                    room,
                    seq,
                    inv,
                    req
                ]),
            );
            let added=self.db.query("INSERT OR IGNORE INTO push_jobs
                (ticket,device,device_revision,actor_generation,room_id,seq,categories,invite_id,management_id,created)
                VALUES(?,?,?,?,?,?,?,?,?,?) RETURNING 1",
                json!([ticket,r["id"],r["revision"],r["generation"],room,seq,r["reasons"],inv,req,self.now]))?;
            *cost += 2 * added.len() as i64;
        }
        Ok(())
    }

    /// Trusted Hub alarm/fixture entry point; never a public API action.
    pub fn push_dispatch(&self, op: &str, a: &V) -> Result<Reply> {
        if !self.db.push_available() {
            return Ok(Reply::ok(V::Null));
        }
        if op == "push_guard" {
            let ticket = fixed_hex(a, "ticket", 64)?;
            let q = format!("SELECT 1 {VALID} AND j.ticket=?2 AND j.attempted=1 AND j.created>?3");
            return Ok(Reply::ok(json!(!self
                .db
                .query(&q, json!([self.now, ticket, self.now - DELIVERY_TTL]))?
                .is_empty())));
        }
        if op == "push_gone" {
            let id = fixed_hex(a, "device", 64)?;
            let rev = fixed_hex(a, "revision", 64)?;
            self.db.run(
                "DELETE FROM push_devices WHERE id=? AND revision=?",
                json!([id, rev]),
            )?;
            return Ok(Reply::ok(V::Null));
        }
        let q=format!("SELECT j.ticket,j.room_id,j.created,d.id,d.revision,d.sealed,MAX(j.created,d.last_attempt+15) AS due
             {VALID} AND j.attempted=0 AND j.created>?2 AND MAX(j.created,d.last_attempt+15)<j.created+120
             ORDER BY due,j.room_id IS NOT NULL,j.created,j.ticket LIMIT 1");
        let Some(row) = self
            .db
            .query(&q, json!([self.now, self.now - DELIVERY_TTL]))?
            .into_iter()
            .next()
        else {
            return Ok(Reply::ok(V::Null));
        };
        let due = number(&row["due"])?;
        if op == "push_schedule" {
            return Ok(Reply::ok(json!(due * 1000)));
        }
        if op != "push_take" {
            return Err(NOT_FOUND);
        }
        if due > self.now {
            return Ok(Reply::ok(V::Null));
        }
        let approval = row["room_id"].is_null();
        let reserve = if approval {
            APPROVAL_TICKETS
        } else {
            CHAT_TICKETS
        };
        self.db.run("DELETE FROM push_jobs WHERE ticket IN (SELECT ticket FROM push_jobs
            WHERE attempted=1 AND (room_id IS NULL)=? ORDER BY created DESC,ticket DESC LIMIT -1 OFFSET ?)",
            json!([approval as i64, reserve - 1]))?;
        self.db.run(
            "UPDATE push_jobs SET attempted=1 WHERE ticket=?",
            json!([row["ticket"]]),
        )?;
        self.db.run(
            "UPDATE push_devices SET last_attempt=? WHERE id=?",
            json!([self.now, row["id"]]),
        )?;
        let subscription =
            match self.push_unseal(text(&row, "id", 64)?, text(&row, "sealed", 3000)?) {
                Ok(v) => v,
                Err(Fault("UNAVAILABLE", _)) => return Ok(Reply::ok(json!({"skip":true}))),
                Err(e) => return Err(e),
            };
        Ok(Reply::ok(
            json!({"ticket":row["ticket"],"device":row["id"],"revision":row["revision"],"subscription":subscription,"dispatch_expires":number(&row["created"])?+DELIVERY_TTL}),
        ))
    }
}
