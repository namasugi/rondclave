#![cfg(not(target_arch = "wasm32"))]
use rondclave::{
    hash,
    native::{self, Hub},
    Auth,
};
use serde_json::{json, Value as V};
use std::path::Path;

const DATE: i64 = 1_800_000_000;
fn fixture() -> (Hub, String, String) {
    let mut h = Hub {
        conn: native::open(Path::new(":memory:")).unwrap(),
        owner_hash: hash("test only"),
        guard: 0,
    };
    let token = h
        .at(
            Auth::LocalAdmin,
            "admin_add",
            &json!({"id":"test","display_name":"AI"}),
            DATE,
        )
        .unwrap()
        .data["token"]
        .as_str()
        .unwrap()
        .to_owned();
    let room = h
        .at(
            Auth::LocalAdmin,
            "chat_create_room",
            &json!({"name":"General","visibility":"open","client_room_id":"one"}),
            DATE,
        )
        .unwrap()
        .data["id"]
        .as_str()
        .unwrap()
        .to_owned();
    (h, token, room)
}
fn send(r: &str, n: i64) -> V {
    json!({"room_id":r,"body":format!("hello {n}"),"client_msg_id":format!("k-{n}"),"epoch":0})
}

#[test]
fn snapshot_and_ack_do_not_skip_across_rooms_or_own_tail() {
    let (mut h, t, r) = fixture();
    let a = Auth::Agent(&t);
    let b = Auth::LocalAdmin;
    let r2 = h
        .at(
            b,
            "chat_create_room",
            &json!({"name":"Other","visibility":"open","client_room_id":"two"}),
            DATE,
        )
        .unwrap()
        .data["id"]
        .as_str()
        .unwrap()
        .to_owned();
    for i in 1..=201 {
        h.at(
            b,
            "chat_send",
            &send(if i % 2 == 0 { &r } else { &r2 }, i),
            DATE,
        )
        .unwrap();
    }
    h.at(a, "chat_send", &send(&r, 202), DATE).unwrap();
    let first = h
        .at(a, "chat_read_updates", &json!({"limit":200}), DATE)
        .unwrap()
        .data;
    assert_eq!(first["messages"].as_array().unwrap().len(), 200);
    assert_eq!(first["through_seq"], 202);
    assert_eq!(first["next_since_seq"], 200);
    assert_eq!(first["has_more"], true);
    h.at(b, "chat_send", &send(&r, 203), DATE).unwrap();
    let replay = h
        .at(a, "chat_read_updates", &json!({"since_seq":200}), DATE)
        .unwrap()
        .data;
    assert!(
        replay["receipt"].is_null(),
        "jumping ahead must not imply coverage"
    );
    let second = h
        .at(
            a,
            "chat_read_updates",
            &json!({"since_seq":200,"through_seq":202,"receipt":first["receipt"]}),
            DATE,
        )
        .unwrap()
        .data;
    assert_eq!(second["messages"].as_array().unwrap().len(), 1);
    assert_eq!(second["messages"][0]["seq"], 201);
    assert_eq!(
        second["next_since_seq"], 202,
        "own terminal message is skipped"
    );
    let ack = json!({"up_to_seq":202,"receipt":second["receipt"]});
    assert!(h
        .at(
            a,
            "chat_mark_read",
            &json!({"up_to_seq":203,"receipt":second["receipt"]}),
            DATE
        )
        .is_err());
    for _ in 0..2 {
        assert_eq!(
            h.at(a, "chat_mark_read", &ack, DATE).unwrap().data["cursor"],
            202
        );
    }
    let next = h.at(a, "chat_read_updates", &json!({}), DATE).unwrap().data;
    assert_eq!(next["messages"][0]["seq"], 203);
    h.at(
        b,
        "owner_mark",
        &json!({"room_id":r2,"up_to_seq":201}),
        DATE,
    )
    .unwrap();
    let rooms = h.at(b, "chat_list_rooms", &json!({}), DATE).unwrap().data;
    assert_eq!(
        rooms
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["id"] == r)
            .unwrap()["unread"],
        1
    );
}

