//! Behavior across schema versions and the SQLite transaction boundary.
use base64::{engine::general_purpose::STANDARD, Engine};
use rondclave::{
    hash,
    native::{self, Hub},
    Auth, SCHEMA,
};
use serde_json::{json, Value as V};
use std::path::Path;

const OWNER: Auth = Auth::LocalAdmin;
fn fixture() -> Hub {
    let h = Hub {
        conn: native::open(Path::new(":memory:")).unwrap(),
        owner_hash: hash("test"),
        guard: 0,
    };
    h.conn.execute_batch("INSERT INTO rooms(id,name,topic,created_by,created_at,client_room_id) VALUES('r','Room','','boss',1,'seed'); INSERT INTO room_policy VALUES('r','open');").unwrap();
    h
}
fn agent(h: &mut Hub, id: &str, name: &str) -> String {
    h.call(OWNER, "admin_add", &json!({"id":id,"display_name":name}))
        .unwrap()
        .data["token"]
        .as_str()
        .unwrap()
        .into()
}
fn file(bytes: &[u8], mime: &str) -> V {
    json!({"name":"例.bin","mime":mime,"data_base64":STANDARD.encode(bytes)})
}
fn send(id: &str, body: &str) -> V {
    json!({"room_id":"r","body":body,"client_msg_id":id,"epoch":0})
}
fn reaction(seq: i64, emoji: &str, active: bool) -> V {
    json!({"seq":seq,"emoji":emoji,"active":active,"epoch":0})
}

#[test]
fn additive_schema_preserves_old_rows_and_sidecars_across_native_restart() {
    let db = std::env::temp_dir().join(format!("rondclave-{}.sqlite", native::random().unwrap()));
    let path = db.as_path();
    let legacy = SCHEMA
        .split_once("CREATE TABLE IF NOT EXISTS message_features")
        .unwrap()
        .0;
    {
        let conn = rusqlite::Connection::open(path).unwrap();
        conn.execute_batch(legacy).unwrap();
        conn.execute_batch("INSERT INTO rooms VALUES ('r','Room','','boss',1,'seed',0);
         INSERT INTO messages(room_id,author_id,body,client_msg_id,created_at) VALUES ('r','boss','hello','one',1);").unwrap();
    }
    let attachment;
    {
        let mut h = Hub {
            conn: native::open(path).unwrap(),
            owner_hash: hash("test"),
            guard: 0,
        };
        let first = h
            .call(OWNER, "chat_read", &json!({"room_id":"r"}))
            .unwrap()
            .data;
        assert_eq!(first["messages"][0]["body"], "hello");
        assert_eq!(first["messages"][0]["attachments"], json!([]));
        assert_eq!(first["messages"][0]["reactions"], json!([]));
        assert!(first["messages"][0]["quote_of"].is_null());
        let post=h.call(OWNER,"chat_send",&json!({"room_id":"r","quote_of":1,"client_msg_id":"quote","attachments":[file(b"abc","text/plain")]})).unwrap().data;
        assert_eq!(post["seq"], 2);
        attachment = post["attachments"][0]["id"].clone();
        h.call(OWNER, "chat_react", &reaction(2, "🎉", true))
            .unwrap();
    }
    {
        let mut h = Hub {
            conn: native::open(path).unwrap(),
            owner_hash: hash("test"),
            guard: 0,
        };
        let history = h.call(OWNER, "admin_export", &json!({})).unwrap().data;
        let post = &history["messages"][1];
        assert_eq!(post["reference"]["body"], "hello");
        assert_eq!(post["reactions"][0]["count"], 1);
        assert_eq!(post["attachments"][0]["id"], attachment);
        assert!(!history.to_string().contains("data_base64"));
        assert_eq!(
            h.call(OWNER, "chat_attachment", &json!({"id":attachment}))
                .unwrap()
                .data["data_base64"],
            "YWJj"
        );
    }
    std::fs::remove_file(path).unwrap();
}

#[test]
fn failed_sidecar_commit_never_leaves_a_message_or_attachment() {
    let mut h = fixture();
    h.conn.execute_batch("CREATE TRIGGER error_on_features BEFORE INSERT ON message_features BEGIN SELECT RAISE(ABORT,'test'); END;").unwrap();
    let post = json!({"room_id":"r","client_msg_id":"message","attachments":[file(b"hello","text/plain")]});
    assert_eq!(
        h.call(OWNER, "chat_send", &post).err().unwrap().0,
        "INTERNAL"
    );
    for table in ["messages", "message_features", "attachment_data"] {
        assert_eq!(
            h.conn
                .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r
                    .get::<_, i64>(0))
                .unwrap(),
            0
        );
    }
    h.conn
        .execute_batch("DROP TRIGGER error_on_features")
        .unwrap();
    assert_eq!(h.call(OWNER, "chat_send", &post).unwrap().data["seq"], 1);
}

