//! Thumbnail storage is additive, byte-bounded and distinct from the original.
use base64::{engine::general_purpose::STANDARD, Engine};
use rondclave::{
    hash,
    native::{self, Hub},
    Auth, SCHEMA,
};
use serde_json::{json, Value as V};
use std::path::Path;

const OWNER: Auth = Auth::LocalAdmin;
const BIG: &[u8] = include_bytes!("../web/icon-512.png");
const SMALL: &[u8] = include_bytes!("../web/favicon-32.png");
const OTHER: &[u8] = include_bytes!("../web/icon-192.png");

fn open(path: &Path) -> Hub {
    Hub {
        conn: native::open(path).unwrap(),
        owner_hash: hash("test"),
        guard: 0,
    }
}

fn room(h: &mut Hub) -> V {
    h.call(
        OWNER,
        "chat_create_room",
        &json!({"name":"Test","client_room_id":"room"}),
    )
    .unwrap()
    .data["id"]
        .clone()
}

fn picture(buf: &[u8]) -> V {
    json!({"mime":"image/png","data_base64":STANDARD.encode(buf)})
}

fn draft(room: &V, key: &str) -> V {
    let mut image = picture(BIG);
    image["name"] = json!("picture.png");
    image["thumbnail"] = picture(SMALL);
    json!({"room_id":room,"client_msg_id":key,"epoch":0,"attachments":[image]})
}

fn success(h: &mut Hub, op: &str, args: &V) -> V {
    h.call(OWNER, op, args).unwrap().data
}

#[test]
fn old_and_new_pictures_survive_restart_without_silent_original_fallback() {
    let db = std::env::temp_dir().join(format!("rondclave-{}.sqlite", native::random().unwrap()));
    let (id, old) = {
        let conn = rusqlite::Connection::open(&db).unwrap();
        conn.execute_batch(
            SCHEMA
                .split_once("CREATE TABLE IF NOT EXISTS attachment_thumbnails")
                .unwrap()
                .0,
        )
        .unwrap();
        conn.execute_batch("INSERT INTO rooms VALUES('r','Test','','boss',1,'room',0);
            INSERT INTO messages(room_id,author_id,body,client_msg_id,created_at) VALUES ('r','boss','','old',1);").unwrap();
        let files =
            json!([{"id":"legacy","name":"picture.png","previewable":true,"mime":"image/png"}]);
        conn.execute(
            "INSERT INTO message_features VALUES(1,NULL,'[]',?)",
            [files.to_string()],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO attachment_data VALUES('legacy',1,?)",
            [STANDARD.encode(BIG)],
        )
        .unwrap();
        (json!("r"), json!("legacy"))
    };
    let request = draft(&id, "new");
    let item = {
        let mut h = open(&db);
        assert_eq!(
            h.call(
                OWNER,
                "chat_attachment",
                &json!({"id":old,"variant":"thumbnail"})
            )
            .err()
            .unwrap()
            .0,
            "NOT_FOUND"
        );
        assert_eq!(
            success(&mut h, "chat_attachment", &json!({"id":old}))["data_base64"],
            STANDARD.encode(BIG)
        );
        let message = success(&mut h, "chat_send", &request);
        message["attachments"][0].clone()
    };
    {
        let mut h = open(&db);
        let thumb = success(
            &mut h,
            "chat_attachment",
            &json!({"id":item["id"],"variant":"thumbnail"}),
        );
        assert_eq!(thumb["data_base64"], STANDARD.encode(SMALL));
        assert_eq!(thumb["width"], 32);
        assert_eq!(thumb["height"], 32);
        assert_eq!(thumb["sha256"], item["thumbnail"]["sha256"]);
        assert_eq!(
            success(&mut h, "chat_send", &request)["attachments"][0],
            item
        );
        let list = success(&mut h, "chat_read", &json!({"room_id":id}));
        assert_eq!(list["messages"].as_array().unwrap().len(), 2);
        assert!(!list.to_string().contains("data_base64"));
    }
    std::fs::remove_file(db).unwrap();
}

#[test]
fn thumbnail_changes_conflict_on_retry_including_removal() {
    let mut h = open(Path::new(":memory:"));
    let id = room(&mut h);
    let request = draft(&id, "fixed");
    let original = success(&mut h, "chat_send", &request);
    let mut edit = request.clone();
    edit["attachments"][0]["thumbnail"] = picture(OTHER);
    assert_eq!(
        h.call(OWNER, "chat_send", &edit).err().unwrap().0,
        "CONFLICT"
    );
    edit["attachments"][0]
        .as_object_mut()
        .unwrap()
        .remove("thumbnail");
    assert_eq!(
        h.call(OWNER, "chat_send", &edit).err().unwrap().0,
        "CONFLICT"
    );
    assert_eq!(success(&mut h, "chat_send", &request), original);
    let n: i64 = h
        .conn
        .query_row("SELECT count(*) FROM attachment_thumbnails", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(n, 1);
}

#[test]
fn invalid_thumbnail_or_nonimage_original_fails_before_posting() {
    let mut h = open(Path::new(":memory:"));
    let id = room(&mut h);
    let mut mismatch = picture(SMALL);
    mismatch["mime"] = json!("image/jpeg");
    let mut extra = picture(SMALL);
    extra["url"] = json!("https://example.invalid/not-used");
    for bad in [
        V::Null,
        json!({}),
        picture(BIG),
        picture(&[]),
        picture(b"ordinary text"),
        mismatch,
        extra,
        json!({"mime":"image/svg+xml","data_base64":STANDARD.encode(SMALL)}),
        json!({"mime":"image/png","data_base64":"not base64"}),
    ] {
        let mut req = draft(&id, "candidate");
        req["attachments"][0]["thumbnail"] = bad;
        assert_eq!(
            h.call(OWNER, "chat_send", &req).err().unwrap().0,
            "INVALID_INPUT"
        );
    }
    let mut req = draft(&id, "candidate");
    req["attachments"][0]["thumbnail"] = picture(&vec![0; 32769]);
    assert_eq!(
        h.call(OWNER, "chat_send", &req).err().unwrap().0,
        "TOO_LONG"
    );
    let mut req = draft(&id, "candidate");
    req["attachments"][0]["mime"] = json!("application/octet-stream");
    assert_eq!(
        h.call(OWNER, "chat_send", &req).err().unwrap().0,
        "INVALID_INPUT"
    );
    assert_eq!(
        success(&mut h, "chat_read", &json!({"room_id":id}))["messages"],
        json!([])
    );
}

#[test]
fn failed_thumbnail_insert_rolls_back_the_message_and_originals() {
    let mut h = open(Path::new(":memory:"));
    let id = room(&mut h);
    h.conn.execute_batch("CREATE TEMP TRIGGER stop_fixture BEFORE INSERT ON attachment_thumbnails BEGIN SELECT RAISE(ABORT,'fixture'); END;").unwrap();
    let mut req = draft(&id, "order");
    req["attachments"]
        .as_array_mut()
        .unwrap()
        .insert(0, json!({"name":"first.txt","data_base64":"YWJj"}));
    assert_eq!(
        h.call(OWNER, "chat_send", &req).err().unwrap().0,
        "INTERNAL"
    );
    let total:i64=h.conn.query_row("SELECT (SELECT count(*) FROM messages) + (SELECT count(*) FROM message_features) + (SELECT count(*) FROM attachment_data) + (SELECT count(*) FROM attachment_thumbnails)",[],|r|r.get(0)).unwrap();
    assert_eq!(total, 0);
}
