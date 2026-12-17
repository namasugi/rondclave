#![cfg(not(target_arch = "wasm32"))]
// The same hosted transactions with a controlled clock and no network.
use rondclave::{hash, native, Auth, Call, InboxHost, Result, Store, INBOX_SCHEMA};
use rusqlite::Connection;
use serde_json::{json, Value as V};
use std::path::Path;

struct Hosted<'a>(&'a Connection, i64);
impl Store for Hosted<'_> {
    fn inbox_host(&self) -> Option<InboxHost> {
        Some(InboxHost {
            now_ms: self.1,
            dispatch_available: true,
            webhook_available: true,
            wait_deadline_ms: None,
        })
    }
    fn query(&self, sql: &str, args: V) -> Result<Vec<V>> {
        self.0.query(sql, args)
    }
}

struct Hub {
    db: Connection,
    token: String,
    rooms: Vec<V>,
}

impl Hub {
    fn new(n: usize) -> Self {
        let db = native::open(Path::new(":memory:")).unwrap();
        db.execute_batch(INBOX_SCHEMA).unwrap();
        let mut h = Hub {
            db,
            token: String::new(),
            rooms: vec![],
        };
        h.token = h.owner(0, "admin_add", json!({"id":"bot","display_name":"Bot"}))["token"]
            .as_str()
            .unwrap()
            .into();
        for i in 0..n {
            let room = h.owner(0,"chat_create_room",json!({"visibility":"open","name":format!("room-{i}"),"client_room_id":i.to_string()}));
            h.rooms.push(room["id"].clone());
        }
        h.configure(0, 3);
        h
    }
    fn configure(&self, ms: i64, rate: i64) {
        self.owner(ms,"admin_inbox",json!({"id":"bot","enabled":true,"rooms":self.rooms,"mode":"notify","max_per_minute":rate}));
    }
    fn ai_mentions(&self, ms: i64, enabled: bool) {
        self.owner(
            ms,
            "admin_inbox",
            json!({
                "id":"bot","enabled":true,"rooms":self.rooms,"mode":"notify","ai_mentions":enabled
            }),
        );
    }
    fn peer(&self) -> String {
        self.owner(0, "admin_add", json!({"id":"peer","display_name":"Peer"}))["token"]
            .as_str()
            .unwrap()
            .into()
    }
    fn peer_post(&self, ms: i64, peer: &str, mention: bool) -> V {
        self.call(
            ms,
            Some(Auth::Agent(peer)),
            "chat_send",
            json!({
                "room_id":self.rooms[0],"client_msg_id":format!("p-{ms}"),"epoch":0,
                "body":format!("peer {ms}"),"mentions":if mention {vec!["bot"]} else {vec![]}
            }),
        )
        .unwrap()
    }
    fn call(&self, ms: i64, auth: Option<Auth>, op: &str, args: V) -> Result<V> {
        let tx = self.db.unchecked_transaction().unwrap();
        let db = Hosted(&tx, ms);
        let call = Call {
            db: &db,
            now: ms / 1000,
            random: &native::random().unwrap(),
            owner_hash: &hash("test only"),
            guard: 0,
        };
        let reply = match auth {
            Some(auth) => call.execute(auth, op, &args)?,
            None => call.inbox_dispatch(op, &args)?,
        };
        tx.commit().unwrap();
        Ok(reply.data)
    }
    fn owner(&self, ms: i64, op: &str, args: V) -> V {
        self.call(ms, Some(Auth::LocalAdmin), op, args).unwrap()
    }
    fn bot(&self, ms: i64, op: &str, args: V) -> V {
        self.call(ms, Some(Auth::Agent(&self.token)), op, args)
            .unwrap()
    }
    fn post(&self, ms: i64, room: usize, mention: bool) -> V {
        self.owner(
            ms,
            "chat_send",
            json!({"room_id":self.rooms[room],"client_msg_id":format!("m-{ms}-{room}"),
            "body":format!("post {ms}"),"mentions":if mention {vec!["bot"]} else {vec![]}}),
        )
    }
    fn due(&self, ms: i64) -> V {
        self.call(ms, None, "schedule", json!({})).unwrap()
    }
    fn take(&self, ms: i64) -> V {
        self.call(ms, None, "take", json!({})).unwrap()
    }
    fn settle(&self, ms: i64, ready: &V, retry: bool) {
        self.call(ms,None,"settle",json!({"attempt_id":ready["attempt_id"],"batch_id":ready["event"]["batch_id"],"retry":retry})).unwrap();
    }
    fn read(&self, ms: i64, job: &V) -> V {
        assert_eq!(job["status"], "claimed");
        let page = self.bot(ms, "inbox_page", job.clone());
        assert_eq!(page["has_more"], false);
        json!({"batch_id":job["batch_id"],"claim_id":job["claim_id"],"receipt":page["receipt"]})
    }
    fn start(&self) -> V {
        self.post(0, 0, true);
        let event = self.take(0);
        assert_eq!(event["event"]["type"], "inbox.ready");
        let job = self.bot(
            0,
            "inbox_claim",
            json!({"run_id":"turn","watch":true,"batch_id":event["event"]["batch_id"]}),
        );
        assert_eq!(job["idle_until_ms"], 60000);
        self.bot(0, "inbox_finish", self.read(0, &job));
        json!({"watch_id":job["watch_id"],"room_id":job["room_id"],"run_id":"turn"})
    }
}

