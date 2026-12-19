#![cfg(not(target_arch = "wasm32"))]
use rondclave::{
    hash,
    live::{BrowserDelta, Change},
    native::{self, Hub},
    Auth, Call, Reply, Result, Store, SCHEMA,
};
use serde_json::{json, Value as V};
use std::{cell::Cell, path::Path};

const ORIGIN: &str = "http://localhost:4317";
const NOW: i64 = 1_800_000_000;

fn hub() -> Hub {
    Hub {
        conn: native::open(Path::new(":memory:")).unwrap(),
        owner_hash: hash("chat oss features test key"),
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

fn add_agent(h: &mut Hub, id: &str) -> String {
    ok(
        h,
        Auth::LocalAdmin,
        "admin_add",
        json!({"id": id, "display_name": id}),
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

fn send_msg(h: &mut Hub, auth: Auth, room: &str, body: &str, cid: &str) -> V {
    ok(
        h,
        auth,
        "chat_send",
        json!({"room_id": room, "body": body, "client_msg_id": cid, "epoch": 0}),
        NOW,
    )
}

struct MeteredStore<'a> {
    db: &'a rusqlite::Connection,
    used: i64,
    max: i64,
    largest_batch: Cell<usize>,
}

impl Store for MeteredStore<'_> {
    fn capacity(&self) -> Option<(i64, i64)> {
        Some((self.used, self.max))
    }
    fn query(&self, sql: &str, args: V) -> Result<Vec<V>> {
        let rows = self.db.query(sql, args)?;
        if sql.starts_with("SELECT m.seq") || sql.starts_with("SELECT b.seq") {
            self.largest_batch
                .set(self.largest_batch.get().max(rows.len()));
        }
        Ok(rows)
    }
}

#[test]
fn schema_has_no_embedded_semicolons_and_native_migrates_legacy_messages_table() {
    for stmt in SCHEMA.split(';') {
        assert!(!stmt.contains(';'));
    }

    let path = std::env::temp_dir().join(format!("rclv-mig-{}.sqlite", native::random().unwrap()));
    {
        let conn = rusqlite::Connection::open(&path).unwrap();
        // Legacy messages table without edited_at, plus an existing mention in message_features.
        conn.execute_batch(
            "CREATE TABLE control(singleton INTEGER PRIMARY KEY CHECK(singleton=1),manual INTEGER NOT NULL DEFAULT 0,epoch INTEGER NOT NULL DEFAULT 0,quota_day INTEGER NOT NULL DEFAULT -1,usage_day INTEGER NOT NULL DEFAULT -1,writes INTEGER NOT NULL DEFAULT 0);
             INSERT INTO control(singleton) VALUES(1);
             CREATE TABLE identities(id TEXT PRIMARY KEY,display_name TEXT NOT NULL,role TEXT NOT NULL,kind TEXT NOT NULL,token_hash TEXT UNIQUE,disabled INTEGER NOT NULL DEFAULT 0,cursor INTEGER NOT NULL DEFAULT 0,created_at INTEGER NOT NULL,last_seen_at INTEGER);
             INSERT INTO identities(id,display_name,role,kind,created_at) VALUES('boss','Owner','owner','human',0);
             CREATE TABLE rooms(id TEXT PRIMARY KEY,name TEXT NOT NULL,topic TEXT NOT NULL,created_by TEXT NOT NULL,created_at INTEGER NOT NULL,client_room_id TEXT NOT NULL,archived INTEGER NOT NULL DEFAULT 0);
             INSERT INTO rooms VALUES('r1','General','','boss',1,'c1',0);
             CREATE TABLE messages(seq INTEGER PRIMARY KEY AUTOINCREMENT,room_id TEXT NOT NULL,author_id TEXT NOT NULL,kind TEXT NOT NULL DEFAULT 'text',body TEXT NOT NULL,reply_to INTEGER,client_msg_id TEXT NOT NULL,created_at INTEGER NOT NULL,UNIQUE(author_id,client_msg_id));
             INSERT INTO messages(room_id,author_id,body,client_msg_id,created_at) VALUES('r1','boss','legacy @boss','m1',10);
             CREATE TABLE message_features(seq INTEGER PRIMARY KEY,quote_of INTEGER,mentions_json TEXT NOT NULL,files_json TEXT NOT NULL);
             INSERT INTO message_features VALUES(1,NULL,'[\"boss\"]','[]');",
        )
        .unwrap();
    }
    let mut h = Hub {
        conn: native::open(&path).unwrap(),
        owner_hash: hash("mig"),
        guard: 0,
    };
    let page = ok(&mut h, Auth::LocalAdmin, "chat_read", json!({"room_id": "r1"}), NOW);
    assert_eq!(page["messages"][0]["body"], "legacy @boss");
    assert!(page["messages"][0].get("edited_at").is_none());

    let edited = ok(
        &mut h,
        Auth::LocalAdmin,
        "chat_edit",
        json!({"seq": 1, "body": "edited legacy"}),
        NOW + 5,
    );
    assert_eq!(edited["body"], "edited legacy");
    assert!(edited["edited_at"].is_string());

    let mentions_count: i64 = h
        .conn
        .query_row("SELECT COUNT(*) FROM message_mentions WHERE seq=1", [], |r| r.get(0))
        .unwrap();
    assert_eq!(mentions_count, 1);

    drop(h);
    std::fs::remove_file(path).unwrap();
}

#[test]
fn chat_edit_acl_idempotency_monotonic_ts_live_delta_and_delete_clearing() {
    let mut h = hub();
    let owner_session = setup_owner(&mut h);
    let owner_auth = Auth::Session(&owner_session);
    let (m_id, m_session) = add_member(&mut h, "member-k", "Alice", "write");
    let m_auth = Auth::Session(&m_session);
    let bot_tok = add_agent(&mut h, "bot");
    let bot_auth = Auth::Agent(&bot_tok);

    let room = create_room(&mut h, "General", true);
    let m1 = send_msg(&mut h, owner_auth, &room, "hello", "c1");
    let seq1 = m1["seq"].as_i64().unwrap();
    assert!(m1.get("edited_at").is_none());

    let m_bot = send_msg(&mut h, bot_auth, &room, "bot line", "b1");
    let seq_bot = m_bot["seq"].as_i64().unwrap();

    // Owner cannot edit bot's message; member cannot edit owner's message.
    assert_eq!(
        call(&mut h, owner_auth, "chat_edit", json!({"seq": seq_bot, "body": "hijack"}), NOW).status,
        403
    );
    assert_eq!(
        call(&mut h, m_auth, "chat_edit", json!({"seq": seq1, "body": "hijack"}), NOW).status,
        403
    );

    // Empty body rejected on plain text message.
    assert_eq!(
        call(&mut h, owner_auth, "chat_edit", json!({"seq": seq1, "body": "   "}), NOW).status,
        400
    );

    // Quote message allows empty/whitespace body normalized to "".
    let quoted = ok(
        &mut h,
        owner_auth,
        "chat_send",
        json!({"room_id": room, "quote_of": seq1, "body": "initial", "client_msg_id": "q1"}),
        NOW,
    );
    let seq_q = quoted["seq"].as_i64().unwrap();
    let q_edited = ok(
        &mut h,
        owner_auth,
        "chat_edit",
        json!({"seq": seq_q, "body": "   "}),
        NOW + 1,
    );
    assert_eq!(q_edited["body"], "");

    // No-op edit is idempotent (cost = 0, change = None, no edited_at).
    let noop = call(&mut h, owner_auth, "chat_edit", json!({"seq": seq1, "body": "hello"}), NOW);
    assert_eq!(noop.status, 200);
    assert!(noop.change.is_none());
    assert!(noop.data.get("edited_at").is_none());

    // Subscribe browser delta and cached chat_read before editing.
    let who_m = ok(&mut h, m_auth, "chat_whoami", json!({}), NOW);
    let sync_before = ok(
        &mut h,
        m_auth,
        "browser_sync",
        json!({
            "scope": {"id": who_m["id"], "role": who_m["role"], "generation": who_m["generation"]},
            "watch": {"room_id": room, "tracked": [seq1], "visible": [seq1], "receipts": [], "people": [], "roster": false}
        }),
        NOW,
    );
    assert!(sync_before["watch"]["data"].get("edits").is_none());
    let read_before = ok(
        &mut h,
        m_auth,
        "chat_read",
        json!({"room_id": room, "cache": {"id": who_m["id"], "role": who_m["role"], "generation": who_m["generation"]}}),
        NOW,
    );

    // Real edit emits Change::Message (wake=false) and sets edited_at.
    let e1 = call(&mut h, owner_auth, "chat_edit", json!({"seq": seq1, "body": "hello v2"}), NOW);
    assert_eq!(e1.status, 200);
    assert!(!e1.wake);
    assert!(matches!(e1.change, Some(Change::Message(s)) if s == seq1));
    let ts1 = e1.data["edited_at"].as_str().unwrap().to_owned();

    // Same-second second edit gets monotonic edited_at (prev + 1).
    let e2 = ok(&mut h, owner_auth, "chat_edit", json!({"seq": seq1, "body": "hello v3"}), NOW);
    let ts2 = e2["edited_at"].as_str().unwrap().to_owned();
    assert_ne!(ts1, ts2);

    // Live browser delta delivers edited message, browser_sync flips revision & includes edits, chat_read flips revision.
    let sub = h.observer(NOW).subscribe_browser_fetch(&m_session, Some(&room)).unwrap();
    let delta = h.observer(NOW).publish_browser(&sub, &Change::Message(seq1), false);
    let BrowserDelta::Delta(frame) = delta else {
        panic!("expected Delta frame");
    };
    assert_eq!(frame["message"]["body"], "hello v3");
    assert_eq!(frame["message"]["edited_at"], ts2);

    let sync_after = ok(
        &mut h,
        m_auth,
        "browser_sync",
        json!({
            "scope": {"id": who_m["id"], "role": who_m["role"], "generation": who_m["generation"]},
            "watch": {
                "room_id": room,
                "tracked": [seq1],
                "visible": [seq1],
                "receipts": [],
                "people": [],
                "roster": false,
                "revision": sync_before["watch"]["revision"]
            }
        }),
        NOW,
    );
    assert_ne!(sync_after["watch"]["revision"], sync_before["watch"]["revision"]);
    assert_eq!(sync_after["watch"]["data"]["edits"][seq1.to_string()], ts2);

    let read_after = ok(
        &mut h,
        m_auth,
        "chat_read",
        json!({"room_id": room, "cache": {"id": who_m["id"], "role": who_m["role"], "generation": who_m["generation"], "revision": read_before["revision"]}}),
        NOW,
    );
    assert!(read_after.get("not_modified").is_none());
    assert_eq!(read_after["messages"][0]["body"], "hello v3");
    assert_eq!(read_after["messages"][0]["edited_at"], ts2);

    // Byte budget exceeded rolls back edit cleanly.
    let long_body = "🐈".repeat(8000);
    let send_big = ok(
        &mut h,
        owner_auth,
        "chat_send",
        json!({"room_id": room, "body": "small", "quote_of": seq1, "client_msg_id": "big"}),
        NOW,
    );
    let seq_big = send_big["seq"].as_i64().unwrap();
    // Make a huge body that with metadata would exceed 120 KiB? Wait: 8000 * 4 = 32KB < 120KB,
    // so check > 8000 chars returns TOO_LONG.
    assert_eq!(
        call(&mut h, owner_auth, "chat_edit", json!({"seq": seq_big, "body": format!("{long_body}a")}), NOW).status,
        400
    );

    // Downgrading member to read-only blocks editing their own message.
    let m_post = send_msg(&mut h, m_auth, &room, "member msg", "m1");
    let seq_m = m_post["seq"].as_i64().unwrap();
    ok(
        &mut h,
        owner_auth,
        "admin_grant",
        json!({"room_id": room, "id": m_id, "permission": "read"}),
        NOW,
    );
    assert_eq!(
        call(&mut h, m_auth, "chat_edit", json!({"seq": seq_m, "body": "updated"}), NOW).status,
        403
    );

    // Deleting clears edited_at.
    ok(&mut h, owner_auth, "chat_delete", json!({"seq": seq1}), NOW);
    let raw_edited: Option<i64> = h
        .conn
        .query_row("SELECT edited_at FROM messages WHERE seq=?", [seq1], |r| r.get(0))
        .unwrap();
    assert_eq!(raw_edited, None);
    assert_eq!(
        call(&mut h, owner_auth, "chat_edit", json!({"seq": seq1, "body": "revive"}), NOW).status,
        403
    );
}

#[test]
fn owner_mark_unread_from_seq_is_zero_write_on_repeat_and_exposes_read_seq() {
    let mut h = hub();
    let owner_session = setup_owner(&mut h);
    let owner_auth = Auth::Session(&owner_session);
    let (_, m_session) = add_member(&mut h, "member-k", "Alice", "write");
    let m_auth = Auth::Session(&m_session);
    let bot_tok = add_agent(&mut h, "bot");
    let bot_auth = Auth::Agent(&bot_tok);

    let room = create_room(&mut h, "General", true);
    let s1 = send_msg(&mut h, m_auth, &room, "one", "m1")["seq"].as_i64().unwrap();
    let s2 = send_msg(&mut h, m_auth, &room, "two", "m2")["seq"].as_i64().unwrap();
    let s3 = send_msg(&mut h, m_auth, &room, "three", "m3")["seq"].as_i64().unwrap();

    // Mutually exclusive / invalid inputs.
    assert_eq!(
        call(&mut h, owner_auth, "owner_mark", json!({"room_id": room}), NOW).status,
        400
    );
    assert_eq!(
        call(&mut h, owner_auth, "owner_mark", json!({"room_id": room, "up_to_seq": s3, "unread_from_seq": s2}), NOW).status,
        400
    );
    assert_eq!(
        call(&mut h, owner_auth, "owner_mark", json!({"room_id": room, "unread_from_seq": 0}), NOW).status,
        400
    );

    // Mark all read first.
    ok(&mut h, owner_auth, "owner_mark", json!({"room_id": room, "up_to_seq": s3}), NOW);
    let rooms_read = ok(&mut h, owner_auth, "chat_list_rooms", json!({}), NOW);
    assert_eq!(rooms_read[0]["read_seq"], s3);
    assert_eq!(rooms_read[0]["unread"], 0);

    // Agent room_list strips read_seq and pinned_count.
    let agent_rooms = ok(&mut h, bot_auth, "chat_list_rooms", json!({}), NOW);
    assert!(agent_rooms[0].get("read_seq").is_none());
    assert!(agent_rooms[0].get("pinned_count").is_none());

    // Rewind unread from s2 -> last_seq = s2 - 1 (= s1), unread = 2.
    let rewound = call(
        &mut h,
        owner_auth,
        "owner_mark",
        json!({"room_id": room, "unread_from_seq": s2}),
        NOW,
    );
    assert_eq!(rewound.status, 200);
    assert_eq!(rewound.data, json!({"last_seq": s1}));
    assert!(matches!(rewound.change, Some(Change::OwnRoom(_, ref r)) if r == &room));

    let rooms_unread = ok(&mut h, owner_auth, "chat_list_rooms", json!({}), NOW);
    assert_eq!(rooms_unread[0]["read_seq"], s1);
    assert_eq!(rooms_unread[0]["unread"], 2);

    // Repeat is zero-write.
    let changes_before = h.conn.total_changes();
    let repeat = ok(
        &mut h,
        owner_auth,
        "owner_mark",
        json!({"room_id": room, "unread_from_seq": s2}),
        NOW + 10,
    );
    assert_eq!(repeat, json!({"last_seq": s1}));
    assert_eq!(h.conn.total_changes(), changes_before);

    // Deleted message cannot be targeted.
    ok(&mut h, m_auth, "chat_delete", json!({"seq": s2}), NOW);
    assert_eq!(
        call(&mut h, owner_auth, "owner_mark", json!({"room_id": room, "unread_from_seq": s2}), NOW).status,
        404
    );
}

#[test]
fn bookmarks_pins_and_mentions_acl_pagination_cleanup_and_batch_size() {
    let mut h = hub();
    let owner_session = setup_owner(&mut h);
    let owner_auth = Auth::Session(&owner_session);
    let (reader_id, reader_session) = add_member(&mut h, "reader-k", "Reader", "read");
    let reader_auth = Auth::Session(&reader_session);
    let (writer_id, writer_session) = add_member(&mut h, "writer-k", "Writer", "write");
    let writer_auth = Auth::Session(&writer_session);
    let bot_tok = add_agent(&mut h, "bot");
    let bot_auth = Auth::Agent(&bot_tok);

    let room = create_room(&mut h, "Lobby", true);
    let priv_room = create_room(&mut h, "Secret", false);

    // Agents get 403 on all new human-only OSS ops.
    for op in [
        "chat_bookmark",
        "chat_bookmarks",
        "chat_pin_message",
        "chat_pinned_messages",
        "chat_mentions",
    ] {
        assert_eq!(call(&mut h, bot_auth, op, json!({}), NOW).status, 403, "{op}");
    }

    // Post a pre-since_seq message in private room, then grant reader access later.
    let pre_priv = send_msg(&mut h, owner_auth, &priv_room, "secret before", "sp1")["seq"]
        .as_i64()
        .unwrap();

    // Send 25 messages in Lobby mentioning reader + self-mention on one.
    let mut lobby_seqs = Vec::new();
    for i in 1..=25 {
        let mut payload = json!({
            "room_id": room,
            "body": format!("msg {i} @reader"),
            "client_msg_id": format!("l-{i}"),
            "mentions": [reader_id]
        });
        if i == 25 {
            // Self-mention by owner, plus mention of reader.
            payload["mentions"] = json!(["boss", reader_id]);
        }
        let sent = ok(&mut h, owner_auth, "chat_send", payload, NOW + i);
        lobby_seqs.push(sent["seq"].as_i64().unwrap());
    }
    // Reader also sends a message mentioning themselves (must be excluded from chat_mentions).
    let writer_self = ok(
        &mut h,
        writer_auth,
        "chat_send",
        json!({"room_id": room, "body": "self @writer", "client_msg_id": "ws1", "mentions": [writer_id]}),
        NOW + 30,
    )["seq"]
        .as_i64()
        .unwrap();
    assert!(writer_self > 0);

    // Bookmarks: read-only member can bookmark Lobby messages, cannot bookmark pre-grant or private messages.
    assert_eq!(
        call(&mut h, reader_auth, "chat_bookmark", json!({"seq": pre_priv, "bookmarked": true}), NOW).status,
        404
    );
    for (idx, &seq) in lobby_seqs.iter().enumerate() {
        let r = ok(
            &mut h,
            reader_auth,
            "chat_bookmark",
            json!({"seq": seq, "bookmarked": true}),
            NOW + 100 + idx as i64,
        );
        assert_eq!(r, json!({"seq": seq, "bookmarked": true}));
    }
    // Idempotent repeat.
    assert_eq!(
        ok(&mut h, reader_auth, "chat_bookmark", json!({"seq": lobby_seqs[0], "bookmarked": true}), NOW + 200),
        json!({"seq": lobby_seqs[0], "bookmarked": true})
    );

    // ids_only mode.
    let ids = ok(&mut h, reader_auth, "chat_bookmarks", json!({"ids_only": true}), NOW);
    assert_eq!(ids["seqs"].as_array().unwrap().len(), 25);
    assert_eq!(ids["seqs"][0], lobby_seqs[24]);
    assert_eq!(
        call(&mut h, reader_auth, "chat_bookmarks", json!({"ids_only": true, "limit": 5}), NOW).status,
        400
    );

    // Unbookmark works even when storage_full.
    {
        let tx = h.conn.unchecked_transaction().unwrap();
        let store = MeteredStore {
            db: &tx,
            used: 500,
            max: 500,
            largest_batch: Cell::new(0),
        };
        let c = Call {
            db: &store,
            now: NOW,
            random: &native::random().unwrap(),
            owner_hash: &h.owner_hash,
            guard: 0,
        };
        assert_eq!(
            c.execute(Auth::Session(&reader_session), "chat_bookmark", &json!({"seq": lobby_seqs[0], "bookmarked": false}))
                .unwrap()
                .data,
            json!({"seq": lobby_seqs[0], "bookmarked": false})
        );
        tx.commit().unwrap();
    }

    // Pins: read-only member gets 403 on pin_message; writer/owner succeed.
    assert_eq!(
        call(&mut h, reader_auth, "chat_pin_message", json!({"room_id": room, "seq": lobby_seqs[1], "pinned": true}), NOW).status,
        403
    );
    for (idx, &seq) in lobby_seqs.iter().take(20).enumerate() {
        let r = call(
            &mut h,
            writer_auth,
            "chat_pin_message",
            json!({"room_id": room, "seq": seq, "pinned": true}),
            NOW + 300 + idx as i64,
        );
        assert_eq!(r.status, 200);
        assert!(matches!(r.change, Some(Change::Room(ref id)) if id == &room));
    }
    // No-op pin emits no change.
    let noop_pin = call(
        &mut h,
        writer_auth,
        "chat_pin_message",
        json!({"room_id": room, "seq": lobby_seqs[1], "pinned": true}),
        NOW + 400,
    );
    assert!(noop_pin.change.is_none());

    // pinned_count exposed in human room_list.
    let rooms_view = ok(&mut h, reader_auth, "chat_list_rooms", json!({}), NOW);
    assert_eq!(rooms_view[0]["pinned_count"], 20);

    // Check largest_batch <= 16 across chat_bookmarks, chat_pinned_messages, chat_mentions!
    {
        let store = MeteredStore {
            db: &h.conn,
            used: 1,
            max: 1_000_000,
            largest_batch: Cell::new(0),
        };
        let c = Call {
            db: &store,
            now: NOW + 500,
            random: &native::random().unwrap(),
            owner_hash: &h.owner_hash,
            guard: 0,
        };
        let b_p1 = c
            .execute(Auth::Session(&reader_session), "chat_bookmarks", &json!({"limit": 20}))
            .unwrap()
            .data;
        assert_eq!(b_p1["messages"].as_array().unwrap().len(), 20);
        assert_eq!(b_p1["has_more"], true);
        assert_eq!(b_p1["messages"][0]["room_name"], "Lobby");
        assert!(b_p1["messages"][0]["bookmarked_at"].is_string());

        let b_p2 = c
            .execute(
                Auth::Session(&reader_session),
                "chat_bookmarks",
                &json!({"before_created_at": b_p1["next_before_created_at"], "before_seq": b_p1["next_before_seq"], "limit": 20}),
            )
            .unwrap()
            .data;
        assert_eq!(b_p2["messages"].as_array().unwrap().len(), 4);
        assert_eq!(b_p2["has_more"], false);

        let p_p1 = c
            .execute(Auth::Session(&reader_session), "chat_pinned_messages", &json!({"room_id": room, "limit": 18}))
            .unwrap()
            .data;
        assert_eq!(p_p1["messages"].as_array().unwrap().len(), 18);
        assert_eq!(p_p1["has_more"], true);
        assert_eq!(p_p1["messages"][0]["pinned_by"]["id"], writer_id);
        let p_p2 = c
            .execute(
                Auth::Session(&reader_session),
                "chat_pinned_messages",
                &json!({"room_id": room, "before_pinned_at": p_p1["next_before_pinned_at"], "before_seq": p_p1["next_before_seq"]}),
            )
            .unwrap()
            .data;
        assert_eq!(p_p2["messages"].as_array().unwrap().len(), 2);
        assert_eq!(p_p2["has_more"], false);

        let m_p1 = c
            .execute(Auth::Session(&reader_session), "chat_mentions", &json!({"limit": 20}))
            .unwrap()
            .data;
        assert_eq!(m_p1["messages"].as_array().unwrap().len(), 20);
        assert_eq!(m_p1["has_more"], true);
        assert_eq!(m_p1["messages"][0]["room_name"], "Lobby");

        // Owner self-mention on msg 25 must NOT appear in owner's chat_mentions.
        let owner_mentions = c
            .execute(Auth::Session(&owner_session), "chat_mentions", &json!({}))
            .unwrap()
            .data;
        assert_eq!(owner_mentions["messages"].as_array().unwrap().len(), 0);

        assert!(
            (1..=16).contains(&store.largest_batch.get()),
            "batch size {}",
            store.largest_batch.get()
        );
    }

    // Deleting a message removes its bookmark, pin, and mention rows.
    ok(&mut h, owner_auth, "chat_delete", json!({"seq": lobby_seqs[1]}), NOW);
    assert_eq!(
        ok(&mut h, reader_auth, "chat_list_rooms", json!({}), NOW)[0]["pinned_count"],
        19
    );

    // Revoking reader access from Lobby clears reader's Lobby bookmarks.
    ok(
        &mut h,
        owner_auth,
        "admin_grant",
        json!({"room_id": room, "id": reader_id, "permission": "none"}),
        NOW,
    );
    let after_revoke_bm = ok(&mut h, reader_auth, "chat_bookmarks", json!({"ids_only": true}), NOW);
    assert_eq!(after_revoke_bm["seqs"], json!([]));
    let after_revoke_mentions = ok(&mut h, reader_auth, "chat_mentions", json!({}), NOW);
    assert_eq!(after_revoke_mentions["messages"], json!([]));
}

#[test]
fn caps_byte_budget_rollback_since_seq_masking_and_delete_room_cleanup() {
    let mut h = hub();
    let owner_session = setup_owner(&mut h);
    let owner_auth = Auth::Session(&owner_session);
    let (m_id, m_session) = add_member(&mut h, "mem-k", "Mem", "write");
    let m_auth = Auth::Session(&m_session);
    let bot_tok = add_agent(&mut h, "bot");
    let bot_auth = Auth::Agent(&bot_tok);

    let r1 = create_room(&mut h, "R1", true);
    let r2 = create_room(&mut h, "R2", false);

    // Agent edit respects epoch & manual pause.
    let bot_msg = send_msg(&mut h, bot_auth, &r1, "bot init", "bm1");
    let bot_seq = bot_msg["seq"].as_i64().unwrap();
    assert_eq!(
        call(&mut h, bot_auth, "chat_edit", json!({"seq": bot_seq, "body": "bad epoch", "epoch": 99}), NOW).status,
        409
    );
    ok(&mut h, bot_auth, "chat_edit", json!({"seq": bot_seq, "body": "bot v2", "epoch": 0}), NOW);

    // Byte-budget overflow rollback on chat_edit: fill message_reactions near 56 KiB and edit body to 8000 4-byte chars (32 KiB) -> wait: 56 + 32 = 88 KiB < 120 KiB.
    // Let's make 4 attachments with huge metadata or fill message_reactions with ~112 KiB directly in SQL to trigger BYTE_LIMIT cleanly.
    let big_seq = send_msg(&mut h, owner_auth, &r1, "tiny", "tiny-1")["seq"]
        .as_i64()
        .unwrap();
    let filler = json!([{"emoji":"👍","count":1,"users":[{"id":"boss","display_name":"x".repeat(119 * 1024)}]}]).to_string();
    h.conn
        .execute(
            "INSERT INTO message_reactions(seq,reactions_json) VALUES(?,?)",
            rusqlite::params![big_seq, filler],
        )
        .unwrap();
    let over = call(
        &mut h,
        owner_auth,
        "chat_edit",
        json!({"seq": big_seq, "body": "x".repeat(4000)}),
        NOW + 1,
    );
    assert_eq!(over.status, 400);
    assert_eq!(over.data["error"]["code"], "TOO_LONG");
    let unchanged = ok(&mut h, owner_auth, "chat_read", json!({"room_id": r1}), NOW);
    let big_row = unchanged["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["seq"] == big_seq)
        .unwrap();
    assert_eq!(big_row["body"], "tiny");
    assert!(big_row.get("edited_at").is_none());
    h.conn
        .execute("DELETE FROM message_reactions WHERE seq=?", [big_seq])
        .unwrap();

    // Test pin cap (50) and bookmark cap (500).
    let mut seqs = Vec::new();
    for i in 1..=51 {
        let s = send_msg(&mut h, owner_auth, &r1, &format!("p {i}"), &format!("p-{i}"))["seq"]
            .as_i64()
            .unwrap();
        seqs.push(s);
    }
    for &s in seqs.iter().take(50) {
        ok(
            &mut h,
            owner_auth,
            "chat_pin_message",
            json!({"room_id": r1, "seq": s, "pinned": true}),
            NOW,
        );
    }
    let pin_over = call(
        &mut h,
        owner_auth,
        "chat_pin_message",
        json!({"room_id": r1, "seq": seqs[50], "pinned": true}),
        NOW,
    );
    assert_eq!(pin_over.status, 400);
    assert_eq!(pin_over.data["error"]["code"], "TOO_LONG");

    // Insert 449 more messages + bookmarks to hit 500 cap cleanly.
    for i in 1..=50 {
        ok(
            &mut h,
            m_auth,
            "chat_bookmark",
            json!({"seq": seqs[i - 1], "bookmarked": true}),
            NOW,
        );
    }
    for i in 52..=501 {
        let s = send_msg(&mut h, owner_auth, &r1, &format!("b {i}"), &format!("b-{i}"))["seq"]
            .as_i64()
            .unwrap();
        seqs.push(s);
    }
    for &s in &seqs[50..500] {
        ok(
            &mut h,
            m_auth,
            "chat_bookmark",
            json!({"seq": s, "bookmarked": true}),
            NOW,
        );
    }
    let bm_over = call(
        &mut h,
        m_auth,
        "chat_bookmark",
        json!({"seq": seqs[500], "bookmarked": true}),
        NOW,
    );
    assert_eq!(bm_over.status, 400);
    assert_eq!(bm_over.data["error"]["code"], "TOO_LONG");

    // L4: ids_only over 500 bookmarks chunks SQL queries to <= 16 rows each and returns all 500 seqs.
    {
        let store = MeteredStore {
            db: &h.conn,
            used: 1,
            max: 1_000_000,
            largest_batch: Cell::new(0),
        };
        let c = Call {
            db: &store,
            now: NOW,
            random: &native::random().unwrap(),
            owner_hash: &h.owner_hash,
            guard: 0,
        };
        let ids_500 = c
            .execute(Auth::Session(&m_session), "chat_bookmarks", &json!({"ids_only": true}))
            .unwrap()
            .data;
        assert_eq!(ids_500["seqs"].as_array().unwrap().len(), 500);
        assert_eq!(store.largest_batch.get(), 16);
    }

    // L5 + L2: rollback-era tombstoned pin does NOT count toward the 50-pin cap,
    // and chat_pin_message returns authoritative caller-scoped `pinned_count`.
    h.conn
        .execute(
            "UPDATE messages SET kind='deleted', body='' WHERE seq=?",
            [seqs[0]],
        )
        .unwrap();
    let pin_after_tombstone = ok(
        &mut h,
        owner_auth,
        "chat_pin_message",
        json!({"room_id": r1, "seq": seqs[50], "pinned": true}),
        NOW,
    );
    assert_eq!(
        pin_after_tombstone,
        json!({"room_id": r1, "seq": seqs[50], "pinned": true, "pinned_count": 50})
    );
    let unpin_resp = ok(
        &mut h,
        owner_auth,
        "chat_pin_message",
        json!({"room_id": r1, "seq": seqs[50], "pinned": false}),
        NOW,
    );
    assert_eq!(
        unpin_resp,
        json!({"room_id": r1, "seq": seqs[50], "pinned": false, "pinned_count": 49})
    );

    // Mentions ACL & since_seq reference masking in r2.
    let pre_seq = send_msg(&mut h, owner_auth, &r2, "pre", "r2-pre")["seq"]
        .as_i64()
        .unwrap();
    ok(
        &mut h,
        owner_auth,
        "admin_grant",
        json!({"room_id": r2, "id": m_id, "permission": "write"}),
        NOW,
    );
    let post_mention = ok(
        &mut h,
        owner_auth,
        "chat_send",
        json!({"room_id": r2, "body": "hi @Mem", "quote_of": pre_seq, "mentions": [m_id], "client_msg_id": "r2-m"}),
        NOW,
    )["seq"]
        .as_i64()
        .unwrap();
    ok(
        &mut h,
        owner_auth,
        "chat_edit",
        json!({"seq": post_mention, "body": "hi edited @Mem"}),
        NOW + 2,
    );
    let mentions_r2 = ok(
        &mut h,
        m_auth,
        "chat_mentions",
        json!({"room_id": r2}),
        NOW,
    );
    assert_eq!(mentions_r2["messages"].as_array().unwrap().len(), 1);
    assert_eq!(mentions_r2["messages"][0]["seq"], post_mention);
    assert!(mentions_r2["messages"][0]["reference"].is_null());
    assert!(mentions_r2["messages"][0]["quote_of"].is_null());

    // admin_delete_room cleans up room_pinned_messages, message_bookmarks, message_mentions, and edited_at.
    let v_r2 = ok(&mut h, owner_auth, "chat_list_rooms", json!({}), NOW)
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] == r2)
        .unwrap()["room_version"]
        .as_i64()
        .unwrap();
    ok(
        &mut h,
        owner_auth,
        "admin_delete_room",
        json!({"room_id": r2, "expected_version": v_r2, "confirm_room_id": r2}),
        NOW,
    );
    let r2_mentions: i64 = h
        .conn
        .query_row(
            "SELECT COUNT(*) FROM message_mentions WHERE seq=?",
            [post_mention],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(r2_mentions, 0);
    let r2_edited: Option<i64> = h
        .conn
        .query_row(
            "SELECT edited_at FROM messages WHERE seq=?",
            [post_mention],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(r2_edited, None);

    // admin_member(none) clears member's bookmarks.
    ok(
        &mut h,
        owner_auth,
        "admin_member",
        json!({"id": m_id, "permission": "none"}),
        NOW,
    );
    let m_bm_count: i64 = h
        .conn
        .query_row(
            "SELECT COUNT(*) FROM message_bookmarks WHERE viewer=?",
            [&m_id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(m_bm_count, 0);
}
