use super::*;
use rondclave::live::{Change, Signal};

fn edit(room: &V, version: i64, name: &str) -> V {
    json!({"room_id":room, "expected_version":version, "name":name})
}
fn archive(room: &V, version: i64, value: bool) -> V {
    json!({"room_id":room, "expected_version":version, "archived":value})
}
fn delete(room: &V, version: i64) -> V {
    json!({"room_id":room, "expected_version":version, "confirm_room_id":room})
}
fn find(h: &mut Hub, auth: Auth, query: &str) -> V {
    ok(h, auth, "chat_list_rooms", json!({"query":query}))
}

#[test]
fn search_uses_the_grant_cutoff_and_a_real_room_match_not_a_global_page() {
    let h = &mut hub(":memory:");
    owner(h);
    let a = room(h, "Team 広場", true);
    let b = room(h, "窓", true);
    let hidden = room(h, "hidden", false);
    let old = ok(h, OWNER, "chat_send", post(&a, "joinSecret"));
    let (id, token) = member(h, "reader", "read");
    let guest = Auth::Session(&token);
    ok(h, OWNER, "chat_send", post(&hidden, "privateSecret"));
    let mut quote = post(&a, "公開");
    quote["quote_of"] = old["seq"].clone();
    ok(h, OWNER, "chat_send", quote);
    for q in ["joinSecret", "hidden", "privateSecret", "_", "%"] {
        assert_eq!(find(h, guest, q), json!([]));
    }
    let title = find(h, guest, "team");
    assert_eq!(title[0]["id"], a);
    assert!(title[0]["match_seq"].is_null() && title[0]["match_body"].is_null());
    let text = "猫".repeat(400) + "100%_Hello🐈" + &"犬".repeat(300);
    let mut payload = post(&a, &text);
    payload["client_msg_id"] = json!("match");
    let first = ok(h, OWNER, "chat_send", payload);
    for i in 0..55 {
        ok(h, OWNER, "chat_send", post(&b, &format!("hello {i}")));
    }
    let hits = find(h, guest, "HELLO");
    assert_eq!(hits.as_array().unwrap().len(), 2);
    assert_eq!(hits[1]["match_seq"], first["seq"]);
    let snippet = hits[1]["match_body"].as_str().unwrap();
    assert!(snippet.contains("100%_Hello🐈") && snippet.chars().count() <= 160);
    let recent = ok(h, OWNER, "chat_send", post(&a, "hello new"));
    assert_eq!(find(h, guest, "%_")[0]["match_seq"], first["seq"]);
    assert_eq!(find(h, guest, "hello")[0]["match_seq"], recent["seq"]);
    ok(h, OWNER, "chat_delete", json!({"seq":recent["seq"]}));
    assert_eq!(find(h, guest, "hello")[0]["match_seq"], first["seq"]);
    grant(h, &a, &id, "none");
    assert_eq!(find(h, guest, "広場"), json!([]));
    grant(h, &a, &id, "read");
    assert_eq!(find(h, guest, "100%"), json!([]));
    assert_eq!(find(h, guest, "広場")[0]["unread"], 0);
    denied(
        h,
        guest,
        "chat_list_rooms",
        json!({"query":"   "}),
        "INVALID_INPUT",
    );
    denied(
        h,
        guest,
        "chat_list_rooms",
        json!({"query":"長".repeat(101)}),
        "TOO_LONG",
    );
    denied(
        h,
        guest,
        "chat_list_rooms",
        json!({"viewer":"boss","query":"x"}),
        "INVALID_INPUT",
    );
}

