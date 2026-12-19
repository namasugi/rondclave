//! The browser gets at most an ephemeral proof in addition to its HttpOnly cookie.
use super::*;

fn viewer(h: &mut Hub, a: Auth) -> V {
    let person = ok(h, a, "chat_whoami", json!({}));
    json!({"id":person["id"],"role":person["role"],"generation":person["generation"]})
}

fn protect(h: &mut Hub, token: &str) -> String {
    let a = Auth::Session(token);
    let who = viewer(h, a);
    let result = ok(h, a, "session_lock", json!({"enabled":true,"viewer":who}));
    assert_eq!(result["locked"], true);
    let key = result["screen_key"].as_str().unwrap();
    assert_eq!(key.len(), 64);
    assert!(key != token);
    format!("{token}{key}")
}

#[test]
fn opt_in_is_scoped_to_one_session_and_does_not_extend_it() {
    let h = &mut hub(":memory:");
    let first = owner(h);
    assert!(first.get("screen_key").is_none());
    let token = first["session"].as_str().unwrap();
    let other = sign_in(h, "owner");
    let guarded = protect(h, token);
    let auth = Auth::Session(&guarded);
    let who = viewer(h, auth);
    assert_eq!(who, viewer(h, Auth::Session(&other)));
    let mixed = format!("{}{}", other, &guarded[64..]);
    for stale in [token, &mixed] {
        denied(
            h,
            Auth::Session(stale),
            "chat_whoami",
            json!({}),
            "UNAUTHORIZED",
        );
        denied(
            h,
            Auth::Session(stale),
            "session_lock",
            json!({"enabled":false,"viewer":who}),
            "UNAUTHORIZED",
        );
        denied(
            h,
            trusted(Some(stale)),
            "auth_begin",
            json!({"mode":"add"}),
            "UNAUTHORIZED",
        );
    }
    let wrong = json!({"enabled":false,"viewer":{"id":who["id"],"role":"member","generation":who["generation"]}});
    denied(h, auth, "session_lock", wrong, "UNAUTHORIZED");
    let result = ok(
        h,
        auth,
        "session_lock",
        json!({"enabled":false,"viewer":who}),
    );
    assert_eq!(result, json!({"locked":false}));
    denied(h, auth, "chat_whoami", json!({}), "UNAUTHORIZED");
    let second = protect(h, token);
    assert!(guarded != second);
    denied(h, auth, "chat_whoami", json!({}), "UNAUTHORIZED");
    assert_eq!(
        call(
            h,
            Auth::Session(&second),
            "chat_whoami",
            json!({}),
            NOW + SESSION_TTL
        )
        .status,
        401
    );
    assert!(h.observer(NOW + SESSION_TTL).subscribe(token, false).is_err());
}

#[test]
fn verified_reentry_rotates_proof_and_logout_removes_both_lookups() {
    let h = &mut hub(":memory:");
    let start = prepare(h);
    let mut p = proof(h, trusted(None), start, "owner");
    p["lock_on_return"] = json!(true);
    let current = ok(h, trusted(None), "auth_finish", p);
    let first = current["session"].as_str().unwrap();
    let protected = format!("{}{}", first, current["screen_key"].as_str().unwrap());
    assert!(h.observer(NOW).subscribe(first, false).is_ok());
    denied(
        h,
        Auth::Session(first),
        "chat_whoami",
        json!({}),
        "UNAUTHORIZED",
    );
    let a = trusted(Some(first));
    let mut proof = proof(h, a, json!({"mode":"login"}), "owner");
    proof["lock_on_return"] = json!(true);
    let result = ok(h, a, "auth_finish", proof);
    let cookie = result["session"].as_str().unwrap();
    let session = format!("{}{}", cookie, result["screen_key"].as_str().unwrap());
    for stale in [first, &protected, cookie] {
        denied(
            h,
            Auth::Session(stale),
            "my_passkeys",
            json!({}),
            "UNAUTHORIZED",
        );
    }
    assert!(h.observer(NOW).subscribe(first, false).is_err());
    assert!(h.observer(NOW).subscribe(cookie, false).is_ok());
    ok(h, Auth::Session(&session), "logout", json!({}));
    assert!(h.observer(NOW).subscribe(cookie, false).is_err());
    denied(
        h,
        Auth::Session(&session),
        "chat_whoami",
        json!({}),
        "UNAUTHORIZED",
    );
    assert_eq!(
        h.conn
            .query_row("SELECT COUNT(*) FROM browser_stream_keys", [], |row| row
                .get::<_, i64>(0))
            .unwrap(),
        0
    );
}

