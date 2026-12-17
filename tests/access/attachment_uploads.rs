use super::*;
use rondclave::{Call, InboxHost, Result, Store};

struct Hosted<'a>(&'a rusqlite::Connection, i64);

impl Store for Hosted<'_> {
    fn inbox_host(&self) -> Option<InboxHost> {
        Some(InboxHost {
            now_ms: self.1 * 1000,
            dispatch_available: false,
            webhook_available: false,
            wait_deadline_ms: None,
        })
    }

    fn query(&self, sql: &str, args: V) -> Result<Vec<V>> {
        self.0.query(sql, args)
    }
}

fn purge(h: &Hub, now: i64) -> V {
    Call {
        db: &Hosted(&h.conn, now),
        ..h.observer(now)
    }
    .inbox_dispatch("purge", &json!({}))
    .unwrap()
    .data
}

fn stored(h: &Hub, expected: i64) {
    for table in ["attachment_uploads", "attachment_parts"] {
        let count: i64 = h
            .conn
            .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, expected, "{table}");
    }
}

fn part(h: &mut Hub, auth: Auth, r: &V, key: &str) -> V {
    let viewer = ok(h, auth, "chat_whoami", json!({}));
    json!({"viewer":viewer,"client_msg_id":key,"room_id":r,"size":3,"part":0,"slot":0,"data_base64":"YWJj"})
}

fn finish(chunk: &V, reply: &V) -> V {
    json!({"room_id":chunk["room_id"],"client_msg_id":chunk["client_msg_id"],"viewer":chunk["viewer"],
        "attachments":[{"name":"keep.txt","upload_id":reply["upload_id"],"sha256":reply["sha256"]}]})
}

#[test]
fn private_staging_has_one_writer_and_commits_with_the_matching_message() {
    let h = &mut hub(":memory:");
    let setup = owner(h);
    let a = Auth::Session(setup["session"].as_str().unwrap());
    let other = sign_in(h, "owner");
    let b = Auth::Session(&other);
    let r = room(h, "r", false);
    let s = room(h, "s", false);
    let payload = part(h, a, &r, "msg");
    let ack = ok(h, a, "chat_upload", payload.clone());
    assert_eq!(ack["sha256"], hash("abc"));
    let replay = ok(h, a, "chat_upload", payload.clone());
    assert_eq!(ack, replay);
    let mut changed = payload.clone();
    changed["data_base64"] = json!("Zm9v");
    denied(h, a, "chat_upload", changed, "CONFLICT");
    denied(h, b, "chat_upload", payload.clone(), "CONFLICT");
    denied(
        h,
        a,
        "chat_attachment",
        json!({"id":ack["upload_id"],"part":0}),
        "NOT_FOUND",
    );
    assert_eq!(
        ok(h, b, "chat_cancel_upload", json!({"client_msg_id":"msg"}))["cancelled"],
        0
    );
    let send = finish(&payload, &ack);
    denied(h, b, "chat_send", send.clone(), "UPLOAD_EXPIRED");
    let mut wrong = send.clone();
    wrong["room_id"] = s;
    denied(h, a, "chat_send", wrong, "UPLOAD_EXPIRED");
    let mut wrong = send.clone();
    wrong["attachments"][0]["sha256"] = json!(hash("other"));
    denied(h, a, "chat_send", wrong, "CONFLICT");
    let mut wrong = send.clone();
    wrong["attachments"][0]["data_base64"] = json!("YWJj");
    denied(h, a, "chat_send", wrong, "INVALID_INPUT");
    let mut wrong = send.clone();
    wrong["client_msg_id"] = json!("different");
    denied(h, a, "chat_send", wrong, "UPLOAD_EXPIRED");
    stored(h, 1);
    let sent = ok(h, a, "chat_send", send.clone());
    assert_eq!(sent, ok(h, a, "chat_send", send));
    assert_eq!(
        ok(h, a, "chat_cancel_upload", json!({"client_msg_id":"msg"}))["cancelled"],
        0
    );
    ok(h, a, "logout", json!({}));
    assert!(purge(h, NOW + 901).is_null());
    stored(h, 1);
    let f = sent["attachments"][0]["id"].clone();
    assert_eq!(
        ok(h, b, "chat_attachment", json!({"id":f,"part":0}))["data_base64"],
        "YWJj"
    );
    ok(h, b, "chat_delete", json!({"seq":sent["seq"]}));
    stored(h, 0);
}

#[test]
fn screen_lock_rekeys_discard_only_uncommitted_uploads_and_allow_safe_retry() {
    let h = &mut hub(":memory:");
    let setup = owner(h);
    let cookie = setup["session"].as_str().unwrap();
    let a = Auth::Session(cookie);
    let r = room(h, "room", false);
    let p = part(h, a, &r, "retry");
    let first = ok(h, a, "chat_upload", p.clone());
    let lock = ok(
        h,
        a,
        "session_lock",
        json!({"enabled":true, "viewer":p["viewer"]}),
    );
    let protected = format!("{cookie}{}", lock["screen_key"].as_str().unwrap());
    let b = Auth::Session(&protected);
    stored(h, 0);
    let next = ok(h, b, "chat_upload", p.clone());
    assert_ne!(first["upload_id"], next["upload_id"]);
    denied(h, b, "chat_send", finish(&p, &first), "UPLOAD_EXPIRED");
    let sent = ok(h, b, "chat_send", finish(&p, &next));
    let pending = part(h, b, &r, "another");
    ok(h, b, "chat_upload", pending);
    stored(h, 2);
    ok(
        h,
        b,
        "session_lock",
        json!({"enabled":false,"viewer":p["viewer"]}),
    );
    stored(h, 1);
    let id = &sent["attachments"][0]["id"];
    assert_eq!(
        ok(h, a, "chat_attachment", json!({"id":id,"part":0}))["data_base64"],
        "YWJj"
    );
}