#[test]
fn pin_is_personal_even_for_readers_and_is_forgotten_across_a_revoked_grant() {
    let h = &mut hub(":memory:");
    let own = owner(h);
    let admin = h
        .observer(NOW)
        .subscribe(own["session"].as_str().unwrap(), true)
        .unwrap();
    let (id, token) = member(h, "reader", "read");
    let guest = Auth::Session(&token);
    let read = h.observer(NOW).subscribe(&token, false).unwrap();
    let bot = agent(h, "bot");
    let a = room(h, "first", true);
    let b = room(h, "last", true);
    let private = room(h, "secret", false);
    ok(h, OWNER, "chat_send", post(&b, "new"));
    let pin = json!({"room_id":a,"pinned":true});
    let change = call(h, guest, "chat_pin_room", pin.clone(), NOW);
    assert!(!change.wake);
    let hint = change.change.as_ref().unwrap();
    assert_eq!(h.observer(NOW).signal(&admin, hint, false), Signal::Skip);
    assert_eq!(h.observer(NOW).signal(&read, hint, false), Signal::Refresh);
    assert!(call(h, guest, "chat_pin_room", pin.clone(), NOW)
        .change
        .is_none());
    let mine = ok(h, guest, "chat_list_rooms", json!({}));
    assert_eq!(mine[0]["id"], a);
    assert_eq!(mine[0]["pinned"], true);
    assert_eq!(mine[0]["can_pin"], true);
    assert_eq!(mine[0]["can_manage"], false);
    assert_eq!(mine[0]["can_write"], false);
    let theirs = ok(h, OWNER, "chat_list_rooms", json!({}));
    assert_eq!(theirs[0]["id"], b);
    assert!(theirs
        .as_array()
        .unwrap()
        .iter()
        .all(|r| r["pinned"] == false));
    denied(
        h,
        guest,
        "chat_pin_room",
        json!({"room_id":private,"pinned":true}),
        "NOT_FOUND",
    );
    denied(
        h,
        guest,
        "chat_pin_room",
        json!({"room_id":a,"viewer":"boss","pinned":true}),
        "INVALID_INPUT",
    );
    denied(
        h,
        Auth::Agent(&bot),
        "chat_pin_room",
        pin.clone(),
        "FORBIDDEN",
    );
    denied(
        h,
        Auth::Agent(&bot),
        "chat_list_rooms",
        json!({"query":"x"}),
        "FORBIDDEN",
    );
    grant(h, &a, &id, "none");
    denied(h, guest, "chat_pin_room", pin.clone(), "NOT_FOUND");
    grant(h, &a, &id, "read");
    assert_eq!(find(h, guest, "first")[0]["pinned"], false);
    ok(h, guest, "chat_pin_room", pin);
    ok(
        h,
        guest,
        "chat_pin_room",
        json!({"room_id":a,"pinned":false}),
    );
    assert_eq!(find(h, guest, "first")[0]["pinned"], false);
}

#[test]
fn owner_only_even_for_creator_and_stale_confirmation_cannot_win() {
    let h = &mut hub(":memory:");
    owner(h);
    let (_, token) = member(h, "writer", "write");
    let guest = Auth::Session(&token);
    let bot = agent(h, "bot");
    let args = json!({"name":"draft","client_room_id":"k"});
    let r = ok(h, guest, "chat_create_room", args.clone())["id"].clone();
    for actor in [guest, Auth::Agent(&bot)] {
        for (op, payload) in [
            ("admin_rename_room", edit(&r, 0, "other")),
            ("admin_archive_room", archive(&r, 0, true)),
            ("admin_delete_room", delete(&r, 0)),
            ("admin_archived_rooms", json!({})),
        ] {
            denied(h, actor, op, payload, "FORBIDDEN");
        }
    }
    for bad in [" ", "\u{200b}", "bad\nname", "a\u{202e}b"] {
        denied(
            h,
            OWNER,
            "admin_rename_room",
            edit(&r, 0, bad),
            "INVALID_INPUT",
        );
    }
    denied(
        h,
        OWNER,
        "admin_rename_room",
        edit(&r, 0, &"字".repeat(81)),
        "TOO_LONG",
    );
    denied(
        h,
        OWNER,
        "admin_delete_room",
        json!({"room_id":r,"expected_version":0}),
        "INVALID_INPUT",
    );
    denied(
        h,
        OWNER,
        "admin_delete_room",
        json!({"room_id":r,"expected_version":0,"confirm_room_id":"different"}),
        "INVALID_INPUT",
    );
    denied(
        h,
        OWNER,
        "admin_delete_room",
        json!({"room_id":r,"confirm_room_id":r}),
        "INVALID_INPUT",
    );
    ok(h, OWNER, "admin_rename_room", edit(&r, 0, "  新しい名前  "));
    let fresh = find(h, OWNER, "新しい");
    assert_eq!(fresh[0]["name"], "新しい名前");
    assert_eq!(fresh[0]["room_version"], 1);
    assert_eq!(fresh[0]["can_manage"], true);
    denied(h, OWNER, "admin_delete_room", delete(&r, 0), "CONFLICT");
    denied(
        h,
        OWNER,
        "admin_archive_room",
        archive(&r, 0, true),
        "CONFLICT",
    );
    denied(h, guest, "chat_create_room", args.clone(), "CONFLICT");
    ok(h, OWNER, "admin_delete_room", delete(&r, 1));
    denied(h, guest, "chat_create_room", args, "NOT_FOUND");
    denied(
        h,
        OWNER,
        "admin_archive_room",
        archive(&r, 2, false),
        "NOT_FOUND",
    );
    denied(
        h,
        OWNER,
        "admin_rename_room",
        edit(&r, 2, "undo"),
        "NOT_FOUND",
    );
    assert_eq!(ok(h, OWNER, "admin_archived_rooms", json!({})), json!([]));
    assert_eq!(ok(h, OWNER, "chat_list_rooms", json!({})), json!([]));
}