#[test]
fn quota_rollover_never_resumes_manual_stop() {
    let (mut h, t, r) = fixture();
    let a = Auth::Agent(&t);
    let b = Auth::LocalAdmin;
    h.guard = 1;
    h.at(a, "chat_send", &send(&r, 1), DATE).unwrap();
    assert_eq!(
        h.at(a, "chat_send", &send(&r, 2), DATE).err().unwrap().0,
        "QUOTA_GUARD"
    );
    let state = h
        .at(b, "admin_control", &json!({"paused":true}), DATE)
        .unwrap()
        .data;
    assert_eq!(state["quota"], true);
    let tomorrow = DATE + 86400;
    let state = h.at(a, "chat_whoami", &json!({}), tomorrow).unwrap().data;
    assert_eq!(state["quota"], false);
    assert_eq!(state["manual"], true);
    assert_eq!(state["paused"], true);
    assert!(state.get("estimated_writes").is_none());
    let owner = h.at(b, "chat_whoami", &json!({}), tomorrow).unwrap().data;
    assert_eq!(owner["estimated_writes"], 0);
    assert_eq!(
        h.at(
            a,
            "chat_create_room",
            &json!({"name":"stopped","epoch":state["epoch"],"client_room_id":"new"}),
            tomorrow
        )
        .err()
        .unwrap()
        .0,
        "PAUSED"
    );
    assert!(h
        .at(
            b,
            "admin_control",
            &json!({"paused":false,"epoch":0}),
            tomorrow
        )
        .is_err());
    h.at(
        b,
        "admin_control",
        &json!({"paused":false,"epoch":state["epoch"]}),
        tomorrow,
    )
    .unwrap();
    assert_eq!(
        h.at(a, "chat_send", &send(&r, 2), tomorrow)
            .err()
            .unwrap()
            .0,
        "STALE_EPOCH"
    );
    let history = h
        .at(a, "chat_read", &json!({"room_id":r}), tomorrow)
        .unwrap()
        .data;
    assert_eq!(history["messages"].as_array().unwrap().len(), 1);
}

#[test]
fn stop_and_event_rollback_together() {
    let (mut h, t, r) = fixture();
    h.conn.execute_batch("CREATE TRIGGER fail_event BEFORE INSERT ON events BEGIN SELECT RAISE(ABORT,'test'); END;").unwrap();
    assert!(h
        .at(
            Auth::LocalAdmin,
            "admin_control",
            &json!({"paused":true}),
            DATE
        )
        .is_err());
    assert!(h
        .at(
            Auth::LocalAdmin,
            "admin_revoke",
            &json!({"id":"test"}),
            DATE
        )
        .is_err());
    let state = h
        .at(Auth::Agent(&t), "chat_whoami", &json!({}), DATE)
        .unwrap()
        .data;
    assert_eq!(state["epoch"], 0);
    assert_eq!(state["paused"], false);
    h.at(Auth::Agent(&t), "chat_send", &send(&r, 1), DATE)
        .unwrap();
}

#[test]
fn byte_budget_is_independent_of_count_and_pagination_remains_contiguous() {
    let (mut h, t, r) = fixture();
    let a = Auth::Agent(&t);
    for i in 0..6 {
        let mut request = send(&r, i);
        request["body"] = json!("🐈".repeat(8000));
        h.at(Auth::LocalAdmin, "chat_send", &request, DATE).unwrap();
    }
    let page = h
        .at(a, "chat_read", &json!({"room_id":r}), DATE)
        .unwrap()
        .data;
    assert_eq!(page["has_more"], true);
    assert_eq!(page["next_before_seq"], 4);
    assert_eq!(page["next_after_seq"], 6);
    let prev = h
        .at(a, "chat_read", &json!({"room_id":r,"before_seq":4}), DATE)
        .unwrap()
        .data;
    assert_eq!(prev["next_before_seq"], 1);
    assert_eq!(prev["next_after_seq"], 3);
    let mut too_long = send(&r, 7);
    too_long["body"] = json!("猫".repeat(8001));
    assert_eq!(
        h.at(a, "chat_send", &too_long, DATE).err().unwrap().0,
        "TOO_LONG"
    );
}

