//! Domain-level checks use opaque key records at the trusted adapter boundary.
//! The browser suite covers the independent WebAuthn verifiers and real cookies.
#![cfg(not(target_arch = "wasm32"))]
use base64::{engine::general_purpose::STANDARD, Engine};
use rondclave::{
    hash,
    native::{self, Hub},
    Auth, Reply, SCHEMA, SESSION_TTL,
};
use serde_json::{json, Value as V};
use std::{
    path::Path,
    sync::{Arc, Barrier},
    thread,
};

const OWNER: Auth = Auth::LocalAdmin;
const ORIGIN: &str = "http://localhost:4317";
const NOW: i64 = 1_800_000_000;

fn hub(path: &str) -> Hub {
    Hub {
        conn: native::open(Path::new(path)).unwrap(),
        owner_hash: hash("local test key"),
        guard: 0,
    }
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
fn call(h: &mut Hub, a: Auth, op: &str, payload: V, now: i64) -> Reply {
    h.at(a, op, &payload, now).unwrap_or_else(Reply::error)
}
fn ok(h: &mut Hub, a: Auth, op: &str, payload: V) -> V {
    let r = call(h, a, op, payload, NOW);
    assert_eq!(r.status, 200, "{op}: {:?}", r.data["error"]);
    r.data
}
fn denied(h: &mut Hub, a: Auth, op: &str, payload: V, code: &str) {
    let r = call(h, a, op, payload, NOW);
    assert!(r.status >= 400, "{op}");
    assert_eq!(r.data["error"]["code"], code, "{op}");
}
fn stage(h: &mut Hub, a: Auth, args: V) -> V {
    let t = ok(h, a, "auth_begin", args)["ticket"].clone();
    ok(
        h,
        a,
        "auth_stage",
        json!({"ticket":t,"state":{"nonce":native::random().unwrap()}}),
    );
    t
}
fn proof(h: &mut Hub, a: Auth, args: V, key: &str) -> V {
    let t = stage(h, a, args);
    let lookup = ok(h, a, "auth_lookup", json!({"ticket":t,"id":key}));
    json!({"ticket":t,"id":key,"credential":{"record":key},"stamp":lookup["stamp"]})
}
fn sign_in(h: &mut Hub, key: &str) -> String {
    let a = trusted(None);
    let p = proof(h, a, json!({"mode":"login"}), key);
    let data = ok(h, a, "auth_finish", p);
    assert!(data.get("recovery_code").is_none());
    data["session"].as_str().unwrap().into()
}
fn prepare(h: &mut Hub) -> V {
    let setup = ok(h, OWNER, "admin_setup", json!({"origin":ORIGIN}));
    assert_eq!(setup["expires"], NOW + 600);
    json!({"mode":"setup","token":setup["token"]})
}
fn owner(h: &mut Hub) -> V {
    let start = prepare(h);
    let p = proof(h, trusted(None), start, "owner");
    ok(h, trusted(None), "auth_finish", p)
}
fn invite(h: &mut Hub, permission: &str) -> V {
    let r = ok(h, OWNER, "admin_invite", json!({"permission":permission}));
    assert_eq!(r["expires"], NOW + 86400);
    r
}
fn registration(inv: &V) -> V {
    json!({"mode":"invite","token":inv["token"],"display_name":"Rin"})
}
fn member(h: &mut Hub, key: &str, permission: &str) -> (String, String) {
    let inv = invite(h, permission);
    let a = trusted(None);
    let p = proof(h, a, registration(&inv), key);
    let pending = ok(h, a, "auth_finish", p);
    assert_eq!(pending["status"], "pending");
    assert!(pending.get("session").is_none() && pending.get("recovery_code").is_none());
    let approved = ok(
        h,
        OWNER,
        "admin_approve",
        json!({"id":inv["id"],"confirmation":pending["confirmation"]}),
    );
    (approved["id"].as_str().unwrap().to_owned(), sign_in(h, key))
}
fn grant(h: &mut Hub, room: &V, id: &str, p: &str) {
    ok(
        h,
        OWNER,
        "admin_grant",
        json!({"room_id":room,"id":id,"permission":p}),
    );
}
fn room(h: &mut Hub, name: &str, open: bool) -> V {
    let mut args = json!({"name":name,"client_room_id":name});
    if open {
        args["visibility"] = json!("open");
    }
    let r = ok(h, OWNER, "chat_create_room", args);
    assert_eq!(r["visibility"], if open { "open" } else { "private" });
    r["id"].clone()
}
fn post(r: &V, body: &str) -> V {
    json!({"room_id":r,"client_msg_id":body,"body":body,"epoch":0})
}
fn file_post(r: &V, body: &str) -> V {
    let png = STANDARD.encode(include_bytes!("../web/favicon-32.png"));
    let mut p = post(r, body);
    p["attachments"] = json!([{"name":"image.png","mime":"image/png","data_base64":png,
        "thumbnail":{"mime":"image/png","data_base64":png}}]);
    p
}

#[test]
fn setup_bound_to_origin_time_current_operator_ticket_and_one_lookup() {
    let h = &mut hub(":memory:");
    let first = prepare(h);
    let a = trusted(None);
    let wrong_origin = Auth::Ceremony {
        bucket: "test",
        origin: "http://localhost:4318",
        setup_hash: None,
        setup_expires: 0,
        session: None,
        browser: None,
        owner_only: false,
    };
    denied(h, wrong_origin, "auth_begin", first.clone(), "UNAUTHORIZED");
    let stale = proof(h, a, first.clone(), "stale");
    let second = prepare(h);
    denied(h, a, "auth_finish", stale, "UNAUTHORIZED");
    denied(h, a, "auth_begin", first, "UNAUTHORIZED");
    assert_eq!(
        call(h, a, "auth_begin", second.clone(), NOW + 600).status,
        401
    );
    let real = proof(h, a, second.clone(), "key");
    denied(
        h,
        a,
        "auth_lookup",
        json!({"ticket":real["ticket"],"id":"key"}),
        "UNAUTHORIZED",
    );
    denied(h, wrong_origin, "auth_finish", real.clone(), "UNAUTHORIZED");
    let alt = proof(h, a, second, "alternative");
    let mut mismatch = real.clone();
    mismatch["stamp"] = alt["stamp"].clone();
    denied(h, a, "auth_finish", mismatch, "UNAUTHORIZED");
    assert_eq!(
        call(h, a, "auth_finish", real.clone(), NOW + 300).status,
        401
    );
    let created = ok(h, a, "auth_finish", real.clone());
    assert_eq!(created["status"], "signed_in");
    denied(h, a, "auth_finish", real, "UNAUTHORIZED");
    denied(h, a, "auth_finish", alt, "UNAUTHORIZED");
    denied(
        h,
        OWNER,
        "admin_setup",
        json!({"origin":ORIGIN}),
        "CONFLICT",
    );
    let own = Auth::Session(created["session"].as_str().unwrap());
    denied(h, own, "admin_setup", json!({"origin":ORIGIN}), "NOT_FOUND");
    denied(
        h,
        own,
        "login",
        json!({"secret":"local test key"}),
        "NOT_FOUND",
    );
    assert_eq!(ok(h, own, "chat_whoami", json!({}))["role"], "owner");
    assert_eq!(
        call(h, own, "chat_whoami", json!({}), NOW + SESSION_TTL).status,
        401
    );
}

#[test]
fn owner_setup_names_come_from_the_begun_locale_and_only_commit_with_a_valid_passkey() {
    for (locale, name) in [
        (json!("en"), "owner"),
        (json!("ja"), "オーナー"),
        (json!("zh-Hans"), "所有者"),
        (json!("zh-Hant"), "擁有者"),
        (json!("es"), "Propietario"),
        (json!("pt-BR"), "Proprietário"),
        (V::Null, "owner"),
        (json!("ko"), "owner"),
        (json!({"locale":"ja"}), "owner"),
        (json!("__proto__"), "owner"),
    ] {
        let h = &mut hub(":memory:");
        let a = trusted(None);
        let mut args = prepare(h);
        if !locale.is_null() {
            args["locale"] = locale;
        }
        let prior = ok(h, OWNER, "chat_whoami", json!({}));
        assert_eq!(prior["handle"], "boss");
        let begun = ok(h, a, "auth_begin", args.clone());
        assert_eq!(begun["display_name"], name);
        assert_eq!(ok(h, OWNER, "chat_whoami", json!({})), prior);
        let mut claim = proof(h, a, args, "first");
        let mut invalid = claim.clone();
        invalid["stamp"] = json!("forged");
        denied(h, a, "auth_finish", invalid, "UNAUTHORIZED");
        assert_eq!(ok(h, OWNER, "chat_whoami", json!({})), prior);
        claim["locale"] = json!("ja");
        claim["display_name"] = json!("Untrusted finish field");
        let result = ok(h, a, "auth_finish", claim);
        let signed = Auth::Session(result["session"].as_str().unwrap());
        let profile = ok(h, signed, "chat_whoami", json!({}));
        assert_eq!(profile["id"], "boss");
        assert_eq!(profile["handle"], "owner");
        assert_eq!(profile["display_name"], name);

        let room = room(h, "Test", true);
        let mut message = post(&room, "@owner hi");
        message["mentions"] = json!(["boss"]);
        let wrote = ok(h, signed, "chat_send", message);
        assert_eq!(wrote["author"]["id"], "boss");
        assert_eq!(wrote["author"]["handle"], "owner");
        assert_eq!(wrote["mentions"], json!(["boss"]));
        assert_eq!(wrote["mention_handles"], json!({"boss":"owner"}));
        denied(
            h,
            OWNER,
            "admin_add",
            json!({"id":"owner","display_name":"Agent"}),
            "CONFLICT",
        );
    }
}

#[test]
fn owner_setup_accepts_an_explicit_validated_name_without_following_the_locale() {
    let h = &mut hub(":memory:");
    let a = trusted(None);
    let mut args = prepare(h);
    args["locale"] = json!("es");
    for bad in [
        json!(" "),
        json!("\u{200b}"),
        json!("line\nbreak"),
        json!("bidi\u{202e}"),
        json!(24),
    ] {
        args["display_name"] = bad;
        denied(h, a, "auth_begin", args.clone(), "INVALID_INPUT");
    }
    args["display_name"] = json!("界".repeat(81));
    denied(h, a, "auth_begin", args.clone(), "TOO_LONG");
    args["display_name"] = json!("  円卓のナナ  ");
    let begun = ok(h, a, "auth_begin", args.clone());
    assert_eq!(begun["display_name"], "円卓のナナ");
    let mut complete = proof(h, a, args, "named-first");
    complete["display_name"] = json!("Different name");
    complete["locale"] = json!("ja");
    let result = ok(h, a, "auth_finish", complete);
    let profile = ok(
        h,
        Auth::Session(result["session"].as_str().unwrap()),
        "chat_whoami",
        json!({}),
    );
    assert_eq!(profile["display_name"], "円卓のナナ");
    assert_eq!(profile["handle"], "owner");
}

#[test]
fn owner_recovery_and_secondary_passkeys_leave_the_existing_profile_alone() {
    let h = &mut hub(":memory:");
    let first = owner(h);
    let session = first["session"].as_str().unwrap();
    let profile = ok(h, Auth::Session(session), "chat_whoami", json!({}));
    let renamed = ok(
        h,
        Auth::Session(session),
        "my_profile",
        json!({
            "viewer":profile,"expected_display_name":"owner","expected_handle":"owner",
            "display_name":"Custom owner name","handle":"boss"
        }),
    );
    assert_eq!(renamed["handle"], "boss");
    let a = trusted(Some(session));
    let add = json!({"mode":"add","locale":"pt-BR"});
    assert_eq!(
        ok(h, a, "auth_begin", add.clone())["display_name"],
        renamed["display_name"]
    );
    let backup = proof(h, a, add, "backup-key");
    let added = ok(h, a, "auth_finish", backup);
    let current = Auth::Session(added["session"].as_str().unwrap());
    let got = ok(h, current, "chat_whoami", json!({}));
    assert_eq!(got["display_name"], renamed["display_name"]);
    assert_eq!(got["handle"], renamed["handle"]);
    let recover = json!({"mode":"recover","token":first["recovery_code"],"locale":"ja"});
    let no_session = trusted(None);
    assert_eq!(
        ok(h, no_session, "auth_begin", recover.clone())["display_name"],
        renamed["display_name"]
    );
    let next = proof(h, no_session, recover, "recovery-key");
    let confirmed = ok(h, no_session, "auth_finish", next);
    let got = ok(
        h,
        Auth::Session(confirmed["session"].as_str().unwrap()),
        "chat_whoami",
        json!({}),
    );
    assert_eq!(got["display_name"], renamed["display_name"]);
    assert_eq!(got["handle"], renamed["handle"]);
    assert_eq!(got["id"], "boss");
}

#[test]
fn owner_setup_never_takes_a_legacy_identity_or_retired_alias() {
    let h = &mut hub(":memory:");
    h.conn.execute_batch(
        "INSERT INTO identities(id,display_name,role,kind,created_at) VALUES('owner','Existing agent','agent','other',0);
         INSERT INTO membership(id,role,permission,since_seq) VALUES('owner','agent','write',0);"
    ).unwrap();
    let created = owner(h);
    let who = Auth::Session(created["session"].as_str().unwrap());
    let profile = ok(h, who, "chat_whoami", json!({}));
    assert_eq!(profile["handle"], "boss");
    let rotated = ok(h, OWNER, "admin_rotate", json!({"id":"owner"}));
    let bot = Auth::Agent(rotated["token"].as_str().unwrap());
    assert_eq!(
        ok(h, bot, "chat_whoami", json!({}))["display_name"],
        "Existing agent"
    );

    let h = &mut hub(":memory:");
    let (id, member_session) = member(h, "legacy-member", "write");
    h.conn
        .execute("INSERT INTO user_handles VALUES('owner',?,0)", [&id])
        .unwrap();
    let enrolled = owner(h);
    let who = Auth::Session(enrolled["session"].as_str().unwrap());
    assert_eq!(ok(h, who, "chat_whoami", json!({}))["handle"], "boss");
    let guest = Auth::Session(&member_session);
    let profile = ok(h, guest, "chat_whoami", json!({}));
    let result = ok(
        h,
        guest,
        "my_profile",
        json!({"viewer":profile,"handle":"owner","display_name":"Rin",
        "expected_handle":id,"expected_display_name":"Rin"}),
    );
    assert_eq!(result["handle"], "owner");
    assert_eq!(result["id"], id);
}

#[test]
fn concurrent_first_enrollment_commits_only_one_owner_across_connections() {
    let path = std::env::temp_dir().join(format!("rclv-{}.sqlite", native::random().unwrap()));
    let file = path.to_str().unwrap();
    let mut h = hub(file);
    let args = prepare(&mut h);
    let a = trusted(None);
    let p1 = proof(&mut h, a, args.clone(), "first");
    let p2 = proof(&mut h, a, args, "second");
    let gate = Arc::new(Barrier::new(2));
    let workers = [p1, p2].map(|p| {
        let start = gate.clone();
        let mut db = hub(file);
        thread::spawn(move || {
            start.wait();
            call(&mut db, trusted(None), "auth_finish", p, NOW).status
        })
    });
    let mut results = workers.map(|w| w.join().unwrap());
    results.sort();
    assert_eq!(results, [200, 401]);
    for table in ["passkeys", "browser_sessions"] {
        assert_eq!(
            h.conn
                .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| row
                    .get::<_, i64>(0))
                .unwrap(),
            1
        );
    }
    drop(h);
    std::fs::remove_file(path).unwrap();
}

