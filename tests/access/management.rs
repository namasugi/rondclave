use super::*;

fn enable(h: &mut Hub, owner_token: &str, id: &str) {
    assert_eq!(
        ok(
            h,
            Auth::Session(owner_token),
            "admin_set_agent_management",
            json!({"id":id,"enabled":true})
        )["enabled"],
        true
    );
}
fn approve_management(h: &mut Hub, session: Auth, id: &V) -> V {
    ok(
        h,
        session,
        "admin_decide_management",
        json!({"request_id":id,"approve":true}),
    )
}

#[test]
fn management_registration_is_opt_in_browser_approved_and_credential_is_not_replayed() {
    let h = &mut hub(":memory:");
    let o = owner(h);
    let owner_token = o["session"].as_str().unwrap();
    let browser = Auth::Session(owner_token);
    let a = agent(h, "mngr");
    let real = Auth::Agent(&a);
    let fake_session = member(h, "member-key", "write").1;
    let enroll = json!({"id":"other-agent","display_name":"Other","epoch":0});
    denied(h, real, "manage_invite_agent", enroll.clone(), "FORBIDDEN");
    denied(
        h,
        real,
        "admin_set_agent_management",
        json!({"id":"mngr","enabled":true}),
        "FORBIDDEN",
    );
    denied(
        h,
        Auth::Session(&fake_session),
        "admin_set_agent_management",
        json!({"id":"mngr","enabled":true}),
        "FORBIDDEN",
    );
    denied(
        h,
        OWNER,
        "admin_set_agent_management",
        json!({"id":"mngr","enabled":true}),
        "REAUTH_REQUIRED",
    );
    assert_eq!(
        call(
            h,
            browser,
            "admin_set_agent_management",
            json!({"id":"mngr","enabled":true}),
            NOW + 301
        )
        .data["error"]["code"],
        "REAUTH_REQUIRED"
    );
    enable(h, owner_token, "mngr");
    let who = ok(h, real, "chat_whoami", json!({}));
    assert_eq!(who["role"], "agent");
    assert_eq!(who["management_enabled"], true);
    let response = ok(h, real, "manage_invite_agent", enroll.clone());
    assert_eq!(response["status"], "pending_owner");
    assert!(response.get("token").is_none());
    assert_eq!(ok(h, real, "manage_invite_agent", enroll.clone()), response);
    assert_eq!(
        ok(h, browser, "chat_whoami", json!({}))["management_pending_count"],
        1
    );
    let pending = ok(h, browser, "admin_management", json!({}));
    assert_eq!(pending["pending"][0]["args"]["id"], "other-agent");
    assert_eq!(
        ok(h, browser, "admin_agents", json!({}))
            .as_array()
            .unwrap()
            .len(),
        1
    );
    denied(
        h,
        real,
        "admin_decide_management",
        json!({"request_id":response["request_id"],"approve":true}),
        "FORBIDDEN",
    );
    denied(h, real, "admin_add", enroll, "FORBIDDEN");
    // Positive control: a long-lived but authenticated browser owner needs only one tap.
    denied(
        h,
        OWNER,
        "admin_decide_management",
        json!({"request_id":response["request_id"],"approve":true}),
        "FORBIDDEN",
    );
    let reply = call(
        h,
        browser,
        "admin_decide_management",
        json!({"request_id":response["request_id"],"approve":true}),
        NOW + 3600,
    );
    assert_eq!(reply.status, 200);
    let receipt = reply.data;
    assert_eq!(receipt["id"], "other-agent");
    let issued = receipt["token"].as_str().unwrap();
    assert_eq!(issued.len(), 64);
    assert!(ok(h, Auth::Agent(issued), "chat_whoami", json!({}))
        .get("management_enabled")
        .is_none());
    denied(
        h,
        browser,
        "admin_decide_management",
        json!({"request_id":response["request_id"],"approve":true}),
        "NOT_FOUND",
    );
    let status = ok(h, browser, "admin_management", json!({}));
    assert_eq!(status["pending"], json!([]));
    assert!(!status.to_string().contains(issued));
    denied(
        h,
        real,
        "admin_control",
        json!({"paused":false,"epoch":0}),
        "FORBIDDEN",
    );
    denied(h, real, "admin_export", json!({}), "FORBIDDEN");
    denied(
        h,
        real,
        "admin_rotate",
        json!({"id":"other-agent"}),
        "FORBIDDEN",
    );
}