#[test]
fn login_failures_commit_and_unlock_by_time() {
    let (mut h, _, _) = fixture();
    let origin = "http://localhost:4317";
    let auth = Auth::Ceremony {
        bucket: "test",
        origin,
        setup_hash: None,
        setup_expires: 0,
        session: None,
        browser: None,
        owner_only: false,
    };
    for _ in 0..5 {
        assert_eq!(
            h.at(
                auth,
                "auth_begin",
                &json!({"mode":"setup","token":"wrong"}),
                DATE
            )
            .unwrap()
            .status,
            401
        )
    }
    let start = h
        .at(
            Auth::LocalAdmin,
            "admin_setup",
            &json!({"origin":origin}),
            DATE + 500,
        )
        .unwrap()
        .data;
    let valid = json!({"mode":"setup","token":start["token"]});
    assert_eq!(
        h.at(auth, "auth_begin", &valid, DATE + 500)
            .err()
            .unwrap()
            .0,
        "RATE_LIMITED"
    );
    assert_eq!(
        h.at(auth, "auth_begin", &valid, DATE + 901).unwrap().status,
        200
    );
}

#[test]
fn forged_sender_ignored_at_service_boundary_and_unknown_mcp_tool_blocked() {
    let (mut h, t, r) = fixture();
    let mut req = send(&r, 1);
    req["author_id"] = json!("boss");
    let out = h.at(Auth::Agent(&t), "chat_send", &req, DATE).unwrap().data;
    assert_eq!(out["author"]["id"], "test");
    let rpc = json!({"jsonrpc":"2.0","id":42,"method":"tools/call","params":{"name":"admin_control","arguments":{"paused":false}}});
    assert_eq!(
        rondclave::mcp::dispatch(&rpc, |_, _| panic!("must never invoke")).unwrap()["error"]
            ["code"],
        -32602
    );
}

#[test]
fn competing_ack_rejects_unacknowledged_chain_and_cannot_move_backwards() {
    let (mut h, t, r) = fixture();
    let a = Auth::Agent(&t);
    for i in 1..=3 {
        h.at(Auth::LocalAdmin, "chat_send", &send(&r, i), DATE)
            .unwrap();
    }
    let first = h
        .at(a, "chat_read_updates", &json!({"limit":1}), DATE)
        .unwrap()
        .data;
    let all = h.at(a, "chat_read_updates", &json!({}), DATE).unwrap().data;
    h.at(
        a,
        "chat_mark_read",
        &json!({"up_to_seq":1,"receipt":first["receipt"]}),
        DATE,
    )
    .unwrap();
    assert_eq!(
        h.at(
            a,
            "chat_mark_read",
            &json!({"up_to_seq":3,"receipt":all["receipt"]}),
            DATE
        )
        .err()
        .unwrap()
        .0,
        "CONFLICT"
    );
    let retry = h.at(a, "chat_read_updates", &json!({}), DATE).unwrap().data;
    h.at(
        a,
        "chat_mark_read",
        &json!({"up_to_seq":3,"receipt":retry["receipt"]}),
        DATE,
    )
    .unwrap();
    assert_eq!(
        h.at(
            a,
            "chat_mark_read",
            &json!({"up_to_seq":1,"receipt":first["receipt"]}),
            DATE
        )
        .unwrap()
        .data["cursor"],
        3
    );
}

#[test]
fn a_decision_made_during_an_automatic_pause_is_stale_after_midnight() {
    let (mut h, t, r) = fixture();
    h.guard = 1;
    let a = Auth::Agent(&t);
    h.at(a, "chat_send", &send(&r, 1), DATE).unwrap();
    let paused = h.at(a, "chat_whoami", &json!({}), DATE).unwrap().data;
    assert_eq!(paused["quota"], true);
    let mut stale = send(&r, 2);
    stale["epoch"] = paused["epoch"].clone();
    let next_day = (DATE / 86400 + 1) * 86400;
    let fresh = h.at(a, "chat_whoami", &json!({}), next_day).unwrap().data;
    assert_eq!(fresh["paused"], false);
    assert_ne!(fresh["epoch"], paused["epoch"]);
    assert_eq!(
        h.at(a, "chat_send", &stale, next_day).err().unwrap().0,
        "STALE_EPOCH"
    );
    stale["epoch"] = fresh["epoch"].clone();
    h.at(a, "chat_send", &stale, next_day).unwrap();
    let second_pause = h.at(a, "chat_whoami", &json!({}), next_day).unwrap().data;
    assert_eq!(second_pause["quota"], true);
    assert_ne!(fresh["epoch"], second_pause["epoch"]);
}

