//! First-party Web connector adaptation. No provider callback, timer or send API.
//! All operations run in the Hub transaction, with its existing authorization,
//! pause, Inbox cursor and idempotent completion rules.
use super::*;

mod service;
#[cfg(any(test, target_arch = "wasm32"))]
mod wake_invitation;
#[cfg(any(test, target_arch = "wasm32"))]
mod wake_provision;
#[cfg(target_arch = "wasm32")]
pub(super) use wake_invitation::InstallScope;
#[cfg(target_arch = "wasm32")]
mod wake;
#[cfg(target_arch = "wasm32")]
pub(super) use wake::WakeScope;

#[derive(Clone, Copy)]
pub(super) struct Target<'a> {
    pub agent: &'a str,
    pub room: Option<&'a str>,
}

const PREFIX: &str = "rm1_";
pub(super) const NO_EXPIRY: i64 = 253_402_300_799; // 9999-12-31T23:59:59Z
const TTL_MAX: i64 = 365 * 86_400;
const TTL_DEFAULT: i64 = 7 * 86_400;
const TTL_MIN: i64 = 300;

pub(super) fn expiry_json(expires: &V) -> V {
    if expires.as_i64() == Some(NO_EXPIRY) {
        V::Null
    } else {
        expires.clone()
    }
}

fn parse_expiry(now: i64, a: &V) -> Result<i64> {
    match a.get("ttl_s") {
        None => Ok(now + TTL_DEFAULT),
        Some(V::Null) => Ok(NO_EXPIRY),
        Some(v) => {
            let ttl = number(v)?;
            if !(TTL_MIN..=TTL_MAX).contains(&ttl) {
                return Err(INVALID);
            }
            Ok(now + ttl)
        }
    }
}
const SCREEN_LOCKED: Fault = Fault("SCREEN_LOCKED", "Verify with the owner passkey");
const ROLLOUT: Fault = Fault(
    "MUSE_ROLLOUT_PENDING",
    "Muse setup is not yet available on this deployment",
);
#[cfg(target_arch = "wasm32")]
pub(super) const UNAVAILABLE: Fault = Fault("UNAVAILABLE", "Service temporarily unavailable");

fn strict(a: &V, keys: &[&str]) -> Result<()> {
    if a.as_object()
        .ok_or(INVALID)?
        .keys()
        .any(|key| !keys.contains(&key.as_str()))
    {
        return Err(INVALID);
    }
    Ok(())
}

fn lower_hex(c: u8) -> bool {
    c.is_ascii_digit() || (b'a'..=b'f').contains(&c)
}

fn valid_chat(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 36
        && matches!(b[14], b'1'..=b'8')
        && matches!(b[19], b'8' | b'9' | b'a' | b'b')
        && b.iter().enumerate().all(|(i, &c)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                c == b'-'
            } else {
                lower_hex(c)
            }
        })
}

// Keep external credentials independent of another client's MCP verifier.
// Unlike the remote credential, this digest is never an auth input.
const SCOPE: &str = "
SELECT c.channel_id,c.agent_id,c.room_id,a.permission,i.token_hash,i.display_name AS agent_name,subject.name AS room_name
FROM inbox_channels c JOIN inbox_agents g ON g.agent_id=c.agent_id AND g.mode='poll'
JOIN room_access a ON a.viewer=c.agent_id AND a.room_id=c.room_id
JOIN identities i ON i.id=c.agent_id
JOIN rooms subject ON subject.id=c.room_id
JOIN room_grants r ON r.room_id=c.room_id AND r.id=c.agent_id AND r.permission IN ('read','write')
WHERE a.role='agent' AND i.token_hash IS NOT NULL AND c.agent_id=?1
  AND (?2 IS NULL OR (c.room_id=?2 AND a.visibility='private'))";