#[test]
fn worker_setup_capability_and_recovery_rotate_keys_and_all_old_owner_sessions() {
    let h = &mut hub(":memory:");
    let raw = native::random().unwrap();
    let digest = hash(&raw);
    let a = Auth::Ceremony {
        bucket: "web",
        origin: "https://chat.test",
        setup_hash: Some(&digest),
        setup_expires: NOW + 600,
        session: None,
        browser: None,
        owner_only: false,
    };
    let args = json!({"mode":"setup","token":raw});
    assert_eq!(
        call(h, a, "auth_begin", args.clone(), NOW + 600).status,
        401
    );
    let request = proof(h, a, args.clone(), "owner");
    let first = ok(h, a, "auth_finish", request);
    denied(h, a, "auth_begin", args, "UNAUTHORIZED");
    let second = proof(h, a, json!({"mode":"login"}), "owner");
    let second = ok(h, a, "auth_finish", second);
    let old_login = proof(h, a, json!({"mode":"login"}), "owner");
    let recover = json!({"mode":"recover","token":first["recovery_code"]});
    let p = proof(h, a, recover.clone(), "new");
    let race = proof(h, a, recover.clone(), "late");
    let current = ok(h, a, "auth_finish", p);
    assert_ne!(current["recovery_code"], first["recovery_code"]);
    denied(h, a, "auth_finish", race, "UNAUTHORIZED");
    denied(h, a, "auth_begin", recover, "UNAUTHORIZED");
    denied(h, a, "auth_finish", old_login, "UNAUTHORIZED");
    for session in [first["session"].as_str(), second["session"].as_str()] {
        denied(
            h,
            Auth::Session(session.unwrap()),
            "chat_list_rooms",
            json!({}),
            "UNAUTHORIZED",
        );
    }
    let keys = ok(
        h,
        Auth::Session(current["session"].as_str().unwrap()),
        "my_passkeys",
        json!({}),
    );
    assert_eq!(keys.as_array().unwrap().len(), 1);
    assert_eq!(keys[0]["id"], "new");
}

