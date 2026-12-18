#![cfg(not(target_arch = "wasm32"))]
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use hmac::{Hmac, Mac};
use rondclave::{hash, native, Auth, Call, InboxHost, Result, Store, INBOX_SCHEMA};
use rusqlite::{params, Connection};
use serde_json::{json, Value as V};
use sha2::Sha256;
use std::path::Path;

const BASE: i64 = 10_000;
struct Hosted<'a>(&'a Connection, i64, bool);
impl Store for Hosted<'_> {
    fn inbox_host(&self) -> Option<InboxHost> {
        Some(InboxHost {
            now_ms: self.1 * 1000,
            dispatch_available: false,
            webhook_available: false,
            wait_deadline_ms: None,
        })
    }
    fn push_available(&self) -> bool {
        self.2
    }
    fn query(&self, q: &str, args: V) -> Result<Vec<V>> {
        self.0.query(q, args)
    }
}
struct Hub {
    db: Connection,
    owner: String,
    guest: String,
    agent: String,
    room: V,
    outside: V,
    enabled: bool,
}
impl Hub {
    fn new(enabled: bool) -> Self {
        let db = native::open(Path::new(":memory:")).unwrap();
        db.execute_batch(INBOX_SCHEMA).unwrap();
        db.execute_batch("INSERT INTO identities(id,display_name,role,kind,created_at) VALUES('guest','Guest','agent','human',0);
            INSERT INTO membership(id,role,permission,since_seq) VALUES('guest','member','write',0);").unwrap();
        let owner = hash("synthetic owner browser session");
        let guest = hash("synthetic member browser session");
        for (id, cookie) in [("boss", &owner), ("guest", &guest)] {
            let mut mac =
                Hmac::<Sha256>::new_from_slice(hash("fixture hub owner").as_bytes()).unwrap();
            mac.update(json!(["browser-session", cookie]).to_string().as_bytes());
            let key = mac
                .finalize()
                .into_bytes()
                .iter()
                .map(|n| format!("{n:02x}"))
                .collect::<String>();
            db.execute("INSERT INTO passkeys(id,identity_id,user_id,credential,stamp,created_at) VALUES(?1,?1,?1,'fixture','fixture',0)",[id]).unwrap();
            db.execute(
                "INSERT INTO browser_sessions VALUES(?,?,?,?)",
                params![key, id, BASE, BASE + 172_800],
            )
            .unwrap();
        }
        let mut h = Hub {
            db,
            owner,
            guest,
            agent: String::new(),
            room: V::Null,
            outside: V::Null,
            enabled,
        };
        h.agent = h
            .call(
                BASE,
                Auth::LocalAdmin,
                "admin_add",
                json!({"id":"bot","display_name":"Test bot"}),
            )
            .unwrap()["token"]
            .as_str()
            .unwrap()
            .into();
        h.room = h
            .call(
                BASE,
                Auth::LocalAdmin,
                "chat_create_room",
                json!({"name":"Private synthetic table","client_room_id":"in"}),
            )
            .unwrap()["id"]
            .clone();
        h.outside = h
            .call(
                BASE,
                Auth::LocalAdmin,
                "chat_create_room",
                json!({"name":"Other synthetic table","client_room_id":"out"}),
            )
            .unwrap()["id"]
            .clone();
        for actor in ["guest", "bot"] {
            h.grant(BASE, actor, "write");
        }
        h
    }
    fn second_guest_session(&self) -> String {
        let token = hash("another synthetic guest browser");
        let mut mac = Hmac::<Sha256>::new_from_slice(hash("fixture hub owner").as_bytes()).unwrap();
        mac.update(json!(["browser-session", token]).to_string().as_bytes());
        let key = mac
            .finalize()
            .into_bytes()
            .iter()
            .map(|n| format!("{n:02x}"))
            .collect::<String>();
        self.db
            .execute(
                "INSERT INTO browser_sessions VALUES(?,'guest',?,?)",
                params![key, BASE, BASE + 172_800],
            )
            .unwrap();
        token
    }
    fn viewer(&self, now: i64, auth: Auth) -> Result<V> {
        let who = self.call(now, auth, "chat_whoami", json!({}))?;
        Ok(
            json!({"id":who["id"],"role":who["role"],"generation":who["generation"],"push_session":who["push_session"]}),
        )
    }
    fn call(&self, now: i64, auth: Auth, op: &str, mut a: V) -> Result<V> {
        if matches!(auth, Auth::Session(_) | Auth::OwnerSession(_))
            && a.get("viewer").is_none()
            && (op.starts_with("push_") || op == "logout" && a.get("push_device").is_some())
        {
            a["viewer"] = self.viewer(now, auth)?;
        }
        let tx = self.db.unchecked_transaction().unwrap();
        let db = Hosted(&tx, now, self.enabled);
        let call = Call {
            db: &db,
            now,
            random: &native::random().unwrap(),
            owner_hash: &hash("fixture hub owner"),
            guard: 0,
        };
        let result = call.execute(auth, op, &a)?;
        tx.commit().unwrap();
        Ok(result.data)
    }
    fn alarm(&self, now: i64, op: &str, a: V) -> V {
        let tx = self.db.unchecked_transaction().unwrap();
        let db = Hosted(&tx, now, self.enabled);
        let call = Call {
            db: &db,
            now,
            random: &native::random().unwrap(),
            owner_hash: &hash("fixture hub owner"),
            guard: 0,
        };
        let result = call.push_dispatch(op, &a).unwrap();
        tx.commit().unwrap();
        result.data
    }
    fn grant(&self, t: i64, actor: &str, p: &str) {
        self.call(
            t,
            Auth::LocalAdmin,
            "admin_grant",
            json!({"id":actor,"room_id":self.room,"permission":p}),
        )
        .unwrap();
    }
    fn subscription(&self, endpoint: &str, expires: Option<i64>) -> V {
        let mut public = [99u8; 65];
        public[0] = 4;
        json!({
            "endpoint":format!("https://fcm.googleapis.com/wp/synthetic-{endpoint}-recipient"),
            "p256dh":URL_SAFE_NO_PAD.encode(public),"auth":URL_SAFE_NO_PAD.encode([0u8;16]),"expires":expires,
        })
    }
    fn enroll(
        &self,
        t: i64,
        who: Auth,
        device: &str,
        endpoint: &str,
        expires: Option<i64>,
    ) -> Result<V> {
        let revision = if matches!(who, Auth::Session(_) | Auth::OwnerSession(_)) {
            self.call(t, who, "push_settings", json!({}))?["device_revision"].clone()
        } else {
            json!("")
        };
        self.call(
            t,
            who,
            "push_subscribe",
            json!({"device":device.repeat(32),
            "device_revision":revision,"subscription":self.subscription(endpoint,expires)}),
        )
    }
    fn ceremony(&self, now: i64, cookie: Option<&str>, args: V, key: &str) -> V {
        let auth = Auth::Ceremony {
            bucket: "human-push-fixture",
            origin: "http://localhost:4317",
            setup_hash: None,
            setup_expires: 0,
            session: cookie,
            browser: None,
            owner_only: false,
        };
        let ticket = self.call(now, auth, "auth_begin", args).unwrap()["ticket"].clone();
        self.call(
            now,
            auth,
            "auth_stage",
            json!({"ticket":ticket,"state":{"fixture":true}}),
        )
        .unwrap();
        let lookup = self
            .call(now, auth, "auth_lookup", json!({"ticket":ticket,"id":key}))
            .unwrap();
        self.call(
            now,
            auth,
            "auth_finish",
            json!({
                "ticket":ticket,"id":key,"credential":{"fixture":true},"stamp":lookup["stamp"]
            }),
        )
        .unwrap()
    }
    fn device_active(&self, t: i64, who: Auth, d: &str) -> bool {
        self.call(t, who, "push_settings", json!({"device":d.repeat(32)}))
            .unwrap()["device_active"]
            == true
    }
    fn send(&self, t: i64, who: Auth, room: &V, key: &str, mentions: V, reply: V) -> V {
        let mut a = json!({"room_id":room,"client_msg_id":key,"body":format!("secret {key}"),"mentions":mentions,"epoch":0});
        if !reply.is_null() {
            a["reply_to"] = reply;
        }
        self.call(t, who, "chat_send", a).unwrap()
    }
    fn owner(&self) -> Auth<'_> {
        Auth::Session(&self.owner)
    }
    fn guest(&self) -> Auth<'_> {
        Auth::Session(&self.guest)
    }
    fn bot(&self) -> Auth<'_> {
        Auth::Agent(&self.agent)
    }
    fn take(&self, t: i64) -> V {
        self.alarm(t, "push_take", json!({}))
    }
}

