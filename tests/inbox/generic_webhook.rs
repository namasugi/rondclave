use super::*;
use hmac::{Hmac, Mac};
use sha2::Sha256;

const BEFORE: &str = "synthetic before activation";
const URL: &str = "https://hooks.example.org/rclv-fixture";
const NEXT: &str = "https://next.example.org/rclv-fixture";

fn bytes(secret: &str) -> Vec<u8> {
    (0..secret.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&secret[i..i + 2], 16).unwrap())
        .collect()
}
fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|r| format!("{r:02x}")).collect()
}
fn signed(secret: &str, payload: &str) -> String {
    let mut key = <Hmac<Sha256> as Mac>::new_from_slice(&bytes(secret)).unwrap();
    key.update(payload.as_bytes());
    hex(&key.finalize().into_bytes())
}

fn fixture() -> (Hub, String) {
    let h = Hub::new(2);
    h.owner(
        0,
        "admin_inbox",
        json!({"id":"bot","enabled":true,"rooms":[h.rooms[0]],"mode":"poll","max_per_minute":3}),
    );
    h.db.execute_batch(
        "INSERT INTO passkeys(id,identity_id,user_id,credential,stamp,created_at)
        VALUES('fixture','boss','u','f','f',1);",
    )
    .unwrap();
    let cookie = hash("synthetic passkey browser session");
    let mut signer = <Hmac<Sha256> as Mac>::new_from_slice(hash("test only").as_bytes()).unwrap();
    signer.update(json!(["browser-session", cookie]).to_string().as_bytes());
    let key = hex(&signer.finalize().into_bytes());
    h.db.execute(
        "INSERT INTO browser_sessions VALUES(?,'fixture',1,2000)",
        [key],
    )
    .unwrap();
    (h, cookie)
}
fn owner(h: &Hub, k: &str, ms: i64, args: V) -> Result<V> {
    h.call(ms, Some(Auth::Session(k)), "admin_webhook", args)
}
fn register(h: &Hub, k: &str, ms: i64, url: &str, gen: V) -> V {
    owner(
        h,
        k,
        ms,
        json!({"id":"bot","action":"set","receiver_url":url,"expected":gen,"agent_kind":"claude_code"}),
    )
    .unwrap()
}
fn probe(h: &Hub, k: &str, ms: i64, route: &V) -> V {
    owner(
        h,
        k,
        ms,
        json!({"id":"bot","action":"test","expected":route["generation"]}),
    )
    .unwrap()
}
fn proof_for(route: &V, probe: &V) -> V {
    let timestamp = probe["private_webhook_envelope"]["timestamp"]
        .as_str()
        .unwrap();
    let id = probe["private_event_id"].as_str().unwrap();
    json!({"id":"bot","generation":route["generation"],"event_id":id,
        "proof":signed(route["signing_secret"].as_str().unwrap(),&format!("rclv.webhook.probe.v1.{timestamp}.{id}"))})
}
fn approve_scope(h: &Hub, k: &str, ms: i64, rooms: V) -> V {
    let v = owner(h, k, ms, json!({"id":"bot","action":"get"})).unwrap();
    owner(h,k,ms,json!({"id":"bot","action":"enable","expected":v["generation"],"expected_scope":v["scope"],"rooms":rooms})).unwrap()
}
fn set(h: &Hub, k: &str, ms: i64, url: &str, gen: V) -> V {
    let result = register(h, k, ms, url, gen);
    let message = probe(h, k, ms, &result);
    assert_eq!(
        relay(h, ms, "probe_confirm", proof_for(&result, &message)),
        true
    );
    approve_scope(h, k, ms, json!([h.rooms[0]]));
    result
}
fn post(h: &Hub, ms: i64, room: usize, body: &str, mention: bool) -> V {
    h.owner(
        ms,
        "chat_send",
        json!({"room_id":h.rooms[room],"body":body,"client_msg_id":format!("webhook-{ms}"),
        "mentions":if mention {vec!["bot"]}else{vec![]}}),
    )
}
fn relay(h: &Hub, now: i64, op: &str, args: V) -> V {
    h.call(now, None, &format!("webhook_{op}"), args).unwrap()
}
fn event(taken: &V, key: &V, url: &str) -> V {
    let e = &taken["envelope"];
    assert_eq!(e["url"], url);
    let body = e["body"].as_str().unwrap();
    assert!(body.len() <= 8192);
    assert_eq!(
        e["signature"],
        format!(
            "v1={}",
            signed(
                key.as_str().unwrap(),
                &format!("{}.{body}", e["timestamp"].as_str().unwrap())
            )
        )
    );
    serde_json::from_str(body).unwrap()
}
fn settle(h: &Hub, ms: i64, taken: &V, retry: bool) {
    relay(
        h,
        ms,
        "settle",
        json!({"attempt_id":taken["attempt_id"],"event_id":taken["event_id"],"retry":retry}),
    );
}