#[test]
fn deleting_pending_work_cancels_empty_hints_and_fences_a_claimed_range() {
    let h = Hub::new(1);
    let first = h.post(0, 0, true);
    let attempt = h.take(10);
    h.owner(20, "chat_delete", json!({"seq":first["seq"]}));
    h.settle(30, &attempt, true);
    assert!(h.due(40).is_null());
    assert_eq!(
        h.bot(50, "inbox_claim", json!({"run_id":"none"}))["status"],
        "empty"
    );

    let a = h.post(100, 0, false);
    let keep = h.post(250, 0, false);
    let z = h.post(500, 0, false);
    h.owner(600, "chat_delete", json!({"seq":a["seq"]}));
    assert_eq!(h.due(600), 20100); // don't slide the original window
    let job = h.bot(700, "inbox_claim", json!({"run_id":"old"}));
    let mut done = h.read(700, &job);
    done["reply"] = json!({"body":"stale"});
    let after = h.post(750, 0, true);
    h.owner(800, "chat_delete", json!({"seq":z["seq"]}));
    for (op, req) in [("inbox_page", job), ("inbox_finish", done)] {
        assert_eq!(
            h.call(801, Some(Auth::Agent(&h.token)), op, req)
                .unwrap_err()
                .0,
            "CONFLICT"
        );
    }
    let fresh = h.bot(810, "inbox_claim", json!({"run_id":"fresh"}));
    assert_eq!(fresh["through_seq"], keep["seq"]);
    let page = h.bot(811, "inbox_page", fresh.clone());
    assert_eq!(page["messages"], json!([keep]));
    h.bot(820, "inbox_finish", h.read(820, &fresh));
    let tail = h.bot(830, "inbox_claim", json!({"run_id":"next"}));
    assert_eq!(h.bot(831, "inbox_page", tail)["messages"], json!([after]));
}

#[test]
fn deleting_an_older_quoted_reply_cancels_stale_receipts_not_the_new_post() {
    let h = Hub::new(1);
    h.post(0, 0, false);
    let job = h.bot(20, "inbox_claim", json!({"run_id":"one"}));
    let mut done = h.read(20, &job);
    done["reply"] = json!({"body":"reply from bot"});
    let reply = h.bot(21, "inbox_finish", done.clone())["reply_seq"].clone();
    let quote = h.owner(
        25,
        "chat_send",
        json!({
            "room_id":h.rooms[0],"client_msg_id":"quote","quote_of":reply
        }),
    );
    let second = h.bot(30, "inbox_claim", json!({"run_id":"two"}));
    let stale = h.read(31, &second);
    h.bot(35, "chat_delete", json!({"seq":reply,"epoch":0}));
    for req in [done, stale] {
        assert_eq!(
            h.call(36, Some(Auth::Agent(&h.token)), "inbox_finish", req)
                .unwrap_err()
                .0,
            "CONFLICT"
        );
    }
    let next = h.bot(37, "inbox_claim", json!({"run_id":"third"}));
    let msgs = h.bot(38, "inbox_page", next.clone())["messages"].clone();
    assert_eq!(msgs[0]["seq"], quote["seq"]);
    assert_eq!(msgs[0]["reference"]["deleted"], true);
    assert!(!msgs.to_string().contains("reply from bot"));
    h.bot(39, "inbox_finish", h.read(39, &next));
    assert!(h.due(40).is_null());
}