#[test]
fn old_session_can_confirm_one_passkey_addition_without_refreshing_other_actions() {
    let h = &mut hub(":memory:");
    let original = owner(h);
    let initial = trusted(original["session"].as_str());
    let backup = proof(h, initial, json!({"mode":"add"}), "old-spare");
    ok(h, initial, "auth_finish", backup);
    let old = sign_in(h, "owner");
    let a = trusted(Some(&old));
    let alternate = sign_in(h, "owner");
    let alias = trusted(Some(&alternate));
    let (_, other) = member(h, "other-person", "read");
    let stranger = trusted(Some(&other));
    let wrong_origin = Auth::Ceremony {
        bucket: "test",
        origin: "https://different.example",
        setup_hash: None,
        setup_expires: 0,
        session: Some(&old),
        browser: None,
        owner_only: false,
    };
    let sessions = |h: &Hub| {
        let mut statement = h
            .conn
            .prepare("SELECT passkey_id,created_at,expires FROM browser_sessions ORDER BY hash")
            .unwrap();
        statement
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, i64>(2)?,
                ))
            })
            .unwrap()
            .collect::<std::result::Result<Vec<_>, _>>()
            .unwrap()
    };
    let before = sessions(h);
    assert!(before
        .iter()
        .all(|(_, created, expiry)| *created == NOW && *expiry == NOW + SESSION_TTL));
    let now = NOW + 301;
    let confirmation = || json!({"mode":"confirm_add"});
    let expired_add = || json!({"mode":"add"});
    let expired = call(h, a, "auth_begin", expired_add(), now);
    assert_eq!(expired.data["error"]["code"], "REAUTH_REQUIRED");
    assert_eq!(
        call(h, trusted(None), "auth_begin", confirmation(), now).status,
        401
    );

    let first = call(h, a, "auth_begin", confirmation(), now);
    assert_eq!(first.status, 200);
    assert!(first.data["user_id"].is_null());
    let bad = first.data["ticket"].clone();
    assert_eq!(
        call(
            h,
            a,
            "auth_stage",
            json!({"ticket":bad,"state":{"challenge":"first"}}),
            now
        )
        .status,
        200
    );
    let refused = call(
        h,
        a,
        "auth_lookup",
        json!({"ticket":bad,"id":"other-person"}),
        now,
    );
    assert_eq!(refused.data["error"]["code"], "FORBIDDEN");
    assert_eq!(
        call(h, a, "auth_lookup", json!({"ticket":bad,"id":"owner"}), now).status,
        401
    );

    let first = call(h, a, "auth_begin", confirmation(), now);
    assert_eq!(first.status, 200);
    let t = first.data["ticket"].clone();
    assert_eq!(
        call(
            h,
            a,
            "auth_stage",
            json!({"ticket":t,"state":{"challenge":"second"}}),
            now
        )
        .status,
        200
    );
    for auth in [alias, stranger, trusted(None), wrong_origin] {
        assert_eq!(
            call(
                h,
                auth,
                "auth_lookup",
                json!({"ticket":t,"id":"owner"}),
                now
            )
            .status,
            401
        );
    }
    let verified = call(h, a, "auth_lookup", json!({"ticket":t,"id":"owner"}), now);
    assert_eq!(verified.status, 200);
    assert_eq!(verified.data["mode"], "login"); // challenge must be verified as an assertion
    let proof = json!({"ticket":t,"id":"owner","credential":{"record":"owner"},"stamp":verified.data["stamp"]});
    assert_eq!(
        call(h, alias, "auth_finish", proof.clone(), now).status,
        401
    );
    let next = call(h, a, "auth_finish", proof.clone(), now);
    assert_eq!(next.status, 200);
    assert_eq!(next.data["status"], "add_ready");
    assert!(next.data.get("session").is_none());
    assert!(next.data.get("screen_key").is_none());
    assert!(next.data["credentials"]
        .as_array()
        .unwrap()
        .contains(&json!("owner")));
    assert!(next.data["credentials"]
        .as_array()
        .unwrap()
        .contains(&json!("old-spare")));
    assert_eq!(next.data["credentials"].as_array().unwrap().len(), 2);
    assert_eq!(sessions(h), before);
    assert_eq!(
        call(
            h,
            Auth::Session(&old),
            "remove_passkey",
            json!({"id":"old-spare"}),
            now
        )
        .data["error"]["code"],
        "REAUTH_REQUIRED"
    );
    assert_eq!(call(h, a, "auth_finish", proof, now).status, 401);
    assert_eq!(
        call(h, a, "auth_begin", expired_add(), now).data["error"]["code"],
        "REAUTH_REQUIRED"
    );
    assert_eq!(
        call(h, Auth::Session(&old), "chat_whoami", json!({}), now).status,
        200
    );

    let t = next.data["ticket"].clone();
    let state = json!({"ticket":t,"state":{"challenge":"register"}});
    assert_eq!(call(h, alias, "auth_stage", state.clone(), now).status, 401);
    assert_eq!(call(h, a, "auth_stage", state, now).status, 200);
    for auth in [alias, stranger, trusted(None), wrong_origin] {
        assert_eq!(
            call(
                h,
                auth,
                "auth_lookup",
                json!({"ticket":t,"id":"second"}),
                now
            )
            .status,
            401
        );
    }
    assert_eq!(
        call(
            h,
            a,
            "auth_lookup",
            json!({"ticket":t,"id":"second"}),
            now + 300
        )
        .status,
        401
    );
    let verified = call(h, a, "auth_lookup", json!({"ticket":t,"id":"second"}), now);
    assert_eq!(verified.status, 200);
    let proof = json!({"ticket":t,"id":"second","credential":{"record":"second"},"stamp":verified.data["stamp"]});
    assert_eq!(verified.data["mode"], "add");
    for auth in [alias, stranger, trusted(None), wrong_origin] {
        assert_eq!(call(h, auth, "auth_finish", proof.clone(), now).status, 401);
    }
    let finish = call(h, a, "auth_finish", proof.clone(), now);
    assert_eq!(finish.status, 200);
    assert_eq!(call(h, a, "auth_finish", proof, now).status, 401);
    let new = Auth::Session(finish.data["session"].as_str().unwrap());
    let keys = call(h, new, "my_passkeys", json!({}), now);
    assert_eq!(keys.status, 200);
    assert_eq!(keys.data.as_array().unwrap().len(), 3);
    assert_eq!(
        call(h, Auth::Session(&old), "chat_whoami", json!({}), now).status,
        401
    );
    // The other signed-in tab was not rekeyed or signed out.
    assert_eq!(
        call(h, Auth::Session(&alternate), "chat_whoami", json!({}), now).status,
        200
    );
}