#[test]
fn modules_are_stock_disabled_and_owner_cannot_register_another_account() {
    let h = Hub::new(false);
    let status = h.call(BASE, h.owner(), "push_settings", json!({})).unwrap();
    assert_eq!(status["mentions"], true);
    assert_eq!(status["approvals"], true);
    assert_eq!(status["available"], false);
    assert_eq!(
        h.enroll(BASE, h.owner(), "a", "owner", None).unwrap_err().0,
        "UNAVAILABLE"
    );
    let h = Hub::new(true);
    assert!(h
        .call(BASE, h.owner(), "push_subscribe", json!({"actor":"guest"}))
        .is_err());
    assert_eq!(
        h.enroll(BASE, h.bot(), "a", "owner", None).unwrap_err().0,
        "FORBIDDEN"
    );
    let no = h
        .call(
            BASE,
            h.guest(),
            "push_preferences",
            json!({"revision":null,"mentions":true,
        "replies":false,"posts":false,"approvals":true}),
        )
        .unwrap_err();
    assert_eq!(no.0, "FORBIDDEN");
    assert!(h.enroll(BASE, h.guest(), "b", "guest", None).is_ok());
    let no = h.enroll(BASE, h.owner(), "b", "guest", None).unwrap_err();
    assert_eq!(no.0, "CONFLICT");
    let saved: String =
        h.db.query_row("SELECT sealed FROM push_devices", [], |row| row.get(0))
            .unwrap();
    assert!(!saved.contains("synthetic"));
}