#[test]
fn archive_hides_all_sidecars_and_fences_reads_without_expanding_live_scope() {
    let h = &mut hub(":memory:");
    owner(h);
    let (id, token) = member(h, "reader", "write");
    let (_, other) = member(h, "peer", "write");
    let existing = h.observer(NOW).subscribe(&token, false).unwrap();
    let stranger = h.observer(NOW).subscribe(&other, false).unwrap();
    let guest = Auth::Session(&token);
    let r = room(h, "秘密", false);
    grant(h, &r, &id, "write");
    let orig = ok(h, guest, "chat_send", file_post(&r, "Image"));
    let seq = &orig["seq"];
    let file = &orig["attachments"][0]["id"];
    for key in ["quote_of", "reply_to"] {
        let mut args = post(&r, key);
        args[key] = seq.clone();
        ok(h, OWNER, "chat_send", args);
    }
    let action = json!({"seq":seq,"emoji":"👍","active":true});
    ok(h, OWNER, "chat_react", action.clone());
    ok(
        h,
        guest,
        "chat_pin_room",
        json!({"room_id":r,"pinned":true}),
    );
    ok(h, OWNER, "owner_mark", json!({"room_id":r,"up_to_seq":seq}));
    let response = call(h, OWNER, "admin_archive_room", archive(&r, 0, true), NOW);
    assert!(response.wake);
    let hint = response.change.as_ref().unwrap();
    assert_eq!(
        h.observer(NOW).signal(&existing, hint, false),
        Signal::Refresh
    );
    assert_eq!(h.observer(NOW).signal(&stranger, hint, false), Signal::Skip);
    assert_eq!(
        h.observer(NOW)
            .signal(&existing, &Change::Message(seq.as_i64().unwrap()), false),
        Signal::Skip
    );
    let metadata = ok(h, OWNER, "admin_archived_rooms", json!({}));
    assert_eq!(metadata[0]["id"], r);
    assert_eq!(metadata[0]["archived"], true);
    assert_eq!(metadata[0]["room_version"], 1);
    assert_eq!(metadata[0]["can_write"], false);
    for actor in [guest, OWNER] {
        for (op, args) in [
            ("chat_read", json!({"room_id":r})),
            ("chat_wait", json!({"room_id":r,"after_seq":0})),
            ("chat_participants", json!({"room_id":r})),
            ("chat_attachment", json!({"id":file})),
            ("chat_attachment", json!({"id":file,"variant":"thumbnail"})),
            ("chat_react", action.clone()),
            ("chat_reactions", json!({"seqs":[seq]})),
            ("chat_delete", json!({"seq":seq})),
            ("chat_pin_room", json!({"room_id":r,"pinned":false})),
            ("owner_mark", json!({"room_id":r,"up_to_seq":seq})),
            ("chat_send", file_post(&r, "Image")),
            ("chat_send", post(&r, "new")),
        ] {
            denied(h, actor, op, args, "NOT_FOUND");
        }
        assert_eq!(find(h, actor, "Image"), json!([]));
        assert_eq!(ok(h, actor, "chat_list_rooms", json!({})), json!([]));
        for (op, args) in [
            ("chat_read_updates", json!({})),
            ("chat_search", json!({"query":"Image"})),
            ("chat_wait", json!({"after_seq":0,"timeout_s":0})),
        ] {
            assert_eq!(ok(h, actor, op, args)["messages"], json!([]));
        }
    }
    denied(
        h,
        OWNER,
        "admin_grant",
        json!({"room_id":r,"id":id,"permission":"read"}),
        "NOT_FOUND",
    );
    assert_eq!(ok(h, OWNER, "admin_access", json!({}))["grants"], json!([]));
    denied(h, OWNER, "admin_delete_room", delete(&r, 0), "CONFLICT");
    ok(h, OWNER, "admin_archive_room", archive(&r, 1, false));
    assert_eq!(find(h, guest, "Image")[0]["pinned"], true);
    assert!(ok(h, guest, "chat_attachment", json!({"id":file}))["data_base64"].is_string());
    ok(h, OWNER, "admin_archive_room", archive(&r, 2, true));
    let removal = call(h, OWNER, "admin_delete_room", delete(&r, 3), NOW);
    assert_eq!(
        h.observer(NOW)
            .signal(&existing, removal.change.as_ref().unwrap(), false),
        Signal::Skip
    );
    assert_eq!(ok(h, OWNER, "admin_archived_rooms", json!({})), json!([]));
    let export = ok(h, OWNER, "admin_export", json!({})).to_string();
    for key in ["Image", "秘密", r.as_str().unwrap()] {
        assert!(!export.contains(key));
    }
    for table in [
        "message_features",
        "message_reactions",
        "room_policy",
        "room_pins",
        "room_grants",
        "owner_read",
        "attachment_data",
        "attachment_thumbnails",
        "room_purge",
    ] {
        assert_eq!(
            h.conn
                .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r
                    .get::<_, i64>(0))
                .unwrap(),
            0,
            "{table}"
        );
    }
    assert_eq!(h.conn.query_row("SELECT COUNT(*) FROM messages WHERE kind='deleted' AND body='' AND reply_to IS NULL",[],|r|r.get::<_,i64>(0)).unwrap(),3);
    assert_eq!(
        h.conn
            .query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |r| r
                .get::<_, i64>(
                0
            ))
            .unwrap(),
        0
    );
}

