#![cfg(not(target_arch = "wasm32"))]
use rondclave::{
    hash,
    live::{BrowserDelta, Change, PresenceEvent},
    native::{self, Hub},
    Auth, Call, InboxHost, Reply, Result, Store, INBOX_SCHEMA, SCHEMA,
};
use rusqlite::{params, Connection};
use serde_json::{json, Value as V};
use std::path::Path;

const ORIGIN: &str = "http://localhost:4317";
const NOW: i64 = 1_800_000_000;

fn hub() -> Hub {
    Hub {
        conn: native::open(Path::new(":memory:")).unwrap(),
        owner_hash: hash("delete agent test key"),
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

fn proof(h: &mut Hub, args: V, key: &str) -> V {
    let a = trusted();
    let t = ok(h, a, "auth_begin", args, NOW)["ticket"].clone();
    ok(
        h,
        a,
        "auth_stage",
        json!({"ticket": t, "state": {"nonce": native::random().unwrap()}}),
        NOW,
    );
    let lookup = ok(h, a, "auth_lookup", json!({"ticket": t, "id": key}), NOW);
    json!({"ticket": t, "id": key, "credential": {"record": key}, "stamp": lookup["stamp"]})
}

fn setup_owner(h: &mut Hub) -> String {
    let setup = ok(
        h,
        Auth::LocalAdmin,
        "admin_setup",
        json!({"origin": ORIGIN}),
        NOW,
    );
    let p = proof(h, json!({"mode": "setup", "token": setup["token"]}), "owner-k");
    ok(h, trusted(), "auth_finish", p, NOW)["session"]
        .as_str()
        .unwrap()
        .to_owned()
}

fn add_member(h: &mut Hub, key: &str, name: &str, perm: &str) -> (String, String) {
    let inv = ok(
        h,
        Auth::LocalAdmin,
        "admin_invite",
        json!({"permission": perm}),
        NOW,
    );
    let reg = proof(
        h,
        json!({"mode": "invite", "token": inv["token"], "display_name": name}),
        key,
    );
    let pend = ok(h, trusted(), "auth_finish", reg, NOW);
    let app = ok(
        h,
        Auth::LocalAdmin,
        "admin_approve",
        json!({"id": inv["id"], "confirmation": pend["confirmation"]}),
        NOW,
    );
    let login = proof(h, json!({"mode": "login"}), key);
    let session = ok(h, trusted(), "auth_finish", login, NOW)["session"]
        .as_str()
        .unwrap()
        .to_owned();
    (app["id"].as_str().unwrap().to_owned(), session)
}

fn add_agent(h: &mut Hub, id: &str, display: &str) -> String {
    ok(
        h,
        Auth::LocalAdmin,
        "admin_add",
        json!({"id": id, "display_name": display, "agent_type": "codex"}),
        NOW,
    )["token"]
        .as_str()
        .unwrap()
        .to_owned()
}

fn create_room(h: &mut Hub, name: &str, open: bool) -> String {
    ok(
        h,
        Auth::LocalAdmin,
        "chat_create_room",
        json!({"name": name, "visibility": if open { "open" } else { "private" }, "client_room_id": name}),
        NOW,
    )["id"]
        .as_str()
        .unwrap()
        .to_owned()
}

struct HostedStore<'a> {
    db: &'a Connection,
    used: i64,
    max: i64,
    now_ms: i64,
}

impl Store for HostedStore<'_> {
    fn inbox_host(&self) -> Option<InboxHost> {
        Some(InboxHost {
            now_ms: self.now_ms,
            dispatch_available: true,
            webhook_available: true,
            wait_deadline_ms: None,
        })
    }
    fn capacity(&self) -> Option<(i64, i64)> {
        Some((self.used, self.max))
    }
    fn query(&self, sql: &str, args: V) -> Result<Vec<V>> {
        self.db.query(sql, args)
    }
}