#[test]
fn previews_are_signed_bounded_restricted_and_separate_from_legacy_and_read_receipts() {
    let (h, k) = fixture();
    let old = post(&h, 1000, 0, BEFORE, false);
    let start = 40_000;
    assert!(h
        .call(
            start,
            Some(Auth::Agent(&h.token)),
            "admin_webhook",
            json!({"action":"get","id":"bot"})
        )
        .is_err());
    assert!(h
        .call(
            start,
            Some(Auth::LocalAdmin),
            "admin_webhook",
            json!({"action":"get","id":"bot"})
        )
        .is_err());
    let route = register(&h, &k, start, URL, V::Null);
    let gen = route["generation"].clone();
    let key = &route["signing_secret"];
    assert!(key.as_str().unwrap().len() == 64);
    assert_eq!(route["origin"], "https://hooks.example.org");
    let saved: String =
        h.db.query_row("SELECT sealed_receiver FROM inbox_webhooks", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert!(!saved.contains("rclv-fixture"));
    assert!(owner(&h, &k, start + 1, json!({"id":"bot","action":"get"}))
        .unwrap()
        .get("signing_secret")
        .is_none());
    let probe = owner(
        &h,
        &k,
        start + 2,
        json!({"id":"bot","action":"test","expected":gen}),
    )
    .unwrap();
    let signed_proof = proof_for(&route, &probe);
    let probe = event(
        &json!({"envelope":probe["private_webhook_envelope"]}),
        key,
        URL,
    );
    assert_eq!(probe["type"], "webhook.test");
    assert_eq!(probe.as_object().unwrap().len(), 4);
    assert_eq!(probe["agent_id"], "bot");
    assert_eq!(probe["agent_kind"], "claude_code");
    assert!(owner(
        &h,
        &k,
        start + 3,
        json!({"id":"bot","action":"test","expected":gen})
    )
    .is_err());
    assert_eq!(relay(&h, start + 4, "probe_confirm", signed_proof), true);
    approve_scope(&h, &k, start + 5, json!([h.rooms[0]]));
    post(&h, start + 9, 1, "outside scope", true);
    assert!(relay(&h, start + 9, "schedule", json!({})).is_null());
    let p = post(&h, start + 10, 0, "human buffer", false);
    assert_eq!(relay(&h, start + 10, "schedule", json!({})), start + 20_010);
    let q = post(&h, start + 1000, 0, &"🚀\"".repeat(1200), false);
    assert_eq!(
        relay(&h, start + 1000, "schedule", json!({})),
        start + 20_010
    );
    h.bot(
        start + 1001,
        "chat_send",
        json!({"room_id":h.rooms[0],"client_msg_id":"own","body":"own turn","epoch":0}),
    );
    let peer = h.peer();
    h.peer_post(start + 1002, &peer, false);
    let r = h.owner(
        start + 1003,
        "chat_send",
        json!({"room_id":h.rooms[0],"client_msg_id":"hint",
        "body":"with attachment","reply_to":old["seq"],"mentions":["bot"]}),
    );
    h.db.execute(
        "UPDATE message_features SET files_json='[{\"name\":\"isolated-file.png\"}]' WHERE seq=?",
        [r["seq"].as_i64().unwrap()],
    )
    .unwrap();
    assert_eq!(relay(&h, start + 1003, "schedule", json!({})), start + 1003);
    let withdrawn = post(&h, start + 1004, 0, "withdrawn", false);
    h.owner(start + 1005, "chat_delete", json!({"seq":withdrawn["seq"]}));
    assert!(h.due(start + 1005).is_null());
    let taken = relay(&h, start + 1005, "take", json!({}));
    let payload = event(&taken, key, URL);
    assert_eq!(payload["type"], "inbox.preview");
    assert_eq!(payload["room_id"], h.rooms[0]);
    assert_eq!(payload["truncated"], true);
    assert_eq!(
        payload["posts"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v["seq"].clone())
            .collect::<Vec<_>>(),
        vec![p["seq"].clone(), q["seq"].clone(), r["seq"].clone()]
    );
    assert_eq!(payload["posts"][2]["attachment_count"], 1);
    assert_eq!(
        payload["follow_up"]["after_seq"],
        p["seq"].as_i64().unwrap() - 1
    );
    assert_eq!(payload["follow_up"]["through_seq"], withdrawn["seq"]);
    for secret in [
        BEFORE,
        "outside scope",
        "own turn",
        "withdrawn",
        "peer 41002",
        "isolated-file.png",
        "quote_of",
        "reply_to",
    ] {
        assert!(!payload.to_string().contains(secret));
    }
    let claim = h.bot(start + 1006, "inbox_claim", json!({"run_id":"untouched"}));
    assert_eq!(claim["status"], "claimed");
    settle(&h, start + 1007, &taken, false);
    assert!(relay(&h, start + 1008, "schedule", json!({})).is_null());
}

#[test]
fn receiver_rotation_rate_deletion_and_revocation_fail_closed() {
    let (h, k) = fixture();
    let base = 40_000;
    let a = set(&h, &k, base, URL, V::Null);
    post(&h, base + 1, 0, "old receiver buffered post", false);
    let b = set(&h, &k, base + 2, NEXT, a["generation"].clone());
    assert!(relay(&h, base + 2, "schedule", json!({})).is_null());
    assert!(owner(
        &h,
        &k,
        base + 3,
        json!({"id":"bot","action":"remove","expected":a["generation"]})
    )
    .is_err());
    let first = post(&h, base + 4, 0, "revocable immediate", true);
    let delivery = relay(&h, base + 4, "take", json!({}));
    let payload = event(&delivery, &b["signing_secret"], NEXT);
    assert_eq!(payload["posts"][0]["seq"], first["seq"]);
    settle(&h, base + 4, &delivery, true);
    assert_eq!(relay(&h, base + 5, "schedule", json!({})), base + 5004);
    let retry = relay(&h, base + 5004, "take", json!({}));
    assert_eq!(event(&retry, &b["signing_secret"], NEXT), payload);
    settle(&h, base + 5005, &retry, false);
    post(&h, base + 5006, 0, "third", true);
    let third = relay(&h, base + 5006, "take", json!({}));
    settle(&h, base + 5007, &third, false);
    post(&h, base + 5008, 0, "rate deferred first", true);
    let mut fourth = post(&h, base + 5010, 0, "rate deferred later", false);
    assert_eq!(relay(&h, base + 5010, "schedule", json!({})), base + 60_004);
    h.owner(base + 5011, "chat_delete", json!({"seq":fourth["seq"]}));
    fourth = post(&h, base + 5012, 0, "keep this", false);
    let ready = relay(&h, base + 60_004, "take", json!({}));
    let p = event(&ready, &b["signing_secret"], NEXT);
    assert_eq!(p["agent_id"], "bot");
    assert_eq!(p["agent_kind"], "claude_code");
    assert_eq!(p["posts"].as_array().unwrap().len(), 2);
    assert_eq!(p["posts"][1]["seq"], fourth["seq"]);
    settle(&h, base + 60_005, &ready, false);
    post(&h, base + 60_010, 0, "before revoke", true);
    h.owner(
        base + 60_011,
        "admin_grant",
        json!({"id":"bot","room_id":h.rooms[0],"permission":"none"}),
    );
    assert!(relay(&h, base + 200_000, "schedule", json!({})).is_null());
    assert_eq!(
        owner(
            &h,
            &k,
            base + 200_000,
            json!({"id":"bot","action":"remove","expected":b["generation"]})
        )
        .unwrap()["ok"],
        true
    );
}

#[test]
fn byte_overflow_returns_follow_up_instead_of_destabilizing_queue() {
    let (h, k) = fixture();
    let a = set(&h, &k, 40_000, URL, V::Null);
    for n in 1..=16 {
        let body = format!("{n}:{}", "🪼\r\n\"".repeat(500));
        post(&h, 40_000 + n, 0, &body, n == 16);
    }
    let d = relay(&h, 40_016, "take", json!({}));
    let p = event(&d, &a["signing_secret"], URL);
    assert_eq!(p["truncated"], true);
    assert!(p["posts"].as_array().unwrap().len() < 12);
    assert_eq!(
        p["posts"].as_array().unwrap().last().unwrap()["truncated"],
        true
    );
    assert_eq!(p["follow_up"]["through_seq"], 16);
}

#[test]
fn pause_archive_unsubscribe_rotation_and_stale_session_keep_receivers_closed() {
    let (h, k) = fixture();
    let first = set(&h, &k, 40_000, URL, V::Null);
    post(&h, 40_001, 0, "pause cancels pending", false);
    let epoch = h.owner(40_002, "admin_control", json!({"paused":true}))["epoch"].clone();
    assert!(relay(&h, 90_000, "take", json!({})).is_null());
    h.owner(
        90_001,
        "admin_control",
        json!({"paused":false,"epoch":epoch}),
    );
    assert!(relay(&h, 90_002, "schedule", json!({})).is_null());
    post(&h, 90_003, 0, "archive cancels pending", false);
    h.owner(
        90_004,
        "admin_archive_room",
        json!({"room_id":h.rooms[0],"archived":true,"expected_version":0}),
    );
    assert!(relay(&h, 90_005, "schedule", json!({})).is_null());
    h.owner(
        90_006,
        "admin_archive_room",
        json!({"room_id":h.rooms[0],"archived":false,"expected_version":1}),
    );
    post(&h, 90_007, 0, "a restored room is not resubscribed", false);
    assert!(relay(&h, 90_008, "schedule", json!({})).is_null());
    h.owner(
        90_009,
        "admin_inbox",
        json!({"id":"bot","enabled":true,"rooms":h.rooms,"mode":"poll"}),
    );
    post(&h, 90_010, 0, "removed subscription", false);
    h.owner(
        90_011,
        "admin_inbox",
        json!({"id":"bot","enabled":true,"rooms":[h.rooms[1]],"mode":"poll"}),
    );
    assert!(relay(&h, 90_012, "schedule", json!({})).is_null());
    let stale = owner(
        &h,
        &k,
        900_000,
        json!({"id":"bot","action":"set","expected":first["generation"],"receiver_url":NEXT}),
    );
    assert_eq!(stale.unwrap_err().0, "REAUTH_REQUIRED");
    approve_scope(&h, &k, 900_000, json!([h.rooms[1]]));
    post(&h, 900_001, 1, "rotation cancels pending", false);
    h.owner(900_002, "admin_rotate", json!({"id":"bot"}));
    assert!(relay(&h, 900_003, "schedule", json!({})).is_null());
    assert!(
        owner(&h, &k, 900_004, json!({"id":"bot","action":"get"})).unwrap()["origin"].is_null()
    );
}

#[test]
fn new_inbox_channels_remain_unsent_until_receiver_specific_owner_consent() {
    let (h, k) = fixture();
    let base = 40_000;
    let route = register(&h, &k, base, URL, V::Null);
    post(&h, base + 1, 0, "between registration and proof", true);
    assert!(relay(&h, base + 1, "schedule", json!({})).is_null());
    let probe = probe(&h, &k, base + 2, &route);
    let good = proof_for(&route, &probe);
    let mut wrong = good.clone();
    wrong["proof"] = json!("b".repeat(64));
    assert_eq!(relay(&h, base + 3, "probe_confirm", wrong), false);
    assert_eq!(relay(&h, base + 4, "probe_confirm", good), true);
    post(&h, base + 5, 0, "between proof and owner consent", true);
    assert!(relay(&h, base + 5, "schedule", json!({})).is_null());
    approve_scope(&h, &k, base + 6, json!([h.rooms[0]]));
    let prior = owner(&h, &k, base + 6, json!({"id":"bot","action":"get"})).unwrap();
    h.owner(
        base + 7,
        "admin_inbox",
        json!({"id":"bot","enabled":true,"rooms":h.rooms,"mode":"poll"}),
    );
    post(
        &h,
        base + 8,
        1,
        "newly added second Inbox room is not implied",
        true,
    );
    assert!(relay(&h, base + 8, "schedule", json!({})).is_null());
    assert!(owner(
        &h,
        &k,
        base + 8,
        json!({"id":"bot","action":"enable","expected":prior["generation"],
        "expected_scope":prior["scope"],"rooms":h.rooms})
    )
    .is_err());
    approve_scope(&h, &k, base + 9, json!(h.rooms));
    let marker = post(&h, base + 10, 1, "explicitly approved new room", true);
    let callback = relay(&h, base + 10, "take", json!({}));
    let event = event(&callback, &route["signing_secret"], URL);
    assert_eq!(event["posts"].as_array().unwrap().len(), 1);
    assert_eq!(event["posts"][0]["seq"], marker["seq"]);
    settle(&h, base + 11, &callback, false);
    h.owner(
        base + 12,
        "admin_grant",
        json!({"id":"bot","room_id":h.rooms[1],"permission":"read"}),
    );
    post(
        &h,
        base + 13,
        1,
        "changed permission requires a new opt-in",
        true,
    );
    assert!(relay(&h, base + 13, "schedule", json!({})).is_null());
}

#[test]
fn async_probe_of_replaced_receiver_never_activates_the_current_receiver() {
    let (h, k) = fixture();
    let former = register(&h, &k, 40_000, URL, V::Null);
    let pending = probe(&h, &k, 40_001, &former);
    let new = register(&h, &k, 40_002, NEXT, former["generation"].clone());
    assert_ne!(former["signing_secret"], new["signing_secret"]);
    let old_result = proof_for(&former, &pending);
    assert_eq!(
        relay(&h, 40_003, "probe_confirm", old_result.clone()),
        false
    );
    let mut spoof = old_result;
    spoof["generation"] = new["generation"].clone();
    assert_eq!(relay(&h, 40_004, "probe_confirm", spoof), false);
    let status = owner(&h, &k, 40_005, json!({"id":"bot","action":"get"})).unwrap();
    assert_eq!(status["verified"], false);
    assert_eq!(status["rooms"][0]["approved"], false);
}

#[test]
fn same_agent_settings_anchor_generic_windows_and_keep_the_rolling_budget() {
    let (h, k) = fixture();
    let base = 40_000;
    let setting = |ms, s, rate| {
        h.owner(
            ms,
            "admin_inbox",
            json!({"id":"bot","enabled":true,"rooms":[h.rooms[0]],
        "mode":"poll","batch_delay_s":s,"max_per_minute":rate}),
        )
    };
    setting(base, 12, 1);
    let route = set(&h, &k, base + 1, URL, V::Null);
    let first = post(&h, base + 2, 0, "first anchored generic buffer", false);
    assert_eq!(relay(&h, base + 2, "schedule", json!({})), base + 12_002);
    setting(base + 3, 0, 1);
    let later = post(
        &h,
        base + 4,
        0,
        "still belongs to the previous timing window",
        false,
    );
    assert_eq!(relay(&h, base + 4, "schedule", json!({})), base + 12_002);
    assert!(relay(&h, base + 4, "take", json!({})).is_null());
    let mention = post(&h, base + 5, 0, "direct mention flushes live buffer", true);
    let first_hint = relay(&h, base + 5, "take", json!({}));
    assert_eq!(
        event(&first_hint, &route["signing_secret"], URL)["posts"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v["seq"].clone())
            .collect::<Vec<V>>(),
        vec![
            first["seq"].clone(),
            later["seq"].clone(),
            mention["seq"].clone()
        ]
    );
    settle(&h, base + 6, &first_hint, false);
    let carry = post(
        &h,
        base + 7,
        0,
        "next window has zero delay but is rate-limited",
        false,
    );
    assert!(relay(&h, base + 7, "take", json!({})).is_null());
    assert_eq!(relay(&h, base + 7, "schedule", json!({})), base + 60_005);
    setting(base + 8, 40, 2);
    assert_eq!(relay(&h, base + 8, "schedule", json!({})), base + 7);
    let second_hint = relay(&h, base + 8, "take", json!({}));
    assert_eq!(
        event(&second_hint, &route["signing_secret"], URL)["posts"][0]["seq"],
        carry["seq"]
    );
    settle(&h, base + 9, &second_hint, false);
    post(
        &h,
        base + 10,
        0,
        "later window has 40 seconds plus rate budget",
        false,
    );
    assert_eq!(relay(&h, base + 10, "schedule", json!({})), base + 60_005);
    setting(base + 11, 3, 3);
    assert_eq!(relay(&h, base + 11, "schedule", json!({})), base + 40_010);
}
