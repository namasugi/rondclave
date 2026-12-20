#![cfg(not(target_arch = "wasm32"))]
use rondclave::{
    hash,
    native::{self, Hub},
    Auth, Call, InboxHost, Reply, Result, Store, INBOX_SCHEMA,
};
use rusqlite::Connection;
use serde_json::{json, Value as V};
use std::path::Path;

const ORIGIN: &str = "http://localhost:4317";
const NOW: i64 = 1_800_000_000;

fn hub() -> Hub {
    let conn = native::open(Path::new(":memory:")).unwrap();
    conn.execute_batch(INBOX_SCHEMA).unwrap();
    Hub {
        conn,
        owner_hash: hash("remote mcp inbox test key"),
        guard: 0,
    }
}

struct Hosted<'a> {
    db: &'a Connection,
    now_ms: i64,
    dispatch_available: bool,
    webhook_available: bool,
}

impl Store for Hosted<'_> {
    fn inbox_host(&self) -> Option<InboxHost> {
        Some(InboxHost {
            now_ms: self.now_ms,
            dispatch_available: self.dispatch_available,
            webhook_available: self.webhook_available,
            wait_deadline_ms: None,
        })
    }
    fn query(&self, sql: &str, args: V) -> Result<Vec<V>> {
        self.db.query(sql, args)
    }
}

fn call_hosted(
    h: &mut Hub,
    auth: Auth,
    op: &str,
    payload: V,
    now: i64,
    dispatch_available: bool,
) -> Reply {
    let tx = h.conn.unchecked_transaction().unwrap();
    let store = Hosted {
        db: &tx,
        now_ms: now * 1000,
        dispatch_available,
        webhook_available: true,
    };
    let c = Call {
        db: &store,
        now,
        random: &native::random().unwrap(),
        owner_hash: &h.owner_hash,
        guard: 0,
    };
    let res = c.execute(auth, op, &payload);
    match res {
        Ok(r) => {
            tx.commit().unwrap();
            r
        }
        Err(e) => {
            drop(tx);
            Reply::error(e)
        }
    }
}

fn ok_hosted(h: &mut Hub, auth: Auth, op: &str, payload: V, now: i64) -> V {
    let r = call_hosted(h, auth, op, payload, now, true);
    assert_eq!(r.status, 200, "{op}: {:?}", r.data["error"]);
    r.data
}

fn trusted() -> Auth<'static> {
    Auth::Ceremony {
        bucket: "test",
        origin: ORIGIN,
        setup_hash: None,
        setup_expires: 0,
        session: None,
        browser: None,
        owner_only: false,
    }
}

fn setup_owner(h: &mut Hub) -> String {
    let setup = ok_hosted(
        h,
        Auth::LocalAdmin,
        "admin_setup",
        json!({"origin": ORIGIN}),
        NOW,
    );
    let t = ok_hosted(
        h,
        trusted(),
        "auth_begin",
        json!({"mode": "setup", "token": setup["token"]}),
        NOW,
    )["ticket"]
        .clone();
    ok_hosted(
        h,
        trusted(),
        "auth_stage",
        json!({"ticket": t, "state": {"nonce": native::random().unwrap()}}),
        NOW,
    );
    let lookup = ok_hosted(
        h,
        trusted(),
        "auth_lookup",
        json!({"ticket": t, "id": "owner-k"}),
        NOW,
    );
    ok_hosted(
        h,
        trusted(),
        "auth_finish",
        json!({"ticket": t, "id": "owner-k", "credential": {"record": "owner-k"}, "stamp": lookup["stamp"]}),
        NOW,
    )["session"]
        .as_str()
        .unwrap()
        .to_owned()
}

fn create_room(h: &mut Hub, name: &str) -> String {
    ok_hosted(
        h,
        Auth::LocalAdmin,
        "chat_create_room",
        json!({"name": name, "visibility": "private", "client_room_id": name}),
        NOW,
    )["id"]
        .as_str()
        .unwrap()
        .to_owned()
}

