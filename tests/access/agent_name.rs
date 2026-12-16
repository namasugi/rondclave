use super::*;
use rondclave::live::Signal;

const ADMIN: &str = "admin_rename";
const SELF: &str = "chat_set_name";

#[test]
fn rename_preserves_identity_credentials_access_history_and_live_visibility() {
    let h = &mut hub(":memory:");
    let setup = owner(h);
    let owner = Auth::Session(setup["session"].as_str().unwrap());
    let (reader, session) = member(h, "reader", "read");
    let sub = h.observer(NOW).subscribe(&session, false).unwrap();
    let token = agent(h, "pilot");
    let bot = Auth::Agent(&token);
    let r = room(h, "notes", false);
    grant(h, &r, "pilot", "write");
    let png = STANDARD.encode(include_bytes!("../../web/favicon-32.png"));
    let image = json!({"mime":"image/png","data_base64":png,"epoch":0});
    ok(h, bot, "chat_set_avatar", image);
    let before = ok(h, bot, "chat_send", post(&r, "original"));
    let mut quote = post(&r, "reply");
    quote["quote_of"] = before["seq"].clone();
    quote["mentions"] = json!(["pilot"]);
    ok(h, owner, "chat_send", quote);
    let expected = ok(h, bot, "chat_whoami", json!({}));
    let grants = ok(h, owner, "admin_access", json!({}));
    let args = json!({"id":"pilot","display_name":"  鳥 🕊️  ","expected_display_name":"pilot"});
    let result = call(h, owner, ADMIN, args.clone(), NOW);
    assert_eq!(result.data, json!({"id":"pilot","display_name":"鳥 🕊️"}));
    assert!(!result.wake);
    let changed = result.change.as_ref().unwrap();
    assert_eq!(json!(changed), json!({"Profile":"pilot"}));
    assert_eq!(h.observer(NOW).signal(&sub, changed, false), Signal::Skip);
    let writes = h.conn.total_changes();
    let replay = call(h, owner, ADMIN, args.clone(), NOW);
    assert_eq!(replay.data, result.data);
    assert!(replay.change.is_none());
    assert_eq!(h.conn.total_changes(), writes);
    assert_eq!(ok(h, owner, "admin_access", json!({})), grants);
    let mut actual = ok(h, bot, "chat_whoami", json!({}));
    assert_eq!(actual["display_name"], "鳥 🕊️");
    actual["display_name"] = json!("pilot");
    assert_eq!(actual, expected);
    grant(h, &r, &reader, "read");
    let change = call(
        h,
        bot,
        SELF,
        json!({"display_name":"青い鳥","epoch":0}),
        NOW,
    );
    assert_eq!(change.data, json!({"id":"pilot","display_name":"青い鳥"}));
    assert!(!change.wake);
    assert_eq!(
        h.observer(NOW)
            .signal(&sub, change.change.as_ref().unwrap(), false),
        Signal::Refresh
    );
    denied(h, owner, ADMIN, args, "CONFLICT");
    denied(
        h,
        bot,
        SELF,
        json!({"display_name":"X","expected_display_name":"pilot","epoch":0}),
        "CONFLICT",
    );
    let log = ok(h, owner, "chat_read", json!({"room_id":r}));
    assert_eq!(log["messages"][0]["author"]["display_name"], "青い鳥");
    assert_eq!(
        log["messages"][1]["reference"]["author"]["display_name"],
        "青い鳥"
    );
    assert_eq!(log["messages"][1]["mentions"], json!(["pilot"]));
    assert_eq!(
        ok(h, bot, "chat_send", post(&r, "original"))["seq"],
        before["seq"]
    );
    ok(h, bot, "chat_send", post(&r, "later"));
}

#[test]
fn neither_humans_nor_agents_can_replace_another_principal() {
    let h = &mut hub(":memory:");
    owner(h);
    let (id, session) = member(h, "visitor", "write");
    let guest = Auth::Session(&session);
    let token = agent(h, "pilot");
    let bot = Auth::Agent(&token);
    let other = agent(h, "peer");
    let admin = json!({"id":"pilot","display_name":"X"});
    let own = json!({"display_name":"X","epoch":0});
    for actor in [guest, bot, Auth::Agent(&other)] {
        denied(h, actor, ADMIN, admin.clone(), "FORBIDDEN");
    }
    for actor in [guest, OWNER] {
        denied(h, actor, SELF, own.clone(), "FORBIDDEN");
    }
    for target in ["boss", &id, "absent"] {
        denied(
            h,
            OWNER,
            ADMIN,
            json!({"id":target,"display_name":"X"}),
            "NOT_FOUND",
        );
    }
    for target in ["pilot", "boss", &id, "peer"] {
        denied(
            h,
            bot,
            SELF,
            json!({"display_name":"X","id":target,"epoch":0}),
            "INVALID_INPUT",
        );
    }
    for field in ["token", "kind", "role", "disabled", "avatar", "agent_id"] {
        let mut payload = admin.clone();
        payload[field] = json!("x");
        denied(h, OWNER, ADMIN, payload, "INVALID_INPUT");
    }
    for name in ["", "　", "\u{200b}", "A\nB", "abc\u{202e}", "\u{2066}"] {
        denied(
            h,
            bot,
            SELF,
            json!({"display_name":name,"epoch":0}),
            "INVALID_INPUT",
        );
    }
    denied(
        h,
        bot,
        SELF,
        json!({"display_name":"😀".repeat(81),"epoch":0}),
        "TOO_LONG",
    );
    assert_eq!(
        ok(h, bot, "chat_whoami", json!({}))["display_name"],
        "pilot"
    );
    ok(
        h,
        bot,
        SELF,
        json!({"display_name":"😀".repeat(80),"epoch":0}),
    );
    ok(h, OWNER, "admin_control", json!({"paused":true}));
    denied(h, bot, SELF, own.clone(), "PAUSED");
    ok(h, OWNER, ADMIN, admin);
    ok(h, OWNER, "admin_control", json!({"paused":false,"epoch":1}));
    denied(h, bot, SELF, own.clone(), "STALE_EPOCH");
    ok(h, OWNER, "admin_revoke", json!({"id":"pilot"}));
    ok(h, OWNER, ADMIN, json!({"id":"pilot","display_name":"off"}));
    denied(h, bot, SELF, own, "UNAUTHORIZED");
    let list = ok(h, OWNER, "admin_agents", json!({}));
    assert_eq!(list[1]["display_name"], "off");
    assert_eq!(list[1]["disabled"], 1);
}

#[test]
fn mcp_exposes_only_self_rename_and_requires_epoch() {
    let req = |name: &str, args: V| {
        let rpc = json!({"id":15,"jsonrpc":"2.0","method":"tools/call",
            "params":{"name":name,"arguments":args}});
        rondclave::mcp::dispatch(&rpc, |op, _| {
            assert_eq!(op, SELF);
            json!({"id":"pilot","display_name":"A"})
        })
        .unwrap()
    };
    for (op, args) in [
        (ADMIN, json!({"id":"x","display_name":"A"})),
        (SELF, json!({"id":"x","display_name":"A","epoch":0})),
        (SELF, json!({"display_name":"A"})),
    ] {
        assert_eq!(req(op, args)["error"]["code"], -32602);
    }
    assert_eq!(
        req(SELF, json!({"display_name":"A","epoch":0}))["result"]["isError"],
        false
    );
}