#[test]
fn passkey_management_is_personal_recent_and_cannot_remove_last_key() {
    let h = &mut hub(":memory:");
    let start = owner(h);
    let token = start["session"].as_str().unwrap();
    let session = Auth::Session(token);
    let a = trusted(Some(token));
    denied(
        h,
        session,
        "remove_passkey",
        json!({"id":"owner"}),
        "CONFLICT",
    );
    let after = call(h, a, "auth_begin", json!({"mode":"add"}), NOW + 300);
    assert_eq!(after.data["error"]["code"], "REAUTH_REQUIRED");
    let add = proof(h, a, json!({"mode":"add"}), "second");
    let current = ok(h, a, "auth_finish", add);
    let fresh = Auth::Session(current["session"].as_str().unwrap());
    let list = ok(h, fresh, "my_passkeys", json!({}));
    assert_eq!(list.as_array().unwrap().len(), 2);
    assert_eq!(
        list.as_array()
            .unwrap()
            .iter()
            .find(|v| v["current"] == true)
            .unwrap()["id"],
        "second"
    );
    denied(h, session, "chat_whoami", json!({}), "UNAUTHORIZED");
    let (_, other) = member(h, "other", "write");
    let other = Auth::Session(&other);
    denied(
        h,
        fresh,
        "remove_passkey",
        json!({"id":"other"}),
        "NOT_FOUND",
    );
    denied(
        h,
        fresh,
        "remove_passkey",
        json!({"id":"second"}),
        "CONFLICT",
    );
    let stale = sign_in(h, "owner");
    ok(h, fresh, "remove_passkey", json!({"id":"owner"}));
    denied(
        h,
        Auth::Session(&stale),
        "chat_whoami",
        json!({}),
        "UNAUTHORIZED",
    );
    assert_eq!(ok(h, other, "my_passkeys", json!({}))[0]["id"], "other");
    let add = proof(
        h,
        trusted(current["session"].as_str()),
        json!({"mode":"add"}),
        "third",
    );
    ok(h, fresh, "logout", json!({}));
    denied(
        h,
        trusted(current["session"].as_str()),
        "auth_finish",
        add,
        "UNAUTHORIZED",
    );
}