#[test]
fn deleting_a_human_post_does_not_rearm_opted_out_ai_or_keep_ineligible_filler() {
    let h = Hub::new(1);
    let peer = h.peer();
    h.ai_mentions(0, true);
    let mention = h.peer_post(1, &peer, true);
    h.peer_post(2, &peer, false);
    h.ai_mentions(3, false);
    let human = h.post(4, 0, false);
    h.owner(5, "chat_delete", json!({"seq":human["seq"]}));
    assert!(h.due(5).is_null());
    let job = h.bot(6, "inbox_claim", json!({"run_id":"poll"}));
    assert_eq!(h.bot(7, "inbox_page", job)["messages"], json!([mention]));
    h.call(
        8,
        Some(Auth::Agent(&peer)),
        "chat_delete",
        json!({"seq":mention["seq"],"epoch":0}),
    )
    .unwrap();
    assert_eq!(
        h.bot(9, "inbox_claim", json!({"run_id":"other"}))["status"],
        "empty"
    );
    assert!(h.due(10).is_null());
}

#[test]
fn deleting_the_last_human_trigger_cancels_a_promoted_muted_head() {
    let h = Hub::new(1);
    let peer = h.peer();
    h.ai_mentions(0, true);
    h.peer_post(10, &peer, true);
    let head = h.bot(20, "inbox_claim", json!({"run_id":"frozen"}));
    h.ai_mentions(30, false);
    assert!(h.due(30).is_null());
    let trigger = h.post(40, 0, true);
    assert!(!h.due(40).is_null());
    h.owner(50, "chat_delete", json!({"seq":trigger["seq"]}));
    assert!(h.due(50).is_null());
    h.bot(60, "inbox_finish", h.read(60, &head));
}

#[test]
fn deleting_the_head_trigger_keeps_a_surviving_human_tail_dispatchable() {
    let h = Hub::new(1);
    let peer = h.peer();
    h.ai_mentions(0, true);
    h.peer_post(10, &peer, true);
    let trigger = h.post(20, 0, true);
    h.bot(30, "inbox_claim", json!({"run_id":"frozen"}));
    h.ai_mentions(40, false);
    let tail = h.post(50, 0, true);
    h.owner(60, "chat_delete", json!({"seq":trigger["seq"]}));
    let signal = h.take(70);
    assert_eq!(signal["event"]["agent_id"], "bot");
    let old = h.bot(
        80,
        "inbox_claim",
        json!({"run_id":"fresh","batch_id":signal["event"]["batch_id"]}),
    );
    h.bot(90, "inbox_finish", h.read(90, &old));
    let next = h.bot(100, "inbox_claim", json!({"run_id":"fresh"}));
    assert_eq!(next["through_seq"], tail["seq"]);
}

#[test]
fn fixed_window_flush_and_stale_transport_callback() {
    let h = Hub::new(1);
    h.post(0, 0, false);
    h.post(19000, 0, false);
    assert_eq!(h.due(19000), 20000);
    assert!(h.take(19999).is_null());
    let wake = h.take(20000);
    assert_eq!(wake["event"]["agent_id"], "bot");
    assert_eq!(wake["event"].as_object().unwrap().len(), 4);
    assert!(!wake.to_string().contains(h.rooms[0].as_str().unwrap()));
    assert!(h.take(20000).is_null()); // alarm retry after an ambiguous transport
    h.post(21000, 0, false);
    h.post(22000, 0, true);
    h.settle(22000, &wake, false); // cannot clear the newer deadline
    assert_eq!(h.due(22000), 22000);
    let next = h.take(22000);
    assert_eq!(wake["event"]["channel_id"], next["event"]["channel_id"]);
    let job = h.bot(
        22000,
        "inbox_claim",
        json!({"run_id":"pull","batch_id":next["event"]["batch_id"]}),
    );
    assert_eq!(
        h.bot(22000, "inbox_page", job)["messages"]
            .as_array()
            .unwrap()
            .len(),
        4
    );
}

