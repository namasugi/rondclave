use super::*;
use rondclave::live::{BrowserDelta, Change};

fn value(delta: BrowserDelta) -> V {
    if let BrowserDelta::Delta(value) = delta {
        value
    } else {
        panic!("expected authorized delta")
    }
}

#[test]
fn browser_delta_has_exact_active_scope_and_authenticates_separate_admission() {
    let h = &mut hub(":memory:");
    let root = owner(h);
    let owner = root["session"].as_str().unwrap();
    let (guest, guest_cookie) = member(h, "stream-guest", "read");
    let (_, other_cookie) = member(h, "stream-other", "read");
    let active = room(h, "stream-active", false);
    let inactive = room(h, "stream-inactive", false);
    let unknown = room(h, "stream-unknown", false);
    let old = ok(h, OWNER, "chat_send", post(&active, "private before grant"));
    grant(h, &active, &guest, "read");
    grant(h, &inactive, &guest, "read");
    let init = ok(h, Auth::Session(&guest_cookie), "browser_sync", json!({}));
    let ticket = init["live_admission"].as_str().unwrap();
    assert!(h
        .observer(NOW)
        .subscribe_browser(&guest_cookie, "", None, false)
        .is_err());
    assert!(h
        .observer(NOW)
        .subscribe_browser(&other_cookie, ticket, None, false)
        .is_err());
    assert!(h
        .observer(NOW + 31)
        .subscribe_browser(&guest_cookie, ticket, None, false)
        .is_err());
    let selected = active.as_str().unwrap();
    let sub = h
        .observer(NOW)
        .subscribe_browser(&guest_cookie, ticket, Some(selected), false)
        .unwrap();
    let before = h
        .observer(NOW)
        .browser_stream_snapshot(&sub, None, false)
        .unwrap();
    assert_eq!(before["page"]["messages"], json!([]));
    assert!(matches!(
        h.observer(NOW).publish_browser(
            &sub,
            &Change::Message(old["seq"].as_i64().unwrap()),
            false
        ),
        BrowserDelta::Skip
    ));
    let live = call(
        h,
        Auth::Session(owner),
        "chat_send",
        post(&active, "actual scoped message"),
        NOW,
    );
    assert_eq!(
        value(
            h.observer(NOW)
                .publish_browser(&sub, live.change.as_ref().unwrap(), false)
        )["message"]["body"],
        "actual scoped message"
    );
    assert!(matches!(h.observer(NOW).publish_browser(
        &sub,live.change.as_ref().unwrap(),true),BrowserDelta::Skip));
    assert!(matches!(h.observer(NOW).publish_browser(
        &sub,&Change::Sessions,true),BrowserDelta::Close));
    let inactive_post = call(
        h,
        Auth::Session(owner),
        "chat_send",
        post(&inactive, "must not appear in another scope"),
        NOW,
    );
    let meta = value(h.observer(NOW).publish_browser(
        &sub,
        inactive_post.change.as_ref().unwrap(),
        false,
    ));
    assert!(meta.get("message").is_none());
    assert_eq!(meta["room_updates"][0]["id"], inactive);
    assert!(!meta.to_string().contains("must not appear"));
    let hidden_post = call(
        h,
        Auth::Session(owner),
        "chat_send",
        post(&unknown, "private and invisible"),
        NOW,
    );
    assert!(matches!(
        h.observer(NOW)
            .publish_browser(&sub, hidden_post.change.as_ref().unwrap(), false),
        BrowserDelta::Skip
    ));
    assert!(h
        .observer(NOW)
        .switch_browser(&sub, unknown.as_str(), false)
        .is_err());
    let moved = h
        .observer(NOW)
        .switch_browser(&sub, inactive.as_str(), false)
        .unwrap();
    assert_eq!(
        h.observer(NOW)
            .browser_stream_snapshot(&moved, None, false)
            .unwrap()["page"]["messages"][0]["body"],
        "must not appear in another scope"
    );
    grant(h, &active, &guest, "none");
    assert!(matches!(
        h.observer(NOW)
            .publish_browser(&sub, &Change::Access(guest.clone()), false),
        BrowserDelta::Reset
    ));
    assert!(h
        .observer(NOW)
        .browser_stream_snapshot(&sub, None, false)
        .is_err());
    assert_eq!(
        h.observer(NOW)
            .switch_browser(&sub, None, false)
            .err()
            .unwrap()
            .status(),
        409
    );
}

#[test]
fn cookie_only_hint_auth_never_admits_payload_after_screen_rekey() {
    let h = &mut hub(":memory:");
    let root = owner(h);
    let cookie = root["session"].as_str().unwrap();
    let first = ok(h, Auth::Session(cookie), "browser_sync", json!({}));
    let old = first["live_admission"].as_str().unwrap();
    let who = first["person"].clone();
    let account = json!({"id":who["id"],"role":who["role"],"generation":who["generation"]});
    let result = ok(
        h,
        Auth::Session(cookie),
        "session_lock",
        json!({"enabled":true,"viewer":account}),
    );
    let screen = result["screen_key"].as_str().unwrap();
    let fresh_token = format!("{cookie}{screen}");
    assert!(h.observer(NOW).subscribe(cookie, false).is_ok()); // legacy non-payload hints
    assert!(h
        .observer(NOW)
        .subscribe_browser(cookie, old, None, false)
        .is_err());
    assert!(h
        .observer(NOW)
        .subscribe_browser_fetch(cookie, None)
        .is_err());
    let fresh = ok(h, Auth::Session(&fresh_token), "browser_sync", json!({}));
    assert!(h
        .observer(NOW)
        .subscribe_browser(
            cookie,
            fresh["live_admission"].as_str().unwrap(),
            None,
            false
        )
        .is_ok());
    assert!(h
        .observer(NOW)
        .subscribe_browser_fetch(&fresh_token, None)
        .is_ok());
}