#[test]
fn one_pending_claim_no_cookie_until_out_of_band_confirmation_and_passkey_login() {
    let h = &mut hub(":memory:");
    owner(h);
    let inv = invite(h, "read");
    let a = trusted(None);
    let claim = proof(h, a, registration(&inv), "member");
    let later = proof(h, a, registration(&inv), "later");
    let pending = ok(h, a, "auth_finish", claim);
    assert!(pending.get("session").is_none());
    assert!(pending.get("recovery_code").is_none());
    assert_eq!(pending["confirmation"].as_str().unwrap().len(), 6);
    denied(h, a, "auth_finish", later, "UNAUTHORIZED");
    denied(h, a, "auth_begin", registration(&inv), "UNAUTHORIZED");
    let access = ok(h, OWNER, "admin_access", json!({}));
    assert_eq!(access["invites"][0]["status"], "pending");
    for k in ["token", "confirmation", "credential", "credential_id"] {
        assert!(access["invites"][0].get(k).is_none());
    }
    assert_eq!(access["members"], json!([]));
    let ticket = stage(h, a, json!({"mode":"login"}));
    denied(
        h,
        a,
        "auth_lookup",
        json!({"ticket":ticket,"id":"member"}),
        "UNAUTHORIZED",
    );
    let approve = json!({"id":inv["id"],"confirmation":pending["confirmation"]});
    let approved = ok(h, OWNER, "admin_approve", approve.clone());
    assert_eq!(ok(h, OWNER, "chat_whoami", json!({}))["pending_count"], 0);
    denied(h, OWNER, "admin_approve", approve, "NOT_FOUND");
    let token = sign_in(h, "member");
    let actor = Auth::Session(&token);
    let who = ok(h, actor, "chat_whoami", json!({}));
    assert_eq!(who["role"], "member");
    assert_eq!(who["permission"], "read");
    assert_eq!(who["id"], approved["id"]);
    assert_eq!(ok(h, OWNER, "admin_agents", json!({})), json!([]));
    denied(
        h,
        OWNER,
        "admin_rotate",
        json!({"id":approved["id"]}),
        "NOT_FOUND",
    );
    denied(
        h,
        Auth::OwnerSession(&token),
        "chat_whoami",
        json!({}),
        "FORBIDDEN",
    );
    for op in [
        "admin_invite",
        "admin_approve",
        "admin_cancel_invite",
        "admin_control",
        "admin_export",
        "admin_access",
        "admin_grant",
        "admin_agents",
        "admin_search",
        "admin_add",
        "auth_finish",
    ] {
        denied(h, actor, op, json!({}), "FORBIDDEN");
    }
    let export = ok(h, OWNER, "admin_export", json!({})).to_string();
    for private in [
        inv["token"].as_str().unwrap(),
        &token,
        "credential",
        "confirmation",
        "passkey",
    ] {
        assert!(!export.contains(private));
    }
    let stale = proof(h, a, json!({"mode":"login"}), "member");
    ok(
        h,
        OWNER,
        "admin_member",
        json!({"id":who["id"],"permission":"none"}),
    );
    denied(h, actor, "chat_whoami", json!({}), "UNAUTHORIZED");
    denied(h, a, "auth_finish", stale, "UNAUTHORIZED");
    let (renewed, _) = member(h, "replacement", "read");
    assert_ne!(who["id"], renewed);
}

#[test]
fn inbox_counts_only_live_claims_and_never_identifies_them_to_members_or_agents() {
    let h = &mut hub(":memory:");
    let login = owner(h);
    let boss = Auth::Session(login["session"].as_str().unwrap());
    let (_, human) = member(h, "existing", "read");
    let ai = agent(h, "agent");
    let a = trusted(None);
    let inv = invite(h, "write");
    let _unused = invite(h, "read");
    assert_eq!(ok(h, boss, "chat_whoami", json!({}))["pending_count"], 0);
    let claim = proof(h, a, registration(&inv), "applicant");
    let pending = ok(h, a, "auth_finish", claim);
    let inbox = json!({"pending_only":true});
    for principal in [Auth::Session(&human), Auth::Agent(&ai)] {
        let who = ok(h, principal, "chat_whoami", json!({}));
        assert!(who.get("pending_count").is_none());
        denied(h, principal, "admin_access", inbox.clone(), "FORBIDDEN");
    }
    denied(
        h,
        boss,
        "admin_cancel_invite",
        json!({"id":inv["id"],"status":"issued"}),
        "NOT_FOUND",
    );
    assert_eq!(ok(h, boss, "chat_whoami", json!({}))["pending_count"], 1);
    assert_eq!(
        ok(h, boss, "admin_access", inbox.clone()),
        json!({"invites":[{"id":inv["id"],"display_name":"Rin","permission":"write",
            "expires":inv["expires"],"status":"pending","method":"code"}]})
    );
    ok(
        h,
        boss,
        "admin_cancel_invite",
        json!({"id":inv["id"],"status":"pending"}),
    );
    assert_eq!(ok(h, boss, "chat_whoami", json!({}))["pending_count"], 0);
    denied(
        h,
        boss,
        "admin_approve",
        json!({"id":inv["id"],"confirmation":pending["confirmation"]}),
        "NOT_FOUND",
    );
    let expiring = invite(h, "read");
    let claim = proof(h, a, registration(&expiring), "expiring");
    ok(h, a, "auth_finish", claim);
    assert_eq!(
        call(h, OWNER, "chat_whoami", json!({}), NOW + 86400).data["pending_count"],
        0
    );
    assert_eq!(
        call(h, OWNER, "admin_access", inbox, NOW + 86400).data,
        json!({"invites":[]})
    );
}

#[test]
fn cancellation_expiry_and_five_mismatches_discard_enrollment() {
    let h = &mut hub(":memory:");
    let a = trusted(None);
    let inv = invite(h, "read");
    let claim = proof(h, a, registration(&inv), "key");
    ok(h, OWNER, "admin_cancel_invite", json!({"id":inv["id"]}));
    denied(h, a, "auth_finish", claim, "UNAUTHORIZED");
    let expired = invite(h, "read");
    assert_eq!(
        call(h, a, "auth_begin", registration(&expired), NOW + 86400).status,
        401
    );
    let inv = invite(h, "read");
    let claim = proof(h, a, registration(&inv), "member");
    let pending = ok(h, a, "auth_finish", claim);
    let mismatch = if pending["confirmation"] == "000000" {
        "111111"
    } else {
        "000000"
    };
    for _ in 0..5 {
        denied(
            h,
            OWNER,
            "admin_approve",
            json!({"id":inv["id"],"confirmation":mismatch}),
            "INVALID_INPUT",
        );
    }
    assert_eq!(ok(h, OWNER, "chat_whoami", json!({}))["pending_count"], 0);
    denied(
        h,
        OWNER,
        "admin_approve",
        json!({"id":inv["id"],"confirmation":pending["confirmation"]}),
        "NOT_FOUND",
    );
}

fn inaccessible(h: &mut Hub, actor: Auth, message: &V) {
    let seq = &message["seq"];
    for variant in ["original", "thumbnail"] {
        denied(
            h,
            actor,
            "chat_attachment",
            json!({"id":message["attachments"][0]["id"],"variant":variant}),
            "NOT_FOUND",
        );
    }
    denied(
        h,
        actor,
        "chat_react",
        json!({"seq":seq,"emoji":"👍","active":true,"epoch":0}),
        "NOT_FOUND",
    );
    denied(
        h,
        actor,
        "chat_reactions",
        json!({"seqs":[seq]}),
        "NOT_FOUND",
    );
}

