#![cfg(not(target_arch = "wasm32"))]
use rondclave::{
    hash, hex, hmac_sha256,
    live::Change,
    native::{self, Hub},
    Auth, Call, InboxHost, Reply, Result, Store, INBOX_SCHEMA, SESSION_ABSOLUTE_MAX,
    SESSION_REFRESH_AFTER, SESSION_TTL,
};
use rusqlite::{params, Connection};
use serde_json::{json, Value as V};
use std::path::Path;

const ORIGIN: &str = "http://localhost:4317";
const NOW: i64 = 1_800_000_000;
const DEVICE_TTL: i64 = 30 * 86_400;

fn hub() -> Hub {
    Hub {
        conn: native::open(Path::new(":memory:")).unwrap(),
        owner_hash: hash("session refresh test key"),
        guard: 0,
    }
}

fn call(h: &mut Hub, a: Auth, op: &str, payload: V, now: i64) -> Reply {
    h.at(a, op, &payload, now).unwrap_or_else(Reply::error)
}

fn ok(h: &mut Hub, a: Auth, op: &str, payload: V, now: i64) -> V {
    let r = call(h, a, op, payload, now);
    assert_eq!(r.status, 200, "{op}: {:?}", r.data["error"]);
    r.data
}

fn trusted(session: Option<&str>) -> Auth<'_> {
    Auth::Ceremony {
        bucket: "test",
        origin: ORIGIN,
        setup_hash: None,
        setup_expires: 0,
        session,
        browser: None,
        owner_only: false,
    }
}

fn proof(h: &mut Hub, a: Auth, args: V, key: &str, now: i64) -> V {
    let t = ok(h, a, "auth_begin", args, now)["ticket"].clone();
    ok(
        h,
        a,
        "auth_stage",
        json!({"ticket": t, "state": {"nonce": native::random().unwrap()}}),
        now,
    );
    let lookup = ok(h, a, "auth_lookup", json!({"ticket": t, "id": key}), now);
    json!({"ticket": t, "id": key, "credential": {"record": key}, "stamp": lookup["stamp"]})
}

fn setup_owner(h: &mut Hub, now: i64) -> V {
    let setup = ok(
        h,
        Auth::LocalAdmin,
        "admin_setup",
        json!({"origin": ORIGIN}),
        now,
    );
    let p = proof(
        h,
        trusted(None),
        json!({"mode": "setup", "token": setup["token"]}),
        "owner-key-1",
        now,
    );
    ok(h, trusted(None), "auth_finish", p, now)
}

fn sign_in(h: &mut Hub, key: &str, now: i64) -> String {
    let a = trusted(None);
    let p = proof(h, a, json!({"mode": "login"}), key, now);
    ok(h, a, "auth_finish", p, now)["session"]
        .as_str()
        .unwrap()
        .to_owned()
}

struct MeteredStore<'a> {
    db: &'a Connection,
    used: i64,
    max: i64,
    inbox: Option<i64>,
    push_available: bool,
}

impl Store for MeteredStore<'_> {
    fn inbox_host(&self) -> Option<InboxHost> {
        self.inbox.map(|now_ms| InboxHost {
            now_ms,
            dispatch_available: false,
            webhook_available: false,
            wait_deadline_ms: None,
        })
    }
    fn push_available(&self) -> bool {
        self.push_available
    }
    fn capacity(&self) -> Option<(i64, i64)> {
        Some((self.used, self.max))
    }
    fn query(&self, sql: &str, args: V) -> Result<Vec<V>> {
        self.db.query(sql, args)
    }
}