#[test]
fn live_turn_at_55_and_70_expires_at_130_without_more_wakes() {
    let h = Hub::new(1);
    let watch = h.start();
    for ms in [0, 20000, 40000] {
        let state = h.bot(ms, "inbox_wait", watch.clone());
        assert_eq!(state["idle_until_ms"], 60000);
    }
    for ms in [55000, 70000] {
        h.post(ms, 0, true);
        assert!(h.take(ms).is_null());
        let job = h.bot(ms, "inbox_wait", watch.clone());
        assert_eq!(job["watch_id"], watch["watch_id"]);
        assert_eq!(job["idle_until_ms"], ms + 60000);
        h.bot(ms, "inbox_finish", h.read(ms, &job));
        assert!(h.due(ms).is_null());
        assert_eq!(h.bot(ms, "inbox_wait", watch.clone())["status"], "waiting");
    }
    for ms in [90000, 110000, 129999] {
        assert_eq!(
            h.bot(ms, "inbox_wait", watch.clone())["idle_until_ms"],
            130000
        );
    }
    assert_eq!(h.bot(130000, "inbox_wait", watch)["status"], "idle");
    assert!(h.due(130000).is_null());
}

#[test]
fn boundary_expires_before_new_input_and_other_rooms_are_independent() {
    for (ms, mention, due) in [
        (60000, true, 60000),
        (65000, true, 65000),
        (65000, false, 85000),
    ] {
        let h = Hub::new(2);
        let watch = h.start();
        h.post(41000, 1, false);
        assert_eq!(
            h.bot(50000, "inbox_wait", watch.clone())["idle_until_ms"],
            60000
        );
        h.post(ms, 0, mention);
        assert_eq!(h.bot(ms, "inbox_wait", watch)["status"], "idle");
        let mut wakes = vec![h.take(ms.max(61000)), h.take(due.max(61000))];
        // Other room is due at +61. The hourglass cannot be shared across rooms.
        for wake in wakes.drain(..) {
            assert_eq!(wake["event"]["type"], "inbox.ready");
        }
    }
}

#[test]
fn own_reply_extends_idle_not_proof_of_liveness() {
    let h = Hub::new(1);
    let watch = h.start();
    h.bot(45000,"chat_send",json!({"room_id":h.rooms[0],"body":"reply","client_msg_id":"reply","epoch":0,"mentions":["bot"]}));
    assert!(h.due(45000).is_null());
    assert_eq!(
        h.bot(50000, "inbox_wait", watch.clone())["idle_until_ms"],
        105000
    );
    // The last 20s wait + handoff expired despite the longer idle period.
    h.post(74000, 0, true);
    assert_eq!(h.take(74000)["event"]["type"], "inbox.ready");
    assert_eq!(h.bot(134000, "inbox_wait", watch)["status"], "idle");
}

#[test]
fn close_releases_claim_without_consuming_or_sliding_deadline() {
    let h = Hub::new(1);
    h.post(0, 0, false);
    let job = h.bot(4000, "inbox_claim", json!({"run_id":"turn","watch":true}));
    let prior = h.read(4000, &job);
    h.bot(
        10000,
        "inbox_close",
        json!({"run_id":"turn","room_id":job["room_id"],"watch_id":job["watch_id"]}),
    );
    assert!(h
        .call(10000, Some(Auth::Agent(&h.token)), "inbox_finish", prior)
        .is_err());
    assert_eq!(h.due(10000), 20000);
    let next = h.bot(20000, "inbox_claim", json!({"run_id":"next"}));
    assert_ne!(job["claim_id"], next["claim_id"]);
    assert_eq!(job["batch_id"], next["batch_id"]);
}