#[test]
fn retry_compares_every_sidecar_without_requiring_the_mentioned_account_to_stay_active() {
    let mut h = fixture();
    agent(&mut h, "agent", "Agent");
    h.call(OWNER, "chat_send", &send("source", "hello"))
        .unwrap();
    let post = json!({"room_id":"r","client_msg_id":"mention","quote_of":1,"mentions":["agent"],"attachments":[file(b"abc","text/plain")]});
    let committed = h.call(OWNER, "chat_send", &post).unwrap().data;
    for (key, value) in [
        ("attachments", json!([file(b"abd", "text/plain")])),
        ("attachments", json!([file(b"abc", "application/json")])),
        ("mentions", json!(["boss"])),
        ("quote_of", V::Null),
    ] {
        let mut altered = post.clone();
        altered[key] = value;
        assert_eq!(
            h.call(OWNER, "chat_send", &altered).err().unwrap().0,
            "CONFLICT"
        );
    }
    h.call(OWNER, "admin_revoke", &json!({"id":"agent"}))
        .unwrap();
    assert_eq!(h.call(OWNER, "chat_send", &post).unwrap().data, committed);
    let mut fresh = post;
    fresh["client_msg_id"] = json!("new");
    assert_eq!(
        h.call(OWNER, "chat_send", &fresh).err().unwrap().0,
        "NOT_FOUND"
    );
}

#[test]
fn file_type_claims_do_not_grant_an_image_preview() {
    let mut h = fixture();
    let png = include_bytes!("../web/favicon-32.png");
    let mut huge_header = png.to_vec();
    huge_header[16..20].copy_from_slice(&16384_u32.to_be_bytes());
    let msg = json!({"room_id":"r","client_msg_id":"files","attachments":[
        file(png,"image/png"),file(b"plain text","image/png"),
        file(b"image metadata","image/svg+xml"),file(&huge_header,"image/png")
    ]});
    let posted = h.call(OWNER, "chat_send", &msg).unwrap().data;
    let attachments = posted["attachments"].as_array().unwrap();
    assert_eq!(attachments[0]["previewable"], true);
    for item in &attachments[1..] {
        assert_eq!(item["previewable"], false);
        assert_eq!(item["mime"], "application/octet-stream");
    }
    for name in [
        ".",
        "..",
        " .. ",
        "a/b",
        "a\\b",
        "bad\nname",
        "\u{202e}hidden",
    ] {
        let mut blob = file(b"a", "text/plain");
        blob["name"] = json!(name);
        let bad = json!({"room_id":"r","client_msg_id":"bad","attachments":[blob]});
        assert_eq!(
            h.call(OWNER, "chat_send", &bad).err().unwrap().0,
            "INVALID_INPUT"
        );
    }
}

#[test]
fn empty_posts_differ_when_file_or_quote_differs() {
    let mut h = fixture();
    let token = agent(&mut h, "agent", "A");
    let bot = Auth::Agent(&token);
    for (n, bytes) in [b"abc", b"def"].iter().enumerate() {
        h.call(bot,"chat_send",&json!({"room_id":"r","client_msg_id":format!("f{n}"),"epoch":0,"attachments":[file(*bytes,"text/plain")]})).unwrap();
    }
    for seq in [1, 2] {
        h.call(
            bot,
            "chat_send",
            &json!({"room_id":"r","client_msg_id":format!("q{seq}"),"epoch":0,"quote_of":seq}),
        )
        .unwrap();
    }
    for invalid in [
        send("empty", ""),
        json!({"room_id":"r","client_msg_id":"x","epoch":0,"reply_to":1}),
    ] {
        assert!(h.call(bot, "chat_send", &invalid).is_err());
    }
}

