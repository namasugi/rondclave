use super::*;

fn issue(h: &mut Hub, browser: Auth, id: &str, room: &V, permission: &str, expected: &V) -> V {
    let k = ok(
        h,
        browser,
        "admin_issue_room_key",
        json!({"id":id,"room_id":room,"permission":permission,"expected_key_id":expected}),
    );
    assert!(rondclave::is_room_key(k["token"].as_str().unwrap()));
    k
}
fn key(k: &V) -> Auth<'_> {
    Auth::RoomAgent(k["token"].as_str().unwrap())
}

#[test]
fn room_key_only_owner_with_current_permission_and_fences_global_ops() {
    let h = &mut hub(":memory:");
    let o = owner(h);
    let browser = Auth::Session(o["session"].as_str().unwrap());
    let ordinary = agent(h, "ai-scoped");
    let ordinary = Auth::Agent(&ordinary);
    let human = member(h, "nonowner", "write");
    let private = room(h, "private", false);
    let outside = room(h, "other", false);
    let a = json!({"id":"ai-scoped","room_id":private,"permission":"write","expected_key_id":null});
    denied(h, browser, "admin_issue_room_key", a.clone(), "NOT_FOUND");
    grant(h, &private, "ai-scoped", "read");
    grant(h, &outside, "ai-scoped", "write");
    denied(h, browser, "admin_issue_room_key", a.clone(), "FORBIDDEN");
    denied(
        h,
        Auth::Session(&human.1),
        "admin_issue_room_key",
        a.clone(),
        "FORBIDDEN",
    );
    denied(h, ordinary, "admin_issue_room_key", a.clone(), "FORBIDDEN");
    denied(h, OWNER, "admin_issue_room_key", a.clone(), "FORBIDDEN");
    let rooms = ok(
        h,
        browser,
        "admin_room_key_rooms",
        json!({"id":"ai-scoped"}),
    );
    assert_eq!(rooms.as_array().unwrap().len(), 2);
    ok(
        h,
        browser,
        "admin_set_agent_management",
        json!({"id":"ai-scoped","enabled":true}),
    );
    let read_key = issue(h, browser, "ai-scoped", &private, "read", &V::Null);
    let limited = key(&read_key);
    let profile = ok(h, limited, "chat_whoami", json!({}));
    assert_eq!(profile["room_id"], private);
    assert_eq!(profile["scope"], "room");
    assert_eq!(profile["permission"], "read");
    assert_eq!(profile["role"], "agent");
    for field in [
        "management_enabled",
        "cursor",
        "inbox_supported",
        "generation",
        "pending_count",
    ] {
        assert!(profile.get(field).is_none(), "{field}");
    }
    let status = ok(
        h,
        browser,
        "admin_room_key",
        json!({"id":"ai-scoped","room_id":private}),
    );
    assert_eq!(status["key"], read_key["key"]);
    assert!(status.get("token").is_none());
    assert_eq!(
        h.conn
            .query_row("SELECT token_hash FROM room_agent_keys", [], |row| row
                .get::<_, String>(
                0
            ))
            .unwrap(),
        hash(read_key["token"].as_str().unwrap())
    );
    denied(
        h,
        Auth::Agent(read_key["token"].as_str().unwrap()),
        "chat_whoami",
        json!({}),
        "UNAUTHORIZED",
    );
    for op in [
        "chat_list_rooms",
        "chat_read_updates",
        "chat_mark_read",
        "chat_seen",
        "chat_set_name",
        "chat_set_avatar",
        "chat_create_room",
        "chat_search",
        "chat_upload",
        "my_profile",
        "inbox_claim",
        "manage_overview",
        "admin_room_key",
        "admin_grant",
        "admin_issue_room_key",
        "admin_inbox",
        "admin_export",
        "chat_pin_room",
        "chat_avatar",
    ] {
        denied(h, limited, op, json!({}), "FORBIDDEN");
    }
    let ordinary_rooms = ok(h, ordinary, "chat_list_rooms", json!({}));
    assert_eq!(ordinary_rooms.as_array().unwrap().len(), 2);
    assert_eq!(
        ok(h, ordinary, "chat_whoami", json!({}))["management_enabled"],
        true
    );
    denied(
        h,
        limited,
        "chat_wait",
        json!({"room_id":outside,"after_seq":0}),
        "NOT_FOUND",
    );
    denied(
        h,
        limited,
        "chat_read",
        json!({"room_id":outside}),
        "NOT_FOUND",
    );
    denied(
        h,
        limited,
        "chat_participants",
        json!({"room_id":outside}),
        "NOT_FOUND",
    );
    denied(
        h,
        limited,
        "chat_send",
        post(&private, "cannot post"),
        "FORBIDDEN",
    );
    denied(
        h,
        limited,
        "chat_react",
        json!({"seq":1,"emoji":"👍","active":true,"epoch":0}),
        "FORBIDDEN",
    );
    denied(
        h,
        limited,
        "chat_delete",
        json!({"seq":1,"epoch":0}),
        "FORBIDDEN",
    );
    assert_eq!(
        ok(h, limited, "chat_read", json!({}))["messages"],
        json!([])
    );
    assert!(
        ok(h, limited, "chat_participants", json!({"room_id":private}))
            .as_array()
            .unwrap()
            .iter()
            .all(|p| p["id"] != "outsider")
    );
}