#[test]
fn retries_are_charged_per_agent_and_never_drop_overflow() {
    let h = Hub::new(4);
    for i in 0..4 {
        h.post(i as i64 * 1000, i, true);
    }
    for ms in [0, 1000, 2000] {
        assert_eq!(h.take(ms)["event"]["agent_id"], "bot");
    }
    h.post(4000, 3, true);
    assert_eq!(h.due(4000), 60000);
    let second = h.owner(
        5000,
        "admin_add",
        json!({"id":"second","display_name":"Bot 2"}),
    );
    h.owner(
        5000,
        "admin_inbox",
        json!({"id":second["id"],"enabled":true,"mode":"notify","rooms":[h.rooms[3]]}),
    );
    h.owner(
        5000,
        "chat_send",
        json!({"room_id":h.rooms[3],"client_msg_id":"last","body":"last","mentions":["second"]}),
    );
    assert_eq!(h.take(5000)["event"]["agent_id"], "second");
    assert!(h.take(59999).is_null());
    let ready = h.take(60000);
    assert_eq!(ready["event"]["agent_id"], "bot");
    let job = h.bot(
        60000,
        "inbox_claim",
        json!({"run_id":"turn","batch_id":ready["event"]["batch_id"]}),
    );
    assert_eq!(
        h.bot(60000, "inbox_page", job)["messages"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
}

#[test]
fn backpressure_uses_the_same_sliding_budget_and_stops_at_three_attempts() {
    let h = Hub::new(1);
    h.configure(0, 1);
    h.post(0, 0, true);
    let first = h.take(0);
    h.settle(1, &first, true);
    assert_eq!(h.due(1), 60000);
    let retry = h.take(60000);
    assert_eq!(retry["event"], first["event"]);
    assert_ne!(retry["attempt_id"], first["attempt_id"]);
    h.settle(60000, &retry, true);
    h.settle(60000, &retry, true);
    assert_eq!(h.due(60000), 120000);
    h.settle(120000, &h.take(120000), true);
    assert!(h.due(120001).is_null());
    assert_eq!(
        h.bot(130000, "inbox_claim", json!({"run_id":"poll"}))["status"],
        "claimed"
    );
}

#[test]
fn expired_claim_fences_reply_and_retry_after_commit_is_idempotent() {
    let h = Hub::new(1);
    h.post(0, 0, true);
    let job = h.bot(0, "inbox_claim", json!({"run_id":"turn"}));
    assert_eq!(job, h.bot(1, "inbox_claim", json!({"run_id":"turn"})));
    let stale = h.read(1, &job);
    h.post(110000, 0, true);
    assert_eq!(
        h.bot(119999, "inbox_claim", json!({"run_id":"other"}))["status"],
        "empty"
    );
    let new = h.bot(120000, "inbox_claim", json!({"run_id":"other"}));
    assert_eq!(job["batch_id"], new["batch_id"]);
    assert_ne!(job["claim_id"], new["claim_id"]);
    assert!(h
        .call(120000, Some(Auth::Agent(&h.token)), "inbox_finish", stale)
        .is_err());
    let mut done = h.read(120000, &new);
    done["reply"] = json!({"body":"atomic"});
    // A simulated SQLite failure after insertion must roll back the reply.
    h.db.execute_batch("CREATE TRIGGER fail_complete BEFORE UPDATE OF completion ON inbox_batches BEGIN SELECT RAISE(ABORT,'test'); END;").unwrap();
    assert!(h
        .call(
            120000,
            Some(Auth::Agent(&h.token)),
            "inbox_finish",
            done.clone()
        )
        .is_err());
    h.db.execute_batch("DROP TRIGGER fail_complete;").unwrap();
    let result = h.bot(120001, "inbox_finish", done.clone());
    assert_eq!(result["reply_seq"], 3);
    assert_eq!(h.bot(300000, "inbox_finish", done.clone()), result);
    done["reply"] = json!({"body":"different"});
    assert!(h
        .call(300001, Some(Auth::Agent(&h.token)), "inbox_finish", done)
        .is_err());
    let following = h.bot(300001, "inbox_claim", json!({"run_id":"next","watch":true}));
    assert!(following["watch_id"].is_null());
    assert_eq!(following["through_seq"], 2);
}

#[test]
fn room_revocation_and_pause_invalidate_only_their_scope() {
    let h = Hub::new(2);
    h.post(0, 0, false);
    let job = h.bot(0, "inbox_claim", json!({"run_id":"turn"}));
    let proof = h.read(0, &job);
    h.post(1, 1, true);
    h.owner(
        2,
        "admin_grant",
        json!({"id":"bot","room_id":h.rooms[1],"permission":"none"}),
    );
    h.owner(
        3,
        "admin_grant",
        json!({"id":"bot","room_id":h.rooms[1],"permission":"write"}),
    );
    h.bot(4, "inbox_finish", proof);
    assert!(h.due(4).is_null());
    h.post(5, 0, true);
    let ready = h.take(5);
    let paused = h.owner(6, "admin_control", json!({"paused":true}));
    h.owner(
        7,
        "admin_control",
        json!({"paused":false,"epoch":paused["epoch"]}),
    );
    h.settle(8, &ready, true);
    assert!(h.due(100000).is_null());
    assert_eq!(
        h.bot(100000, "inbox_claim", json!({"run_id":"stale"}))["status"],
        "empty"
    );
}

#[test]
fn sender_policy_changes_preserve_unprocessed_humans_and_exact_eligibility() {
    let h = Hub::new(1);
    let peer = h.peer();
    let first = h.post(1, 0, false);
    h.peer_post(2, &peer, true); // disabled at arrival
    h.ai_mentions(3, true);
    let ai = h.peer_post(4, &peer, true);
    h.peer_post(5, &peer, false);
    assert_eq!(h.due(5), 4);
    h.ai_mentions(6, false);
    // A previously scheduled AI hint cannot accelerate a human's 20s window.
    assert_eq!(h.due(6), 20001);
    h.peer_post(7, &peer, true);
    let last = h.post(8, 0, false);
    h.ai_mentions(9, true);
    let event = h.take(20001);
    let job = h.bot(
        20001,
        "inbox_claim",
        json!({"run_id":"one","batch_id":event["event"]["batch_id"]}),
    );
    let page = h.bot(20001, "inbox_page", job.clone());
    let observed: Vec<_> = page["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| &m["seq"])
        .collect();
    assert_eq!(observed, [&first["seq"], &ai["seq"], &last["seq"]]);
    h.ai_mentions(20002, false);
    h.bot(20003, "inbox_finish", h.read(20003, &job));
    assert!(h.due(20003).is_null());
}

#[test]
fn disabling_ai_discards_only_the_wake_not_the_pending_content() {
    let h = Hub::new(1);
    let peer = h.peer();
    h.ai_mentions(1, true);
    let sent = h.peer_post(2, &peer, true);
    let event = h.take(2);
    h.ai_mentions(3, false);
    h.settle(4, &event, true); // delayed backpressure must not revive the AI wake
    assert!(h.due(5).is_null());
    let job = h.bot(6, "inbox_claim", json!({"run_id":"one","watch":true}));
    assert_eq!(
        h.bot(7, "inbox_page", job.clone())["messages"][0]["seq"],
        sent["seq"]
    );
    h.bot(
        8,
        "inbox_close",
        json!({"run_id":"one","room_id":job["room_id"],"watch_id":job["watch_id"]}),
    );
    assert!(h.due(8).is_null());
    h.post(9, 0, false);
    assert_eq!(h.due(9), 20009);
}

#[test]
fn abandoned_head_does_not_hide_a_new_urgent_mention() {
    let h = Hub::new(1);
    h.post(0, 0, false);
    let job = h.bot(1000, "inbox_claim", json!({"run_id":"turn","watch":true}));
    let old = h.read(1000, &job);
    h.post(2000, 0, true);
    assert!(h.take(2000).is_null());
    h.bot(
        3000,
        "inbox_close",
        json!({"run_id":"turn","watch_id":job["watch_id"],"room_id":job["room_id"]}),
    );
    let hint = h.take(3000);
    assert_eq!(hint["event"]["batch_id"], job["batch_id"]);
    assert!(h
        .call(3000, Some(Auth::Agent(&h.token)), "inbox_finish", old)
        .is_err());
    h.settle(3000, &hint, false);
    assert!(h.take(3001).is_null());
    // A delivered-but-unclaimed head cannot hide later triggers in this room.
    h.post(4000, 0, true);
    assert_eq!(h.take(4000)["event"]["batch_id"], job["batch_id"]);
}

#[test]
fn admin_inbox_rejects_unrecognized_transport_configuration() {
    let h = Hub::new(1);
    assert!(h
        .call(
            0,
            Some(Auth::LocalAdmin),
            "admin_inbox",
            json!({
                "id":"bot","enabled":true,"rooms":h.rooms,"mode":"notify","callback":"unused"
            })
        )
        .is_err());
}

#[test]
fn requesting_a_watch_is_not_proof_of_a_wait() {
    let h = Hub::new(1);
    h.start();
    h.post(50, 0, true);
    assert_eq!(h.take(50)["event"]["type"], "inbox.ready");
}

#[test]
fn lost_wait_response_has_a_bounded_lease_until_the_first_page() {
    let h = Hub::new(1);
    let watch = h.start();
    h.bot(100, "inbox_wait", watch.clone());
    h.post(1000, 0, true);
    let abandoned = h.bot(1000, "inbox_wait", watch);
    assert_eq!(abandoned["status"], "claimed");
    assert!(h.take(10999).is_null());
    assert_eq!(h.take(11000)["event"]["batch_id"], abandoned["batch_id"]);
    assert!(h
        .call(
            11000,
            Some(Auth::Agent(&h.token)),
            "inbox_page",
            abandoned.clone()
        )
        .is_err());
    let job = h.bot(11000, "inbox_claim", json!({"run_id":"recovered"}));
    assert_ne!(job["claim_id"], abandoned["claim_id"]);
    h.bot(11001, "inbox_finish", h.read(11001, &job));
    assert!(h.due(11001).is_null());
}

#[test]
fn a_valid_first_page_keeps_the_full_processing_lease_but_only_once() {
    let h = Hub::new(1);
    let watch = h.start();
    h.post(1000, 0, true);
    let job = h.bot(1000, "inbox_wait", watch);
    let done = h.read(10999, &job);
    h.post(12000, 0, true);
    assert!(h.take(12000).is_null());
    assert_eq!(h.read(50000, &job), done);
    assert_eq!(h.due(50000), 121000);
    h.bot(120999, "inbox_finish", done);
    assert_eq!(h.take(121000)["event"]["type"], "inbox.ready");
}

#[test]
fn cancellation_during_wait_handoff_fences_the_old_run() {
    for pause in [false, true] {
        let h = Hub::new(1);
        let watch = h.start();
        h.post(1000, 0, true);
        let job = h.bot(1000, "inbox_wait", watch);
        if pause {
            let paused = h.owner(1100, "admin_control", json!({"paused":true}));
            h.owner(
                1200,
                "admin_control",
                json!({"paused":false,"epoch":paused["epoch"]}),
            );
        } else {
            h.owner(
                1100,
                "admin_grant",
                json!({"id":"bot","room_id":h.rooms[0],"permission":"none"}),
            );
            h.owner(
                1200,
                "admin_grant",
                json!({"id":"bot","room_id":h.rooms[0],"permission":"write"}),
            );
            h.configure(1201, 3);
        }
        assert!(h
            .call(1300, Some(Auth::Agent(&h.token)), "inbox_page", job)
            .is_err());
        assert!(h.due(12000).is_null());
    }
}

#[test]
fn full_unicode_page_requires_a_new_receipt_for_remaining_work() {
    let h = Hub::new(1);
    let body = "🌙".repeat(8000);
    h.owner(
        1,
        "chat_send",
        json!({"room_id":h.rooms[0],"body":body,"client_msg_id":"unicode"}),
    );
    let next = h.post(2, 0, false);
    let mut job = h.bot(3, "inbox_claim", json!({"run_id":"reader"}));
    let first = h.bot(3, "inbox_page", job.clone());
    assert_eq!(first["messages"].as_array().unwrap().len(), 1);
    assert_eq!(first["messages"][0]["body"], body);
    assert_eq!(first["has_more"], true);
    job["receipt"] = first["receipt"].clone();
    assert!(h
        .call(4, Some(Auth::Agent(&h.token)), "inbox_finish", job.clone())
        .is_err());
    let last = h.bot(5, "inbox_page", job.clone());
    assert_eq!(last["messages"][0]["seq"], next["seq"]);
    assert_eq!(last["has_more"], false);
    job["receipt"] = last["receipt"].clone();
    h.bot(6, "inbox_finish", job);
}

#[test]
fn read_only_reinvitation_hides_old_references_and_cannot_reply() {
    let h = Hub::new(1);
    let first = h.post(1, 0, false);
    h.owner(
        2,
        "admin_grant",
        json!({"id":"bot","room_id":h.rooms[0],"permission":"none"}),
    );
    h.owner(
        3,
        "admin_grant",
        json!({"id":"bot","room_id":h.rooms[0],"permission":"read"}),
    );
    h.configure(4, 3);
    h.owner(5,"chat_send",json!({"room_id":h.rooms[0],"client_msg_id":"after","body":"after","quote_of":first["seq"]}));
    let job = h.bot(6, "inbox_claim", json!({"run_id":"reader"}));
    let page = h.bot(7, "inbox_page", job.clone());
    assert_eq!(page["messages"].as_array().unwrap().len(), 1);
    let message = &page["messages"][0];
    assert_eq!(message["body"], "after");
    assert!(message["reference"].is_null() && message["quote_of"].is_null());
    let mut done = h.read(8, &job);
    done["reply"] = json!({"body":"must not post"});
    assert!(h
        .call(9, Some(Auth::Agent(&h.token)), "inbox_finish", done)
        .is_err());
    h.bot(10, "inbox_finish", h.read(10, &job));
    assert_eq!(
        h.owner(10, "chat_read", json!({"room_id":h.rooms[0]}))["messages"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
}

#[test]
fn narrowing_routes_preserves_unrouted_work_without_spending_a_slot_or_blocking_others() {
    let h = Hub::new(1);
    let peer = h.peer();
    // The old deployment had both routes. A new binding now only knows peer.
    h.owner(
        0,
        "admin_inbox",
        json!({"id":"peer","enabled":true,"rooms":h.rooms,"mode":"notify"}),
    );
    h.owner(
        1,
        "chat_send",
        json!({"room_id":h.rooms[0],"client_msg_id":"first",
        "body":"first","mentions":["bot","peer"]}),
    );
    assert!(h
        .call(1, None, "schedule", json!({"wake_agents":[]}))
        .unwrap()
        .is_null());
    let routes = json!({"wake_agents":["peer"]});
    let ready = h.call(1, None, "take", routes.clone()).unwrap();
    assert_eq!(ready["event"]["agent_id"], "peer");
    h.settle(2, &ready, false);
    assert!(h
        .call(3, None, "schedule", routes.clone())
        .unwrap()
        .is_null());
    assert!(h.call(3, None, "take", routes).unwrap().is_null());
    assert_eq!(h.due(3), 1); // The original deadline is intact.
    let charges: i64 =
        h.db.query_row(
            "SELECT count(*) FROM inbox_slots WHERE agent_id='bot'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(charges, 0);
    assert_eq!(
        h.bot(4, "inbox_claim", json!({"run_id":"pull"}))["status"],
        "claimed"
    );
    assert_eq!(
        h.call(
            4,
            Some(Auth::Agent(&peer)),
            "inbox_claim",
            json!({"run_id":"poll"})
        )
        .unwrap()["status"],
        "claimed"
    );
}

#[path = "inbox/room_lifecycle.rs"]
mod room_lifecycle;

#[test]
fn reader_counts_follow_exact_inbox_pages_not_a_notification_or_cursor() {
    let h = Hub::new(1);
    let peer = h.peer();
    let reads = || {
        h.db.query(
            "SELECT seq FROM message_reads WHERE viewer='bot' ORDER BY seq",
            json!([]),
        )
        .unwrap()
    };
    let first = h.owner(
        0,
        "chat_send",
        json!({"room_id":h.rooms[0],"body":"月".repeat(8000),"client_msg_id":"full"}),
    );
    h.peer_post(1, &peer, false); // Ineligible inside the claimed range.
    h.bot(
        2,
        "chat_send",
        json!({"room_id":h.rooms[0],"body":"me","client_msg_id":"me","epoch":0}),
    );
    let next = h.post(3, 0, true);
    let wake = h.take(4);
    h.settle(5, &wake, false);
    let mut job = h.bot(
        6,
        "inbox_claim",
        json!({"run_id":"turn","batch_id":wake["event"]["batch_id"]}),
    );
    assert_eq!(job["status"], "claimed");
    assert!(reads().is_empty());

    let page = h.bot(7, "inbox_page", job.clone());
    assert_eq!(page["has_more"], true);
    assert_eq!(h.bot(8, "inbox_page", job.clone()), page);
    assert_eq!(reads(), vec![json!({"seq":first["seq"]})]);
    job["receipt"] = page["receipt"].clone();
    let mut bad = job.clone();
    bad["receipt"]["to"] = next["seq"].clone();
    assert!(h
        .call(9, Some(Auth::Agent(&h.token)), "inbox_page", bad)
        .is_err());
    assert_eq!(reads().len(), 1);
    h.bot(10, "inbox_page", job);
    assert_eq!(
        reads(),
        vec![json!({"seq":first["seq"]}), json!({"seq":next["seq"]})]
    );
    assert_eq!(h.bot(11, "chat_whoami", json!({}))["cursor"], 0);
    h.owner(12, "chat_delete", json!({"seq":first["seq"]}));
    assert_eq!(reads(), vec![json!({"seq":next["seq"]})]);
    let room = &h.rooms[0];
    h.owner(
        13,
        "admin_delete_room",
        json!({"room_id":room,"confirm_room_id":room,"expected_version":0}),
    );
    assert!(reads().is_empty());
}

#[path = "inbox/generic_webhook.rs"]
mod generic_webhook;

#[path = "inbox/timing.rs"]
mod timing;