#[test]
fn schema_has_no_embedded_semicolons_and_deleted_agents_guards_and_unrevivability() {
    let raw_conn = Connection::open_in_memory().unwrap();
    for sql in [SCHEMA, INBOX_SCHEMA] {
        for stmt in sql.split(';') {
            let trimmed = stmt.trim();
            if !trimmed.is_empty() {
                raw_conn.execute_batch(trimmed).unwrap();
            }
        }
    }

    let mut h = hub();
    h.conn.execute_batch(INBOX_SCHEMA).unwrap();
    let owner_session = setup_owner(&mut h);
    let owner_auth = Auth::Session(&owner_session);
    let (member_id, member_session) = add_member(&mut h, "mem-k", "Alice", "write");
    let member_auth = Auth::Session(&member_session);
    let bot_tok = add_agent(&mut h, "oldbot", "Old Bot");
    let bot_auth = Auth::Agent(&bot_tok);

    // Non-owners cannot call admin_delete_agent.
    assert_eq!(
        call(
            &mut h,
            member_auth,
            "admin_delete_agent",
            json!({"id": "oldbot", "confirm_id": "oldbot"}),
            NOW
        )
        .status,
        403
    );
    assert_eq!(
        call(
            &mut h,
            bot_auth,
            "admin_delete_agent",
            json!({"id": "oldbot", "confirm_id": "oldbot"}),
            NOW
        )
        .status,
        403
    );

    // Validation & target checks.
    assert_eq!(
        call(
            &mut h,
            owner_auth,
            "admin_delete_agent",
            json!({"id": "oldbot", "confirm_id": "wrong"}),
            NOW
        )
        .status,
        400
    );
    assert_eq!(
        call(
            &mut h,
            owner_auth,
            "admin_delete_agent",
            json!({"id": "oldbot", "confirm_id": "oldbot", "extra": true}),
            NOW
        )
        .status,
        400
    );
    assert_eq!(
        call(
            &mut h,
            owner_auth,
            "admin_delete_agent",
            json!({"id": "boss", "confirm_id": "boss"}),
            NOW
        )
        .status,
        400
    );
    assert_eq!(
        call(
            &mut h,
            owner_auth,
            "admin_delete_agent",
            json!({"id": member_id, "confirm_id": member_id}),
            NOW
        )
        .status,
        404
    );
    assert_eq!(
        call(
            &mut h,
            owner_auth,
            "admin_delete_agent",
            json!({"id": "missing", "confirm_id": "missing"}),
            NOW
        )
        .status,
        404
    );

    // Active (non-disabled) agent must be disabled first (409 CONFLICT).
    assert_eq!(
        call(
            &mut h,
            owner_auth,
            "admin_delete_agent",
            json!({"id": "oldbot", "confirm_id": "oldbot"}),
            NOW
        )
        .status,
        409
    );

    // Disable then permanently delete.
    ok(&mut h, owner_auth, "admin_revoke", json!({"id": "oldbot"}), NOW);
    let del = call(
        &mut h,
        owner_auth,
        "admin_delete_agent",
        json!({"id": "oldbot", "confirm_id": "oldbot"}),
        NOW + 1,
    );
    assert_eq!(del.status, 200);
    assert_eq!(del.data, json!({"id": "oldbot", "deleted": true}));
    assert!(del.wake);
    assert!(matches!(del.change, Some(Change::AgentDeleted(ref who)) if who == "oldbot"));
    assert_eq!(
        del.presence,
        Some(PresenceEvent::Clear {
            room_id: None,
            actor_id: "oldbot".into(),
        })
    );

    // Double delete -> 404.
    assert_eq!(
        call(
            &mut h,
            owner_auth,
            "admin_delete_agent",
            json!({"id": "oldbot", "confirm_id": "oldbot"}),
            NOW + 2
        )
        .status,
        404
    );

    // Excluded from admin_agents (native).
    let list_native = ok(&mut h, owner_auth, "admin_agents", json!({}), NOW + 2);
    assert!(list_native.as_array().unwrap().is_empty());

    // Excluded from admin_agents (hosted).
    {
        let store = HostedStore {
            db: &h.conn,
            used: 1,
            max: 1_000_000,
            now_ms: (NOW + 2) * 1000,
        };
        let c = Call {
            db: &store,
            now: NOW + 2,
            random: &native::random().unwrap(),
            owner_hash: &h.owner_hash,
            guard: 0,
        };
        let list_hosted = c.execute(owner_auth, "admin_agents", &json!({})).unwrap().data;
        assert!(list_hosted.as_array().unwrap().is_empty());
    }

    // Permanently un-revivable and ID stays reserved.
    assert_eq!(
        call(&mut h, owner_auth, "admin_rotate", json!({"id": "oldbot"}), NOW + 2).status,
        404
    );
    assert_eq!(
        call(&mut h, owner_auth, "admin_revoke", json!({"id": "oldbot"}), NOW + 2).status,
        404
    );
    assert_eq!(
        call(
            &mut h,
            owner_auth,
            "admin_rename",
            json!({"id": "oldbot", "display_name": "Zombie"}),
            NOW + 2
        )
        .status,
        404
    );
    assert_eq!(
        call(
            &mut h,
            owner_auth,
            "admin_set_agent_type",
            json!({"id": "oldbot", "agent_type": "muse", "expected_agent_type": ""}),
            NOW + 2
        )
        .status,
        404
    );
    assert_eq!(
        call(
            &mut h,
            owner_auth,
            "admin_add",
            json!({"id": "oldbot", "display_name": "Impostor"}),
            NOW + 2
        )
        .status,
        409
    );
    assert_eq!(
        call(&mut h, bot_auth, "chat_whoami", json!({}), NOW + 2).status,
        401
    );
    let ev_count: i64 = h
        .conn
        .query_row(
            "SELECT COUNT(*) FROM events WHERE action='delete_agent:oldbot'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(ev_count, 1);

    // Additional owner ops reject deleted agent IDs.
    let dummy_room = create_room(&mut h, "GuardRoom", true);
    assert_eq!(
        call(
            &mut h,
            owner_auth,
            "admin_grant",
            json!({"room_id": dummy_room, "id": "oldbot", "permission": "read"}),
            NOW + 2
        )
        .status,
        404
    );
    assert_eq!(
        call(
            &mut h,
            owner_auth,
            "admin_member",
            json!({"id": "oldbot", "permission": "read"}),
            NOW + 2
        )
        .status,
        404
    );
    assert_eq!(
        call(
            &mut h,
            owner_auth,
            "admin_set_agent_management",
            json!({"id": "oldbot", "enabled": true}),
            NOW + 2
        )
        .status,
        404
    );
    assert_eq!(
        call(
            &mut h,
            owner_auth,
            "admin_issue_room_key",
            json!({"id": "oldbot", "room_id": dummy_room, "permission": "read", "expected_key_id": null}),
            NOW + 2
        )
        .status,
        404
    );
    {
        let store = HostedStore {
            db: &h.conn,
            used: 1,
            max: 1_000_000,
            now_ms: (NOW + 2) * 1000,
        };
        let c = Call {
            db: &store,
            now: NOW + 2,
            random: &native::random().unwrap(),
            owner_hash: &h.owner_hash,
            guard: 0,
        };
        assert_eq!(
            c.execute(
                owner_auth,
                "admin_issue_remote_mcp_key",
                &json!({"id": "oldbot", "profile": "chat", "expected_key_id": null}),
            )
            .err()
            .map(|e| e.0),
            Some("NOT_FOUND")
        );
    }

    // BE-M1: manually reviving a deleted agent row is repaired when SCHEMA re-runs.
    h.conn
        .execute(
            "UPDATE identities SET disabled=0, token_hash=? WHERE id='oldbot'",
            params![hash(&bot_tok)],
        )
        .unwrap();
    h.conn.execute_batch(SCHEMA).unwrap();
    let (disabled, token_hash): (i64, Option<String>) = h
        .conn
        .query_row(
            "SELECT disabled, token_hash FROM identities WHERE id='oldbot'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(disabled, 1);
    assert!(token_hash.is_none());
    assert_eq!(
        call(&mut h, bot_auth, "chat_whoami", json!({}), NOW + 3).status,
        401
    );
}

#[test]
fn delete_agent_preserves_history_cleans_aux_tables_works_when_full_and_updates_live_sync() {
    let mut h = hub();
    h.conn.execute_batch(INBOX_SCHEMA).unwrap();
    let owner_session = setup_owner(&mut h);
    let owner_auth = Auth::Session(&owner_session);
    let (viewer_id, viewer_session) = add_member(&mut h, "viewer-k", "Viewer", "write");
    let viewer_auth = Auth::Session(&viewer_session);
    let (late_id, late_session) = add_member(&mut h, "late-k", "Late", "read");
    let late_auth = Auth::Session(&late_session);
    let (outsider_id, outsider_session) = add_member(&mut h, "out-k", "Out", "read");
    let outsider_auth = Auth::Session(&outsider_session);

    let bot_tok = add_agent(&mut h, "ghostbot", "Ghost Bot");
    let bot_auth = Auth::Agent(&bot_tok);

    let room = create_room(&mut h, "General", true);
    let priv_room = create_room(&mut h, "PrivateLater", false);
    let other_room = create_room(&mut h, "Other", true);

    ok(
        &mut h,
        owner_auth,
        "admin_grant",
        json!({"room_id": room, "id": "ghostbot", "permission": "write"}),
        NOW,
    );
    ok(
        &mut h,
        owner_auth,
        "admin_grant",
        json!({"room_id": priv_room, "id": "ghostbot", "permission": "write"}),
        NOW,
    );
    ok(
        &mut h,
        owner_auth,
        "admin_grant",
        json!({"room_id": other_room, "id": outsider_id, "permission": "read"}),
        NOW,
    );

    // Agent posts a message, creates a room, receives a reply/quote, reaction, bookmark, pin, mention.
    let agent_room = ok(
        &mut h,
        bot_auth,
        "chat_create_room",
        json!({"name": "BotRoom", "visibility": "open", "client_room_id": "br-1", "epoch": 0}),
        NOW,
    )["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let bot_msg = ok(
        &mut h,
        bot_auth,
        "chat_send",
        json!({"room_id": room, "body": "hello from ghostbot", "client_msg_id": "g1", "epoch": 0}),
        NOW,
    )["seq"]
        .as_i64()
        .unwrap();
    let priv_bot_msg = ok(
        &mut h,
        bot_auth,
        "chat_send",
        json!({"room_id": priv_room, "body": "before late joined", "client_msg_id": "gp1", "epoch": 0}),
        NOW,
    )["seq"]
        .as_i64()
        .unwrap();

    // Grant `late` access AFTER priv_bot_msg so `late` cannot see it (since_seq).
    ok(
        &mut h,
        owner_auth,
        "admin_grant",
        json!({"room_id": priv_room, "id": late_id, "permission": "read"}),
        NOW,
    );

    let owner_reply = ok(
        &mut h,
        owner_auth,
        "chat_send",
        json!({"room_id": room, "body": "replying to @ghostbot", "reply_to": bot_msg, "mentions": ["ghostbot"], "client_msg_id": "or1"}),
        NOW,
    )["seq"]
        .as_i64()
        .unwrap();
    let owner_mention_to_viewer = ok(
        &mut h,
        bot_auth,
        "chat_send",
        json!({"room_id": room, "body": "hi @Viewer", "mentions": [viewer_id], "client_msg_id": "g2", "epoch": 0}),
        NOW,
    )["seq"]
        .as_i64()
        .unwrap();
    ok(
        &mut h,
        viewer_auth,
        "chat_bookmark",
        json!({"seq": bot_msg, "bookmarked": true}),
        NOW,
    );
    ok(
        &mut h,
        viewer_auth,
        "chat_pin_message",
        json!({"room_id": room, "seq": bot_msg, "pinned": true}),
        NOW,
    );
    ok(
        &mut h,
        owner_auth,
        "chat_react",
        json!({"seq": bot_msg, "emoji": "👍", "active": true}),
        NOW,
    );

    // Populate auxiliary rows (hosted inbox, webhook, slots, pilot seat, wake history, avatar, management, room key, remote mcp key, uncommitted upload).
    let tiny_png = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";
    ok(
        &mut h,
        bot_auth,
        "chat_set_avatar",
        json!({"mime": "image/png", "data_base64": tiny_png, "epoch": 0}),
        NOW,
    );
    ok(
        &mut h,
        owner_auth,
        "admin_set_agent_management",
        json!({"id": "ghostbot", "enabled": true}),
        NOW,
    );
    let room_key = ok(
        &mut h,
        owner_auth,
        "admin_issue_room_key",
        json!({"id": "ghostbot", "room_id": room, "permission": "read", "expected_key_id": null}),
        NOW,
    )["token"]
        .as_str()
        .unwrap()
        .to_owned();
    {
        let tx = h.conn.unchecked_transaction().unwrap();
        let store = HostedStore {
            db: &tx,
            used: 1,
            max: 1_000_000,
            now_ms: NOW * 1000,
        };
        let c = Call {
            db: &store,
            now: NOW,
            random: &native::random().unwrap(),
            owner_hash: &h.owner_hash,
            guard: 0,
        };
        c.execute(
            owner_auth,
            "admin_inbox",
            &json!({"id": "ghostbot", "rooms": [room], "enabled": true, "mode": "poll"}),
        )
        .unwrap();
        tx.execute(
            "INSERT INTO inbox_slots(agent_id,sent_ms,attempt_id) VALUES('ghostbot',?,'slot-1')",
            params![NOW * 1000],
        )
        .unwrap();
        tx.execute(
            "INSERT INTO gadget_pilot_seats(agent_id,room_id,channel_id,grant_generation,inbox_revision,after_seq,marker_hash,side_chat_hash,key_hash,expires)
             VALUES('ghostbot',?,'chan-p',1,'rev',0,'m','s','k',?)",
            params![room, NOW + 1000],
        )
        .unwrap();
        tx.execute(
            "INSERT INTO muse_wake_room_history(agent_id,room_id) VALUES('ghostbot',?)",
            params![room],
        )
        .unwrap();
        tx.execute(
            "INSERT INTO message_reads(seq,viewer) VALUES(?,'ghostbot')",
            params![owner_reply],
        )
        .unwrap();
        let sess_hash: String = tx
            .query_row("SELECT hash FROM browser_sessions LIMIT 1", [], |r| r.get(0))
            .unwrap();
        tx.execute(
            "INSERT INTO attachment_uploads(id,actor,room_id,batch,slot,generation,session_hash,file_id,size,received,expires)
             VALUES('up-pending','ghostbot',?,'b1',0,0,?,NULL,10,0,?)",
            params![room, sess_hash, NOW + 600],
        )
        .unwrap();
        tx.execute(
            "INSERT INTO remote_mcp_keys(agent_id,key_id,token_hash,parent_token_hash,edge_generation,profile,room_id,permission,agent_generation,after_seq,created_at,expires_at)
             VALUES('ghostbot','rmcp-1','th1','pth1','eg1','room',?,'read',0,0,?,?)",
            params![room, NOW, NOW + 3600],
        )
        .unwrap();
        tx.commit().unwrap();
    }

    // Confirm normal message omits author.deleted before deletion.
    let pre_read = ok(&mut h, owner_auth, "chat_read", json!({"room_id": room}), NOW);
    let pre_bot_msg = pre_read["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["seq"] == bot_msg)
        .unwrap();
    assert!(pre_bot_msg["author"].get("deleted").is_none());

    // Capture browser_sync watch revision before deletion.
    let who_viewer = ok(&mut h, viewer_auth, "chat_whoami", json!({}), NOW);
    let cache_viewer = json!({"id": who_viewer["id"], "role": who_viewer["role"], "generation": who_viewer["generation"]});
    let sync_before = ok(
        &mut h,
        viewer_auth,
        "browser_sync",
        json!({
            "scope": cache_viewer,
            "watch": {
                "room_id": room,
                "tracked": [bot_msg, owner_reply],
                "visible": [bot_msg, owner_reply],
                "receipts": [],
                "people": [],
                "roster": false
            }
        }),
        NOW,
    );
    assert!(sync_before["watch"]["data"].get("deleted_agents").is_none());

    // Prepare live subscribers BEFORE deletion.
    let sub_owner_noroom = h
        .observer(NOW)
        .subscribe_browser_fetch(&owner_session, None)
        .unwrap();
    let sub_viewer_room = h
        .observer(NOW)
        .subscribe_browser_fetch(&viewer_session, Some(&room))
        .unwrap();
    let sub_late_priv = h
        .observer(NOW)
        .subscribe_browser_fetch(&late_session, Some(&priv_room))
        .unwrap();
    let sub_outsider_other = h
        .observer(NOW)
        .subscribe_browser_fetch(&outsider_session, Some(&other_room))
        .unwrap();

    // Disable ghostbot, set manual pause + storage_full, and delete permanently.
    ok(&mut h, owner_auth, "admin_revoke", json!({"id": "ghostbot"}), NOW);
    ok(&mut h, owner_auth, "admin_control", json!({"paused": true}), NOW);

    let del_change = {
        let tx = h.conn.unchecked_transaction().unwrap();
        let store = HostedStore {
            db: &tx,
            used: 999_999,
            max: 999_999, // storage_full!
            now_ms: (NOW + 10) * 1000,
        };
        let c = Call {
            db: &store,
            now: NOW + 10,
            random: &native::random().unwrap(),
            owner_hash: &h.owner_hash,
            guard: 0,
        };
        let r = c
            .execute(
                owner_auth,
                "admin_delete_agent",
                &json!({"id": "ghostbot", "confirm_id": "ghostbot"}),
            )
            .unwrap();
        assert_eq!(r.status, 200);
        assert_eq!(r.data, json!({"id": "ghostbot", "deleted": true}));
        tx.commit().unwrap();
        r.change.unwrap()
    };

    // Unpause for read checks.
    let epoch = ok(&mut h, owner_auth, "chat_whoami", json!({}), NOW)["epoch"].clone();
    ok(
        &mut h,
        owner_auth,
        "admin_control",
        json!({"paused": false, "epoch": epoch}),
        NOW,
    );

    // Auxiliary tables cleaned cleanly.
    for (tbl, col) in [
        ("agent_management", "agent_id"),
        ("room_agent_keys", "agent_id"),
        ("remote_mcp_keys", "agent_id"),
        ("inbox_agents", "agent_id"),
        ("inbox_channels", "agent_id"),
        ("inbox_slots", "agent_id"),
        ("gadget_pilot_seats", "agent_id"),
        ("muse_wake_room_history", "agent_id"),
        ("room_grants", "id"),
        ("agent_types", "agent_id"),
        ("avatars", "identity_id"),
        ("message_mentions", "target_id"),
        ("message_reads", "viewer"),
        ("attachment_uploads", "actor"),
    ] {
        let n: i64 = h
            .conn
            .query_row(
                &format!("SELECT COUNT(*) FROM {tbl} WHERE {col}='ghostbot'"),
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(n, 0, "expected 0 rows in {tbl}.{col}");
    }
    assert_eq!(
        call(&mut h, Auth::RoomAgent(&room_key), "chat_whoami", json!({}), NOW).status,
        401
    );
    assert_eq!(
        call(&mut h, viewer_auth, "chat_avatar", json!({"id": "ghostbot"}), NOW).status,
        404
    );

    // Room created by deleted agent is preserved.
    let rooms_after = ok(&mut h, owner_auth, "chat_list_rooms", json!({}), NOW);
    assert!(rooms_after.as_array().unwrap().iter().any(|r| r["id"] == agent_room));

    // Past messages stay intact with author.deleted=true & reference.author.deleted=true.
    let read_after = ok(&mut h, viewer_auth, "chat_read", json!({"room_id": room}), NOW);
    let msgs = read_after["messages"].as_array().unwrap();
    let m_bot = msgs.iter().find(|m| m["seq"] == bot_msg).unwrap();
    assert_eq!(m_bot["body"], "hello from ghostbot");
    assert_eq!(m_bot["author"]["deleted"], true);
    assert_eq!(m_bot["reactions"][0]["emoji"], "👍");

    let m_reply = msgs.iter().find(|m| m["seq"] == owner_reply).unwrap();
    assert!(m_reply["author"].get("deleted").is_none());
    assert_eq!(m_reply["reference"]["author"]["id"], "ghostbot");
    assert_eq!(m_reply["reference"]["author"]["deleted"], true);

    // Search, bookmarks, pins, mentions, export all carry author.deleted=true.
    let search = ok(&mut h, viewer_auth, "chat_search", json!({"query": "ghostbot"}), NOW);
    let s_msgs = search["messages"].as_array().unwrap();
    let s_bot = s_msgs.iter().find(|m| m["seq"] == bot_msg).unwrap();
    assert_eq!(s_bot["author"]["deleted"], true);
    let s_reply = s_msgs.iter().find(|m| m["seq"] == owner_reply).unwrap();
    assert_eq!(s_reply["reference"]["author"]["deleted"], true);
    let bms = ok(&mut h, viewer_auth, "chat_bookmarks", json!({}), NOW);
    assert_eq!(bms["messages"][0]["author"]["deleted"], true);
    let pins = ok(&mut h, viewer_auth, "chat_pinned_messages", json!({"room_id": room}), NOW);
    assert_eq!(pins["messages"][0]["author"]["deleted"], true);
    let mentions = ok(&mut h, viewer_auth, "chat_mentions", json!({"room_id": room}), NOW);
    assert_eq!(mentions["messages"][0]["seq"], owner_mention_to_viewer);
    assert_eq!(mentions["messages"][0]["author"]["deleted"], true);
    let exp = ok(&mut h, owner_auth, "admin_export", json!({}), NOW);
    let exp_bot = exp["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["seq"] == bot_msg)
        .unwrap();
    assert_eq!(exp_bot["author"]["deleted"], true);

    // Live Change::AgentDeleted ACL checks (before archiving bumps non-owner generation):
    let BrowserDelta::Delta(owner_frame) = h
        .observer(NOW)
        .publish_browser(&sub_owner_noroom, &del_change, false)
    else {
        panic!("expected owner delta even with no room selected");
    };
    assert_eq!(owner_frame["deleted_agent"], "ghostbot");
    assert!(owner_frame["person"].is_object());

    let BrowserDelta::Delta(viewer_frame) = h
        .observer(NOW)
        .publish_browser(&sub_viewer_room, &del_change, false)
    else {
        panic!("expected viewer delta for room with ghostbot post");
    };
    assert_eq!(viewer_frame["deleted_agent"], "ghostbot");

    assert!(matches!(
        h.observer(NOW)
            .publish_browser(&sub_late_priv, &del_change, false),
        BrowserDelta::Skip
    ));
    assert!(matches!(
        h.observer(NOW)
            .publish_browser(&sub_outsider_other, &del_change, false),
        BrowserDelta::Skip
    ));

    // browser_sync watch flips revision and reports deleted_agents: ["ghostbot"].
    let sync_after = ok(
        &mut h,
        viewer_auth,
        "browser_sync",
        json!({
            "scope": cache_viewer,
            "watch": {
                "room_id": room,
                "tracked": [bot_msg, owner_reply],
                "visible": [bot_msg, owner_reply],
                "receipts": [],
                "people": [],
                "roster": false,
                "revision": sync_before["watch"]["revision"]
            }
        }),
        NOW,
    );
    assert_ne!(
        sync_after["watch"]["revision"],
        sync_before["watch"]["revision"]
    );
    assert_eq!(
        sync_after["watch"]["data"]["deleted_agents"],
        json!(["ghostbot"])
    );

    // BE-L2: tracking ONLY owner_reply (whose visible reference author is deleted ghostbot)
    // still includes "ghostbot" in watch.data.deleted_agents.
    let sync_ref_only = ok(
        &mut h,
        viewer_auth,
        "browser_sync",
        json!({
            "scope": cache_viewer,
            "watch": {
                "room_id": room,
                "tracked": [owner_reply],
                "visible": [owner_reply],
                "receipts": [],
                "people": [],
                "roster": false
            }
        }),
        NOW,
    );
    assert_eq!(
        sync_ref_only["watch"]["data"]["deleted_agents"],
        json!(["ghostbot"])
    );

    // Archived room history carries author.deleted=true & reference.author.deleted=true.
    let v_room = ok(&mut h, owner_auth, "chat_list_rooms", json!({}), NOW)
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] == room)
        .unwrap()["room_version"]
        .as_i64()
        .unwrap();
    ok(
        &mut h,
        owner_auth,
        "admin_archive_room",
        json!({"room_id": room, "expected_version": v_room, "archived": true}),
        NOW,
    );
    let arch = ok(
        &mut h,
        owner_auth,
        "admin_read_archived_room",
        json!({"room_id": room, "expected_version": v_room + 1}),
        NOW,
    );
    let arch_bot = arch["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["seq"] == bot_msg)
        .unwrap();
    assert_eq!(arch_bot["author"]["deleted"], true);
    let arch_reply = arch["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["seq"] == owner_reply)
        .unwrap();
    assert_eq!(arch_reply["reference"]["author"]["deleted"], true);

    // Verify `late` does NOT learn about priv_bot_msg (pre-since_seq) or ghostbot.
    let late_read = ok(&mut h, late_auth, "chat_read", json!({"room_id": priv_room}), NOW);
    assert!(late_read["messages"]
        .as_array()
        .unwrap()
        .iter()
        .all(|m| m["seq"] != priv_bot_msg));
    assert!(late_read["messages"].as_array().unwrap().is_empty());
    let _ = outsider_auth;
}

#[test]
fn deleted_message_by_deleted_agent_does_not_leak_in_watch_or_live_delta() {
    let mut h = hub();
    let owner_session = setup_owner(&mut h);
    let owner_auth = Auth::Session(&owner_session);
    let (_, viewer_session) = add_member(&mut h, "v2-k", "Viewer2", "read");
    let viewer_auth = Auth::Session(&viewer_session);
    let bot_tok = add_agent(&mut h, "tempbot", "Temp Bot");
    let bot_auth = Auth::Agent(&bot_tok);
    let room = create_room(&mut h, "TempRoom", true);

    ok(
        &mut h,
        owner_auth,
        "admin_grant",
        json!({"room_id": room, "id": "tempbot", "permission": "write"}),
        NOW,
    );
    let posted_seq = ok(
        &mut h,
        bot_auth,
        "chat_send",
        json!({"room_id": room, "body": "ephemeral", "client_msg_id": "t1", "epoch": 0}),
        NOW,
    )["seq"]
        .as_i64()
        .unwrap();
    ok(&mut h, bot_auth, "chat_delete", json!({"seq": posted_seq, "epoch": 0}), NOW);

    let sub_viewer = h
        .observer(NOW)
        .subscribe_browser_fetch(&viewer_session, Some(&room))
        .unwrap();
    let who_viewer = ok(&mut h, viewer_auth, "chat_whoami", json!({}), NOW);
    let cache_viewer = json!({"id": who_viewer["id"], "role": who_viewer["role"], "generation": who_viewer["generation"]});

    ok(&mut h, owner_auth, "admin_revoke", json!({"id": "tempbot"}), NOW);
    let del_change = call(
        &mut h,
        owner_auth,
        "admin_delete_agent",
        json!({"id": "tempbot", "confirm_id": "tempbot"}),
        NOW + 1,
    )
    .change
    .unwrap();

    // Non-owner subscriber must NOT receive Change::AgentDeleted when only deleted messages exist.
    assert!(matches!(
        h.observer(NOW + 1)
            .publish_browser(&sub_viewer, &del_change, false),
        BrowserDelta::Skip
    ));

    // browser_sync watch probing the deleted seq must return it in unavailable and omit deleted_agents.
    let sync = ok(
        &mut h,
        viewer_auth,
        "browser_sync",
        json!({
            "scope": cache_viewer,
            "watch": {
                "room_id": room,
                "tracked": [posted_seq],
                "visible": [],
                "receipts": [],
                "people": [],
                "roster": false
            }
        }),
        NOW + 1,
    );
    assert_eq!(sync["watch"]["data"]["unavailable"], json!([posted_seq]));
    assert!(sync["watch"]["data"].get("deleted_agents").is_none());
}