#[test]
fn archived_content_has_only_an_owner_lifecycle_witness_on_live_stream() {
    let h = &mut hub(":memory:");
    let root = owner(h);
    let key = root["session"].as_str().unwrap();
    let (member, guest) = member(h, "archive-reader", "read");
    let room = room(h, "archive-synthetic", false);
    grant(h, &room, &member, "read");
    ok(
        h,
        OWNER,
        "chat_send",
        post(&room, "archived text not streamable"),
    );
    let owner_stream = h.observer(NOW).subscribe_browser_fetch(key, None).unwrap();
    let guest_stream = h
        .observer(NOW)
        .subscribe_browser_fetch(&guest, None)
        .unwrap();
    let archived = call(
        h,
        Auth::Session(key),
        "admin_archive_room",
        json!({
            "room_id":room,"expected_version":0,"archived":true
        }),
        NOW,
    );
    assert_eq!(archived.status, 200);
    let change = archived.change.as_ref().unwrap();
    let lifecycle = value(
        h.observer(NOW)
            .publish_browser(&owner_stream, change, false),
    );
    assert_eq!(
        lifecycle["archive_state"],
        json!({"room_id":room,"version":1})
    );
    assert!(!lifecycle
        .to_string()
        .contains("archived text not streamable"));
    assert!(matches!(
        h.observer(NOW)
            .publish_browser(&guest_stream, change, false),
        BrowserDelta::Reset
    ));
    let deletion = call(
        h,
        Auth::Session(key),
        "admin_delete_room",
        json!({
            "room_id":room,"expected_version":1,"confirm_room_id":room
        }),
        NOW,
    );
    assert_eq!(deletion.status, 200);
    let closed = value(h.observer(NOW).publish_browser(
        &owner_stream,
        deletion.change.as_ref().unwrap(),
        false,
    ));
    assert_eq!(
        closed["archive_state"],
        json!({"room_id":room,"version":null})
    );
}

#[test]
fn quota_witness_is_exactly_one_utc_boundary_not_a_new_session() {
    let h = &mut hub(":memory:");
    let root = owner(h);
    let key = root["session"].as_str().unwrap();
    let midnight = (NOW / 86400 + 1) * 86400;
    h.conn
        .execute("UPDATE control SET quota_day=?", [NOW / 86400])
        .unwrap();
    h.conn
        .execute("UPDATE browser_sessions SET expires=?", [midnight + 60])
        .unwrap();
    let first = call(
        h,
        Auth::Session(key),
        "browser_sync",
        json!({}),
        midnight - 2,
    );
    assert_eq!(first.status, 200);
    assert_eq!(first.data["person"]["quota_ttl_s"], 2);
    let stream = h
        .observer(midnight - 2)
        .subscribe_browser_fetch(key, None)
        .unwrap();
    let after = h
        .observer(midnight)
        .browser_stream_snapshot(&stream, None, false)
        .unwrap();
    assert_eq!(after["person"]["quota"], false);
    assert_eq!(after["person"]["id"], "boss");
    assert!(after["person"].get("quota_ttl_s").is_none());
}

#[test]
fn large_authorized_room_index_signals_bounded_compatibility_without_streaming() {
    let h = &mut hub(":memory:");
    let root = owner(h);
    let cookie = root["session"].as_str().unwrap();
    let first = ok(h, Auth::Session(cookie), "browser_sync", json!({}));
    let ticket = first["live_admission"].as_str().unwrap();
    let sub = h.observer(NOW).subscribe_browser(cookie, ticket, None, false).unwrap();
    // Use a disposable synthetic SQL fixture, not 513 user writes.
    h.conn.execute(
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<513)
         INSERT INTO rooms(id,name,topic,created_by,created_at,client_room_id)
         SELECT printf('%032x',i),'bounded fixture','','boss',?1,printf('%d',i) FROM n",
        [NOW],
    ).unwrap();
    let sync=ok(h,Auth::Session(cookie),"browser_sync",json!({}));
    assert_eq!(sync["rooms_overflow"],true);
    assert!(sync["rooms"].is_null());
    let err=h.observer(NOW).browser_stream_snapshot(&sub,None,false).unwrap_err();
    assert_eq!(err.status(),413);
    assert_eq!(err.0,"BROWSER_STREAM_OVERFLOW");
    assert!(matches!(h.observer(NOW).publish_browser(
        &sub,&Change::Audience(vec!["boss".to_owned()]),false),BrowserDelta::Overflow));
}
