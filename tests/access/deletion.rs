use super::*;
use rondclave::live::Signal;

#[test]
fn author_only_and_scoped_refresh_even_after_rejoining() {
    let h = &mut hub(":memory:");
    let own = owner(h);
    let owner = h
        .observer(NOW)
        .subscribe(own["session"].as_str().unwrap(), true)
        .unwrap();
    let (id, token) = member(h, "writer", "write");
    let writer = Auth::Session(&token);
    let mine = h.observer(NOW).subscribe(&token, false).unwrap();
    let r = room(h, "private", false);
    grant(h, &r, &id, "write");
    let sent = ok(h, writer, "chat_send", post(&r, "from member"));
    let args = json!({"seq":sent["seq"]});
    let (other, session) = member(h, "late", "write");
    grant(h, &r, &other, "write");
    let late = h.observer(NOW).subscribe(&session, false).unwrap();
    denied(h, OWNER, "chat_delete", args.clone(), "FORBIDDEN");
    denied(
        h,
        Auth::Session(&session),
        "chat_delete",
        args.clone(),
        "NOT_FOUND",
    );
    denied(
        h,
        Auth::Session(&session),
        "chat_reactions",
        json!({"seqs":[sent["seq"]],"deleted_only":true}),
        "NOT_FOUND",
    );
    for bad in [
        json!({}),
        json!({"seq":0}),
        json!({"seq":"1"}),
        json!({"seq":1,"id":id}),
    ] {
        denied(h, writer, "chat_delete", bad, "INVALID_INPUT");
    }
    grant(h, &r, &id, "read");
    denied(h, writer, "chat_delete", args.clone(), "FORBIDDEN");
    grant(h, &r, &id, "write");

    assert_eq!(ok(h, OWNER, "chat_list_rooms", json!({}))[0]["unread"], 1);
    let deleted = call(h, writer, "chat_delete", args.clone(), NOW);
    assert_eq!(deleted.data, json!({"seq":sent["seq"],"deleted":true}));
    let event = deleted.change.as_ref().unwrap();
    assert_eq!(
        h.observer(NOW).signal(&owner, event, false),
        Signal::Refresh
    );
    assert_eq!(h.observer(NOW).signal(&mine, event, false), Signal::Refresh);
    assert_eq!(h.observer(NOW).signal(&late, event, false), Signal::Skip);
    let rooms = ok(h, OWNER, "chat_list_rooms", json!({}));
    assert_eq!(rooms[0]["unread"], 0);
    assert_eq!(rooms[0]["last_seq"], sent["seq"]);
    let before = h.conn.total_changes();
    let replay = call(h, writer, "chat_delete", args.clone(), NOW);
    assert_eq!(deleted.data, replay.data);
    assert!(!replay.wake && replay.change.is_none());
    assert_eq!(h.conn.total_changes(), before);
    grant(h, &r, &id, "none");
    grant(h, &r, &id, "write");
    denied(h, writer, "chat_delete", args, "NOT_FOUND");
    assert_eq!(h.observer(NOW).signal(&mine, event, false), Signal::Skip);
}