#[test]
fn room_key_applies_history_boundary_nested_ids_and_retry_isolation() {
    let h = &mut hub(":memory:");
    let o = owner(h);
    let browser = Auth::Session(o["session"].as_str().unwrap());
    let a = agent(h, "ai-scoped");
    let ordinary = Auth::Agent(&a);
    let private = room(h, "private", false);
    let outside = room(h, "other", false);
    grant(h, &private, "ai-scoped", "write");
    grant(h, &outside, "ai-scoped", "write");
    let old = ok(h, OWNER, "chat_send", file_post(&private, "pre-key"));
    let k = issue(h, browser, "ai-scoped", &private, "write", &V::Null);
    let scoped = key(&k);
    let foreign = ok(h, OWNER, "chat_send", file_post(&outside, "other room"));
    let mut in_room = file_post(&private, "new message and old reply");
    in_room["reply_to"] = old["seq"].clone();
    let msg = ok(h, OWNER, "chat_send", in_room);
    let page = ok(h, scoped, "chat_read", json!({"room_id":private}));
    assert_eq!(page["messages"].as_array().unwrap().len(), 1);
    assert_eq!(page["messages"][0]["seq"], msg["seq"]);
    for field in ["reference", "quote_of", "reply_to"] {
        assert!(page["messages"][0][field].is_null());
    }
    let wait = ok(h, scoped, "chat_wait", json!({"after_seq":0,"timeout_s":0}));
    assert_eq!(wait["messages"][0]["seq"], msg["seq"]);
    let attach = |message: &V| json!({"id":message["attachments"][0]["id"]});
    for hidden in [&foreign, &old] {
        denied(h, scoped, "chat_attachment", attach(hidden), "NOT_FOUND");
        denied(
            h,
            scoped,
            "chat_reactions",
            json!({"seqs":[msg["seq"],hidden["seq"]]}),
            "NOT_FOUND",
        );
        denied(
            h,
            scoped,
            "chat_react",
            json!({"seq":hidden["seq"],"emoji":"👍","active":true,"epoch":0}),
            "NOT_FOUND",
        );
        denied(
            h,
            scoped,
            "chat_delete",
            json!({"seq":hidden["seq"],"epoch":0}),
            "NOT_FOUND",
        );
        for field in ["reply_to", "quote_of"] {
            let mut a = post(&private, "no hidden ref");
            a[field] = hidden["seq"].clone();
            denied(h, scoped, "chat_send", a, "NOT_FOUND");
        }
    }
    let file = ok(h, scoped, "chat_attachment", attach(&msg));
    assert!(file["data_base64"].is_string());
    let mut thumb = attach(&msg);
    thumb["variant"] = json!("thumbnail");
    assert!(ok(h, scoped, "chat_attachment", thumb)["data_base64"].is_string());
    ok(
        h,
        scoped,
        "chat_react",
        json!({"seq":msg["seq"],"emoji":"👍","active":true,"epoch":0}),
    );
    denied(
        h,
        scoped,
        "chat_delete",
        json!({"seq":msg["seq"],"epoch":0}),
        "FORBIDDEN",
    );
    let outsider = agent(h, "outsider");
    assert!(!outsider.is_empty());
    denied(
        h,
        scoped,
        "chat_send",
        json!({"room_id":private,"body":"check scope","client_msg_id":"mention","epoch":0,"mentions":["outsider"]}),
        "NOT_FOUND",
    );
    let body = post(&outside, "same client id");
    let regular = ok(h, ordinary, "chat_send", body);
    let mut body = post(&private, "same client id");
    body["reply_to"] = msg["seq"].clone();
    let sent = ok(h, scoped, "chat_send", body.clone());
    assert_ne!(sent["seq"], regular["seq"]);
    assert_eq!(sent["room_id"], private);
    assert_eq!(ok(h, scoped, "chat_send", body), sent);
    denied(
        h,
        scoped,
        "chat_send",
        post(&outside, "not in scope"),
        "NOT_FOUND",
    );
    ok(
        h,
        scoped,
        "chat_delete",
        json!({"seq":sent["seq"],"epoch":0}),
    );
    ok(h, OWNER, "admin_control", json!({"paused":true,"epoch":0}));
    denied(
        h,
        scoped,
        "chat_send",
        post(&private, "cannot while paused"),
        "PAUSED",
    );
    denied(h, scoped, "chat_wait", json!({"after_seq":0}), "PAUSED");
    assert_eq!(ok(h, scoped, "chat_whoami", json!({}))["paused"], true);
}