fn session_row(h: &Hub, owner_hash: &str, token: &str) -> (i64, i64) {
    let key = hex(&hmac_sha256(
        owner_hash.as_bytes(),
        json!(["browser-session", token]).to_string().as_bytes(),
    ));
    h.conn
        .query_row(
            "SELECT created_at, expires FROM browser_sessions WHERE hash=?",
            [key],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap()
}

#[test]
fn sliding_refresh_extends_after_24h_throttles_within_24h_and_preserves_recent_reauth() {
    let mut h = hub();
    let owner_hash = h.owner_hash.clone();
    let first = setup_owner(&mut h, NOW);
    let token = first["session"].as_str().unwrap().to_owned();
    let auth = Auth::Session(&token);

    assert_eq!(session_row(&h, &owner_hash, &token), (NOW, NOW + SESSION_TTL));

    // Within 24h throttle window: no refresh, session_refresh_ttl is None.
    let early = call(&mut h, auth, "chat_whoami", json!({}), NOW + SESSION_REFRESH_AFTER - 1);
    assert_eq!(early.status, 200);
    assert_eq!(early.session_refresh_ttl, None);
    assert_eq!(
        session_row(&h, &owner_hash, &token),
        (NOW, NOW + SESSION_TTL)
    );

    // At exact 24h threshold: refreshes to t + SESSION_TTL, leaves created_at untouched.
    let t1 = NOW + SESSION_REFRESH_AFTER;
    let refreshed = call(&mut h, auth, "browser_sync", json!({}), t1);
    assert_eq!(refreshed.status, 200);
    assert_eq!(refreshed.session_refresh_ttl, Some(SESSION_TTL));
    assert_eq!(refreshed.data["session_ttl_s"], SESSION_TTL);
    assert_eq!(
        session_row(&h, &owner_hash, &token),
        (NOW, t1 + SESSION_TTL)
    );

    // Subsequent call 10s later is throttled again.
    let t2 = t1 + 10;
    let throttled = call(&mut h, auth, "chat_whoami", json!({}), t2);
    assert_eq!(throttled.status, 200);
    assert_eq!(throttled.session_refresh_ttl, None);
    assert_eq!(
        session_row(&h, &owner_hash, &token),
        (NOW, t1 + SESSION_TTL)
    );

    // Step-up RECENT (300s) reauth still enforces original created_at.
    let add_attempt = call(
        &mut h,
        trusted(Some(&token)),
        "auth_begin",
        json!({"mode": "add"}),
        t1,
    );
    assert_eq!(add_attempt.status, 403);
    assert_eq!(add_attempt.data["error"]["code"], "REAUTH_REQUIRED");
}

#[test]
fn legacy_12h_sessions_upgrade_to_90d_on_first_call_and_clock_skew_never_shrinks() {
    let mut h = hub();
    let owner_hash = h.owner_hash.clone();
    let first = setup_owner(&mut h, NOW);
    let token = first["session"].as_str().unwrap().to_owned();
    let key = hex(&hmac_sha256(
        owner_hash.as_bytes(),
        json!(["browser-session", token]).to_string().as_bytes(),
    ));

    // Simulate an existing legacy 12h session from before upgrade.
    h.conn
        .execute(
            "UPDATE browser_sessions SET expires=?1 WHERE hash=?2",
            params![NOW + 43200, key],
        )
        .unwrap();

    let t1 = NOW + 60;
    let r = call(&mut h, Auth::Session(&token), "chat_whoami", json!({}), t1);
    assert_eq!(r.status, 200);
    assert_eq!(r.session_refresh_ttl, Some(SESSION_TTL));
    assert_eq!(
        session_row(&h, &owner_hash, &token),
        (NOW, t1 + SESSION_TTL)
    );

    // Clock skew backwards must never move expiry backwards.
    let r2 = call(&mut h, Auth::Session(&token), "chat_whoami", json!({}), NOW + 10);
    assert_eq!(r2.status, 200);
    assert_eq!(r2.session_refresh_ttl, None);
    assert_eq!(
        session_row(&h, &owner_hash, &token),
        (NOW, t1 + SESSION_TTL)
    );
}

#[test]
fn excluded_paths_and_storage_full_and_quota_pause_behave_correctly() {
    let mut h = hub();
    let owner_hash = h.owner_hash.clone();
    let first = setup_owner(&mut h, NOW);
    let token = first["session"].as_str().unwrap().to_owned();
    let second = sign_in(&mut h, "owner-key-1", NOW);
    let t_due = NOW + SESSION_REFRESH_AFTER;

    // hint_session / observer subscribe must not refresh.
    assert!(h.observer(t_due).subscribe(&token, false).is_ok());
    assert_eq!(
        session_row(&h, &owner_hash, &token),
        (NOW, NOW + SESSION_TTL)
    );

    // session_lock must not refresh or set session_refresh_ttl.
    let who = ok(&mut h, Auth::Session(&token), "chat_whoami", json!({}), NOW);
    let viewer = json!({"id": who["id"], "role": who["role"], "generation": who["generation"]});
    let locked = call(
        &mut h,
        Auth::Session(&token),
        "session_lock",
        json!({"enabled": true, "viewer": viewer}),
        t_due,
    );
    assert_eq!(locked.status, 200);
    assert_eq!(locked.session_refresh_ttl, None);
    let guarded = format!("{token}{}", locked.data["screen_key"].as_str().unwrap());
    assert_eq!(
        session_row(&h, &owner_hash, &guarded),
        (NOW, NOW + SESSION_TTL)
    );

    // logout must not set session_refresh_ttl.
    let out = call(&mut h, Auth::Session(&guarded), "logout", json!({}), t_due);
    assert_eq!(out.status, 200);
    assert_eq!(out.session_refresh_ttl, None);

    // storage_full skips refresh cleanly without failing the call.
    {
        let tx = h.conn.unchecked_transaction().unwrap();
        let store = MeteredStore {
            db: &tx,
            used: 1000,
            max: 1000,
            inbox: None,
            push_available: false,
        };
        let call_ctx = Call {
            db: &store,
            now: t_due,
            random: &native::random().unwrap(),
            owner_hash: &owner_hash,
            guard: 1,
        };
        let r = call_ctx
            .execute(Auth::Session(&second), "chat_whoami", &json!({}))
            .unwrap();
        assert_eq!(r.status, 200);
        assert_eq!(r.session_refresh_ttl, None);
        tx.commit().unwrap();
    }
    assert_eq!(
        session_row(&h, &owner_hash, &second),
        (NOW, NOW + SESSION_TTL)
    );

    // manual pause + quota guard do not block or meter session refresh.
    ok(
        &mut h,
        Auth::LocalAdmin,
        "admin_control",
        json!({"paused": true}),
        t_due,
    );
    h.guard = 1;
    let agent = ok(
        &mut h,
        Auth::LocalAdmin,
        "admin_add",
        json!({"id": "bot", "display_name": "Bot"}),
        t_due,
    )["token"]
        .as_str()
        .unwrap()
        .to_owned();
    let room = ok(
        &mut h,
        Auth::LocalAdmin,
        "chat_create_room",
        json!({"name": "R", "visibility": "open", "client_room_id": "r"}),
        t_due,
    )["id"]
        .as_str()
        .unwrap()
        .to_owned();
    // Create room triggered guard=1 -> quota is now active too.
    let who_bot = ok(&mut h, Auth::Agent(&agent), "chat_whoami", json!({}), t_due);
    assert_eq!(who_bot["manual"], true);
    assert_eq!(who_bot["quota"], true);
    assert_eq!(room.len(), 32);

    let r = call(
        &mut h,
        Auth::OwnerSession(&second),
        "chat_whoami",
        json!({}),
        t_due,
    );
    assert_eq!(r.status, 200);
    assert_eq!(r.session_refresh_ttl, Some(SESSION_TTL));
    assert_eq!(
        session_row(&h, &owner_hash, &second),
        (NOW, t_due + SESSION_TTL)
    );
}

#[test]
fn push_devices_extend_on_session_refresh_and_ignore_expired_devices() {
    let mut h = hub();
    h.conn.execute_batch(INBOX_SCHEMA).unwrap();
    let owner_hash = h.owner_hash.clone();
    let first = setup_owner(&mut h, NOW);
    let token = first["session"].as_str().unwrap().to_owned();
    let other_token = sign_in(&mut h, "owner-key-1", NOW);

    let key = hex(&hmac_sha256(
        owner_hash.as_bytes(),
        json!(["browser-session", token]).to_string().as_bytes(),
    ));
    let other_key = hex(&hmac_sha256(
        owner_hash.as_bytes(),
        json!(["browser-session", other_token])
            .to_string()
            .as_bytes(),
    ));

    let t_due = NOW + SESSION_REFRESH_AFTER;
    // Active device on `token`, expired device on `token`, active device on `other_token`.
    h.conn
        .execute(
            "INSERT INTO push_devices(id,actor,passkey_id,last_session,endpoint_hash,sealed,revision,expires)
             VALUES('d_active','boss','owner-key-1',?,'e1','s1','r1',?)",
            params![key, t_due + 100],
        )
        .unwrap();
    h.conn
        .execute(
            "INSERT INTO push_devices(id,actor,passkey_id,last_session,endpoint_hash,sealed,revision,expires)
             VALUES('d_expired','boss','owner-key-1',?,'e2','s2','r2',?)",
            params![key, t_due - 1],
        )
        .unwrap();
    h.conn
        .execute(
            "INSERT INTO push_devices(id,actor,passkey_id,last_session,endpoint_hash,sealed,revision,expires)
             VALUES('d_other','boss','owner-key-1',?,'e3','s3','r3',?)",
            params![other_key, t_due + 100],
        )
        .unwrap();

    {
        let tx = h.conn.unchecked_transaction().unwrap();
        let store = MeteredStore {
            db: &tx,
            used: 1,
            max: 1_000_000,
            inbox: Some(t_due * 1000),
            push_available: true,
        };
        let call_ctx = Call {
            db: &store,
            now: t_due,
            random: &native::random().unwrap(),
            owner_hash: &owner_hash,
            guard: 0,
        };
        let r = call_ctx
            .execute(Auth::Session(&token), "my_sessions", &json!({}))
            .unwrap();
        assert_eq!(r.status, 200);
        assert_eq!(r.session_refresh_ttl, Some(SESSION_TTL));
        let current = r.data["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["current"] == true)
            .unwrap();
        assert_eq!(current["push_active"], true);
        assert_eq!(current["expires"], t_due + SESSION_TTL);
        tx.commit().unwrap();
    }

    let get_exp = |id: &str| -> i64 {
        h.conn
            .query_row("SELECT expires FROM push_devices WHERE id=?", [id], |r| {
                r.get(0)
            })
            .unwrap()
    };
    assert_eq!(get_exp("d_active"), t_due + DEVICE_TTL);
    assert_eq!(get_exp("d_expired"), t_due - 1);
    assert_eq!(get_exp("d_other"), t_due + 100);
}

#[test]
fn my_sessions_revoke_session_and_revoke_other_sessions() {
    let mut h = hub();
    h.conn.execute_batch(INBOX_SCHEMA).unwrap();
    let owner_hash = h.owner_hash.clone();
    let first = setup_owner(&mut h, NOW);
    let s1 = first["session"].as_str().unwrap().to_owned();
    let s2 = sign_in(&mut h, "owner-key-1", NOW + 10);
    let s3 = sign_in(&mut h, "owner-key-1", NOW + 20);

    // Add a member with their own session (must be isolated).
    let inv = ok(
        &mut h,
        Auth::LocalAdmin,
        "admin_invite",
        json!({"permission": "write"}),
        NOW,
    );
    let reg = proof(
        &mut h,
        trusted(None),
        json!({"mode": "invite", "token": inv["token"], "display_name": "Guest"}),
        "guest-key",
        NOW,
    );
    let pend = ok(&mut h, trusted(None), "auth_finish", reg, NOW);
    ok(
        &mut h,
        Auth::LocalAdmin,
        "admin_approve",
        json!({"id": inv["id"], "confirmation": pend["confirmation"]}),
        NOW,
    );
    let guest_session = sign_in(&mut h, "guest-key", NOW + 30);

    // Agent & LocalAdmin are forbidden from session management ops.
    let bot = ok(
        &mut h,
        Auth::LocalAdmin,
        "admin_add",
        json!({"id": "bot", "display_name": "Bot"}),
        NOW,
    )["token"]
        .as_str()
        .unwrap()
        .to_owned();
    for auth in [Auth::Agent(&bot), Auth::LocalAdmin] {
        for op in ["my_sessions", "revoke_session", "revoke_other_sessions"] {
            let r = call(&mut h, auth, op, json!({}), NOW + 40);
            assert_eq!(r.status, 403, "{op}");
        }
    }

    // Lock s2 so we verify screen_locked flag and handle opacity.
    let who2 = ok(&mut h, Auth::Session(&s2), "chat_whoami", json!({}), NOW + 40);
    let lock2 = ok(
        &mut h,
        Auth::Session(&s2),
        "session_lock",
        json!({"enabled": true, "viewer": {"id": who2["id"], "role": who2["role"], "generation": who2["generation"]}}),
        NOW + 40,
    );
    let s2_guarded = format!("{s2}{}", lock2["screen_key"].as_str().unwrap());

    // Attach a push_device to s2_guarded to verify revoke cleans push_devices too.
    let s2_hash = hex(&hmac_sha256(
        owner_hash.as_bytes(),
        json!(["browser-session", s2_guarded])
            .to_string()
            .as_bytes(),
    ));
    h.conn
        .execute(
            "INSERT INTO push_devices(id,actor,passkey_id,last_session,endpoint_hash,sealed,revision,expires)
             VALUES('d_s2','boss','owner-key-1',?,'e_s2','s','r',?)",
            params![s2_hash, NOW + DEVICE_TTL],
        )
        .unwrap();

    // Wait past RECENT (300s) and verify session management works without reauth & under storage_full.
    let t = NOW + 500;
    let listed = {
        let tx = h.conn.unchecked_transaction().unwrap();
        let store = MeteredStore {
            db: &tx,
            used: 999,
            max: 999,
            inbox: Some(t * 1000),
            push_available: true,
        };
        let call_ctx = Call {
            db: &store,
            now: t,
            random: &native::random().unwrap(),
            owner_hash: &owner_hash,
            guard: 0,
        };
        let r = call_ctx
            .execute(Auth::Session(&s1), "my_sessions", &json!({}))
            .unwrap();
        assert_eq!(r.status, 200);
        tx.commit().unwrap();
        r.data
    };
    let list = listed["sessions"].as_array().unwrap();
    assert_eq!(list.len(), 3);
    assert_eq!(list[0]["current"], true);
    assert_eq!(list[0]["passkey_id"], "owner-key-1");
    assert!(list[0]["passkey_created_at"].is_i64());
    assert!(list[0]["passkey_last_used_at"].is_i64());
    // Must never expose raw browser_sessions.hash.
    let raw_s1_hash = hex(&hmac_sha256(
        owner_hash.as_bytes(),
        json!(["browser-session", s1]).to_string().as_bytes(),
    ));
    let raw_s3_hash = hex(&hmac_sha256(
        owner_hash.as_bytes(),
        json!(["browser-session", s3]).to_string().as_bytes(),
    ));
    for item in list {
        let sid = item["id"].as_str().unwrap();
        assert_eq!(sid.len(), 64);
        assert_ne!(sid, raw_s1_hash);
        assert_ne!(sid, s2_hash);
        assert_ne!(sid, raw_s3_hash);
    }
    let locked_entry = list.iter().find(|s| s["screen_locked"] == true).unwrap();
    assert_eq!(locked_entry["push_active"], true);
    let current_id = list[0]["id"].as_str().unwrap().to_owned();
    let locked_id = locked_entry["id"].as_str().unwrap().to_owned();

    // Cannot revoke current session (409), invalid id (400), or guest session id (404).
    assert_eq!(
        call(
            &mut h,
            Auth::Session(&s1),
            "revoke_session",
            json!({"id": current_id}),
            t
        )
        .status,
        409
    );
    assert_eq!(
        call(
            &mut h,
            Auth::Session(&s1),
            "revoke_session",
            json!({"id": "not-hex"}),
            t
        )
        .status,
        400
    );
    let guest_list = ok(
        &mut h,
        Auth::Session(&guest_session),
        "my_sessions",
        json!({}),
        t,
    );
    let guest_id = guest_list["sessions"][0]["id"].as_str().unwrap();
    assert_eq!(
        call(
            &mut h,
            Auth::Session(&s1),
            "revoke_session",
            json!({"id": guest_id}),
            t
        )
        .status,
        404
    );

    // Revoke s2_guarded via hosted store so push_devices is cleaned.
    {
        let tx = h.conn.unchecked_transaction().unwrap();
        let store = MeteredStore {
            db: &tx,
            used: 999,
            max: 999,
            inbox: Some(t * 1000),
            push_available: true,
        };
        let call_ctx = Call {
            db: &store,
            now: t,
            random: &native::random().unwrap(),
            owner_hash: &owner_hash,
            guard: 0,
        };
        let r = call_ctx
            .execute(
                Auth::Session(&s1),
                "revoke_session",
                &json!({"id": locked_id}),
            )
            .unwrap();
        assert_eq!(r.status, 200);
        assert_eq!(r.data, json!({"ok": true}));
        assert!(matches!(r.change, Some(Change::Sessions)));
        assert!(r.wake);
        tx.commit().unwrap();
    }
    assert_eq!(
        h.conn
            .query_row("SELECT COUNT(*) FROM push_devices", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        0
    );
    assert_eq!(
        call(&mut h, Auth::Session(&s2_guarded), "chat_whoami", json!({}), t).status,
        401
    );

    // Revoke remaining other session (s3) while leaving s1 and guest_session intact.
    let revoked_others = call(&mut h, Auth::Session(&s1), "revoke_other_sessions", json!({}), t);
    assert_eq!(revoked_others.status, 200);
    assert_eq!(revoked_others.data, json!({"ok": true, "revoked": 1}));
    assert!(matches!(revoked_others.change, Some(Change::Sessions)));
    assert!(revoked_others.wake);

    assert_eq!(
        call(&mut h, Auth::Session(&s3), "chat_whoami", json!({}), t).status,
        401
    );
    assert_eq!(
        call(&mut h, Auth::Session(&s1), "chat_whoami", json!({}), t).status,
        200
    );
    assert_eq!(
        call(&mut h, Auth::Session(&guest_session), "chat_whoami", json!({}), t).status,
        200
    );
    assert_eq!(
        ok(&mut h, Auth::Session(&s1), "revoke_other_sessions", json!({}), t),
        json!({"ok": true, "revoked": 0})
    );
}

#[test]
fn relogin_replaces_unlocked_cookie_slot_caps_at_365d_and_bounds_my_sessions_to_100() {
    let mut h = hub();
    h.conn.execute_batch(INBOX_SCHEMA).unwrap();
    let owner_hash = h.owner_hash.clone();
    let first = setup_owner(&mut h, NOW);
    let s1 = first["session"].as_str().unwrap().to_owned();
    let other = sign_in(&mut h, "owner-key-1", NOW + 1);

    // Attach a push device to s1 to verify re-login revokes it as well.
    let s1_key = hex(&hmac_sha256(
        owner_hash.as_bytes(),
        json!(["browser-session", s1]).to_string().as_bytes(),
    ));
    h.conn
        .execute(
            "INSERT INTO push_devices(id,actor,passkey_id,last_session,endpoint_hash,sealed,revision,expires)
             VALUES('d_old','boss','owner-key-1',?,'e_old','s_old','r_old',?)",
            params![s1_key, NOW + DEVICE_TTL],
        )
        .unwrap();

    // M1 part A: re-login presenting unlocked s1 replaces s1 + fires Change::Sessions + wake,
    // revokes push_devices for s1, while leaving independent `other` valid.
    let login_proof = proof(
        &mut h,
        trusted(Some(&s1)),
        json!({"mode": "login"}),
        "owner-key-1",
        NOW + 10,
    );
    let relogin = {
        let tx = h.conn.unchecked_transaction().unwrap();
        let store = MeteredStore {
            db: &tx,
            used: 1,
            max: 1_000_000,
            inbox: Some((NOW + 10) * 1000),
            push_available: true,
        };
        let call_ctx = Call {
            db: &store,
            now: NOW + 10,
            random: &native::random().unwrap(),
            owner_hash: &owner_hash,
            guard: 0,
        };
        let r = call_ctx
            .execute(trusted(Some(&s1)), "auth_finish", &login_proof)
            .unwrap();
        tx.commit().unwrap();
        r
    };
    assert_eq!(relogin.status, 200);
    assert!(relogin.wake);
    assert!(matches!(relogin.change, Some(Change::Sessions)));
    let s2 = relogin.data["session"].as_str().unwrap().to_owned();
    assert_ne!(s2, s1);

    assert_eq!(
        call(&mut h, Auth::Session(&s1), "chat_whoami", json!({}), NOW + 11).status,
        401
    );
    assert_eq!(
        h.conn
            .query_row("SELECT COUNT(*) FROM push_devices WHERE id='d_old'", [], |r| {
                r.get::<_, i64>(0)
            })
            .unwrap(),
        0
    );
    assert_eq!(
        call(&mut h, Auth::Session(&other), "chat_whoami", json!({}), NOW + 11).status,
        200
    );

    // M1 part B: sliding refresh caps at created_at + SESSION_ABSOLUTE_MAX (365d).
    let (created_at, _) = session_row(&h, &owner_hash, &s2);
    assert_eq!(created_at, NOW + 10);
    let s2_key = hex(&hmac_sha256(
        owner_hash.as_bytes(),
        json!(["browser-session", s2]).to_string().as_bytes(),
    ));
    let t_near_cap = created_at + SESSION_ABSOLUTE_MAX - 60 * 86_400;
    let unrefreshed_exp = created_at + SESSION_ABSOLUTE_MAX - 20 * 86_400;
    h.conn
        .execute(
            "UPDATE browser_sessions SET expires=? WHERE hash=?",
            params![unrefreshed_exp, s2_key],
        )
        .unwrap();

    let capped = call(&mut h, Auth::Session(&s2), "chat_whoami", json!({}), t_near_cap);
    assert_eq!(capped.status, 200);
    let expected_cap = created_at + SESSION_ABSOLUTE_MAX;
    assert_eq!(session_row(&h, &owner_hash, &s2), (created_at, expected_cap));
    assert_eq!(capped.session_refresh_ttl, Some(expected_cap - t_near_cap));
    assert!(capped.session_refresh_ttl.unwrap() < SESSION_TTL);

    // Once expires == created_at + SESSION_ABSOLUTE_MAX, subsequent calls do NOT extend past ceiling.
    let changes_before = h.conn.total_changes();
    let after_cap = call(
        &mut h,
        Auth::Session(&s2),
        "chat_whoami",
        json!({}),
        t_near_cap + SESSION_REFRESH_AFTER + 10,
    );
    assert_eq!(after_cap.status, 200);
    assert_eq!(after_cap.session_refresh_ttl, None);
    assert_eq!(h.conn.total_changes(), changes_before);
    assert_eq!(session_row(&h, &owner_hash, &s2), (created_at, expected_cap));

    // L4: my_sessions and revoke_session cap scan/output at LIMIT 100 (current first, then newest).
    for i in 1..=105 {
        let tok = format!("{i:064x}");
        let k = hex(&hmac_sha256(
            owner_hash.as_bytes(),
            json!(["browser-session", tok]).to_string().as_bytes(),
        ));
        h.conn
            .execute(
                "INSERT INTO browser_sessions(hash,passkey_id,created_at,expires) VALUES(?,'owner-key-1',?,?)",
                params![k, NOW + 1000 + i, expected_cap + 1000],
            )
            .unwrap();
    }
    let list = ok(
        &mut h,
        Auth::Session(&s2),
        "my_sessions",
        json!({}),
        t_near_cap + 10,
    );
    let sessions = list["sessions"].as_array().unwrap();
    assert_eq!(sessions.len(), 100);
    assert_eq!(sessions[0]["current"], true);
    assert_eq!(sessions[1]["created_at"], NOW + 1000 + 105);

    // Oldest session outside the top-100 window (plus current s2 and `other`) is not scanned.
    let oldest_key = hex(&hmac_sha256(
        owner_hash.as_bytes(),
        json!(["browser-session", format!("{:064x}", 1)])
            .to_string()
            .as_bytes(),
    ));
    let oldest_handle = hex(&hmac_sha256(
        owner_hash.as_bytes(),
        json!(["rclv.session.id.v1", "boss", oldest_key])
            .to_string()
            .as_bytes(),
    ));
    assert_eq!(
        call(
            &mut h,
            Auth::Session(&s2),
            "revoke_session",
            json!({"id": oldest_handle}),
            t_near_cap + 10
        )
        .status,
        404
    );
    let second_id = sessions[1]["id"].as_str().unwrap();
    assert_eq!(
        call(
            &mut h,
            Auth::Session(&s2),
            "revoke_session",
            json!({"id": second_id}),
            t_near_cap + 10
        )
        .status,
        200
    );
}