#[test]
fn notify_toggle_decouples_inbox_and_pauses_webhook_without_retroactive_blast() {
    let mut h = hub();
    let owner_session = setup_owner(&mut h);
    let owner_auth = Auth::Session(&owner_session);
    let room = create_room(&mut h, "NotifyRoom");

    let hookai_tok = ok_hosted(
        &mut h,
        owner_auth,
        "admin_add",
        json!({"id": "hookai", "display_name": "Hook AI", "agent_type": "claude_code"}),
        NOW,
    )["token"]
        .as_str()
        .unwrap()
        .to_owned();
    ok_hosted(
        &mut h,
        owner_auth,
        "admin_grant",
        json!({"room_id": room, "id": "hookai", "permission": "write"}),
        NOW,
    );

    // Mutually exclusive args rejected.
    assert_eq!(
        call_hosted(
            &mut h,
            owner_auth,
            "admin_inbox",
            json!({"id": "hookai", "enabled": true, "notify": true, "rooms": [room]}),
            NOW,
            true
        )
        .status,
        400
    );

    // Turn notifications ON (with dispatch_available=true & no webhook -> mode='notify').
    let on = ok_hosted(
        &mut h,
        owner_auth,
        "admin_inbox",
        json!({"id": "hookai", "notify": true, "rooms": [room]}),
        NOW,
    );
    assert_eq!(on["notifications_on"], true);
    assert_eq!(on["mode"], "notify");
    assert_eq!(on["rooms"], json!([room]));
    assert_eq!(on["webhook_paused"], false);

    // Turn notifications OFF -> mode='poll', notifications_on=false, rooms PRESERVED!
    let off = ok_hosted(
        &mut h,
        owner_auth,
        "admin_inbox",
        json!({"id": "hookai", "notify": false}),
        NOW,
    );
    assert_eq!(off["notifications_on"], false);
    assert_eq!(off["mode"], "poll");
    assert_eq!(off["rooms"], json!([room]));

    // Messages posted while notifications OFF keep due_ms non-NULL (for Muse Wake v1/v2)
    // and stay pullable via inbox_claim, while inbox_dispatch("schedule") stays Null (zero INBOX_WAKE).
    let silent_msg = ok_hosted(
        &mut h,
        owner_auth,
        "chat_send",
        json!({"room_id": room, "body": "while off @hookai", "mentions": ["hookai"], "client_msg_id": "off-1"}),
        NOW + 1,
    );
    let due_ms: Option<i64> = h
        .conn
        .query_row("SELECT due_ms FROM inbox_batches LIMIT 1", [], |r| r.get(0))
        .unwrap();
    assert!(due_ms.is_some());
    {
        let tx = h.conn.unchecked_transaction().unwrap();
        let store = Hosted {
            db: &tx,
            now_ms: (NOW + 1) * 1000,
            dispatch_available: true,
            webhook_available: true,
        };
        let c = Call {
            db: &store,
            now: NOW + 1,
            random: &native::random().unwrap(),
            owner_hash: &h.owner_hash,
            guard: 0,
        };
        assert_eq!(c.inbox_dispatch("schedule", &json!({})).unwrap().data, V::Null);
        let claimed = c
            .execute(
                Auth::Agent(&hookai_tok),
                "inbox_claim",
                &json!({"run_id": "silent-pull", "room_id": room}),
            )
            .unwrap()
            .data;
        assert_eq!(claimed["status"], "claimed");
        tx.commit().unwrap();
    }

    // Configure verified webhook while mode='poll' & notifications OFF.
    let reg = ok_hosted(
        &mut h,
        owner_auth,
        "admin_webhook",
        json!({
            "id": "hookai",
            "action": "set",
            "receiver_url": "https://hooks.rondclave.org/v1/cb",
            "expected": null,
            "agent_kind": "claude_code"
        }),
        NOW + 2,
    );
    h.conn
        .execute(
            "UPDATE inbox_webhooks SET verified=1 WHERE agent_id='hookai'",
            [],
        )
        .unwrap();
    let info = ok_hosted(
        &mut h,
        owner_auth,
        "admin_webhook",
        json!({"id": "hookai", "action": "get"}),
        NOW + 2,
    );
    assert_eq!(info["paused"], true);
    ok_hosted(
        &mut h,
        owner_auth,
        "admin_webhook",
        json!({
            "id": "hookai",
            "action": "enable",
            "expected": reg["generation"],
            "expected_scope": info["scope"],
            "rooms": [room]
        }),
        NOW + 2,
    );

    // While paused, sending a message MUST NOT enqueue a webhook window!
    ok_hosted(
        &mut h,
        owner_auth,
        "chat_send",
        json!({"room_id": room, "body": "paused @hookai", "mentions": ["hookai"], "client_msg_id": "off-2"}),
        NOW + 3,
    );
    let win_count: i64 = h
        .conn
        .query_row("SELECT COUNT(*) FROM inbox_webhook_windows", [], |r| r.get(0))
        .unwrap();
    assert_eq!(win_count, 0);

    // Turn notifications ON -> mode stays 'poll' (webhook takes precedence),
    // paused becomes false, and webhook after_seq advances to head (zero retroactive blast!).
    let resumed = ok_hosted(
        &mut h,
        owner_auth,
        "admin_inbox",
        json!({"id": "hookai", "notify": true, "rooms": [room]}),
        NOW + 4,
    );
    assert_eq!(resumed["notifications_on"], true);
    assert_eq!(resumed["mode"], "poll");
    assert_eq!(resumed["webhook_paused"], false);
    let info_resumed = ok_hosted(
        &mut h,
        owner_auth,
        "admin_webhook",
        json!({"id": "hookai", "action": "get"}),
        NOW + 4,
    );
    assert_eq!(info_resumed["paused"], false);

    let after_seq: i64 = h
        .conn
        .query_row(
            "SELECT after_seq FROM inbox_webhooks WHERE agent_id='hookai'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(after_seq > silent_msg["seq"].as_i64().unwrap());

    // New message AFTER resume DOES enqueue webhook window.
    ok_hosted(
        &mut h,
        owner_auth,
        "chat_send",
        json!({"room_id": room, "body": "live @hookai", "mentions": ["hookai"], "client_msg_id": "on-1"}),
        NOW + 5,
    );
    let win_after: i64 = h
        .conn
        .query_row("SELECT COUNT(*) FROM inbox_webhook_windows", [], |r| r.get(0))
        .unwrap();
    assert_eq!(win_after, 1);

    // Turn notifications OFF again -> cancels pending window while keeping webhook row intact!
    let paused_again = ok_hosted(
        &mut h,
        owner_auth,
        "admin_inbox",
        json!({"id": "hookai", "notify": false}),
        NOW + 6,
    );
    assert_eq!(paused_again["webhook_paused"], true);
    let win_cleared: i64 = h
        .conn
        .query_row("SELECT COUNT(*) FROM inbox_webhook_windows", [], |r| r.get(0))
        .unwrap();
    assert_eq!(win_cleared, 0);
    let wh_kept: i64 = h
        .conn
        .query_row(
            "SELECT COUNT(*) FROM inbox_webhooks WHERE agent_id='hookai'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(wh_kept, 1);

    // BE-M2: legacy enabled:true preserves explicit webhook_paused state.
    let legacy_keep_pause = ok_hosted(
        &mut h,
        owner_auth,
        "admin_inbox",
        json!({"id": "hookai", "enabled": true, "mode": "poll", "rooms": [room]}),
        NOW + 6,
    );
    assert_eq!(legacy_keep_pause["notifications_on"], false);
    assert_eq!(legacy_keep_pause["webhook_paused"], true);

    // FE-M3: notify:false with explicit rooms:[] clears channels while keeping paused webhook.
    let cleared_rooms = ok_hosted(
        &mut h,
        owner_auth,
        "admin_inbox",
        json!({"id": "hookai", "notify": false, "rooms": []}),
        NOW + 7,
    );
    assert_eq!(cleared_rooms["rooms"], json!([]));
    assert_eq!(cleared_rooms["notifications_on"], false);
    let wh_still_kept: i64 = h
        .conn
        .query_row(
            "SELECT COUNT(*) FROM inbox_webhooks WHERE agent_id='hookai'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(wh_still_kept, 1);

    // BE-M3: removing a webhook on a poll-mode agent clears stale inbox_notification_state.enabled=1.
    ok_hosted(
        &mut h,
        owner_auth,
        "admin_inbox",
        json!({"id": "hookai", "notify": true, "rooms": [room]}),
        NOW + 8,
    );
    let wh_meta = ok_hosted(
        &mut h,
        owner_auth,
        "admin_webhook",
        json!({"id": "hookai", "action": "get"}),
        NOW + 8,
    );
    ok_hosted(
        &mut h,
        owner_auth,
        "admin_webhook",
        json!({"id": "hookai", "action": "remove", "expected": wh_meta["generation"]}),
        NOW + 8,
    );
    let after_remove = ok_hosted(&mut h, owner_auth, "admin_inbox", json!({"id": "hookai"}), NOW + 8);
    assert_eq!(after_remove["notifications_on"], false);
    let stored_after_remove: Option<i64> = h
        .conn
        .query_row(
            "SELECT enabled FROM inbox_notification_state WHERE agent_id='hookai'",
            [],
            |r| r.get(0),
        )
        .ok();
    assert_eq!(stored_after_remove, None);

    // R3-M1: re-adding & verifying a replacement webhook after removal delivers normally (not stuck paused),
    // while removing an explicitly paused (enabled=0) webhook keeps the pause intact.
    let reg2 = ok_hosted(
        &mut h,
        owner_auth,
        "admin_webhook",
        json!({
            "id": "hookai",
            "action": "set",
            "receiver_url": "https://hooks.rondclave.org/v1/cb",
            "expected": null,
            "agent_kind": "claude_code"
        }),
        NOW + 9,
    );
    let wh2 = ok_hosted(
        &mut h,
        owner_auth,
        "admin_webhook",
        json!({"id": "hookai", "action": "get"}),
        NOW + 9,
    );
    assert_eq!(wh2["paused"], false);
    // Explicitly pause then remove -> stored 0 is preserved.
    ok_hosted(
        &mut h,
        owner_auth,
        "admin_inbox",
        json!({"id": "hookai", "notify": false, "rooms": [room]}),
        NOW + 10,
    );
    ok_hosted(
        &mut h,
        owner_auth,
        "admin_webhook",
        json!({"id": "hookai", "action": "remove", "expected": reg2["generation"]}),
        NOW + 10,
    );
    let stored_after_paused_remove: i64 = h
        .conn
        .query_row(
            "SELECT enabled FROM inbox_notification_state WHERE agent_id='hookai'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(stored_after_paused_remove, 0);
}

#[test]
fn legacy_enabled_and_archived_rooms_preserve_stored_notification_state() {
    let mut h = hub();
    let owner_session = setup_owner(&mut h);
    let owner_auth = Auth::Session(&owner_session);
    let room = create_room(&mut h, "LegacyStateRoom");

    ok_hosted(
        &mut h,
        owner_auth,
        "admin_add",
        json!({"id": "leg", "display_name": "Leg", "agent_type": "claude_code"}),
        NOW,
    );
    ok_hosted(
        &mut h,
        owner_auth,
        "admin_grant",
        json!({"room_id": room, "id": "leg", "permission": "write"}),
        NOW,
    );

    // (a) Legacy enabled:false -> enabled:true preserves stored webhook state (both ON and paused).
    ok_hosted(
        &mut h,
        owner_auth,
        "admin_inbox",
        json!({"id": "leg", "enabled": true, "mode": "poll", "rooms": [room]}),
        NOW,
    );
    // No webhook and no stored row -> stays None and notifications_on == false.
    let no_row: Option<i64> = h
        .conn
        .query_row(
            "SELECT enabled FROM inbox_notification_state WHERE agent_id='leg'",
            [],
            |r| r.get(0),
        )
        .ok();
    assert_eq!(no_row, None);
    let poll_no_wh = ok_hosted(&mut h, owner_auth, "admin_inbox", json!({"id": "leg"}), NOW);
    assert_eq!(poll_no_wh["notifications_on"], false);

    // Turn ON explicitly with webhook so stored=1, then legacy enabled:false -> enabled:true keeps ON.
    ok_hosted(
        &mut h,
        owner_auth,
        "admin_webhook",
        json!({
            "id": "leg",
            "action": "set",
            "receiver_url": "https://hooks.rondclave.org/v1/cb",
            "expected": null,
            "agent_kind": "claude_code"
        }),
        NOW + 1,
    );
    ok_hosted(
        &mut h,
        owner_auth,
        "admin_inbox",
        json!({"id": "leg", "notify": true, "rooms": [room]}),
        NOW + 1,
    );
    ok_hosted(
        &mut h,
        owner_auth,
        "admin_inbox",
        json!({"id": "leg", "enabled": false}),
        NOW + 2,
    );
    let stored_after_disable: i64 = h
        .conn
        .query_row(
            "SELECT enabled FROM inbox_notification_state WHERE agent_id='leg'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(stored_after_disable, 1);
    let restored = ok_hosted(
        &mut h,
        owner_auth,
        "admin_inbox",
        json!({"id": "leg", "enabled": true, "mode": "poll", "rooms": [room]}),
        NOW + 3,
    );
    assert_eq!(restored["notifications_on"], true);
    assert_eq!(restored["webhook_paused"], false);

    // (b) Explicit notify:false followed by legacy enabled:true, mode:"poll" stays OFF.
    ok_hosted(
        &mut h,
        owner_auth,
        "admin_inbox",
        json!({"id": "leg", "notify": false}),
        NOW + 4,
    );
    let stayed_off = ok_hosted(
        &mut h,
        owner_auth,
        "admin_inbox",
        json!({"id": "leg", "enabled": true, "mode": "poll", "rooms": [room]}),
        NOW + 5,
    );
    assert_eq!(stayed_off["notifications_on"], false);
    assert_eq!(stayed_off["webhook_paused"], true);

    // (c) notify:false when all subscribed rooms are archived still persists stored 0.
    ok_hosted(
        &mut h,
        owner_auth,
        "admin_inbox",
        json!({"id": "leg", "notify": true, "rooms": [room]}),
        NOW + 6,
    );
    let v_room = ok_hosted(&mut h, owner_auth, "chat_list_rooms", json!({}), NOW + 7)
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] == room)
        .unwrap()["room_version"]
        .as_i64()
        .unwrap();
    ok_hosted(
        &mut h,
        owner_auth,
        "admin_archive_room",
        json!({"room_id": room, "expected_version": v_room, "archived": true}),
        NOW + 7,
    );
    // Effective notifications_on is already false (no active rooms), yet stored enabled is still 1.
    let before_off = ok_hosted(
        &mut h,
        owner_auth,
        "admin_inbox",
        json!({"id": "leg"}),
        NOW + 7,
    );
    assert_eq!(before_off["rooms"], json!([]));
    assert_eq!(before_off["notifications_on"], false);
    let stored_before: i64 = h
        .conn
        .query_row(
            "SELECT enabled FROM inbox_notification_state WHERE agent_id='leg'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(stored_before, 1);

    ok_hosted(
        &mut h,
        owner_auth,
        "admin_inbox",
        json!({"id": "leg", "notify": false}),
        NOW + 8,
    );
    let stored_after: i64 = h
        .conn
        .query_row(
            "SELECT enabled FROM inbox_notification_state WHERE agent_id='leg'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(stored_after, 0);
}

#[test]
fn admin_room_key_rooms_projects_active_legacy_key_id_and_permission() {
    let mut h = hub();
    let owner_session = setup_owner(&mut h);
    let owner_auth = Auth::Session(&owner_session);
    let room_a = create_room(&mut h, "KeyRoomA");
    let room_b = create_room(&mut h, "KeyRoomB");

    ok_hosted(
        &mut h,
        owner_auth,
        "admin_add",
        json!({"id": "kbot", "display_name": "KBot", "agent_type": "codex"}),
        NOW,
    );
    ok_hosted(
        &mut h,
        owner_auth,
        "admin_grant",
        json!({"room_id": room_a, "id": "kbot", "permission": "write"}),
        NOW,
    );
    ok_hosted(
        &mut h,
        owner_auth,
        "admin_grant",
        json!({"room_id": room_b, "id": "kbot", "permission": "read"}),
        NOW,
    );

    let before = ok_hosted(
        &mut h,
        owner_auth,
        "admin_room_key_rooms",
        json!({"id": "kbot"}),
        NOW,
    );
    let rows = before.as_array().unwrap();
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().all(|r| r["key_id"].is_null() && r["key_permission"].is_null()));

    // Issuing a legacy room key on room_a surfaces key_id/key_permission in 1 query.
    let issued = ok_hosted(
        &mut h,
        owner_auth,
        "admin_issue_room_key",
        json!({"id": "kbot", "room_id": room_a, "permission": "read", "expected_key_id": null}),
        NOW,
    );
    let key_id = issued["key"]["key_id"].clone();

    let during = ok_hosted(
        &mut h,
        owner_auth,
        "admin_room_key_rooms",
        json!({"id": "kbot"}),
        NOW,
    );
    let row_a = during
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] == room_a)
        .unwrap();
    let row_b = during
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] == room_b)
        .unwrap();
    assert_eq!(row_a["permission"], "write");
    assert_eq!(row_a["key_id"], key_id);
    assert_eq!(row_a["key_permission"], "read");
    assert!(row_b["key_id"].is_null());

    // Revoking with the projected key_id succeeds cleanly.
    ok_hosted(
        &mut h,
        owner_auth,
        "admin_revoke_room_key",
        json!({"id": "kbot", "room_id": room_a, "expected_key_id": row_a["key_id"]}),
        NOW,
    );
    let after = ok_hosted(
        &mut h,
        owner_auth,
        "admin_room_key_rooms",
        json!({"id": "kbot"}),
        NOW,
    );
    assert!(after
        .as_array()
        .unwrap()
        .iter()
        .all(|r| r["key_id"].is_null() && r["key_permission"].is_null()));

    // Issuing unified Remote MCP profile="chat" never auto-creates inbox_channels.
    let rmcp = ok_hosted(
        &mut h,
        owner_auth,
        "admin_issue_remote_mcp_key",
        json!({"id": "kbot", "profile": "chat", "expected_key_id": null}),
        NOW,
    );
    assert_eq!(rmcp["key"]["profile"], "chat");
    let ch_count: i64 = h
        .conn
        .query_row(
            "SELECT COUNT(*) FROM inbox_channels WHERE agent_id='kbot'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(ch_count, 0);

    // L10: Rotating the agent token clears key_id (parent_token_hash / agent_generation join).
    let issued_before_rot = ok_hosted(
        &mut h,
        owner_auth,
        "admin_issue_room_key",
        json!({"id": "kbot", "room_id": room_a, "permission": "read", "expected_key_id": null}),
        NOW + 1,
    );
    let during_rot = ok_hosted(
        &mut h,
        owner_auth,
        "admin_room_key_rooms",
        json!({"id": "kbot"}),
        NOW + 1,
    );
    assert!(during_rot
        .as_array()
        .unwrap()
        .iter()
        .any(|r| r["id"] == room_a && r["key_id"] == issued_before_rot["key"]["key_id"]));
    ok_hosted(&mut h, owner_auth, "admin_rotate", json!({"id": "kbot"}), NOW + 2);
    let after_rot = ok_hosted(
        &mut h,
        owner_auth,
        "admin_room_key_rooms",
        json!({"id": "kbot"}),
        NOW + 2,
    );
    assert!(after_rot
        .as_array()
        .unwrap()
        .iter()
        .all(|r| r["key_id"].is_null() && r["key_permission"].is_null()));

    // L10: Revoking & re-granting room_a bumps agent_generation, also hiding stale key_id.
    let issued_before_gen = ok_hosted(
        &mut h,
        owner_auth,
        "admin_issue_room_key",
        json!({"id": "kbot", "room_id": room_a, "permission": "read", "expected_key_id": null}),
        NOW + 3,
    );
    assert_eq!(issued_before_gen["key"]["permission"], "read");
    ok_hosted(
        &mut h,
        owner_auth,
        "admin_grant",
        json!({"room_id": room_a, "id": "kbot", "permission": "none"}),
        NOW + 4,
    );
    ok_hosted(
        &mut h,
        owner_auth,
        "admin_grant",
        json!({"room_id": room_a, "id": "kbot", "permission": "write"}),
        NOW + 4,
    );
    let after_gen = ok_hosted(
        &mut h,
        owner_auth,
        "admin_room_key_rooms",
        json!({"id": "kbot"}),
        NOW + 4,
    );
    assert!(after_gen
        .as_array()
        .unwrap()
        .iter()
        .all(|r| r["key_id"].is_null() && r["key_permission"].is_null()));
}

#[test]
fn remote_mcp_inbox_auto_enables_silently_supports_notify_and_poll_and_gates_presence() {
    let mut h = hub();
    let owner_session = setup_owner(&mut h);
    let owner_auth = Auth::Session(&owner_session);

    let sub_room = create_room(&mut h, "SubRoom");
    let unsub_room = create_room(&mut h, "UnsubRoom");

    ok_hosted(
        &mut h,
        owner_auth,
        "admin_add",
        json!({"id": "empty", "display_name": "Empty", "agent_type": "gemini"}),
        NOW,
    );
    // 0 accessible rooms -> inbox_available=false and issuing inbox key returns 403.
    let empty_info = ok_hosted(
        &mut h,
        owner_auth,
        "admin_remote_mcp_key",
        json!({"id": "empty"}),
        NOW,
    );
    assert_eq!(empty_info["inbox_available"], false);
    assert_eq!(
        call_hosted(
            &mut h,
            owner_auth,
            "admin_issue_remote_mcp_key",
            json!({"id": "empty", "profile": "inbox", "expected_key_id": null}),
            NOW,
            true
        )
        .status,
        403
    );

    // Agent with room grant and NO inbox config yet:
    // admin_remote_mcp_key advertises inbox_available=true, and issuing profile="inbox"
    // silently enables poll Inbox with notifications_on=false!
    ok_hosted(
        &mut h,
        owner_auth,
        "admin_add",
        json!({"id": "dots", "display_name": "Dots", "agent_type": "dots"}),
        NOW,
    );
    ok_hosted(
        &mut h,
        owner_auth,
        "admin_grant",
        json!({"room_id": sub_room, "id": "dots", "permission": "write"}),
        NOW,
    );
    let pre_info = ok_hosted(
        &mut h,
        owner_auth,
        "admin_remote_mcp_key",
        json!({"id": "dots"}),
        NOW,
    );
    assert_eq!(pre_info["inbox_available"], true);

    let issued = ok_hosted(
        &mut h,
        owner_auth,
        "admin_issue_remote_mcp_key",
        json!({"id": "dots", "profile": "inbox", "expected_key_id": null}),
        NOW,
    );
    assert!(issued["token"].as_str().unwrap().starts_with("rm1_"));
    let inbox_state = ok_hosted(&mut h, owner_auth, "admin_inbox", json!({"id": "dots"}), NOW);
    assert_eq!(inbox_state["notifications_on"], false);
    assert_eq!(inbox_state["mode"], "poll");
    assert_eq!(inbox_state["rooms"], json!([sub_room]));

    // Switching dots to notify mode keeps Remote MCP key active and reports inbox_available=true.
    ok_hosted(
        &mut h,
        owner_auth,
        "admin_inbox",
        json!({"id": "dots", "notify": true, "rooms": [sub_room]}),
        NOW,
    );
    let notify_info = ok_hosted(
        &mut h,
        owner_auth,
        "admin_remote_mcp_key",
        json!({"id": "dots"}),
        NOW,
    );
    assert_eq!(notify_info["inbox_available"], true);
    assert_eq!(notify_info["key"]["active"], true);

    // Losing all subscribed rooms drops notifications_on to false (even with stale ns.enabled=1),
    // and issuing Remote MCP profile="inbox" after a new grant forces mode='poll', notifications_on=false.
    ok_hosted(
        &mut h,
        owner_auth,
        "admin_grant",
        json!({"room_id": sub_room, "id": "dots", "permission": "none"}),
        NOW + 1,
    );
    let lost_state = ok_hosted(&mut h, owner_auth, "admin_inbox", json!({"id": "dots"}), NOW + 1);
    assert_eq!(lost_state["rooms"], json!([]));
    assert_eq!(lost_state["notifications_on"], false);
    let stale_mode: String = h
        .conn
        .query_row("SELECT mode FROM inbox_agents WHERE agent_id='dots'", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(stale_mode, "notify");

    ok_hosted(
        &mut h,
        owner_auth,
        "admin_grant",
        json!({"room_id": unsub_room, "id": "dots", "permission": "write"}),
        NOW + 2,
    );
    let prev_key_id = notify_info["key"]["key_id"].clone();
    ok_hosted(
        &mut h,
        owner_auth,
        "admin_issue_remote_mcp_key",
        json!({"id": "dots", "profile": "inbox", "expected_key_id": prev_key_id}),
        NOW + 2,
    );
    let reset_state = ok_hosted(&mut h, owner_auth, "admin_inbox", json!({"id": "dots"}), NOW + 2);
    assert_eq!(reset_state["mode"], "poll");
    assert_eq!(reset_state["notifications_on"], false);
    assert_eq!(reset_state["rooms"], json!([unsub_room]));
}
