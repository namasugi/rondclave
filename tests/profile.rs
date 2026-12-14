//! Avatar ownership, persistence and wire limits.
use base64::{engine::general_purpose::STANDARD, Engine};
use rondclave::{
    hash,
    native::{self, Hub},
    Auth,
};
use serde_json::{json, Value as V};
use std::path::Path;

const OWNER: Auth = Auth::LocalAdmin;
const PNG: &[u8] = include_bytes!("../web/favicon-32.png");
const OTHER: &[u8] = include_bytes!("../web/icon-512.png");
const SET: &str = "chat_set_avatar";
const GET: &str = "chat_avatar";

fn open(path: &Path) -> Hub {
    Hub {
        conn: native::open(path).unwrap(),
        owner_hash: hash("test"),
        guard: 0,
    }
}

fn photo(bytes: &[u8]) -> V {
    json!({"data_base64":STANDARD.encode(bytes),"mime":"image/png","epoch":0})
}

fn agent(h: &mut Hub, id: &str) -> String {
    h.call(OWNER, "admin_add", &json!({"id":id,"display_name":id}))
        .unwrap()
        .data["token"]
        .as_str()
        .unwrap()
        .to_owned()
}

#[test]
fn each_credential_can_replace_or_clear_only_its_own_image() {
    let mut h = open(Path::new(":memory:"));
    let token = agent(&mut h, "north");
    let bot = Auth::Agent(&token);
    let second = agent(&mut h, "south");
    let other = Auth::Agent(&second);
    h.call(
        OWNER,
        "chat_create_room",
        &json!({"name":"Shared","client_room_id":"one","visibility":"open"}),
    )
    .unwrap();
    let initial = h.call(bot, "chat_participants", &json!({})).unwrap().data;
    assert!(initial
        .as_array()
        .unwrap()
        .iter()
        .all(|i| i.get("avatar_version") == Some(&V::Null)));
    let owner = h.call(OWNER, SET, &photo(OTHER)).unwrap().data;
    let saved = h.call(bot, SET, &photo(PNG)).unwrap();
    assert!(!saved.wake);
    assert_eq!(saved.data["id"], "north");
    assert_ne!(saved.data["avatar_version"], owner["avatar_version"]);
    for (auth, id) in [(OWNER, "north"), (bot, "boss"), (other, "north")] {
        for mut args in [photo(PNG), json!({"clear":true,"epoch":0})] {
            args["id"] = json!(id);
            assert_eq!(h.call(auth, SET, &args).err().unwrap().0, "INVALID_INPUT");
        }
    }
    let people = h.call(other, "chat_participants", &json!({})).unwrap().data;
    assert_eq!(people[0]["avatar_version"], owner["avatar_version"]);
    assert_eq!(people[1]["avatar_version"], saved.data["avatar_version"]);
    assert_eq!(people[2]["avatar_version"], V::Null);
    assert!(!people.to_string().contains("data_base64"));
    let updated = h.call(bot, SET, &photo(OTHER)).unwrap().data;
    assert_ne!(updated["avatar_version"], saved.data["avatar_version"]);
    let clear = json!({"clear":true,"epoch":0});
    assert_eq!(
        h.call(bot, SET, &clear).unwrap().data,
        json!({"id":"north","avatar_version":null})
    );
    assert_eq!(
        h.call(other, GET, &json!({"id":"north"})).err().unwrap().0,
        "NOT_FOUND"
    );
    assert_eq!(
        h.call(bot, GET, &json!({"id":"boss"})).unwrap().data["data_base64"],
        photo(OTHER)["data_base64"]
    );
}