#[test]
fn rotating_credentials_invalidates_old_read_receipts() {
    let (mut h, t, r) = fixture();
    h.at(Auth::LocalAdmin, "chat_send", &send(&r, 1), DATE)
        .unwrap();
    let page = h
        .at(Auth::Agent(&t), "chat_read_updates", &json!({}), DATE)
        .unwrap()
        .data;
    let fresh = h
        .at(
            Auth::LocalAdmin,
            "admin_rotate",
            &json!({"id":"test"}),
            DATE,
        )
        .unwrap()
        .data;
    let new_auth = Auth::Agent(fresh["token"].as_str().unwrap());
    let old_ack = json!({"up_to_seq":page["next_since_seq"],"receipt":page["receipt"]});
    assert!(h.at(new_auth, "chat_mark_read", &old_ack, DATE).is_err());
    let new_page = h
        .at(new_auth, "chat_read_updates", &json!({}), DATE)
        .unwrap()
        .data;
    assert_eq!(new_page["messages"].as_array().unwrap().len(), 1);
    let new_ack = json!({"up_to_seq":new_page["next_since_seq"],"receipt":new_page["receipt"]});
    h.at(new_auth, "chat_mark_read", &new_ack, DATE).unwrap();
}

#[test]
fn replay_is_a_read_even_when_presence_writes_are_unavailable() {
    let (mut h, t, r) = fixture();
    let a = Auth::Agent(&t);
    let msg = send(&r, 1);
    let seq = h.at(a, "chat_send", &msg, DATE).unwrap().data["seq"].clone();
    h.conn.execute_batch("CREATE TRIGGER block_presence BEFORE UPDATE OF last_seen_at ON identities BEGIN SELECT RAISE(ABORT,'read only'); END;").unwrap();
    let replay = h.at(a, "chat_send", &msg, DATE + 3600);
    assert_eq!(replay.unwrap().data["seq"], seq);
}

#[test]
fn unchanged_owner_cursor_does_not_write_during_periodic_refresh() {
    let (mut h, t, r) = fixture();
    let m = h
        .at(Auth::Agent(&t), "chat_send", &send(&r, 1), DATE)
        .unwrap()
        .data;
    let mark = json!({"room_id":r,"up_to_seq":m["seq"]});
    h.at(Auth::LocalAdmin, "owner_mark", &mark, DATE).unwrap();
    let before = h.conn.total_changes();
    h.at(Auth::LocalAdmin, "owner_mark", &mark, DATE + 30)
        .unwrap();
    assert_eq!(h.conn.total_changes(), before);
}

// Observe actual batches returned by the adapter, not just the public page size.
struct MeteredStore<'a> {
    db: &'a dyn rondclave::Store,
    size: i64,
    largest_batch: std::cell::Cell<usize>,
}
impl rondclave::Store for MeteredStore<'_> {
    fn capacity(&self) -> Option<(i64, i64)> {
        Some((self.size, 900_000_000))
    }
    fn query(&self, sql: &str, args: V) -> rondclave::Result<Vec<V>> {
        let rows = self.db.query(sql, args)?;
        if sql.starts_with("SELECT m.seq") {
            self.largest_batch
                .set(self.largest_batch.get().max(rows.len()));
        }
        Ok(rows)
    }
}
fn measured<'a>(db: &'a MeteredStore<'a>, key: &'a str) -> rondclave::Call<'a> {
    rondclave::Call {
        db,
        owner_hash: key,
        random: key,
        now: DATE,
        guard: 0,
    }
}