#[test]
fn room_key_replacement_permission_gap_archive_and_rotation_retire_only_affected_keys() {
    let h = &mut hub(":memory:");
    let o = owner(h);
    let browser = Auth::Session(o["session"].as_str().unwrap());
    let _a = agent(h, "ai-scoped");
    let room_a = room(h, "a", false);
    let room_b = room(h, "b", false);
    grant(h, &room_a, "ai-scoped", "write");
    grant(h, &room_b, "ai-scoped", "write");
    let a = issue(h, browser, "ai-scoped", &room_a, "write", &V::Null);
    let b = issue(h, browser, "ai-scoped", &room_b, "write", &V::Null);
    let new = issue(
        h,
        browser,
        "ai-scoped",
        &room_a,
        "write",
        &a["key"]["key_id"],
    );
    denied(h, key(&a), "chat_read", json!({}), "UNAUTHORIZED");
    denied(
        h,
        browser,
        "admin_revoke_room_key",
        json!({"id":"ai-scoped","room_id":room_a,"expected_key_id":a["key"]["key_id"]}),
        "CONFLICT",
    );
    ok(h, key(&new), "chat_read", json!({}));
    grant(h, &room_a, "ai-scoped", "read");
    denied(h, key(&new), "chat_read", json!({}), "UNAUTHORIZED");
    ok(h, key(&b), "chat_read", json!({}));
    grant(h, &room_a, "ai-scoped", "write");
    denied(h, key(&new), "chat_read", json!({}), "UNAUTHORIZED");
    let later = issue(h, browser, "ai-scoped", &room_a, "write", &V::Null);
    ok(
        h,
        OWNER,
        "admin_archive_room",
        json!({"room_id":room_a,"expected_version":0,"archived":true}),
    );
    denied(h, key(&later), "chat_read", json!({}), "UNAUTHORIZED");
    ok(h, key(&b), "chat_read", json!({}));
    ok(
        h,
        OWNER,
        "admin_archive_room",
        json!({"room_id":room_a,"expected_version":1,"archived":false}),
    );
    denied(h, key(&later), "chat_read", json!({}), "UNAUTHORIZED");
    ok(h, key(&b), "chat_read", json!({}));
    let latest = issue(h, browser, "ai-scoped", &room_a, "write", &V::Null);
    let revoked = ok(
        h,
        browser,
        "admin_revoke_room_key",
        json!({"id":"ai-scoped","room_id":room_a,"expected_key_id":latest["key"]["key_id"]}),
    );
    assert!(revoked["key"].is_null());
    denied(h, key(&latest), "chat_read", json!({}), "UNAUTHORIZED");
    ok(h, key(&b), "chat_read", json!({}));
    ok(h, OWNER, "admin_rotate", json!({"id":"ai-scoped"}));
    denied(h, key(&b), "chat_read", json!({}), "UNAUTHORIZED");
    let final_key = issue(h, browser, "ai-scoped", &room_b, "read", &V::Null);
    ok(h, OWNER, "admin_revoke", json!({"id":"ai-scoped"}));
    denied(h, key(&final_key), "chat_whoami", json!({}), "UNAUTHORIZED");
}