#[test]
fn management_room_acl_archive_and_pause_do_not_confuse_agent_with_owner() {
    let h = &mut hub(":memory:");
    let o = owner(h);
    let ui = o["session"].as_str().unwrap();
    let a = agent(h, "mngr");
    let other = agent(h, "other-mngr");
    enable(h, ui, "mngr");
    enable(h, ui, "other-mngr");
    let real = Auth::Agent(&a);
    let open = room(h, "open-room", true);
    let locked = room(h, "private-other", false);
    let private = room(h, "private-write", false);
    grant(h, &private, "mngr", "write");
    grant(h, &private, "other-mngr", "read");
    let rename = |r: &V, v| json!({"room_id":r,"name":"changed","expected_version":v,"epoch":0});
    denied(
        h,
        real,
        "manage_rename_room",
        rename(&locked, 0),
        "NOT_FOUND",
    );
    denied(
        h,
        Auth::Agent(&other),
        "manage_rename_room",
        rename(&private, 0),
        "FORBIDDEN",
    );
    ok(h, real, "manage_rename_room", rename(&private, 0));
    denied(
        h,
        real,
        "manage_rename_room",
        rename(&private, 0),
        "CONFLICT",
    );
    assert_eq!(
        ok(h, real, "chat_list_rooms", json!({}))[0]["can_manage"],
        false
    );
    let archive = |r: &V, archived, v, epoch| json!({"room_id":r,"archived":archived,"expected_version":v,"epoch":epoch});
    ok(
        h,
        OWNER,
        "admin_archive_room",
        json!({"room_id":locked,"archived":true,"expected_version":0}),
    );
    ok(
        h,
        real,
        "manage_archive_room",
        archive(&private, true, 1, 0),
    );
    denied(
        h,
        real,
        "chat_read",
        json!({"room_id":private}),
        "NOT_FOUND",
    );
    let archived = ok(h, real, "manage_archived_rooms", json!({}));
    assert_eq!(archived.as_array().unwrap().len(), 1);
    assert_eq!(archived[0]["id"], private);
    assert_eq!(
        ok(h, Auth::Agent(&other), "manage_archived_rooms", json!({})),
        json!([])
    );
    denied(
        h,
        Auth::Agent(&other),
        "manage_archive_room",
        archive(&private, false, 2, 0),
        "NOT_FOUND",
    );
    denied(
        h,
        real,
        "manage_archive_room",
        archive(&locked, false, 1, 0),
        "NOT_FOUND",
    );
    ok(
        h,
        real,
        "manage_archive_room",
        archive(&private, false, 2, 0),
    );
    assert_eq!(ok(h, real, "manage_archived_rooms", json!({})), json!([]));
    ok(h, OWNER, "admin_control", json!({"paused":true,"epoch":0}));
    denied(h, real, "manage_rename_room", rename(&open, 0), "PAUSED");
    denied(
        h,
        real,
        "manage_archive_room",
        archive(&open, true, 0, 0),
        "PAUSED",
    );
    assert_eq!(ok(h, real, "manage_overview", json!({}))["paused"], true);
    denied(
        h,
        real,
        "admin_control",
        json!({"paused":false,"epoch":1}),
        "FORBIDDEN",
    );
    ok(h, OWNER, "admin_control", json!({"paused":false,"epoch":1}));
    denied(
        h,
        real,
        "manage_rename_room",
        rename(&open, 0),
        "STALE_EPOCH",
    );
    ok(h, real, "manage_archive_room", archive(&open, true, 0, 2));
    let c = agent(h, "late-agent");
    enable(h, ui, "late-agent");
    assert_eq!(
        ok(h, Auth::Agent(&c), "manage_archived_rooms", json!({})),
        json!([])
    );
}