#[test]
fn rollback_and_native_multiple_pages_do_not_touch_interleaved_rooms() {
    let h = &mut hub(":memory:");
    let r = room(h, "discard", false);
    let other = room(h, "keep", false);
    for i in 0..35 {
        ok(h, OWNER, "chat_send", post(&r, &format!("old-{i}")));
        ok(h, OWNER, "chat_send", post(&other, &format!("safe-{i}")));
    }
    h.conn.execute_batch("CREATE TRIGGER fail_late BEFORE UPDATE ON messages WHEN OLD.seq=65 BEGIN SELECT RAISE(ABORT,'fixture'); END;").unwrap();
    denied(h, OWNER, "admin_delete_room", delete(&r, 0), "INTERNAL");
    assert_eq!(find(h, OWNER, "old-")[0]["room_version"], 0);
    assert_eq!(
        ok(h, OWNER, "admin_export", json!({}))["messages"]
            .as_array()
            .unwrap()
            .len(),
        70
    );
    h.conn.execute_batch("DROP TRIGGER fail_late").unwrap();
    ok(h, OWNER, "admin_delete_room", delete(&r, 0));
    let kept = ok(h, OWNER, "admin_export", json!({}));
    assert_eq!(kept["messages"].as_array().unwrap().len(), 35);
    assert_eq!(kept["messages"][34]["body"], "safe-34");
    assert_eq!(ok(h, OWNER, "chat_send", post(&other, "next"))["seq"], 71);
}

