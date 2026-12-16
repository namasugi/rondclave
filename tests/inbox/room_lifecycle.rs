use super::*;

#[test]
fn archive_cancels_only_its_channel_and_stale_claims_never_resume() {
    let h = Hub::new(2);
    let actor = Some(Auth::Agent(&h.token));
    let r = &h.rooms[0];
    let original = h.owner(0, "admin_inbox", json!({"id":"bot"}));
    h.post(0, 0, true);
    let hint = h.take(1);
    let job = h.bot(
        2,
        "inbox_claim",
        json!({"run_id":"prior","room_id":r,"watch":true}),
    );
    let finish = h.read(3, &job);
    let mut proposed = finish.clone();
    proposed["reply"] = json!({"body":"old reply"});
    let watch = json!({"run_id":"prior","room_id":r,"watch_id":job["watch_id"]});
    h.post(4, 0, true);
    let other = h.post(5, 1, false);
    let receipt = h.bot(6, "chat_read_updates", json!({}));
    let ack = json!({"receipt":receipt["receipt"],"up_to_seq":receipt["next_since_seq"]});
    h.owner(
        7,
        "admin_archive_room",
        json!({"room_id":r,"archived":true,"expected_version":0}),
    );
    h.settle(8, &hint, true);
    assert_eq!(h.due(9), 20005);
    assert_eq!(h.bot(10, "inbox_wait", watch.clone())["status"], "idle");
    let remaining = h.owner(11, "admin_inbox", json!({"id":"bot"}));
    assert_eq!(remaining["rooms"], json!([h.rooms[1]]));
    assert_ne!(remaining["version"], original["version"]);
    let only = h.bot(12, "chat_read_updates", json!({}));
    assert_eq!(only["messages"], json!([other]));
    assert!(h.call(13, actor, "chat_mark_read", ack).is_err());
    assert_eq!(
        h.call(14, actor, "inbox_page", job.clone()).unwrap_err().0,
        "CONFLICT"
    );
    let other_claim = h.bot(15, "inbox_claim", json!({"run_id":"other"}));
    assert_eq!(other_claim["room_id"], h.rooms[1]);
    h.owner(
        16,
        "admin_archive_room",
        json!({"room_id":r,"archived":false,"expected_version":1}),
    );
    assert!(h
        .call(
            17,
            actor,
            "chat_mark_read",
            json!({"receipt":only["receipt"],"up_to_seq":only["next_since_seq"]})
        )
        .is_err());
    assert_eq!(
        h.call(
            18,
            Some(Auth::LocalAdmin),
            "admin_inbox",
            json!({
                "id":"bot","enabled":true,"rooms":h.rooms,"version":original["version"]
            })
        )
        .unwrap_err()
        .0,
        "CONFLICT"
    );
    assert_eq!(
        h.owner(19, "admin_inbox", json!({"id":"bot"}))["rooms"],
        json!([h.rooms[1]])
    );
    h.configure(20, 3);
    assert_eq!(
        h.bot(21, "inbox_claim", json!({"run_id":"prior","room_id":r}))["status"],
        "empty"
    );
    assert_eq!(h.bot(22, "inbox_wait", watch)["status"], "idle");
    assert_eq!(
        h.call(23, actor, "inbox_finish", proposed).unwrap_err().0,
        "CONFLICT"
    );
    h.bot(25, "inbox_finish", h.read(24, &other_claim));
    h.post(26, 0, true);
    assert_ne!(
        h.take(27)["event"]["channel_id"],
        hint["event"]["channel_id"]
    );
    let active = h.bot(28, "inbox_claim", json!({"run_id":"new"}));
    assert_eq!(active["room_id"], *r);
    let done = h.read(29, &active);
    h.owner(30, "admin_control", json!({"paused":true}));
    h.owner(
        31,
        "admin_delete_room",
        json!({"room_id":r,"confirm_room_id":r,"expected_version":2}),
    );
    assert_eq!(
        h.call(32, actor, "inbox_finish", done.clone())
            .unwrap_err()
            .0,
        "PAUSED"
    );
    h.owner(33, "admin_control", json!({"paused":false,"epoch":1}));
    assert_eq!(
        h.call(34, actor, "inbox_finish", done).unwrap_err().0,
        "CONFLICT"
    );
    assert!(h.due(35).is_null());
    assert_eq!(
        h.db.query_row("SELECT COUNT(*) FROM inbox_slots", [], |row| row
            .get::<_, i64>(0))
            .unwrap(),
        2
    );
}

#[test]
fn hidden_before_disposal_restartable_bounded_purge_preserves_other_rooms() {
    let h = Hub::new(2);
    let r = &h.rooms[0];
    for i in 0..34 {
        h.post(i, 0, false);
    }
    let keep = h.post(35, 1, false);
    h.owner(
        36,
        "admin_delete_room",
        json!({"room_id":r,"confirm_room_id":r,"expected_version":0}),
    );
    let remaining = || {
        h.db.query_row(
            "SELECT COUNT(*) FROM messages WHERE room_id=? AND body<>''",
            [r.as_str().unwrap()],
            |row| row.get::<_, i64>(0),
        )
        .unwrap()
    };
    assert_eq!(remaining(), 18);
    assert_eq!(
        h.owner(37, "admin_export", json!({}))["messages"],
        json!([keep])
    );
    assert!(h
        .owner(38, "chat_list_rooms", json!({"query":"post 33"}))
        .as_array()
        .unwrap()
        .is_empty());
    assert_eq!(
        h.call(39, Some(Auth::LocalAdmin), "purge", json!({}))
            .unwrap_err()
            .0,
        "NOT_FOUND"
    );
    h.db.execute_batch("CREATE TRIGGER fail BEFORE UPDATE ON messages WHEN OLD.seq=31 BEGIN SELECT RAISE(ABORT,'retry'); END;").unwrap();
    assert!(h.call(40, None, "purge", json!({})).is_err());
    assert_eq!(remaining(), 18);
    h.db.execute_batch("DROP TRIGGER fail").unwrap();
    h.call(41, None, "purge", json!({})).unwrap();
    assert_eq!(remaining(), 2);
    h.call(42, None, "purge", json!({})).unwrap();
    assert_eq!(remaining(), 0);
    assert!(h.call(43, None, "purge", json!({})).unwrap().is_null());
    assert_eq!(h.due(44), 20035);
    assert_eq!(
        h.bot(45, "chat_read_updates", json!({}))["messages"],
        json!([keep])
    );
}