#[test]
fn management_peer_permission_approval_is_atomic_and_rechecks_revoked_or_stale_access() {
    let h = &mut hub(":memory:");
    let o = owner(h);
    let ui = o["session"].as_str().unwrap();
    let browser = Auth::Session(ui);
    let key = agent(h, "mngr");
    let peer = agent(h, "peer");
    let caller = Auth::Agent(&key);
    let peer_auth = Auth::Agent(&peer);
    let private = room(h, "private-room", false);
    let old = ok(h, OWNER, "chat_send", post(&private, "hidden old post"))["seq"].clone();
    grant(h, &private, "mngr", "write");
    enable(h, ui, "mngr");
    let request = |id, p, before| json!({"room_id":private,"id":id,"permission":p,"expected_permission":before,"epoch":0});
    denied(
        h,
        caller,
        "manage_agent_room_access",
        request("mngr", "none", "write"),
        "FORBIDDEN",
    );
    denied(
        h,
        caller,
        "manage_agent_room_access",
        request("boss", "read", "write"),
        "FORBIDDEN",
    );
    let r = ok(
        h,
        caller,
        "manage_agent_room_access",
        request("peer", "write", "none"),
    );
    assert_eq!(r["status"], "pending_owner");
    denied(
        h,
        peer_auth,
        "chat_read",
        json!({"room_id":private}),
        "NOT_FOUND",
    );
    assert_eq!(approve_management(h, browser, &r["request_id"])["ok"], true);
    let visible = ok(h, peer_auth, "chat_read", json!({"room_id":private}));
    assert!(visible["messages"]
        .as_array()
        .unwrap()
        .iter()
        .all(|m| m["seq"] != old));
    let peer_list = ok(h, caller, "manage_room_agents", json!({"room_id":private}));
    assert_eq!(peer_list[0]["id"], "peer");
    assert_eq!(peer_list[0]["permission"], "write");
    ok(
        h,
        caller,
        "manage_agent_room_access",
        request("peer", "read", "write"),
    );
    denied(
        h,
        peer_auth,
        "chat_send",
        post(&private, "blocked"),
        "FORBIDDEN",
    );
    let queued = ok(
        h,
        caller,
        "manage_agent_room_access",
        request("peer", "write", "read"),
    );
    grant(h, &private, "peer", "none");
    denied(
        h,
        browser,
        "admin_decide_management",
        json!({"request_id":queued["request_id"],"approve":true}),
        "CONFLICT",
    );
    let too_late = ok(
        h,
        caller,
        "manage_agent_room_access",
        request("peer", "read", "none"),
    );
    grant(h, &private, "mngr", "none");
    grant(h, &private, "mngr", "write");
    denied(
        h,
        browser,
        "admin_decide_management",
        json!({"request_id":too_late["request_id"],"approve":true}),
        "CONFLICT",
    );
    let while_enabled = ok(
        h,
        caller,
        "manage_agent_room_access",
        request("peer", "read", "none"),
    );
    ok(
        h,
        browser,
        "admin_set_agent_management",
        json!({"id":"mngr","enabled":false}),
    );
    denied(
        h,
        browser,
        "admin_decide_management",
        json!({"request_id":while_enabled["request_id"],"approve":true}),
        "NOT_FOUND",
    );
    denied(h, caller, "manage_overview", json!({}), "FORBIDDEN");
    enable(h, ui, "mngr");
    ok(h, OWNER, "admin_rotate", json!({"id":"mngr"}));
    denied(h, caller, "manage_overview", json!({}), "UNAUTHORIZED");
}