#[test]
fn earlier_permissions_view_upgrades_once_and_stays_closed_after_restart() {
    let path = std::env::temp_dir().join(format!("rooms-{}.sqlite", native::random().unwrap()));
    let file = path.to_str().unwrap();
    {
        let conn = rusqlite::Connection::open(&path).unwrap();
        let legacy = SCHEMA
            .split_once("CREATE TABLE IF NOT EXISTS room_lifecycle")
            .unwrap()
            .0;
        conn.execute_batch(legacy).unwrap();
        conn.execute_batch("INSERT INTO rooms VALUES('r','Before','','boss',1,'key',1);
            INSERT INTO messages(room_id,author_id,body,client_msg_id,created_at) VALUES ('r','boss','private','one',1);
            CREATE VIEW room_access AS SELECT id AS room_id,'boss' AS viewer,'owner' AS role,'private' AS visibility,'write' AS permission,0 AS since_seq FROM rooms;").unwrap();
    }
    for _ in 0..2 {
        let h = &mut hub(file);
        assert_eq!(ok(h, OWNER, "chat_list_rooms", json!({})), json!([]));
        assert_eq!(
            ok(h, OWNER, "admin_archived_rooms", json!({}))[0]["id"],
            "r"
        );
        denied(h, OWNER, "chat_read", json!({"room_id":"r"}), "NOT_FOUND");
    }
    std::fs::remove_file(path).unwrap();
}

#[test]
fn one_of_two_simultaneous_owner_actions_commits_for_the_same_version() {
    let path = std::env::temp_dir().join(format!("rooms-{}.sqlite", native::random().unwrap()));
    let file = path.to_str().unwrap();
    let r = room(&mut hub(file), "room", true);
    let barrier = Arc::new(Barrier::new(2));
    let jobs = [
        ("admin_delete_room", delete(&r, 0)),
        ("admin_rename_room", edit(&r, 0, "after")),
    ]
    .into_iter()
    .map(|(op, payload)| {
        let barrier = barrier.clone();
        let path = path.clone();
        thread::spawn(move || {
            let h = &mut hub(path.to_str().unwrap());
            barrier.wait();
            call(h, OWNER, op, payload, NOW).status
        })
    })
    .collect::<Vec<_>>();
    let results = jobs
        .into_iter()
        .map(|job| job.join().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(results.iter().filter(|&&code| code == 200).count(), 1);
    assert!(results.iter().all(|c| matches!(c, 200 | 404 | 409)));
    std::fs::remove_file(path).unwrap();
}

#[test]
fn archived_history_is_read_only_owner_scoped_and_bound_to_one_archive_version() {
    let h = &mut hub(":memory:");
    let session = owner(h);
    let admin = Auth::Session(session["session"].as_str().unwrap());
    let (_, member_token) = member(h, "writer", "write");
    let guest = Auth::Session(&member_token);
    let bot = agent(h, "bot");
    let r = room(h, "archive", true);
    let other = room(h, "private", false);
    let foreign = ok(h, OWNER, "chat_send", post(&other, "unrelated"));
    let a = ok(h, guest, "chat_send", file_post(&r, "image"));
    let b = ok(h, guest, "chat_send", file_post(&r, "removed"));
    let mut reply = post(&r, "reply");
    reply["reply_to"] = a["seq"].clone();
    ok(h, OWNER, "chat_send", reply);
    let mut quote = post(&r, "quote");
    quote["quote_of"] = b["seq"].clone();
    ok(h, OWNER, "chat_send", quote);
    ok(h, guest, "chat_delete", json!({"seq":b["seq"]}));
    // Even a legacy reference to a different room must never resolve.
    let crossed = ok(h, OWNER, "chat_send", post(&r, "crossed"));
    h.conn
        .execute(
            "UPDATE messages SET reply_to=? WHERE seq=?",
            [
                foreign["seq"].as_i64().unwrap(),
                crossed["seq"].as_i64().unwrap(),
            ],
        )
        .unwrap();
    let op = "admin_read_archived_room";
    let mut args = json!({"room_id":r, "expected_version":1, "limit":3});
    denied(h, admin, op, args.clone(), "NOT_FOUND");
    ok(h, admin, "admin_archive_room", archive(&r, 0, true));
    for actor in [guest, Auth::Agent(&bot)] {
        denied(h, actor, op, args.clone(), "FORBIDDEN");
    }
    for bad in [
        json!({"room_id":r}),
        json!({"room_id":r,"expected_version":1,"limit":101}),
        json!({"room_id":r,"expected_version":1,"before_seq":-1}),
        json!({"room_id":r,"expected_version":1,"after_seq":-1}),
        json!({"room_id":r,"expected_version":1,"after_seq":1,"before_seq":4}),
        json!({"room_id":r,"expected_version":1,"viewer":"boss"}),
    ] {
        denied(h, admin, op, bad, "INVALID_INPUT");
    }
    let page = call(h, admin, op, args.clone(), NOW);
    assert_eq!(page.status, 200);
    assert!(!page.wake && page.change.is_none());
    let latest = page.data;
    assert_eq!(latest["has_more"], true);
    assert_eq!(latest["last_seq"], latest["next_after_seq"]);
    let oldest = ok(h, admin, op, json!({
        "room_id":r,"expected_version":1,"limit":2,"after_seq":0
    }));
    assert_eq!(oldest["has_more"], true);
    let after = ok(h, admin, op, json!({
        "room_id":r,"expected_version":1,"after_seq":oldest["next_after_seq"]
    }));
    assert_eq!(after["messages"], latest["messages"]);
    assert_eq!(after["last_seq"], latest["last_seq"]);
    let rows = &latest["messages"];
    assert_eq!(rows[0]["reference"]["body"], "image");
    assert_eq!(rows[0]["author"]["role"], "owner");
    assert_eq!(rows[0]["reference"]["author"]["role"], "member");
    assert_eq!(rows[1]["reference"]["deleted"], true);
    assert_eq!(rows[1]["reference"]["body"], "");
    assert!(rows[2]["reference"].is_null() && rows[2]["reply_to"].is_null());
    args["before_seq"] = latest["next_before_seq"].clone();
    let earlier = ok(h, admin, op, args.clone());
    assert_eq!(earlier["has_more"], false);
    assert_eq!(earlier["messages"].as_array().unwrap().len(), 2);
    let file = &earlier["messages"][0]["attachments"][0];
    assert_eq!(file["name"], "image.png");
    assert_eq!(file.as_object().unwrap().len(), 3);
    assert!(file.get("id").is_none() && file.get("thumbnail").is_none());
    assert_eq!(earlier["messages"][1]["body"], "");
    assert_eq!(earlier["messages"][1]["attachments"], json!([]));
    assert!(!earlier.to_string().contains("removed"));
    assert_eq!(
        h.conn
            .query_row("SELECT COUNT(*) FROM owner_read", [], |r| r
                .get::<_, i64>(0))
            .unwrap(),
        0
    );
    denied(
        h,
        admin,
        "chat_attachment",
        json!({"id":a["attachments"][0]["id"]}),
        "NOT_FOUND",
    );
    denied(h, admin, "chat_read", json!({"room_id":r}), "NOT_FOUND");
    ok(h, admin, "admin_archive_room", archive(&r, 1, false));
    denied(h, admin, op, args.clone(), "NOT_FOUND");
    ok(h, admin, "admin_archive_room", archive(&r, 2, true));
    denied(h, admin, op, args.clone(), "CONFLICT");
    ok(h, admin, "admin_delete_room", delete(&r, 3));
    args["expected_version"] = json!(4);
    denied(h, admin, op, args, "NOT_FOUND");
}

#[test]
fn archived_history_byte_bound_and_exclusive_cursor_preserve_every_message_once() {
    let h = &mut hub(":memory:");
    let r = room(h, "pages", true);
    let op = "admin_read_archived_room";
    for i in 0..9 {
        let mut item = post(&r, &"本".repeat(8000));
        item["client_msg_id"] = json!(format!("k{i}"));
        ok(h, OWNER, "chat_send", item);
    }
    ok(h, OWNER, "admin_archive_room", archive(&r, 0, true));
    let mut args = json!({"room_id":r,"expected_version":1});
    let mut seqs = vec![];
    for _ in 0..3 {
        let data = ok(h, OWNER, op, args.clone());
        assert!(data["messages"].to_string().len() <= 120 * 1024);
        let list = data["messages"].as_array().unwrap();
        seqs.extend(list.iter().rev().map(|m| m["seq"].as_i64().unwrap()));
        args["before_seq"] = data["next_before_seq"].clone();
        if data["has_more"] == false {
            break;
        }
    }
    assert_eq!(seqs, (1..=9).rev().collect::<Vec<_>>());
    let end = ok(h, OWNER, op, args);
    assert_eq!(end["messages"], json!([]));
    assert!(end["next_before_seq"].is_null() && end["next_after_seq"].is_null());
}