#[test]
fn window_starts_at_approval_not_link_or_claim_with_no_old_reference_or_blob() {
    let h = &mut hub(":memory:");
    let r = room(h, "open", true);
    let private = room(h, "private", false);
    let inv = invite(h, "read");
    let a = trusted(None);
    let claim = proof(h, a, registration(&inv), "Rin");
    let pending = ok(h, a, "auth_finish", claim);
    let old = ok(h, OWNER, "chat_send", file_post(&r, "earlier"));
    let approved = ok(
        h,
        OWNER,
        "admin_approve",
        json!({"id":inv["id"],"confirmation":pending["confirmation"]}),
    );
    let id = approved["id"].as_str().unwrap();
    let token = sign_in(h, "Rin");
    let guest = Auth::Session(&token);
    let rooms = ok(h, guest, "chat_list_rooms", json!({}));
    assert_eq!(rooms.as_array().unwrap().len(), 1);
    assert_eq!(rooms[0]["last_seq"], 0);
    assert_eq!(rooms[0]["unread"], 0);
    assert_eq!(rooms[0]["can_write"], false);
    inaccessible(h, guest, &old);
    for op in ["chat_read", "chat_wait", "chat_participants"] {
        denied(
            h,
            guest,
            op,
            json!({"room_id":private,"after_seq":0}),
            "NOT_FOUND",
        );
    }
    denied(h, guest, "chat_send", post(&r, "read-only"), "FORBIDDEN");
    for field in ["reply_to", "quote_of"] {
        let mut p = post(&r, field);
        p[field] = old["seq"].clone();
        let msg = ok(h, OWNER, "chat_send", p);
        assert_eq!(msg["reference"]["body"], "earlier");
    }
    let hidden = ok(h, OWNER, "chat_send", file_post(&private, "hidden"));
    inaccessible(h, guest, &hidden);
    for (op, p) in [
        ("chat_read", json!({"room_id":r,"before_seq":20})),
        ("chat_read", json!({"room_id":r,"after_seq":0})),
        ("chat_wait", json!({"after_seq":0})),
        ("chat_read_updates", json!({"since_seq":0})),
        ("chat_search", json!({"query":"_"})),
    ] {
        let data = ok(h, guest, op, p);
        assert_eq!(data["messages"].as_array().unwrap().len(), 2);
        assert!(!data.to_string().contains("earlier"));
        for m in data["messages"].as_array().unwrap() {
            assert!(m["reference"].is_null() && m["reply_to"].is_null() && m["quote_of"].is_null());
        }
        if op == "chat_read_updates" {
            assert_eq!(data["through_seq"], 3);
        }
    }
    let hits = ok(h, guest, "chat_search", json!({"query":"earlier"}));
    assert_eq!(hits["messages"], json!([]));
    denied(
        h,
        guest,
        "chat_react",
        json!({"seq":2,"emoji":"👍","active":true}),
        "FORBIDDEN",
    );
    denied(
        h,
        guest,
        "owner_mark",
        json!({"room_id":r,"up_to_seq":1}),
        "NOT_FOUND",
    );
    ok(h, guest, "owner_mark", json!({"room_id":r,"up_to_seq":2}));
    assert_eq!(ok(h, guest, "chat_list_rooms", json!({}))[0]["unread"], 1);
    grant(h, &r, id, "write");
    denied(
        h,
        guest,
        "chat_send",
        json!({"room_id":r,"client_msg_id":"bad","quote_of":1}),
        "NOT_FOUND",
    );
    let own = ok(h, guest, "chat_send", post(&r, "new"));
    assert_eq!(own["author"]["id"], id);
    ok(
        h,
        guest,
        "chat_react",
        json!({"seq":2,"emoji":"👍","active":true}),
    );
    grant(h, &private, id, "read");
    inaccessible(h, guest, &hidden);
    assert_eq!(
        ok(h, guest, "chat_read", json!({"room_id":private}))["messages"],
        json!([])
    );
    let visible = ok(h, OWNER, "chat_send", file_post(&private, "current"));
    ok(
        h,
        guest,
        "chat_attachment",
        json!({"id":visible["attachments"][0]["id"],"variant":"thumbnail"}),
    );
    grant(h, &private, id, "none");
    inaccessible(h, guest, &visible);
    grant(h, &private, id, "write");
    inaccessible(h, guest, &visible);
    assert_eq!(
        ok(h, guest, "chat_read", json!({"room_id":private}))["messages"],
        json!([])
    );
    grant(h, &r, id, "none");
    grant(h, &r, id, "write");
    denied(h, guest, "chat_send", post(&r, "new"), "CONFLICT");
    assert_eq!(
        ok(h, guest, "chat_read_updates", json!({}))["messages"],
        json!([])
    );
}

fn agent(h: &mut Hub, id: &str) -> String {
    ok(h, OWNER, "admin_add", json!({"id":id,"display_name":id}))["token"]
        .as_str()
        .unwrap()
        .into()
}

#[test]
fn agent_membership_limits_mentions_waits_receipts_and_repeated_sends() {
    let h = &mut hub(":memory:");
    let bot = agent(h, "north");
    let bot = Auth::Agent(&bot);
    let guest = agent(h, "south");
    let other = Auth::Agent(&guest);
    let args = json!({"name":"notes","client_room_id":"n","epoch":0});
    let r = ok(h, bot, "chat_create_room", args.clone())["id"].clone();
    let photo = json!({"mime":"image/png","data_base64":STANDARD.encode(include_bytes!("../web/favicon-32.png")),"epoch":0});
    ok(h, bot, "chat_set_avatar", photo);
    denied(h, other, "chat_avatar", json!({"id":"north"}), "NOT_FOUND");
    denied(h, other, "chat_read", json!({"room_id":r}), "NOT_FOUND");
    assert_eq!(ok(h, other, "chat_list_rooms", json!({})), json!([]));
    let targets = ok(h, bot, "chat_participants", json!({"room_id":r}));
    assert_eq!(targets.as_array().unwrap().len(), 2);
    let mut mention = post(&r, "hello");
    mention["mentions"] = json!(["south"]);
    denied(h, bot, "chat_send", mention.clone(), "NOT_FOUND");
    let secret = ok(h, bot, "chat_send", file_post(&r, "private"));
    grant(h, &r, "south", "read");
    inaccessible(h, other, &secret);
    ok(h, bot, "chat_send", mention);
    let update = ok(h, other, "chat_read_updates", json!({}));
    assert_eq!(update["messages"].as_array().unwrap().len(), 1);
    ok(h, other, "chat_avatar", json!({"id":"north"}));
    denied(h, other, "chat_send", post(&r, "denied"), "FORBIDDEN");
    grant(h, &r, "south", "none");
    let ack = json!({"receipt":update["receipt"],"up_to_seq":update["next_since_seq"]});
    denied(h, other, "chat_mark_read", ack, "INVALID_INPUT");
    assert_eq!(
        ok(h, other, "chat_wait", json!({"after_seq":0}))["messages"],
        json!([])
    );
    denied(
        h,
        other,
        "chat_wait",
        json!({"room_id":r,"after_seq":0}),
        "NOT_FOUND",
    );
    grant(h, &r, "north", "none");
    denied(h, bot, "chat_create_room", args, "NOT_FOUND");
    denied(h, bot, "chat_send", file_post(&r, "private"), "NOT_FOUND");
    let shared = room(h, "open", true);
    ok(h, OWNER, "chat_send", post(&shared, "prior"));
    let new_token = agent(h, "new");
    let new_agent = Auth::Agent(&new_token);
    assert_eq!(
        ok(h, new_agent, "chat_read_updates", json!({}))["through_seq"],
        0
    );
    ok(h, OWNER, "chat_send", post(&shared, "first access"));
    ok(h, OWNER, "admin_revoke", json!({"id":"new"}));
    ok(h, OWNER, "chat_send", post(&shared, "gap"));
    let token = ok(h, OWNER, "admin_rotate", json!({"id":"new"}));
    let reactivated = Auth::Agent(token["token"].as_str().unwrap());
    assert_eq!(
        ok(h, reactivated, "chat_read_updates", json!({}))["through_seq"],
        0
    );
}