impl Call<'_> {
    // Only the active owner can see why their configured target has no rooms.
    fn muse_readiness(&self, target: Target<'_>) -> Result<&'static str> {
        let flags = self.db.one(
            "SELECT EXISTS(
                SELECT 1 FROM identities i JOIN membership h ON i.id=h.id
                WHERE i.id=?1 AND h.role='agent' AND i.disabled=0 AND i.token_hash IS NOT NULL
             ) AS agent_ok, (?2 IS NULL OR EXISTS(
                SELECT 1 FROM room_access WHERE viewer=?3 AND room_id=?2 AND visibility='private'
             )) AS room_ok, EXISTS(
                SELECT 1 FROM room_access a JOIN room_grants g ON g.room_id=a.room_id AND g.id=a.viewer
                WHERE a.viewer=?1 AND (?2 IS NULL OR (a.room_id=?2 AND a.visibility='private'))
                  AND g.permission IN ('read','write')
             ) AS grant_ok",
            json!([target.agent, target.room, OWNER]),
        )?;
        Ok(if flags["agent_ok"] != 1 {
            "agent_unavailable"
        } else if flags["room_ok"] != 1 {
            "room_unavailable"
        } else if flags["grant_ok"] != 1 {
            "grant_missing"
        } else {
            "poll_missing"
        })
    }

    fn muse_owner_session(&self, token: &str, recent: bool) -> Result<()> {
        let session = self.session(token, recent, None);
        if matches!(&session, Err(Fault("UNAUTHORIZED", _)))
            && token.len() == 64
            && self.hint_session(token).is_ok_and(|(id, _)| id == OWNER)
        {
            return Err(SCREEN_LOCKED);
        }
        if session?.0 != OWNER {
            return Err(FORBIDDEN);
        }
        Ok(())
    }

    /// Trusted host ABI. Cookie and Origin are validated by the Worker before
    /// entry. A valid owner passkey session is required; only a recent session
    /// can issue a fresh secret. This function is not a chat or MCP operation.
    pub(super) fn muse_admin(
        &self,
        target: Option<Target<'_>>,
        origin: &str,
        token: &str,
        op: &str,
        a: &V,
    ) -> Result<Reply> {
        self.validate_input(a)?;
        self.db.inbox_host().ok_or(NOT_FOUND)?;
        // A locked cookie may load the empty owner shell. All data routes
        // below need the active screen key just like the rest of the Hub.
        if op == "shell" {
            strict(a, &[])?;
            return if self.hint_session(token)?.0 == OWNER {
                Ok(Reply::ok(V::Null))
            } else {
                Err(FORBIDDEN)
            };
        }
        self.muse_owner_session(token, op == "issue")?;
        let target = target.ok_or(ROLLOUT)?;
        strict(
            a,
            match op {
                "issue" => &[
                    "agent_id",
                    "room_id",
                    "chat_id",
                    "ttl_s",
                    "allow_reply",
                    "expected_version",
                ],
                "status" => &["agent_id", "room_id"],
                "revoke" => &["agent_id", "room_id", "expected_version"],
                "list" => &[],
                _ => return Err(NOT_FOUND),
            },
        )?;
        if op == "list" {
            let rows = self.db.query(
                &format!(
                    "SELECT agent_id,room_id,agent_name,room_name,permission
                          FROM ({SCOPE}) ORDER BY agent_name,room_name,agent_id,room_id LIMIT 129"
                ),
                json!([target.agent, target.room]),
            )?;
            return Ok(Reply::ok(json!({
                "rows":rows.iter().take(128).collect::<Vec<_>>(),
                "has_more":rows.len()>128,
                "readiness":if rows.is_empty() { self.muse_readiness(target)? } else { "ready" },
            })));
        }
        let id = text(a, "agent_id", 48)?;
        let room = text(a, "room_id", 64)?;
        if id != target.agent || target.room.is_some_and(|r| r != room) {
            return Err(NOT_FOUND);
        }
        let scope = self.db.one(
            &format!("{SCOPE} AND c.room_id=?3"),
            json!([target.agent, target.room, room]),
        )?;
        let channel = &scope["channel_id"];
        let known = self.db.query(
            "SELECT chat_hash, key_hash, key_hash IS NOT NULL AS issued, permission, expires, origin, identity_key, generation
             FROM muse_web_bindings WHERE channel_id=?",
            json!([channel]),
        )?;
        let previous = known.first();
        let active = previous.is_some_and(|key| {
            key["issued"] == 1
                && key["expires"].as_i64().unwrap_or(0) > self.now
                && key["origin"] == origin
                && key["identity_key"] == scope["token_hash"]
        });
        // Fence *first* issue as well as rotation. A stale setup tab must
        // not grant access to a re-invited room or another control epoch.
        let state = self.state()?;
        let revision = sign(
            self.owner_hash,
            json!([
                "muse-web-version",
                origin,
                channel,
                state["epoch"],
                scope["permission"],
                previous
            ]),
        );
        if op == "status" {
            return Ok(Reply::ok(match previous {
                Some(key) => json!({
                    "bound":true,
                    "active":active, "version":revision,
                    "allow_reply":key["permission"]=="write" && scope["permission"]=="write",
                    "expires":expiry_json(&key["expires"]),
                }),
                None => json!({"active":false,"bound":false,"version":revision}),
            }));
        }
        if a["expected_version"] != revision {
            return Err(CONFLICT);
        }
        if op == "revoke" {
            self.db.run(
                "UPDATE muse_web_bindings SET key_hash=NULL, expires=0 WHERE channel_id=?",
                json!([channel]),
            )?;
            return Ok(Reply::ok(json!({"active":false})));
        }
        // Never hand the same dedicated agent to both external credential
        // modes at once. Key revocation remains available in either mode.
        if !self
            .db
            .query(
                "SELECT 1 FROM muse_services WHERE agent_id=? AND expires>?",
                json!([id, self.now]),
            )?
            .is_empty()
        {
            return Err(CONFLICT);
        }
        self.check_write(id, &json!({"epoch":state["epoch"]}), &state)?;
        let cid = text(a, "chat_id", 36)?;
        if !valid_chat(cid) {
            return Err(INVALID);
        }
        let expires = parse_expiry(self.now, a)?;
        let write = a
            .get("allow_reply")
            .map_or(Ok(false), |v| v.as_bool().ok_or(INVALID))?;
        if write && scope["permission"] != "write" {
            return Err(FORBIDDEN);
        }
        let chat_hash = hash(cid);
        if previous.is_some_and(|p| p["chat_hash"] != chat_hash) {
            return Err(CONFLICT);
        }
        // An uninterrupted subscription may rotate its key with the same
        // chat. Never rebind a private thread to a new room or a later grant.
        let seen = self.db.query(
            "SELECT channel_id FROM muse_web_used_chats WHERE chat_hash=?",
            json!([chat_hash]),
        )?;
        if seen.first().is_some_and(|p| p["channel_id"] != *channel) {
            return Err(CONFLICT);
        }
        self.db.run(
            "INSERT OR IGNORE INTO muse_web_used_chats(chat_hash,channel_id) VALUES(?,?)",
            json!([chat_hash, channel]),
        )?;
        let key = format!("{PREFIX}{}", self.random);
        self.db.run(
            "INSERT INTO muse_web_bindings(channel_id,chat_hash,key_hash,identity_key,origin,permission,expires)
             VALUES(?,?,?,?,?,?,?)
             ON CONFLICT(channel_id) DO UPDATE SET key_hash=excluded.key_hash,identity_key=excluded.identity_key,
               origin=excluded.origin,permission=excluded.permission,expires=excluded.expires,
               generation=muse_web_bindings.generation+1",
            json!([channel,chat_hash,hash(&key),scope["token_hash"],origin,if write {"write"} else {"read"},expires]),
        )?;
        let mut reply = Reply::ok(json!({"key":key,"expires":expiry_json(&json!(expires)),"allow_reply":write}));
        if self.guard > 0 && self.meter(6)? {
            reply.change = Some(live::Change::Control);
            reply.wake = true;
        }
        Ok(reply)
    }

    fn muse_scope(
        &self,
        target: Target<'_>,
        origin: &str,
        token: &str,
        chat: Option<&str>,
    ) -> Result<V> {
        if chat.is_some_and(|value| !valid_chat(value))
            || !token
                .strip_prefix(PREFIX)
                .is_some_and(|suffix| suffix.len() == 64 && suffix.bytes().all(lower_hex))
        {
            return Err(UNAUTH);
        }
        let q = format!(
            "{SCOPE} AND EXISTS (
             SELECT 1 FROM muse_web_bindings k WHERE k.channel_id=c.channel_id AND k.key_hash=?3
               AND (?4 IS NULL OR k.chat_hash=?4) AND k.origin=?5 AND k.expires>?6
               AND k.identity_key=i.token_hash)"
        );
        let scope = self
            .db
            .query(
                &q,
                json!([
                    target.agent,
                    target.room,
                    hash(token),
                    chat.map(hash),
                    origin,
                    self.now
                ]),
            )?
            .into_iter()
            .next()
            .ok_or(UNAUTH)?;
        let key = self.db.one(
            "SELECT permission,expires FROM muse_web_bindings WHERE channel_id=?",
            json!([scope["channel_id"]]),
        )?;
        Ok(json!({
            "id":scope["agent_id"], "room_id":scope["room_id"],
            "channel_id":scope["channel_id"],"expires":expiry_json(&key["expires"]),
            "allow_reply":key["permission"]=="write" && scope["permission"]=="write",
        }))
    }

    /// Verify that the connector sent a live credential. This ABI cannot
    /// disclose its room, claim work, record a read, or submit an action.
    pub(super) fn muse_probe(
        &self,
        target: Target<'_>,
        origin: &str,
        token: &str,
        a: &V,
    ) -> Result<Reply> {
        self.validate_input(a)?;
        self.db.inbox_host().ok_or(NOT_FOUND)?;
        strict(a, &[])?;
        self.muse_scope(target, origin, token, None)?;
        Ok(Reply::ok(json!({"authenticated":true})))
    }

    /// Narrow, grant-bound ABI for one existing side chat. Its UUID is an
    /// operator-supplied routing check, not an attestation from the provider.
    /// The credential, not the caller-provided chat ID, is the boundary.
    pub(super) fn muse_inbox(
        &self,
        target: Target<'_>,
        origin: &str,
        token: &str,
        chat: &str,
        op: &str,
        a: &V,
    ) -> Result<Reply> {
        self.validate_input(a)?;
        self.db.inbox_host().ok_or(NOT_FOUND)?;
        let scope = self.muse_scope(target, origin, token, Some(chat))?;
        self.muse_work(scope, token, op, a, None)
    }

    fn muse_work(
        &self,
        mut scope: V,
        token: &str,
        op: &str,
        a: &V,
        after: Option<i64>,
    ) -> Result<Reply> {
        strict(
            a,
            match op {
                "me" => &[],
                "pull" => &["run_id"],
                "page" => &["run_id", "batch_id", "claim_id", "receipt"],
                "finish" => &["run_id", "batch_id", "claim_id", "receipt", "reply"],
                _ => return Err(NOT_FOUND),
            },
        )?;
        if op == "me" {
            scope.as_object_mut().ok_or(DB)?.remove("channel_id");
            scope["paused"] = self.state()?["paused"].clone();
            return Ok(Reply::ok(scope));
        }
        let id = text(&scope, "id", 48)?;
        let channel = &scope["channel_id"];
        // Claim identifiers never migrate between connector keys or instances.
        // Distinct runs in the same side chat still serialize through Inbox.
        let run = sign(
            self.owner_hash,
            json!([
                "muse-web-run/v1",
                channel,
                hash(token),
                text(a, "run_id", 128)?
            ]),
        );
        let actor = || Actor {
            id: id.into(),
            session: None,
            agent: true,
            management_allowed: false,
            send_floor: 0,
            presence_due: false,
        };
        if op == "pull" {
            let mut claim = if let Some(floor) = after {
                self.claim_bound(id, &run, &scope["room_id"], floor)?
            } else {
                self.execute_as(
                    actor(),
                    "inbox_claim",
                    &json!({
                        "run_id":run,
                        "room_id":scope["room_id"],
                    }),
                )?
            };
            if claim.data["status"] == "claimed" {
                let page = self.execute_as(
                    actor(),
                    "inbox_page",
                    &json!({
                        "batch_id":claim.data["batch_id"],
                        "claim_id":claim.data["claim_id"],
                    }),
                )?;
                claim.wake |= page.wake;
                if page.change.is_some() {
                    claim.change = page.change;
                }
                claim.data = json!({
                    "status":"claimed","batch_id":claim.data["batch_id"],
                    "claim_id":claim.data["claim_id"],"page":page.data
                });
            }
            return Ok(claim);
        }
        let batch = text(a, "batch_id", 64)?;
        let fence = text(a, "claim_id", 64)?;
        if self.db.query(
            "SELECT batch_id FROM inbox_batches WHERE channel_id=? AND batch_id=? AND claim_id=? AND run_id=?",
            json!([channel,batch,fence,run]),
        )?.is_empty() {
            return Err(CONFLICT);
        }
        if op == "finish" {
            if let Some(reply) = a.get("reply") {
                if scope["allow_reply"] != true {
                    return Err(FORBIDDEN);
                }
                strict(reply, &["body", "reply_to", "quote_of", "mentions"])?;
                text(reply, "body", 8000)?;
                if let Some(floor) = after {
                    for field in ["quote_of", "reply_to"] {
                        if !reply[field].is_null() && number(&reply[field])? <= floor {
                            return Err(CONFLICT);
                        }
                    }
                }
            }
            return self.execute_as(actor(), "inbox_finish", a);
        }
        self.execute_as(actor(), "inbox_page", a)
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use rusqlite::Connection;
    use std::{cell::Cell, path::Path};

    struct Fixture(Connection, Cell<i64>);
    impl Store for Fixture {
        fn inbox_host(&self) -> Option<InboxHost> {
            Some(InboxHost {
                now_ms: self.1.get(),
                dispatch_available: true,
                webhook_available: false,
                wait_deadline_ms: None,
            })
        }
        fn query(&self, sql: &str, args: V) -> Result<Vec<V>> {
            self.0.query(sql, args)
        }
    }

    #[test]
    fn one_registration_does_not_move_the_owner_reauth_or_room_history_boundary() {
        let db = Fixture(native::open(Path::new(":memory:")).unwrap(), Cell::new(0));
        db.0.execute_batch(INBOX_SCHEMA).unwrap();
        let owner_hash = hash("synthetic owner signing key");
        let browser = hash("synthetic passkey browser session");
        let session = sign(&owner_hash, json!(["browser-session", browser]));
        db.0.execute_batch(
            "INSERT INTO passkeys(id,identity_id,user_id,credential,stamp,created_at) VALUES('p','boss','u','fixture','fixture',0);
             INSERT INTO identities(id,display_name,role,kind,token_hash,created_at) VALUES('muse','Muse','agent','muse','fixture',0);
             INSERT INTO membership(id,role,permission,since_seq) VALUES('muse','agent','write',0);
             INSERT INTO rooms(id,name,topic,created_by,created_at,client_room_id) VALUES('r','Synthetic','','boss',0,'fixture');
             INSERT INTO room_policy VALUES('r','open');"
        ).unwrap();
        db.run(
            "INSERT INTO browser_sessions VALUES(?,'p',100,2000)",
            json!([session]),
        )
        .unwrap();
        let chat = "00000000-0000-4000-8000-000000000001";
        let target = Target {
            agent: "muse",
            room: None,
        };
        let origin = "https://fixture.invalid";
        let entropy: Vec<_> = (0..750).map(|n| hash(&n.to_string())).collect();
        let at = |now| {
            db.1.set(now * 1000);
            Call {
                db: &db,
                now,
                random: &entropy[now as usize],
                owner_hash: &owner_hash,
                guard: 0,
            }
        };
        let status = |now| {
            at(now)
                .muse_service_admin(Some(target), origin, &browser, "status", &json!({}))
                .unwrap()
                .data
        };
        let blank = status(100);
        assert_eq!(blank["rows"], json!([]));
        let issued = at(100)
            .muse_service_admin(
                Some(target),
                origin,
                &browser,
                "issue",
                &json!({"expected_version":blank["version"],"ttl_s":600}),
            )
            .unwrap()
            .data;
        let key = issued["key"].as_str().unwrap();
        let client = |now, op: &str, args: &V| {
            at(now).muse_service_client(target, origin, key, Some(chat), op, args)
        };
        assert_eq!(issued["version"], status(101)["version"]);
        assert_eq!(
            at(101)
                .muse_service_client(target, origin, key, None, "me", &json!({}))
                .unwrap()
                .data,
            json!({"authenticated":true})
        );
        assert!(client(101, "me", &json!({})).is_err());
        db.run(
            "INSERT INTO room_grants VALUES('r','muse','write',0)",
            json!([]),
        )
        .unwrap();
        at(102)
            .execute(
                Auth::LocalAdmin,
                "admin_inbox",
                &json!({"id":"muse","enabled":true,"mode":"poll","rooms":["r"]}),
            )
            .unwrap();
        let prior = at(103)
            .execute(
                Auth::LocalAdmin,
                "chat_send",
                &json!({"room_id":"r","body":"pre-consent","client_msg_id":"previous"}),
            )
            .unwrap()
            .data;
        let snapshot = status(400);
        // Reissuing a bearer requires a fresh passkey. A room already
        // granted to the agent only needs an explicit owner decision.
        assert_eq!(
            at(400)
                .muse_service_admin(
                    Some(target),
                    origin,
                    &browser,
                    "issue",
                    &json!({"expected_version":snapshot["version"]})
                )
                .err()
                .unwrap()
                .0,
            "REAUTH_REQUIRED"
        );
        let binding = json!({"room_id":"r","expected_version":snapshot["version"],"chat_id":chat,"subscribe":true});
        at(401)
            .muse_service_admin(Some(target), origin, &browser, "bind", &binding)
            .unwrap();
        assert_eq!(
            at(402)
                .muse_service_admin(Some(target), origin, &browser, "bind", &binding)
                .err()
                .unwrap()
                .0,
            "CONFLICT"
        );
        let info = client(403, "me", &json!({})).unwrap().data;
        assert_eq!(info["allow_reply"], false);
        let pull = json!({"route_id":info["route_id"],"run_id":"one"});
        assert_eq!(client(403, "pull", &pull).unwrap().data["status"], "empty");
        at(404)
            .execute(
                Auth::LocalAdmin,
                "chat_send",
                &json!({"room_id":"r",
            "body":"post-consent","client_msg_id":"current","reply_to":prior["seq"]}),
            )
            .unwrap();
        let batch = client(405, "pull", &pull).unwrap().data;
        let messages = batch["page"]["messages"].as_array().unwrap();
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0]["body"], "post-consent");
        assert!(messages[0]["reference"].is_null() && messages[0]["reply_to"].is_null());
        assert_eq!(
            db.query(
                "SELECT seq FROM message_reads WHERE viewer='muse'",
                json!([])
            )
            .unwrap(),
            vec![json!({"seq":messages[0]["seq"]})]
        );
        let finish = json!({"route_id":info["route_id"],"run_id":"one","batch_id":batch["batch_id"],
             "claim_id":batch["claim_id"],"receipt":batch["page"]["receipt"]});
        assert_eq!(client(525, "finish", &finish).err().unwrap().0, "CONFLICT");
        // An older Hub cannot check for a v2 credential while issuing v1.
        // On upgrade the effective mode must match the owner status.
        db.run(
            "INSERT INTO muse_web_bindings(channel_id,chat_hash,key_hash,identity_key,origin,permission,expires)
             SELECT channel_id,'legacy-chat','legacy-key','fixture',?,'read',699
             FROM inbox_channels WHERE agent_id='muse' AND room_id='r'",
            json!([origin]),
        ).unwrap();
        assert_eq!(status(698)["readiness"], "legacy_active");
        assert_eq!(
            client(698, "me", &json!({})).err().unwrap().0,
            "UNAUTHORIZED"
        );
        assert_eq!(
            at(698)
                .muse_service_client(target, origin, key, None, "me", &json!({}))
                .err()
                .unwrap()
                .0,
            "UNAUTHORIZED"
        );
        assert!(client(699, "me", &json!({})).is_ok());
        assert_eq!(
            client(700, "me", &json!({})).err().unwrap().0,
            "UNAUTHORIZED"
        );
        assert_eq!(status(700)["active"], false);
    }

    #[test]
    fn an_invited_user_cannot_view_or_configure_a_connector() {
        let db = Fixture(
            native::open(Path::new(":memory:")).unwrap(),
            Cell::new(100_000),
        );
        db.0.execute_batch(INBOX_SCHEMA).unwrap();
        db.0.execute_batch(
            "INSERT INTO identities(id,display_name,role,kind,created_at) VALUES('member','Member','agent','human',0);
             INSERT INTO membership(id,role,permission,since_seq) VALUES('member','member','write',0);
             INSERT INTO passkeys(id,identity_id,user_id,credential,stamp,created_at) VALUES('p','member','u','fixture','fixture',0);"
        ).unwrap();
        let owner_hash = hash("synthetic owner signing key");
        let member = hash("synthetic member session");
        let session = sign(&owner_hash, json!(["browser-session", member]));
        db.run(
            "INSERT INTO browser_sessions VALUES(?,'p',100,2000)",
            json!([session]),
        )
        .unwrap();
        let ctx = Call {
            db: &db,
            now: 100,
            random: &hash("random"),
            owner_hash: &owner_hash,
            guard: 0,
        };
        let target = Target {
            agent: "muse",
            room: None,
        };
        for op in ["shell", "status", "issue", "bind", "unbind", "revoke"] {
            assert_eq!(
                ctx.muse_service_admin(
                    Some(target),
                    "https://fixture.invalid",
                    &member,
                    op,
                    &json!({})
                )
                .err()
                .unwrap()
                .0,
                "FORBIDDEN"
            );
        }
        for op in ["shell", "list", "status", "issue", "revoke"] {
            assert_eq!(
                ctx.muse_admin(
                    Some(target),
                    "https://fixture.invalid",
                    &member,
                    op,
                    &json!({})
                )
                .err()
                .unwrap()
                .0,
                "FORBIDDEN"
            );
        }
    }

    #[test]
    fn authorization_clock_and_explicit_room_grant_are_independent() {
        let db = Fixture(native::open(Path::new(":memory:")).unwrap(), Cell::new(0));
        db.0.execute_batch(INBOX_SCHEMA).unwrap();
        let owner_hash = hash("synthetic owner signing key");
        let owner_session = hash("synthetic passkey browser session");
        let session = sign(&owner_hash, json!(["browser-session", owner_session]));
        db.0.execute_batch(
            "INSERT INTO passkeys(id,identity_id,user_id,credential,stamp,created_at) VALUES('p','boss','u','fixture','fixture',0);
             INSERT INTO identities(id,display_name,role,kind,token_hash,created_at) VALUES('muse','Muse','agent','muse','fixture',0);
             INSERT INTO membership(id,role,permission,since_seq) VALUES('muse','agent','write',0);
             INSERT INTO rooms(id,name,topic,created_by,created_at,client_room_id) VALUES('r','Synthetic','','boss',0,'fixture');
             INSERT INTO room_policy VALUES('r','open');
             INSERT INTO inbox_agents VALUES('muse','revision',0,'poll',3);
             INSERT INTO inbox_channels(channel_id,agent_id,room_id) VALUES('channel','muse','r');"
        ).unwrap();
        db.run(
            "INSERT INTO browser_sessions VALUES(?,'p',100,2000)",
            json!([session]),
        )
        .unwrap();
        let cid = "00000000-0000-4000-a000-000000000001";
        let target = Target {
            agent: "muse",
            room: None,
        };
        let mut args = json!({"agent_id":"muse","room_id":"r","chat_id":cid,"ttl_s":300});
        let rnd = hash("temporary randomness");
        let at = |now| {
            db.1.set(now * 1000);
            Call {
                db: &db,
                now,
                random: &rnd,
                owner_hash: &owner_hash,
                guard: 0,
            }
        };
        let origin = "https://fixture.invalid";
        // Being able to see an open room does not provision it for Muse.
        assert!(at(100)
            .muse_admin(Some(target), origin, &owner_session, "issue", &args)
            .is_err());
        db.run(
            "INSERT INTO room_grants VALUES('r','muse','read',0)",
            json!([]),
        )
        .unwrap();
        args["expected_version"] = at(100)
            .muse_admin(
                Some(target),
                origin,
                &owner_session,
                "status",
                &json!({"agent_id":"muse","room_id":"r"}),
            )
            .unwrap()
            .data["version"]
            .clone();
        assert!(at(100)
            .muse_admin(
                Some(Target {
                    agent: "muse",
                    room: Some("r")
                }),
                origin,
                &owner_session,
                "status",
                &json!({"agent_id":"muse","room_id":"r"})
            )
            .is_err());
        let mut writable = args.clone();
        writable["allow_reply"] = json!(true);
        assert_eq!(
            at(100)
                .muse_admin(Some(target), origin, &owner_session, "issue", &writable)
                .err()
                .unwrap()
                .0,
            "FORBIDDEN"
        );
        let key = at(100)
            .muse_admin(Some(target), origin, &owner_session, "issue", &args)
            .unwrap()
            .data["key"]
            .as_str()
            .unwrap()
            .to_owned();
        assert!(at(399)
            .muse_inbox(target, origin, &key, cid, "me", &json!({}))
            .is_ok());
        assert_eq!(
            at(400)
                .muse_inbox(target, origin, &key, cid, "me", &json!({}))
                .err()
                .unwrap()
                .0,
            "UNAUTHORIZED"
        );
        assert_eq!(
            at(400)
                .muse_admin(Some(target), origin, &owner_session, "issue", &args)
                .err()
                .unwrap()
                .0,
            "REAUTH_REQUIRED"
        );
        // A lost/late response must not commit after the 120s claim window,
        // even though the independently expiring connector key is still good.
        at(102)
            .execute(
                Auth::LocalAdmin,
                "chat_send",
                &json!({
                    "room_id":"r","body":"fixture","client_msg_id":"post"
                }),
            )
            .unwrap();
        let batches = || db.query("SELECT * FROM inbox_batches", json!([])).unwrap();
        let ready = batches();
        assert!(!ready.is_empty());
        assert_eq!(
            at(102)
                .muse_probe(target, origin, &key, &json!({}))
                .unwrap()
                .data,
            json!({"authenticated":true})
        );
        assert_eq!(batches(), ready);
        assert!(db
            .query("SELECT seq FROM message_reads", json!([]))
            .unwrap()
            .is_empty());
        for (t, site) in [(103, "https://else.invalid"), (400, origin)] {
            assert_eq!(
                at(t)
                    .muse_probe(target, site, &key, &json!({}))
                    .err()
                    .unwrap()
                    .0,
                "UNAUTHORIZED"
            );
        }
        let old = at(103)
            .muse_inbox(target, origin, &key, cid, "pull", &json!({"run_id":"one"}))
            .unwrap()
            .data;
        let finish = json!({
            "run_id":"one","batch_id":old["batch_id"],"claim_id":old["claim_id"],
            "receipt":old["page"]["receipt"],
        });
        assert_eq!(
            at(223)
                .muse_inbox(target, origin, &key, cid, "finish", &finish)
                .err()
                .unwrap()
                .0,
            "CONFLICT"
        );
        let fresh = at(223)
            .muse_inbox(target, origin, &key, cid, "pull", &json!({"run_id":"two"}))
            .unwrap()
            .data;
        assert_eq!(fresh["status"], "claimed");
        assert_eq!(fresh["page"]["messages"][0]["body"], "fixture");
        assert_eq!(
            at(224)
                .muse_inbox(target, origin, &key, cid, "finish", &finish)
                .err()
                .unwrap()
                .0,
            "CONFLICT"
        );
        // Leaving polling mode retires the key even if the owner switches
        // straight back. The same room can still receive another key.
        for mode in ["notify", "poll"] {
            at(225)
                .execute(
                    Auth::LocalAdmin,
                    "admin_inbox",
                    &json!({
                        "id":"muse", "mode":mode, "enabled":true, "rooms":["r"]
                    }),
                )
                .unwrap();
        }
        assert!(at(226)
            .muse_inbox(target, origin, &key, cid, "me", &json!({}))
            .is_err());
        assert!(at(226)
            .muse_probe(target, origin, &key, &json!({}))
            .is_err());
        // A revoked or expired key cannot be reclaimed by posting its hash.
        let digest = hash(&key);
        assert_eq!(
            at(101)
                .muse_inbox(target, origin, &digest, cid, "me", &json!({}))
                .err()
                .unwrap()
                .0,
            "UNAUTHORIZED"
        );
    }

    #[test]
    fn parse_expiry_supports_no_expiry_and_365d_finite_max() {
        let now = 1_800_000_000;
        assert_eq!(parse_expiry(now, &json!({})).unwrap(), now + TTL_DEFAULT);
        assert_eq!(parse_expiry(now, &json!({"ttl_s": null})).unwrap(), NO_EXPIRY);
        assert_eq!(
            parse_expiry(now, &json!({"ttl_s": 365 * 86_400})).unwrap(),
            now + 365 * 86_400
        );
        assert!(parse_expiry(now, &json!({"ttl_s": 365 * 86_400 + 1})).is_err());
        assert_eq!(expiry_json(&json!(NO_EXPIRY)), V::Null);
        assert_eq!(expiry_json(&json!(now + 600)), json!(now + 600));
    }
}