#[test]
fn temporary_parts_expire_even_without_webhooks_and_are_cascaded_on_access_loss() {
    let h = &mut hub(":memory:");
    owner(h);
    let (id, token) = member(h, "testing", "write");
    let a = Auth::Session(&token);
    let r = room(h, "private", false);
    grant(h, &r, &id, "write");
    let mut chunk = part(h, a, &r, "sample");
    chunk["size"] = json!(768 * 1024 + 1);
    chunk["data_base64"] = json!(STANDARD.encode(vec![0; 768 * 1024]));
    let ack = ok(h, a, "chat_upload", chunk.clone());
    assert!(ack["sha256"].is_null());
    stored(h, 1);
    denied(h, a, "chat_send", finish(&chunk, &ack), "UPLOAD_EXPIRED");
    assert_eq!(purge(h, NOW + 899), json!((NOW + 900) * 1000));
    stored(h, 1);
    assert!(purge(h, NOW + 900).is_null());
    stored(h, 0);

    let next = ok(h, a, "chat_upload", chunk.clone());
    assert_ne!(next["upload_id"], ack["upload_id"]);
    let mut stale = chunk.clone();
    stale["part"] = json!(1);
    stale["data_base64"] = json!("AQ==");
    stale["upload_id"] = ack["upload_id"].clone();
    denied(h, a, "chat_upload", stale, "UPLOAD_EXPIRED");
    grant(h, &r, &id, "none");
    stored(h, 0);
    grant(h, &r, &id, "write");
    denied(h, a, "chat_upload", chunk, "ACCESS_CHANGED");
    let p = part(h, a, &r, "before-archive");
    ok(h, a, "chat_upload", p);
    ok(
        h,
        OWNER,
        "admin_archive_room",
        json!({"room_id":r,"expected_version":0,"archived":true}),
    );
    stored(h, 0);
    let next = room(h, "next", true);
    let p = part(h, a, &next, "logout");
    ok(h, a, "chat_upload", p);
    ok(h, a, "logout", json!({}));
    stored(h, 0);
}

#[test]
fn pending_file_count_and_decoded_length_are_bounded() {
    let h = &mut hub(":memory:");
    let setup = owner(h);
    let a = Auth::Session(setup["session"].as_str().unwrap());
    let r = room(h, "room", false);
    let p = part(h, a, &r, "zero");
    for (field, value) in [
        ("size", json!(0)),
        ("size", json!(2)),
        ("data_base64", json!("####")),
        ("part", json!(1)),
    ] {
        let mut q = p.clone();
        q[field] = value;
        denied(h, a, "chat_upload", q, "INVALID_INPUT");
    }
    for (field, value) in [("slot", json!(4)), ("size", json!(20 * 1024 * 1024 + 1))] {
        let mut q = p.clone();
        q[field] = value;
        denied(h, a, "chat_upload", q, "TOO_LONG");
    }
    stored(h, 0);
    for i in 0..8 {
        let q = part(h, a, &r, &format!("key-{i}"));
        ok(h, a, "chat_upload", q);
    }
    denied(h, a, "chat_upload", p.clone(), "RATE_LIMITED");
    stored(h, 8);
    assert_eq!(
        ok(h, a, "chat_cancel_upload", json!({"client_msg_id":"key-2"}))["cancelled"],
        1
    );
    ok(h, a, "chat_upload", p);
    stored(h, 8);
}

#[test]
fn hosted_room_removal_hides_all_bytes_before_batched_disposal() {
    let h = &mut hub(":memory:");
    h.conn.execute_batch(rondclave::INBOX_SCHEMA).unwrap();
    let setup = owner(h);
    let a = Auth::Session(setup["session"].as_str().unwrap());
    let r = room(h, "private", false);
    let mut ids = vec![];
    for key in ["first", "second", "third"] {
        let p = part(h, a, &r, key);
        let staged = ok(h, a, "chat_upload", p.clone());
        let msg = ok(h, a, "chat_send", finish(&p, &staged));
        ids.push(msg["attachments"][0]["id"].clone());
    }
    stored(h, 3);
    let host = Hosted(&h.conn, NOW);
    let call = Call {
        db: &host,
        random: &native::random().unwrap(),
        ..h.observer(NOW)
    };
    let args = json!({"room_id":r,"confirm_room_id":r,"expected_version":0});
    call.execute(OWNER, "admin_delete_room", &args).unwrap();
    stored(h, 2);
    for id in ids {
        denied(
            h,
            a,
            "chat_attachment",
            json!({"id":id,"part":0}),
            "NOT_FOUND",
        );
    }
    assert!(purge(h, NOW + 2).is_number());
    stored(h, 1);
    assert!(purge(h, NOW + 4).is_number());
    stored(h, 0);
    assert!(purge(h, NOW + 6).is_null());
}