#[test]
fn old_rooms_are_owner_only_until_explicit_grant_even_after_restart() {
    let path = std::env::temp_dir().join(format!("rclv-{}.sqlite", native::random().unwrap()));
    let file = path.to_str().unwrap();
    let token = native::random().unwrap();
    let legacy = SCHEMA.split_once("-- Do not reinterpret").unwrap().0;
    {
        let conn = rusqlite::Connection::open(&path).unwrap();
        conn.execute_batch(legacy).unwrap();
        conn.execute("INSERT INTO identities(id,display_name,role,kind,token_hash,created_at) VALUES('a','A','agent','other',?,1)",[hash(&token)]).unwrap();
        conn.execute_batch("INSERT INTO rooms VALUES('r','Before','','a',1,'key',0);
          INSERT INTO messages(room_id,author_id,body,client_msg_id,created_at) VALUES ('r','a','private','one',1);
          INSERT INTO sessions VALUES('old',9999999999);").unwrap();
    }
    let actor = Auth::Agent(&token);
    {
        let h = &mut hub(file);
        assert_eq!(ok(h, actor, "chat_list_rooms", json!({})), json!([]));
        assert_eq!(
            ok(h, OWNER, "chat_list_rooms", json!({}))[0]["visibility"],
            "private"
        );
        assert_eq!(
            ok(h, OWNER, "admin_export", json!({}))["messages"][0]["body"],
            "private"
        );
        assert_eq!(
            h.conn
                .query_row("SELECT COUNT(*) FROM sessions", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            0
        );
        grant(h, &json!("r"), "a", "write");
        ok(h, OWNER, "chat_send", post(&json!("r"), "after"));
    }
    {
        let h = &mut hub(file);
        let read = ok(h, actor, "chat_read", json!({"room_id":"r"}));
        assert_eq!(read["messages"].as_array().unwrap().len(), 1);
        assert_eq!(read["messages"][0]["body"], "after");
    }
    std::fs::remove_file(path).unwrap();
}

#[test]
fn concurrent_logins_recheck_the_key_version_after_verification() {
    let h = &mut hub(":memory:");
    owner(h);
    let a = trusted(None);
    let first = proof(h, a, json!({"mode":"login"}), "owner");
    let stale = proof(h, a, json!({"mode":"login"}), "owner");
    ok(h, a, "auth_finish", first);
    denied(h, a, "auth_finish", stale, "UNAUTHORIZED");
}

#[test]
fn members_create_rooms_without_inheriting_owner_or_other_room_permissions() {
    let h = &mut hub(":memory:");
    let shared = room(h, "lobby", true);
    let private = room(h, "old", false);
    let (id, token) = member(h, "author", "read");
    let (_, other) = member(h, "peer", "read");
    let agent_token = agent(h, "bot");
    let author = Auth::Session(&token);
    let peer = Auth::Session(&other);
    let ai = Auth::Agent(&agent_token);
    ok(h, OWNER, "admin_control", json!({"paused":true}));
    // Pausing an agent must not prevent an approved person from making a room.
    denied(
        h,
        ai,
        "chat_create_room",
        json!({"client_room_id":"bot","name":"bot","epoch":1}),
        "PAUSED",
    );
    for visibility in ["open", "private"] {
        let mut request = json!({"client_room_id":visibility,"name":visibility});
        if visibility == "open" {
            request["visibility"] = json!("open");
        }
        let created = ok(h, author, "chat_create_room", request.clone());
        assert_eq!(created["visibility"], visibility);
        assert_eq!(created["created_by"], id);
        assert_eq!(created["can_write"], true);
        let r = &created["id"];
        let sent = ok(h, author, "chat_send", post(r, visibility));
        let query = json!({"room_id":r});
        assert_eq!(
            ok(h, OWNER, "chat_read", query.clone())["messages"][0],
            sent
        );
        if visibility == "private" {
            for viewer in [peer, ai] {
                denied(h, viewer, "chat_read", query.clone(), "NOT_FOUND");
            }
        } else {
            for viewer in [peer, ai] {
                assert_eq!(
                    ok(h, viewer, "chat_read", query.clone())["messages"][0],
                    sent
                );
            }
            denied(h, peer, "chat_send", post(r, "not mine"), "FORBIDDEN");
        }
        denied(
            h,
            author,
            "admin_grant",
            json!({"id":"bot","room_id":r,"permission":"write"}),
            "FORBIDDEN",
        );
        grant(h, r, &id, "read");
        let replay = ok(h, author, "chat_create_room", request.clone());
        assert_eq!(replay["can_write"], false);
        assert_eq!(replay["id"], *r);
        denied(
            h,
            author,
            "chat_send",
            post(r, "no longer allowed"),
            "FORBIDDEN",
        );
        grant(h, r, &id, "none");
        denied(h, author, "chat_create_room", request, "NOT_FOUND");
    }
    denied(
        h,
        author,
        "chat_send",
        post(&shared, "unchanged"),
        "FORBIDDEN",
    );
    denied(
        h,
        author,
        "chat_read",
        json!({"room_id":private}),
        "NOT_FOUND",
    );
    assert_eq!(
        ok(h, author, "chat_whoami", json!({}))["permission"],
        "read"
    );
    denied(
        h,
        author,
        "chat_create_room",
        json!({"client_room_id":"bad","name":"invalid","visibility":"public"}),
        "INVALID_INPUT",
    );
    ok(
        h,
        OWNER,
        "admin_member",
        json!({"id":id,"permission":"none"}),
    );
    denied(
        h,
        author,
        "chat_create_room",
        json!({"name":"absent","client_room_id":"other"}),
        "UNAUTHORIZED",
    );
}

#[path = "access/agent_name.rs"]
mod agent_name;
#[path = "access/deletion.rs"]
mod deletion;
#[path = "access/oidc.rs"]
mod oidc;
#[path = "access/user_profile.rs"]
mod user_profile;

#[test]
fn receipt_signals_are_idempotent_and_only_for_current_authors() {
    use rondclave::live::Signal;
    let h = &mut hub(":memory:");
    let root = owner(h);
    let (author, key) = member(h, "author", "write");
    let (_, bystander) = member(h, "bystander", "read");
    let r = room(h, "work", true);
    let msg = ok(h, Auth::Session(&key), "chat_send", post(&r, "note"));
    let token = root["session"].as_str().unwrap();
    let viewer = ok(h, Auth::Session(token), "chat_whoami", json!({}));
    let seen = json!({"room_id":r,"seqs":[msg["seq"],msg["seq"]],"cache":viewer});
    let reply = call(h, Auth::Session(token), "chat_seen", seen.clone(), NOW);
    assert_eq!(reply.data, json!({"counts":{}}));
    let event = reply.change.as_ref().unwrap();
    assert!(call(h, Auth::Session(token), "chat_seen", seen, NOW)
        .change
        .is_none());
    let subscriber = |key| h.observer(NOW).subscribe(key, false).unwrap();
    let sender = subscriber(&key);
    assert_eq!(
        h.observer(NOW).signal(&sender, event, false),
        Signal::Refresh
    );
    for sub in [subscriber(token), subscriber(&bystander)] {
        assert_eq!(h.observer(NOW).signal(&sub, event, false), Signal::Skip);
    }
    grant(h, &r, &author, "none");
    grant(h, &r, &author, "write");
    assert_eq!(h.observer(NOW).signal(&sender, event, false), Signal::Skip);
}

#[test]
fn live_recipient_policy_survives_rehydration_but_not_expiry_or_logout() {
    use rondclave::live::{Change, Signal, Subscriber};
    let h = &mut hub(":memory:");
    let own = owner(h);
    let owner = h
        .observer(NOW)
        .subscribe(own["session"].as_str().unwrap(), true)
        .unwrap();
    let (id, token) = member(h, "guest", "read");
    assert!(h.observer(NOW).subscribe(&token, true).is_err());
    let mut saved = json!(h.observer(NOW).subscribe(&token, false).unwrap());
    assert!(!saved.to_string().contains(&token));
    let guest: Subscriber = serde_json::from_value(saved.clone()).unwrap();
    saved["viewer"] = json!(owner.viewer);
    let forged: Subscriber = serde_json::from_value(saved).unwrap();
    let r = room(h, "secret", false);
    let note = call(h, OWNER, "chat_send", post(&r, "before"), NOW);
    let event = note.change.as_ref().unwrap();
    assert!(call(h, OWNER, "chat_send", post(&r, "before"), NOW)
        .change
        .is_none());
    assert_eq!(
        h.observer(NOW).signal(&owner, event, false),
        Signal::Refresh
    );
    assert_eq!(h.observer(NOW).signal(&guest, event, false), Signal::Skip);
    assert_eq!(h.observer(NOW).signal(&forged, event, false), Signal::Skip);
    grant(h, &r, &id, "read");
    assert_eq!(h.observer(NOW).signal(&guest, event, false), Signal::Skip);
    let after = call(h, OWNER, "chat_send", post(&r, "after"), NOW);
    let event = after.change.as_ref().unwrap();
    assert_eq!(h.observer(NOW).signal(&guest, event, true), Signal::Skip);
    assert_eq!(
        h.observer(NOW + SESSION_TTL - 1).signal(&guest, event, false),
        Signal::Refresh
    );
    assert_eq!(
        h.observer(NOW + SESSION_TTL).signal(&guest, event, false),
        Signal::Skip
    );
    assert_eq!(
        h.observer(NOW + SESSION_TTL)
            .signal(&guest, &Change::Sessions, false),
        Signal::Close
    );
    grant(h, &r, &id, "none");
    grant(h, &r, &id, "read");
    assert_eq!(h.observer(NOW).signal(&guest, event, false), Signal::Skip);
    let second = sign_in(h, "guest");
    let peer = h.observer(NOW).subscribe(&second, false).unwrap();
    let logout = call(h, Auth::Session(&token), "logout", json!({}), NOW);
    let event = logout.change.as_ref().unwrap();
    assert_eq!(h.observer(NOW).signal(&guest, event, false), Signal::Close);
    assert_eq!(h.observer(NOW).signal(&peer, event, false), Signal::Skip);
    assert_eq!(
        h.observer(NOW).signal(&peer, &Change::Control, false),
        Signal::Refresh
    );
}

#[path = "access/room_lifecycle.rs"]
mod room_lifecycle;

#[path = "access/return_lock.rs"]
mod return_lock;

#[path = "access/attachment_uploads.rs"]
mod attachment_uploads;

#[test]
fn room_editor_is_owner_only_and_cannot_regrant_a_stale_seat() {
    let h = &mut hub(":memory:");
    let private = room(h, "private", false);
    let lobby = room(h, "lobby", true);
    let (id, session) = member(h, "reader", "read");
    let agent = ok(
        h,
        OWNER,
        "admin_add",
        json!({"id":"ink","display_name":"Ink"}),
    );
    ok(
        h,
        OWNER,
        "admin_add",
        json!({"id":"former","display_name":"Former"}),
    );
    ok(h, OWNER, "admin_revoke", json!({"id":"former"}));
    invite(h, "write");
    grant(h, &private, "ink", "write");
    let query = json!({"room_id":private});
    let seats = ok(h, OWNER, "admin_access", query.clone());
    assert_eq!(
        seats,
        json!({"room_id":private,"seats":[
            {"id":id,"handle":id,"role":"member","display_name":"Rin","permission":"none"},
            {"id":"ink","handle":"ink","role":"agent","display_name":"Ink","permission":"write"}
        ]})
    );
    let open = ok(h, OWNER, "admin_access", json!({"room_id":lobby}));
    assert_eq!(open["seats"][0]["permission"], "read");
    grant(h, &private, &id, "read");
    for auth in [
        Auth::Session(&session),
        Auth::Agent(agent["token"].as_str().unwrap()),
    ] {
        denied(h, auth, "admin_access", query.clone(), "FORBIDDEN");
        denied(
            h,
            auth,
            "admin_grant",
            json!({"room_id":private,"id":id,"permission":"write"}),
            "FORBIDDEN",
        );
    }
    let edit = json!({"room_id":private,"id":id,"expected_permission":"read","permission":"write"});
    ok(h, OWNER, "admin_grant", edit.clone());
    grant(h, &private, &id, "none");
    denied(h, OWNER, "admin_grant", edit, "CONFLICT");
    assert_eq!(ok(h, OWNER, "admin_access", query.clone()), seats);
    assert_eq!(ok(h, OWNER, "admin_access", json!({"room_id":lobby})), open);
    ok(
        h,
        OWNER,
        "admin_archive_room",
        json!({"room_id":private,"expected_version":0,"archived":true}),
    );
    denied(h, OWNER, "admin_access", query, "NOT_FOUND");
    denied(
        h,
        OWNER,
        "admin_access",
        json!({"room_id":"unknown"}),
        "NOT_FOUND",
    );
    denied(
        h,
        OWNER,
        "admin_access",
        json!({"room_id":null}),
        "INVALID_INPUT",
    );
}

#[path = "access/management.rs"]
mod management;

#[path = "access/room_key.rs"]
mod room_key;

#[path = "access/browser_delta.rs"]
mod browser_delta;
