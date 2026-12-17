use super::*;

fn configure(h: &Hub, ms: i64, id: &str, s: i64, rate: i64) -> V {
    h.owner(
        ms,
        "admin_inbox",
        json!({"id":id,"enabled":true,"rooms":h.rooms,
        "mode":"notify","batch_delay_s":s,"max_per_minute":rate}),
    )
}

fn room_due(h: &Hub, id: &str, room: usize) -> Option<i64> {
    h.db.query_row(
        "SELECT b.due_ms FROM inbox_batches b JOIN inbox_channels c USING(channel_id)
         WHERE c.agent_id=? AND c.room_id=? AND b.open=1",
        rusqlite::params![id, h.rooms[room].as_str().unwrap()],
        |row| row.get(0),
    )
    .unwrap()
}

#[test]
fn per_agent_first_post_anchors_ordinary_windows_and_mentions_can_advance() {
    let h = Hub::new(2);
    h.peer();
    let defaults = h.owner(0, "admin_inbox", json!({"id":"bot"}));
    assert_eq!(defaults["batch_delay_s"], 20);
    assert_eq!(defaults["max_per_minute"], 3);
    configure(&h, 0, "bot", 30, 2);
    configure(&h, 0, "peer", 5, 1);
    h.post(1000, 0, false);
    assert_eq!(room_due(&h, "bot", 0), Some(31_000));
    assert_eq!(room_due(&h, "peer", 0), Some(6_000));
    configure(&h, 2000, "bot", 1, 2);
    assert_eq!(room_due(&h, "bot", 0), Some(31_000));
    h.post(2900, 0, false);
    assert_eq!(room_due(&h, "bot", 0), Some(31_000));
    assert_eq!(room_due(&h, "peer", 0), Some(6_000));
    h.post(3000, 1, false);
    assert_eq!(room_due(&h, "bot", 1), Some(4_000));
    assert_eq!(room_due(&h, "peer", 1), Some(8_000));
    assert_eq!(h.due(3999), 4_000);
    assert!(h.take(3999).is_null());
    let second_room = h.take(4000);
    assert_eq!(second_room["event"]["agent_id"], "bot");
    h.settle(4001, &second_room, false);
    h.post(5000, 0, true);
    assert_eq!(room_due(&h, "bot", 0), Some(5000));
    assert_eq!(room_due(&h, "peer", 0), Some(6000));
    let first_room = h.take(5000);
    assert_eq!(first_room["event"]["agent_id"], "bot");
    h.settle(5001, &first_room, false);

    // The two charges used the same rolling budget across rooms. An immediate
    // mention still joins pending work and must wait; it cannot block a peer.
    h.post(5002, 1, true);
    assert_eq!(h.due(5002), 6000);
    let peer = h.take(6000);
    assert_eq!(peer["event"]["agent_id"], "peer");
    h.settle(6001, &peer, false);
    assert_eq!(h.due(6002), 64000);
    configure(&h, 6100, "bot", 60, 1);
    assert_eq!(h.due(6100), 65000);
    configure(&h, 6101, "bot", 60, 3);
    assert_eq!(h.take(6101)["event"]["agent_id"], "bot");
    let slots: i64 =
        h.db.query_row(
            "SELECT count(*) FROM inbox_slots WHERE agent_id='bot'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(slots, 3);
}

#[test]
fn timed_settings_validate_and_compare_and_save_without_resetting_omissions() {
    let h = Hub::new(1);
    let saved = configure(&h, 100, "bot", 0, 7);
    for bad in [json!(-1), json!(61), json!(1.25), json!("10"), V::Null] {
        assert_eq!(
            h.call(
                101,
                Some(Auth::LocalAdmin),
                "admin_inbox",
                json!({"id":"bot","enabled":true,
            "rooms":h.rooms,"mode":"notify","batch_delay_s":bad})
            )
            .unwrap_err()
            .0,
            "INVALID_INPUT"
        );
    }
    assert!(h
        .call(
            101,
            Some(Auth::Agent(&h.token)),
            "admin_inbox",
            json!({"id":"bot","enabled":true,
            "rooms":h.rooms,"mode":"notify","batch_delay_s":5})
        )
        .is_err());
    let changed = configure(&h, 102, "bot", 17, 7);
    assert_ne!(saved["version"], changed["version"]);
    assert_eq!(
        h.call(
            103,
            Some(Auth::LocalAdmin),
            "admin_inbox",
            json!({"id":"bot","enabled":true,
        "rooms":h.rooms,"mode":"notify","batch_delay_s":5,"version":saved["version"]})
        )
        .unwrap_err()
        .0,
        "CONFLICT"
    );
    let disabled = h.owner(
        104,
        "admin_inbox",
        json!({"id":"bot","enabled":false,"version":changed["version"]}),
    );
    assert_eq!(disabled["batch_delay_s"], 17);
    assert_eq!(disabled["max_per_minute"], 7);
    let reenabled=h.owner(105,"admin_inbox",json!({"id":"bot","enabled":true,"rooms":h.rooms,"mode":"notify","version":disabled["version"]}));
    assert_eq!(reenabled["batch_delay_s"], 17);
    assert_eq!(reenabled["max_per_minute"], 7);
    configure(&h, 106, "bot", 20, 3);
    assert_eq!(
        h.db.query_row("SELECT COUNT(*) FROM inbox_timing", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
    configure(&h, 107, "bot", 0, 2);
    h.post(108, 0, false);
    assert_eq!(h.due(108), 108);
    let attempt = h.take(108);
    assert_eq!(attempt["event"].as_object().unwrap().len(), 4);
    h.settle(109, &attempt, false);
    h.bot(110,"chat_send",json!({"room_id":h.rooms[0],"body":"Only our own post","mentions":["bot"],"client_msg_id":"own","epoch":0}));
    assert!(h.due(110).is_null());
    configure(&h, 111, "bot", 50, 2);
    h.post(112, 0, false);
    assert_eq!(h.due(112), 50_112);
}