#[test]
fn typed_activity_dedupes_and_respects_acl_mute_and_device_revocation() {
    let h = Hub::new(true);
    h.enroll(BASE, h.owner(), "a", "owner", None).unwrap();
    h.enroll(BASE, h.guest(), "b", "guest-first", None).unwrap();
    let second_guest = h.second_guest_session();
    h.enroll(
        BASE,
        Auth::Session(&second_guest),
        "c",
        "guest-second",
        None,
    )
    .unwrap();
    let own = h.send(
        BASE + 1,
        h.guest(),
        &h.room,
        "self",
        json!(["guest"]),
        V::Null,
    );
    assert!(h.take(BASE + 1).is_null());
    h.send(BASE + 2, h.bot(), &h.room, "chatter", json!([]), V::Null);
    assert!(h.take(BASE + 2).is_null());
    // Membership and ACL are validated at enqueue, at dispatch, and on click.
    let first = h.send(
        BASE + 3,
        h.owner(),
        &h.room,
        "aligned",
        json!(["guest"]),
        own["seq"].clone(),
    );
    h.send(
        BASE + 3,
        h.owner(),
        &h.room,
        "aligned",
        json!(["guest"]),
        own["seq"].clone(),
    );
    let a = h.take(BASE + 3);
    let b = h.take(BASE + 3);
    assert_ne!(a["device"], b["device"]);
    assert_eq!(a.as_object().unwrap().len(), 5);
    assert!(h.take(BASE + 3).is_null());
    let tap = json!({"ticket":a["ticket"]});
    assert_eq!(
        h.call(BASE + 3, h.owner(), "push_open", tap.clone())
            .unwrap_err()
            .0,
        "NOT_FOUND"
    );
    let allowed = h
        .call(BASE + 3, h.guest(), "push_open", tap.clone())
        .unwrap();
    assert_eq!(allowed["room_id"], h.room);
    assert_eq!(allowed["seq"], first["seq"]);
    h.call(
        BASE + 4,
        h.guest(),
        "push_table",
        json!({"room_id":h.room,"enabled":false,"expected_enabled":true}),
    )
    .unwrap();
    assert_eq!(h.alarm(BASE + 4, "push_guard", tap.clone()), false);
    h.send(
        BASE + 4,
        h.owner(),
        &h.room,
        "muted",
        json!(["guest"]),
        V::Null,
    );
    assert!(h.take(BASE + 20).is_null());
    h.call(
        BASE + 21,
        h.guest(),
        "push_table",
        json!({"room_id":h.room,"enabled":true,"expected_enabled":false}),
    )
    .unwrap();
    h.send(
        BASE + 21,
        h.owner(),
        &h.room,
        "lost-access",
        json!(["guest"]),
        V::Null,
    );
    let issued = h.take(BASE + 21);
    let queued = json!({"ticket":issued["ticket"]});
    h.grant(BASE + 22, "guest", "none");
    assert_eq!(h.alarm(BASE + 22, "push_guard", queued.clone()), false);
    assert!(h.take(BASE + 22).is_null());
    h.grant(BASE + 24, "guest", "write");
    assert_eq!(
        h.call(BASE + 24, h.guest(), "push_open", queued)
            .unwrap_err()
            .0,
        "NOT_FOUND"
    );
    h.call(
        BASE + 25,
        h.guest(),
        "logout",
        json!({"push_device":"b".repeat(32)}),
    )
    .unwrap();
    let count: i64 =
        h.db.query_row(
            "SELECT COUNT(*) FROM push_devices WHERE actor='guest'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(count, 1); // Signing out this browser does not disconnect another device.
    let other = h
        .call(
            BASE + 25,
            Auth::Session(&second_guest),
            "push_settings",
            json!({"device":"c".repeat(32)}),
        )
        .unwrap();
    assert_eq!(other["device_active"], true);
}

#[test]
fn existing_owner_approval_queue_creates_a_single_private_job_and_old_expiries_drop() {
    let h = Hub::new(true);
    h.enroll(BASE, h.owner(), "a", "owner", None).unwrap();
    h.enroll(BASE, h.guest(), "b", "guest", Some((BASE + 5) * 1000))
        .unwrap();
    h.call(
        BASE,
        h.owner(),
        "admin_set_agent_management",
        json!({"id":"bot","enabled":true}),
    )
    .unwrap();
    let args = json!({"id":"candidate","display_name":"Candidate","epoch":0});
    let req = h
        .call(BASE + 2, h.bot(), "manage_invite_agent", args.clone())
        .unwrap();
    assert_eq!(req["status"], "pending_owner");
    let first = h.take(BASE + 2);
    let open = json!({"ticket":first["ticket"]});
    assert_eq!(
        h.call(BASE + 2, h.owner(), "push_open", open.clone())
            .unwrap()["page"],
        "notices"
    );
    h.call(BASE + 3, h.bot(), "manage_invite_agent", args)
        .unwrap();
    assert!(h.take(BASE + 3).is_null());
    h.call(
        BASE + 4,
        h.owner(),
        "admin_decide_management",
        json!({"request_id":req["request_id"],"approve":false}),
    )
    .unwrap();
    assert_eq!(h.alarm(BASE + 5, "push_guard", open), false);
    h.send(
        BASE + 6,
        h.owner(),
        &h.room,
        "expired",
        json!(["guest"]),
        V::Null,
    );
    assert!(h.take(BASE + 6).is_null());
}

#[test]
fn opted_in_replies_only_match_the_recipient_and_no_routine_agent_chatter() {
    let h = Hub::new(true);
    h.enroll(BASE, h.guest(), "b", "guest", None).unwrap();
    let prefs =
        json!({"revision":null,"mentions":false,"replies":true,"posts":false,"approvals":false});
    assert_eq!(
        h.call(BASE, h.guest(), "push_preferences", prefs).unwrap()["replies"],
        true
    );
    let own = h.send(
        BASE + 1,
        h.guest(),
        &h.room,
        "reply-root",
        json!([]),
        V::Null,
    );
    h.send(
        BASE + 1,
        h.owner(),
        &h.room,
        "mention-off",
        json!(["guest"]),
        V::Null,
    );
    h.send(
        BASE + 1,
        h.bot(),
        &h.room,
        "other-agent",
        json!([]),
        V::Null,
    );
    assert!(h.take(BASE + 1).is_null());
    let reply = h.send(
        BASE + 2,
        h.owner(),
        &h.room,
        "actual-reply",
        json!([]),
        own["seq"].clone(),
    );
    let job = h.take(BASE + 2);
    let t = json!({"ticket":job["ticket"]});
    assert_eq!(
        h.call(BASE + 2, h.guest(), "push_open", t.clone()).unwrap()["seq"],
        reply["seq"]
    );
    assert_eq!(
        h.call(BASE + 2 + 86_400, h.guest(), "push_open", t)
            .unwrap_err()
            .0,
        "NOT_FOUND"
    );
}

#[test]
fn rapid_category_off_and_on_does_not_revive_a_reserved_ticket() {
    let h = Hub::new(true);
    h.enroll(BASE, h.guest(), "b", "guest", None).unwrap();
    h.send(
        BASE + 1,
        h.owner(),
        &h.room,
        "before-preference-toggle",
        json!(["guest"]),
        V::Null,
    );
    let old = h.take(BASE + 1);
    let guard = json!({"ticket":old["ticket"]});
    assert_eq!(h.alarm(BASE + 1, "push_guard", guard.clone()), true);
    let disabled=h.call(BASE+2,h.guest(),"push_preferences",json!({"revision":null,"mentions":false,"replies":false,"posts":false,"approvals":false})).unwrap();
    h.call(BASE+3,h.guest(),"push_preferences",json!({"revision":disabled["revision"],"mentions":true,"replies":false,"posts":false,"approvals":false})).unwrap();
    assert_eq!(h.alarm(BASE + 3, "push_guard", guard.clone()), false);
    assert_eq!(
        h.call(BASE + 3, h.guest(), "push_open", guard)
            .unwrap_err()
            .0,
        "NOT_FOUND"
    );
    h.send(
        BASE + 16,
        h.owner(),
        &h.room,
        "new-preference-event",
        json!(["guest"]),
        V::Null,
    );
    assert!(h.take(BASE + 16)["ticket"].is_string());
}

#[test]
fn archiving_retires_owner_queued_and_reserved_jobs_even_if_table_is_restored() {
    let h = Hub::new(true);
    h.enroll(BASE, h.owner(), "a", "owner", None).unwrap();
    h.send(
        BASE + 1,
        h.guest(),
        &h.room,
        "beforeArchive",
        json!(["boss"]),
        V::Null,
    );
    let reserved = h.take(BASE + 1);
    let t = json!({"ticket":reserved["ticket"]});
    assert_eq!(h.alarm(BASE + 1, "push_guard", t.clone()), true);
    h.send(
        BASE + 2,
        h.guest(),
        &h.room,
        "queuedArchive",
        json!(["boss"]),
        V::Null,
    );
    h.call(
        BASE + 3,
        h.owner(),
        "admin_archive_room",
        json!({"room_id":h.room,"expected_version":0,"archived":true}),
    )
    .unwrap();
    h.call(
        BASE + 4,
        h.owner(),
        "admin_archive_room",
        json!({"room_id":h.room,"expected_version":1,"archived":false}),
    )
    .unwrap();
    assert_eq!(h.alarm(BASE + 20, "push_guard", t.clone()), false);
    assert_eq!(
        h.call(BASE + 20, h.owner(), "push_open", t).unwrap_err().0,
        "NOT_FOUND"
    );
    assert!(h.take(BASE + 20).is_null());
    h.send(
        BASE + 20,
        h.bot(),
        &h.room,
        "fresh-after-restore",
        json!(["boss"]),
        V::Null,
    );
    assert!(h.take(BASE + 20)["ticket"].is_string());
}

#[test]
fn delayed_enable_cannot_override_off_or_enroll_for_changed_viewer_or_cookie() {
    let h = Hub::new(true);
    let guest = h.viewer(BASE, h.guest()).unwrap();
    let owner = h.viewer(BASE, h.owner()).unwrap();
    let old = json!({"viewer":guest,"device":"b".repeat(32),"device_revision":"",
         "subscription":h.subscription("guest-stalled",None)});
    let other = h.second_guest_session();
    let new_cookie = Auth::Session(&other);
    let new_view = h.viewer(BASE, new_cookie).unwrap();
    let account =
        |auth| h.call(BASE, auth, "chat_whoami", json!({})).unwrap()["push_account"].clone();
    assert_eq!(account(h.guest()), account(new_cookie));
    assert_ne!(account(h.guest()), account(h.owner()));
    assert!(account(h.bot()).is_null());
    for who in [h.owner(), new_cookie] {
        assert_eq!(
            h.call(BASE, who, "push_subscribe", old.clone())
                .unwrap_err()
                .0,
            "UNAUTHORIZED"
        );
        assert_eq!(
            h.call(
                BASE,
                who,
                "push_disconnect",
                json!({"viewer":guest,"device":"b".repeat(32)})
            )
            .unwrap_err()
            .0,
            "UNAUTHORIZED"
        );
        assert_eq!(
            h.call(
                BASE,
                who,
                "push_preferences",
                json!({"viewer":guest,"revision":null,
          "mentions":false,"replies":false,"posts":false,"approvals":false})
            )
            .unwrap_err()
            .0,
            "UNAUTHORIZED"
        );
        assert_eq!(
            h.call(
                BASE,
                who,
                "push_table",
                json!({"viewer":guest,"room_id":h.room,
          "enabled":false,"expected_enabled":true})
            )
            .unwrap_err()
            .0,
            "UNAUTHORIZED"
        );
    }
    h.call(
        BASE + 1,
        new_cookie,
        "push_disconnect",
        json!({"viewer":new_view,"device":"b".repeat(32)}),
    )
    .unwrap();
    assert_eq!(
        h.call(BASE + 2, h.guest(), "push_subscribe", old.clone())
            .unwrap_err()
            .0,
        "CONFLICT"
    );
    assert!(!h.device_active(BASE + 2, h.guest(), "b"));
    assert!(!h.device_active(BASE + 2, h.owner(), "b"));
    assert_eq!(
        h.call(
            BASE + 2,
            h.owner(),
            "push_settings",
            json!({"viewer":owner})
        )
        .unwrap()["mentions"],
        true
    );
    h.grant(BASE + 3, "guest", "none");
    // A legitimate same-account cookie still cannot replay a stale ACL snapshot.
    assert_eq!(
        h.call(
            BASE + 3,
            h.guest(),
            "push_settings",
            json!({"viewer":guest})
        )
        .unwrap_err()
        .0,
        "ACCESS_CHANGED"
    );
    h.enroll(BASE + 4, h.guest(), "b", "guest-fresh", None)
        .unwrap();
    assert!(h.device_active(BASE + 4, h.guest(), "b"));
}

#[test]
fn passkey_add_remove_protected_login_recovery_and_quiet_expiry_have_explicit_device_semantics() {
    let h = Hub::new(true);
    h.db.execute("UPDATE passkeys SET credential='{}'", [])
        .unwrap();
    let old_owner = h.owner.clone();
    let orig = h.owner();
    h.enroll(BASE, orig, "a", "original", None).unwrap();
    let independent = h.ceremony(BASE + 1, None, json!({"mode":"login"}), "boss");
    let separate = Auth::Session(independent["session"].as_str().unwrap());
    h.enroll(BASE + 1, separate, "b", "separate", None).unwrap();
    let added = h.ceremony(BASE + 2, Some(&old_owner), json!({"mode":"add"}), "backup");
    let new_cookie = added["session"].as_str().unwrap();
    let new = Auth::Session(new_cookie);
    assert!(!h.device_active(BASE + 2, new, "a")); // No transfer from the replaced session.
    assert!(h.device_active(BASE + 2, separate, "b")); // Adding a key leaves other devices alone.
    h.enroll(BASE + 3, new, "a", "original", None).unwrap();
    let lock = h
        .call(
            BASE + 4,
            new,
            "session_lock",
            json!({"viewer":h.viewer(BASE+4,new).unwrap(),"enabled":true}),
        )
        .unwrap();
    let composite = format!("{}{}", new_cookie, lock["screen_key"].as_str().unwrap());
    let locked = Auth::Session(&composite);
    assert!(h.device_active(BASE + 4, locked, "a"));
    let login = h.ceremony(
        BASE + 5,
        Some(new_cookie),
        json!({"mode":"login","lock":true}),
        "backup",
    );
    let latest = format!(
        "{}{}",
        login["session"].as_str().unwrap(),
        login["screen_key"].as_str().unwrap_or_default()
    );
    let active = Auth::Session(&latest);
    assert!(!h.device_active(BASE + 5, active, "a")); // Replacing a protected cookie revokes that binding.
    assert!(h.device_active(BASE + 5, separate, "b"));
    h.enroll(BASE + 6, active, "a", "original", None).unwrap();
    h.db.execute(
        "INSERT INTO passkeys(id,identity_id,user_id,credential,stamp,created_at)
      SELECT 'unused','boss',p.user_id,'{}','fixture',0 FROM passkeys p WHERE p.id='boss'",
        [],
    )
    .unwrap();
    h.call(BASE + 7, active, "remove_passkey", json!({"id":"unused"}))
        .unwrap();
    assert!(h.device_active(BASE + 7, active, "a")); // Kept session stays enabled.
    assert!(!h.device_active(BASE + 7, active, "b")); // Forced session revocation beyond the deleted key.
                                                      // Let the normal session expire, then have an ordinary login elsewhere
                                                      // sweep expired session rows. The existing independent device opt-in lasts.
    let quiet = BASE + 43_210;
    let again = h.ceremony(quiet, None, json!({"mode":"login"}), "backup");
    let again = Auth::Session(again["session"].as_str().unwrap());
    assert!(h.device_active(quiet, again, "a"));
    let raw = hash("fixture passkey recovery");
    h.db.execute("UPDATE owner_access SET recovery_hash=?", [hash(&raw)])
        .unwrap();
    let recovered = h.ceremony(
        quiet + 1,
        None,
        json!({"mode":"recover","token":raw}),
        "recovered",
    );
    let recovered = Auth::Session(recovered["session"].as_str().unwrap());
    assert!(!h.device_active(quiet + 1, recovered, "a"));
}

#[test]
fn send_deadline_is_shorter_than_click_window_and_conversation_queue_cannot_starve_approvals() {
    let h = Hub::new(true);
    h.enroll(BASE, h.owner(), "a", "owner", None).unwrap();
    h.send(
        BASE + 1,
        h.guest(),
        &h.room,
        "deadline",
        json!(["boss"]),
        V::Null,
    );
    let job = h.take(BASE + 1);
    let t = json!({"ticket":job["ticket"]});
    assert_eq!(h.alarm(BASE + 120, "push_guard", t.clone()), true);
    assert_eq!(h.alarm(BASE + 121, "push_guard", t.clone()), false);
    assert_eq!(
        h.call(BASE + 121, h.owner(), "push_open", t.clone())
            .unwrap()["page"],
        "table"
    );
    h.call(
        BASE + 122,
        h.owner(),
        "admin_set_agent_management",
        json!({"id":"bot","enabled":true}),
    )
    .unwrap();
    h.send(
        BASE + 123,
        h.guest(),
        &h.room,
        "full-chat-queue",
        json!(["boss"]),
        V::Null,
    );
    // Deterministic saturation using cloned existing authorized synthetic jobs.
    h.db.execute("INSERT INTO push_jobs
      SELECT ?1,device,device_revision,actor_generation,room_id,seq,categories,invite_id,management_id,created,attempted
      FROM push_jobs WHERE attempted=0 LIMIT 1",["x".repeat(64)]).unwrap();
    for n in 1..63 {
        h.db.execute("INSERT INTO push_jobs
          SELECT ?1,device,device_revision,actor_generation,room_id,seq,categories,invite_id,management_id,created,attempted
          FROM push_jobs WHERE ticket=?2", [format!("{n:064x}"),"x".repeat(64)]).unwrap();
    }
    h.call(
        BASE + 123,
        h.bot(),
        "manage_invite_agent",
        json!({"id":"candidate","display_name":"Candidate","epoch":0}),
    )
    .unwrap();
    let approval = h.take(BASE + 123);
    assert_eq!(
        h.call(
            BASE + 123,
            h.owner(),
            "push_open",
            json!({"ticket":approval["ticket"]})
        )
        .unwrap()["page"],
        "notices"
    );
}