#[test]
fn deleted_post_has_no_body_sidecars_search_or_quote_preview() {
    let h = &mut hub(":memory:");
    owner(h);
    let (_, token) = member(h, "reader", "write");
    let peer = Auth::Session(&token);
    let r = room(h, "general", true);
    ok(h, OWNER, "chat_send", post(&r, "earlier"));
    let mut msg = file_post(&r, "unique body");
    msg["client_msg_id"] = json!("stable");
    msg["reply_to"] = json!(1);
    msg["mentions"] = json!(["boss"]);
    let orig = ok(h, OWNER, "chat_send", msg.clone());
    let id = &orig["attachments"][0]["id"];
    let action = json!({"seq":2,"emoji":"❤️","active":true});
    ok(h, peer, "chat_react", action.clone());
    for key in ["reply_to", "quote_of"] {
        let mut reply = post(&r, key);
        reply[key] = json!(2);
        let sent = ok(h, peer, "chat_send", reply);
        assert_eq!(sent["reference"]["body"], "unique body");
    }
    h.conn.execute_batch("CREATE TRIGGER fail_late BEFORE DELETE ON message_reactions BEGIN SELECT RAISE(ABORT,'fixture'); END;").unwrap();
    denied(h, OWNER, "chat_delete", json!({"seq":2}), "INTERNAL");
    h.conn.execute_batch("DROP TRIGGER fail_late").unwrap();
    let image = json!({"id":id,"variant":"thumbnail"});
    assert!(ok(h, peer, "chat_attachment", image.clone())["data_base64"].is_string());
    let recovered = ok(h, OWNER, "chat_send", msg.clone());
    assert_eq!(recovered["body"], "unique body");
    assert_eq!(recovered["reactions"][0]["count"], 1);

    ok(h, OWNER, "chat_delete", json!({"seq":2}));
    denied(h, OWNER, "chat_send", msg, "CONFLICT");
    denied(h, peer, "chat_attachment", image, "NOT_FOUND");
    denied(h, OWNER, "chat_attachment", json!({"id":id}), "NOT_FOUND");
    denied(h, peer, "chat_react", action, "NOT_FOUND");
    assert_eq!(
        ok(
            h,
            peer,
            "chat_reactions",
            json!({"seqs":[1,2,3],"deleted_only":true})
        ),
        json!([{"seq":2,"deleted":true,"reactions":[]}])
    );
    assert_eq!(
        ok(h, peer, "chat_reactions", json!({"seqs":[2]})),
        json!([{"seq":2,"deleted":true,"reactions":[]}])
    );
    for table in [
        "message_features",
        "attachment_thumbnails",
        "attachment_data",
        "message_reactions",
    ] {
        let key = if table.starts_with("attachment_") {
            "message_seq"
        } else {
            "seq"
        };
        let count: i64 = h
            .conn
            .query_row(
                &format!("SELECT COUNT(*) FROM {table} WHERE {key}=2"),
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(count, 0, "{table}");
    }
    for (op, auth) in [("admin_search", OWNER), ("chat_search", peer)] {
        assert_eq!(
            ok(h, auth, op, json!({"query":"unique"}))["messages"],
            json!([])
        );
    }
    let history = ok(h, peer, "chat_read", json!({"room_id":r}));
    let export = ok(h, OWNER, "admin_export", json!({}));
    assert_eq!(history["messages"], export["messages"]);
    assert!(!export.to_string().contains("unique body"));
    assert!(!export.to_string().contains(id.as_str().unwrap()));
    let marker = &history["messages"][1];
    for key in ["seq", "room_id", "author", "created_at"] {
        assert_eq!(marker[key], orig[key]);
    }
    assert_eq!(marker["kind"], "deleted");
    assert_eq!(marker["body"], "");
    for key in ["reference", "reply_to", "quote_of"] {
        assert!(marker[key].is_null());
    }
    for key in ["attachments", "mentions", "reactions"] {
        assert_eq!(marker[key], json!([]));
    }
    for (i, key) in [(2, "reply_to"), (3, "quote_of")] {
        let reply = &history["messages"][i];
        assert_eq!(reply[key], 2);
        assert_eq!(reply["reference"]["body"], "");
        assert_eq!(reply["reference"]["deleted"], true);
        let mut fresh = post(&r, "late");
        fresh[key] = json!(2);
        denied(h, peer, "chat_send", fresh, "NOT_FOUND");
    }
}

#[test]
fn agent_deletion_respects_pause_and_does_not_strand_cursors() {
    let h = &mut hub(":memory:");
    let token = ok(
        h,
        OWNER,
        "admin_add",
        json!({"id":"bot","display_name":"AI"}),
    );
    let bot = Auth::Agent(token["token"].as_str().unwrap());
    let r = room(h, "open", true);
    let args = json!({"seq":1,"epoch":0});
    ok(h, bot, "chat_send", post(&r, "from bot"));
    denied(h, bot, "chat_delete", json!({"seq":1}), "INVALID_INPUT");
    let pause = ok(h, OWNER, "admin_control", json!({"paused":true}));
    denied(h, bot, "chat_delete", args.clone(), "PAUSED");
    let resumed = ok(
        h,
        OWNER,
        "admin_control",
        json!({"paused":false,"epoch":pause["epoch"]}),
    );
    denied(h, bot, "chat_delete", args, "STALE_EPOCH");
    ok(
        h,
        bot,
        "chat_delete",
        json!({"seq":1,"epoch":resumed["epoch"]}),
    );
    ok(h, OWNER, "chat_send", post(&r, "keep"));
    ok(
        h,
        OWNER,
        "chat_send",
        post(&r, "removed before second page"),
    );
    let first = ok(h, bot, "chat_read_updates", json!({"limit":1}));
    assert_eq!(first["has_more"], true);
    ok(h, OWNER, "chat_delete", json!({"seq":3}));
    let last = ok(
        h,
        bot,
        "chat_read_updates",
        json!({"since_seq":first["next_since_seq"],"through_seq":first["through_seq"],"receipt":first["receipt"]}),
    );
    assert_eq!(last["messages"], json!([]));
    assert_eq!(last["next_since_seq"], 3);
    assert_eq!(
        ok(
            h,
            bot,
            "chat_mark_read",
            json!({"up_to_seq":3,"receipt":last["receipt"]})
        )["cursor"],
        3
    );
    assert_eq!(
        ok(h, bot, "chat_wait", json!({"after_seq":2,"timeout_s":0}))["messages"],
        json!([])
    );
    assert_eq!(ok(h, OWNER, "chat_send", post(&r, "next"))["seq"], 4);
}