#[test]
fn cached_pages_include_reactions_and_tombstones_and_never_cross_a_grant() {
    let h = &mut hub(":memory:");
    let root = owner(h);
    let r = room(h, "private", false);
    let (id, session) = member(h, "reader", "read");
    grant(h, &r, &id, "read");
    let guarded = protect(h, &session);
    let a = Auth::Session(&guarded);
    let who = viewer(h, a);
    let sent = ok(h, OWNER, "chat_send", file_post(&r, "one"));
    let seq = &sent["seq"];
    let file = &sent["attachments"][0];
    let mut args = json!({"room_id":r,"cache":who});
    let initial = ok(h, a, "chat_read", args.clone());
    assert!(initial["revision"].is_string());
    args["cache"]["revision"] = initial["revision"].clone();
    let hit = ok(h, a, "chat_read", args.clone());
    assert_eq!(
        hit,
        json!({"not_modified":true,"revision":initial["revision"]})
    );
    denied(
        h,
        Auth::Session(root["session"].as_str().unwrap()),
        "chat_read",
        args.clone(),
        "UNAUTHORIZED",
    );
    ok(
        h,
        OWNER,
        "chat_react",
        json!({"seq":seq,"emoji":"👍","active":true}),
    );
    let update = ok(h, a, "chat_read", args.clone());
    assert_ne!(initial["revision"], update["revision"]);
    assert!(update["messages"].is_array());
    args["cache"]["revision"] = update["revision"].clone();
    for thumbnail in [false, true] {
        let mut get = json!({"id":file["id"],"cache":who});
        if thumbnail {
            get["variant"] = json!("thumbnail");
        }
        let bytes = ok(h, a, "chat_attachment", get.clone());
        assert!(bytes["data_base64"].is_string());
        get["cache"]["revision"] = bytes["sha256"].clone();
        let found = ok(h, a, "chat_attachment", get.clone());
        assert_eq!(found["not_modified"], true);
        assert!(found.get("data_base64").is_none());
        get["cache"]["revision"] = json!("bogus");
        denied(h, a, "chat_attachment", get, "CONFLICT");
    }
    let attachment = json!({"id":file["id"],"cache":{"revision":file["sha256"],"id":id,"role":who["role"],"generation":who["generation"]}});
    grant(h, &r, &id, "none");
    for perm in [false, true] {
        if perm {
            grant(h, &r, &id, "read");
        }
        denied(h, a, "chat_read", args.clone(), "ACCESS_CHANGED");
        denied(
            h,
            a,
            "chat_attachment",
            attachment.clone(),
            "ACCESS_CHANGED",
        );
        let who = viewer(h, a);
        denied(
            h,
            a,
            "chat_attachment",
            json!({"id":file["id"],"cache":who}),
            "NOT_FOUND",
        );
    }
    let owner_auth = Auth::Session(root["session"].as_str().unwrap());
    let info = viewer(h, owner_auth);
    let mut read = json!({"room_id":r,"cache":info});
    let before = ok(h, owner_auth, "chat_read", read.clone());
    read["cache"]["revision"] = before["revision"].clone();
    ok(h, OWNER, "chat_delete", json!({"seq":seq}));
    let deleted = ok(h, owner_auth, "chat_read", read);
    assert_ne!(deleted["revision"], before["revision"]);
    assert_eq!(deleted["messages"][0]["kind"], "deleted");
    denied(
        h,
        owner_auth,
        "chat_attachment",
        json!({"id":file["id"],"cache":info}),
        "NOT_FOUND",
    );
}