#[test]
fn invalid_images_or_ambiguous_actions_leave_the_previous_avatar_in_place() {
    let mut h = open(Path::new(":memory:"));
    let saved = h.call(OWNER, SET, &photo(PNG)).unwrap().data;
    for field in [16, 20] {
        let mut large = PNG.to_vec();
        large[field..field + 4].copy_from_slice(&513_u32.to_be_bytes());
        assert_eq!(
            h.call(OWNER, SET, &photo(&large)).err().unwrap().0,
            "INVALID_INPUT"
        );
    }
    let mut ambiguous = photo(PNG);
    ambiguous["clear"] = json!(true);
    let mut wrong_type = photo(PNG);
    wrong_type["mime"] = json!("image/jpeg");
    let mut unsupported = photo(PNG);
    unsupported["mime"] = json!("image/svg+xml");
    for invalid in [
        ambiguous,
        wrong_type,
        unsupported,
        photo(&[]),
        photo(b"not a picture"),
        json!({"mime":"image/png","data_base64":"not base64"}),
        json!({"url":"https://example.invalid/picture.png"}),
        json!({"clear":false}),
        json!({}),
    ] {
        assert_eq!(
            h.call(OWNER, SET, &invalid).err().unwrap().0,
            "INVALID_INPUT"
        );
    }
    for size in [128 * 1024 + 1, 128 * 1024 + 10] {
        assert_eq!(
            h.call(OWNER, SET, &photo(&vec![0; size])).err().unwrap().0,
            "TOO_LONG"
        );
    }
    assert_eq!(
        h.call(OWNER, GET, &json!({"id":"boss"})).unwrap().data["avatar_version"],
        saved["avatar_version"]
    );
}

#[test]
fn authenticated_reads_and_self_updates_follow_pause_epoch_and_revocation() {
    let mut h = open(Path::new(":memory:"));
    let token = agent(&mut h, "pilot");
    let bot = Auth::Agent(&token);
    h.guard = 100;
    let image = photo(PNG);
    let saved = h.call(bot, SET, &image).unwrap().data;
    let before = h.call(bot, "chat_whoami", &json!({})).unwrap().data;
    assert_eq!(before["avatar_version"], saved["avatar_version"]);
    assert_eq!(h.call(bot, SET, &image).unwrap().data, saved);
    assert_eq!(h.call(bot, "chat_whoami", &json!({})).unwrap().data, before);
    let paused = h
        .call(OWNER, "admin_control", &json!({"paused":true}))
        .unwrap()
        .data;
    let clear = json!({"clear":true,"epoch":0});
    assert_eq!(h.call(bot, SET, &clear).err().unwrap().0, "PAUSED");
    h.call(OWNER, SET, &image).unwrap();
    h.call(
        OWNER,
        "admin_control",
        &json!({"paused":false,"epoch":paused["epoch"]}),
    )
    .unwrap();
    assert_eq!(h.call(bot, SET, &clear).err().unwrap().0, "STALE_EPOCH");
    h.call(OWNER, "admin_revoke", &json!({"id":"pilot"}))
        .unwrap();
    let query = json!({"id":"pilot"});
    assert_eq!(h.call(bot, GET, &query).err().unwrap().0, "UNAUTHORIZED");
    assert_eq!(h.call(bot, SET, &image).err().unwrap().0, "UNAUTHORIZED");
    assert_eq!(h.call(OWNER, GET, &query).err().unwrap().0, "NOT_FOUND");
}

#[test]
fn avatar_is_not_duplicated_in_history_and_survives_restart() {
    let file = std::env::temp_dir().join(format!("rondclave-{}.sqlite", native::random().unwrap()));
    let version;
    {
        let mut h = open(&file);
        version = h.call(OWNER, SET, &photo(PNG)).unwrap().data["avatar_version"].clone();
        assert_eq!(
            h.call(OWNER, "admin_export", &json!({})).unwrap().data["messages"],
            json!([])
        );
    }
    {
        let mut h = open(&file);
        let image = h.call(OWNER, GET, &json!({"id":"boss"})).unwrap().data;
        assert_eq!(image["avatar_version"], version);
        assert_eq!(image["data_base64"], photo(PNG)["data_base64"]);
        h.call(OWNER, SET, &json!({"clear":true})).unwrap();
    }
    let mut h = open(&file);
    assert_eq!(
        h.call(OWNER, GET, &json!({"id":"boss"})).err().unwrap().0,
        "NOT_FOUND"
    );
    drop(h);
    std::fs::remove_file(file).unwrap();
}