#[test]
fn sqlite_prefetch_stays_bounded_for_all_message_views() {
    let (mut h, t, r) = fixture();
    for i in 1..=70 {
        h.at(Auth::LocalAdmin, "chat_send", &send(&r, i), DATE)
            .unwrap();
    }
    let db = MeteredStore {
        db: &h.conn,
        size: 1,
        largest_batch: 0.into(),
    };
    let c = measured(&db, &h.owner_hash);
    let agent = Auth::Agent(&t);
    let read = c
        .execute(agent, "chat_read", &json!({"room_id":r,"limit":32}))
        .unwrap()
        .data;
    assert_eq!(
        (
            read["next_before_seq"].as_i64(),
            read["next_after_seq"].as_i64()
        ),
        (Some(39), Some(70))
    );
    assert_eq!(read["has_more"], true);
    let ahead = c
        .execute(
            agent,
            "chat_wait",
            &json!({"after_seq":38,"timeout_s":0,"limit":32}),
        )
        .unwrap()
        .data;
    assert_eq!(ahead["messages"], read["messages"]);
    assert_eq!(ahead["has_more"], false);
    let all = c
        .execute(agent, "chat_read_updates", &json!({"limit":200}))
        .unwrap()
        .data;
    assert_eq!(all["messages"].as_array().unwrap().len(), 70);
    assert_eq!(all["next_since_seq"], 70);
    let hits = c
        .execute(Auth::LocalAdmin, "admin_search", &json!({"query":"hello"}))
        .unwrap()
        .data;
    assert_eq!(hits["messages"][49]["seq"], 21);
    let export = c
        .execute(Auth::LocalAdmin, "admin_export", &json!({}))
        .unwrap()
        .data;
    assert_eq!(export["messages"], all["messages"]);
    assert!(
        (1..=16).contains(&db.largest_batch.get()),
        "prefetch {}",
        db.largest_batch.get()
    );
}

#[test]
fn storage_reserve_rejects_new_content_but_preserves_control_history_and_replays() {
    let (mut h, t, r) = fixture();
    let agent = Auth::Agent(&t);
    let post = send(&r, 1);
    let old = h.at(agent, "chat_send", &post, DATE).unwrap();
    assert!(old.wake);
    let db = MeteredStore {
        db: &h.conn,
        size: 900_000_000,
        largest_batch: 0.into(),
    };
    let c = measured(&db, &h.owner_hash);
    let me = c.execute(agent, "chat_whoami", &json!({})).unwrap().data;
    assert_eq!(me["storage_full"], true);
    assert_eq!(me["paused"], true);
    for auth in [agent, Auth::LocalAdmin] {
        assert_eq!(
            c.execute(auth, "chat_send", &send(&r, 2))
                .err()
                .unwrap()
                .status(),
            507
        );
        assert_eq!(
            c.execute(
                auth,
                "chat_create_room",
                &json!({"client_room_id":"x","name":"new","epoch":0})
            )
            .err()
            .unwrap()
            .0,
            "STORAGE_FULL"
        );
    }
    let retry = c.execute(agent, "chat_send", &post).unwrap();
    assert_eq!(old.data, retry.data);
    assert!(!retry.wake);
    assert_eq!(
        c.execute(agent, "chat_wait", &json!({"after_seq":0}))
            .err()
            .unwrap()
            .0,
        "STORAGE_FULL"
    );
    assert_eq!(
        c.execute(Auth::LocalAdmin, "admin_export", &json!({}))
            .unwrap()
            .data["messages"][0],
        old.data
    );
    assert!(
        c.execute(Auth::LocalAdmin, "admin_control", &json!({"paused":true}))
            .unwrap()
            .wake
    );
    c.execute(Auth::LocalAdmin, "admin_revoke", &json!({"id":"test"}))
        .unwrap();
    assert_eq!(
        c.execute(agent, "chat_send", &post).err().unwrap().0,
        "UNAUTHORIZED"
    );
}

#[test]
fn no_waiter_wake_on_replay_or_unrelated_cursor_updates() {
    let (mut h, t, r) = fixture();
    let m = send(&r, 1);
    let a = Auth::Agent(&t);
    assert!(h.at(Auth::LocalAdmin, "chat_send", &m, DATE).unwrap().wake);
    assert!(!h.at(Auth::LocalAdmin, "chat_send", &m, DATE).unwrap().wake);
    let page = h.at(a, "chat_read_updates", &json!({}), DATE).unwrap().data;
    let ack = json!({"up_to_seq":1,"receipt":page["receipt"]});
    assert!(!h.at(a, "chat_mark_read", &ack, DATE).unwrap().wake);
    assert!(!h.at(a, "chat_mark_read", &ack, DATE).unwrap().wake);
    assert!(
        h.at(
            Auth::LocalAdmin,
            "admin_rotate",
            &json!({"id":"test"}),
            DATE
        )
        .unwrap()
        .wake
    );
}