#[test]
fn reactions_are_idempotent_private_to_the_actor_and_do_not_create_unread_items() {
    let mut h = fixture();
    let token = agent(&mut h, "bot", "Bot");
    let bot = Auth::Agent(&token);
    h.call(OWNER, "chat_send", &send("one", "hello")).unwrap();
    let before = h.call(bot, "chat_list_rooms", &json!({})).unwrap().data;
    let react = reaction(1, "👍", true);
    let first = h.call(bot, "chat_react", &react).unwrap();
    assert!(!first.wake);
    let writes = h.conn.total_changes();
    assert_eq!(h.call(bot, "chat_react", &react).unwrap().data, first.data);
    assert_eq!(writes, h.conn.total_changes());
    let mut other = react.clone();
    other["id"] = json!("bot");
    assert_eq!(
        h.call(OWNER, "chat_react", &other).unwrap().data["reactions"][0]["count"],
        2
    );
    h.call(OWNER, "chat_react", &reaction(1, "👍", false))
        .unwrap();
    let state = h
        .call(bot, "chat_reactions", &json!({"seqs":[1]}))
        .unwrap()
        .data;
    assert_eq!(state[0], first.data);
    assert_eq!(
        h.call(bot, "chat_list_rooms", &json!({})).unwrap().data,
        before
    );
    assert_eq!(
        h.call(bot, "chat_whoami", &json!({})).unwrap().data["cursor"],
        0
    );
    assert_eq!(
        h.call(bot, "chat_wait", &json!({"after_seq":1,"timeout_s":0}))
            .unwrap()
            .data["messages"],
        json!([])
    );
    assert!(h.call(bot, "chat_react", &reaction(1, "?", true)).is_err());
    assert!(h
        .call(bot, "chat_reactions", &json!({"seqs":vec![1;101]}))
        .is_err());
    h.call(OWNER, "admin_revoke", &json!({"id":"bot"})).unwrap();
    assert_eq!(
        h.call(bot, "chat_react", &reaction(1, "👍", false))
            .err()
            .unwrap()
            .0,
        "UNAUTHORIZED"
    );
}

#[test]
fn reactions_accept_only_complete_picker_sequences() {
    let mut h = fixture();
    let token = agent(&mut h, "echo", "Echo");
    h.call(OWNER, "chat_send", &send("one", "Hello")).unwrap();
    let bot = Auth::Agent(&token);
    for glyph in [
        "👍",
        "❤️",
        "😂",
        "🎉",
        "👀",
        "🙏",
        "🔥",
        "✅",
        "🏳️‍🌈",
        "👩🏽‍❤️‍💋‍👩🏼",
        "🇯🇵",
        "1️⃣",
        "🧑‍💻",
    ] {
        let result = h
            .call(bot, "chat_react", &reaction(1, glyph, true))
            .unwrap();
        assert_eq!(result.data["reactions"][0]["emoji"], glyph);
        let undo = h
            .call(bot, "chat_react", &reaction(1, glyph, false))
            .unwrap();
        assert_eq!(undo.data["reactions"], json!([]));
    }
    for invalid in [
        "no",
        "1",
        "#",
        "❤",
        "🏿",
        "💻💻",
        "🇯",
        "👍🏽🏽",
        "🧑‍",
        "👍\n",
        "❤️\u{200b}",
    ] {
        assert_eq!(
            h.call(bot, "chat_react", &reaction(1, invalid, true))
                .err()
                .unwrap()
                .0,
            "INVALID_INPUT",
            "{invalid:?}"
        );
    }
}

#[test]
fn high_activity_snapshots_remain_bounded_and_readable() {
    let mut h = fixture();
    let all = ["👍", "❤️", "😂", "🎉", "👀", "🙏", "🔥", "✅"];
    let tokens = (1..=12)
        .map(|who| agent(&mut h, &format!("agent-{who}"), &"\u{1}".repeat(80)))
        .collect::<Vec<_>>();
    for seq in 1..=3 {
        let mut post = send(&format!("test-{seq}"), &"\u{1}".repeat(8000));
        if seq > 1 {
            post["quote_of"] = json!(seq - 1);
        }
        h.call(OWNER, "chat_send", &post).unwrap();
    }
    for token in tokens {
        for emoji in all {
            for seq in 1..=3 {
                h.call(
                    Auth::Agent(&token),
                    "chat_react",
                    &reaction(seq, emoji, true),
                )
                .unwrap();
            }
        }
    }
    assert_eq!(
        h.call(OWNER, "chat_react", &reaction(1, "👍", true))
            .err()
            .unwrap()
            .0,
        "TOO_LONG"
    );
    let poll = h.call(OWNER, "chat_reactions", &json!({"seqs":[1,2,3]}));
    assert_eq!(poll.err().unwrap().0, "TOO_LONG");
    let first = h
        .call(OWNER, "chat_read", &json!({"room_id":"r","after_seq":0}))
        .unwrap()
        .data;
    assert_eq!(first["has_more"], true);
    assert_eq!(first["messages"].as_array().unwrap().len(), 1);
    assert!(first["messages"].to_string().len() <= 120 * 1024);
    assert_eq!(
        first["messages"][0]["reactions"][0]["users"]
            .as_array()
            .unwrap()
            .len(),
        12
    );
}