#[test]
fn older_code_authority_epoch_cannot_resurrect_a_stale_room_key() {
    let h = &mut hub(":memory:");
    let o = owner(h);
    let browser = Auth::Session(o["session"].as_str().unwrap());
    let _a = agent(h, "ai-scoped");
    let r = room(h, "a", false);
    grant(h, &r, "ai-scoped", "write");
    let k = issue(h, browser, "ai-scoped", &r, "write", &V::Null);
    // Model a membership mutation by an older deployed binary without the
    // key-retirement hook. Reading/regranting through current code fails closed.
    h.conn
        .execute(
            "UPDATE membership SET generation=generation+1 WHERE id='ai-scoped'",
            [],
        )
        .unwrap();
    denied(h, key(&k), "chat_whoami", json!({}), "UNAUTHORIZED");
    assert!(ok(
        h,
        browser,
        "admin_room_key",
        json!({"id":"ai-scoped","room_id":r})
    )["key"]
        .is_null());
    let latest = issue(h, browser, "ai-scoped", &r, "write", &V::Null);
    ok(h, key(&latest), "chat_whoami", json!({}));
    denied(h, key(&k), "chat_whoami", json!({}), "UNAUTHORIZED");
}

#[test]
fn room_key_repeated_post_check_ignores_invisible_own_text_but_preserves_idempotency() {
    let h = &mut hub(":memory:");
    let o = owner(h);
    let browser = Auth::Session(o["session"].as_str().unwrap());
    let ordinary = agent(h, "ai-scoped");
    let ordinary = Auth::Agent(&ordinary);
    let r = room(h, "private-boundary", false);
    grant(h, &r, "ai-scoped", "write");
    let post_with = |client_key: &str| json!({"room_id":r,"client_msg_id":client_key,"body":"Same text","epoch":0});
    let old = ok(h, ordinary, "chat_send", post_with("first-ordinary"));
    denied(
        h,
        ordinary,
        "chat_send",
        post_with("next-ordinary"),
        "INVALID_INPUT",
    );
    let k = issue(h, browser, "ai-scoped", &r, "write", &V::Null);
    let scoped = key(&k);
    assert_eq!(ok(h, scoped, "chat_read", json!({}))["messages"], json!([]));
    let body = post_with("first-scoped");
    let sent = ok(h, scoped, "chat_send", body.clone());
    assert_ne!(sent["seq"], old["seq"]);
    assert_eq!(ok(h, scoped, "chat_send", body), sent);
    denied(
        h,
        scoped,
        "chat_send",
        post_with("next-scoped"),
        "INVALID_INPUT",
    );
    let mut tamper = post_with("next-scoped");
    tamper["send_floor"] = sent["seq"].clone();
    tamper["body"] = json!("Ordinarily permitted text");
    denied(h, scoped, "chat_send", tamper, "INVALID_INPUT");
    assert_eq!(
        ok(h, ordinary, "chat_send", post_with("first-ordinary")),
        old
    );
}

#[test]
fn room_key_repeat_comparison_uses_its_visible_reference_projection() {
    let h = &mut hub(":memory:");
    let o = owner(h);
    let browser = Auth::Session(o["session"].as_str().unwrap());
    let ordinary = agent(h, "ai-scoped");
    let ordinary = Auth::Agent(&ordinary);
    let r = room(h, "reference-boundary", false);
    grant(h, &r, "ai-scoped", "write");
    let hidden = ok(h, OWNER, "chat_send", post(&r, "Reference before issuance"));
    let k = issue(h, browser, "ai-scoped", &r, "write", &V::Null);
    let scoped = key(&k);
    for field in ["reply_to", "quote_of"] {
        let mut input = post(&r, field);
        input[field] = hidden["seq"].clone();
        let original = ok(h, ordinary, "chat_send", input.clone());
        let seen = ok(h, scoped, "chat_read", json!({"limit":1}));
        assert_eq!(seen["messages"][0]["seq"], original["seq"]);
        for masked in ["reply_to", "quote_of", "reference"] {
            assert!(seen["messages"][0][masked].is_null());
        }
        let mut repeat = post(&r, field);
        repeat["client_msg_id"] = json!(format!("no-reference-{field}"));
        let denied = call(h, scoped, "chat_send", repeat, NOW);
        assert_eq!(denied.data["error"]["message"], "Repeated post");
        assert_eq!(ok(h, ordinary, "chat_send", input), original);
    }
    let visible = ok(h, OWNER, "chat_send", post(&r, "Visible target"));
    let mut input = post(&r, "Visible reply head");
    input["reply_to"] = visible["seq"].clone();
    let reply = ok(h, ordinary, "chat_send", input.clone());
    assert_eq!(
        ok(h, scoped, "chat_read", json!({"limit":1}))["messages"][0]["reply_to"],
        visible["seq"]
    );
    input["client_msg_id"] = json!("distinct-visible-projection");
    input.as_object_mut().unwrap().remove("reply_to");
    assert_ne!(ok(h, scoped, "chat_send", input)["seq"], reply["seq"]);
}
