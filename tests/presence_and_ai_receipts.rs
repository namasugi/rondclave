#![cfg(not(target_arch = "wasm32"))]
use rondclave::{
    hash, hex, hmac_sha256,
    live::{BrowserDelta, PresenceEvent},
    mcp,
    native::{self, Hub},
    Auth, Call, InboxHost, Reply, Result, Store, INBOX_SCHEMA,
};
use rusqlite::{params, Connection};
use serde_json::{json, Value as V};
use std::path::Path;

const ORIGIN: &str = "http://localhost:4317";
const NOW: i64 = 1_800_000_000;

fn hub() -> Hub {
    Hub {
        conn: native::open(Path::new(":memory:")).unwrap(),
        owner_hash: hash("presence and ai receipts test key"),
        guard: 0,
    }
}

fn call(h: &mut Hub, a: Auth, op: &str, payload: V, now: i64) -> Reply {
    h.at(a, op, &payload, now).unwrap_or_else(Reply::error)
}

fn ok(h: &mut Hub, a: Auth, op: &str, payload: V, now: i64) -> V {
    let r = call(h, a, op, payload, now);
    assert_eq!(r.status, 200, "{op}: {:?}", r.data["error"]);
    r.data
}

fn trusted() -> Auth<'static> {
    Auth::Ceremony {
        bucket: "test",
        origin: ORIGIN,
        setup_hash: None,
        setup_expires: 0,
        session: None,
        browser: None,
        owner_only: false,
    }
}

fn proof(h: &mut Hub, args: V, key: &str) -> V {
    let a = trusted();
    let t = ok(h, a, "auth_begin", args, NOW)["ticket"].clone();
    ok(
        h,
        a,
        "auth_stage",
        json!({"ticket": t, "state": {"nonce": native::random().unwrap()}}),
        NOW,
    );
    let lookup = ok(h, a, "auth_lookup", json!({"ticket": t, "id": key}), NOW);
    json!({"ticket": t, "id": key, "credential": {"record": key}, "stamp": lookup["stamp"]})
}

fn setup_owner(h: &mut Hub) -> String {
    let setup = ok(
        h,
        Auth::LocalAdmin,
        "admin_setup",
        json!({"origin": ORIGIN}),
        NOW,
    );
    let p = proof(h, json!({"mode": "setup", "token": setup["token"]}), "owner-k");
    ok(h, trusted(), "auth_finish", p, NOW)["session"]
        .as_str()
        .unwrap()
        .to_owned()
}

fn add_member(h: &mut Hub, key: &str, name: &str, perm: &str) -> (String, String) {
    let inv = ok(
        h,
        Auth::LocalAdmin,
        "admin_invite",
        json!({"permission": perm}),
        NOW,
    );
    let reg = proof(
        h,
        json!({"mode": "invite", "token": inv["token"], "display_name": name}),
        key,
    );
    let pend = ok(h, trusted(), "auth_finish", reg, NOW);
    let app = ok(
        h,
        Auth::LocalAdmin,
        "admin_approve",
        json!({"id": inv["id"], "confirmation": pend["confirmation"]}),
        NOW,
    );
    let login = proof(h, json!({"mode": "login"}), key);
    let session = ok(h, trusted(), "auth_finish", login, NOW)["session"]
        .as_str()
        .unwrap()
        .to_owned();
    (app["id"].as_str().unwrap().to_owned(), session)
}

fn create_room(h: &mut Hub, name: &str, open: bool) -> String {
    ok(
        h,
        Auth::LocalAdmin,
        "chat_create_room",
        json!({"name": name, "visibility": if open { "open" } else { "private" }, "client_room_id": name}),
        NOW,
    )["id"]
        .as_str()
        .unwrap()
        .to_owned()
}

struct HostedFull<'a> {
    db: &'a Connection,
    used: i64,
    max: i64,
    now_ms: i64,
}

impl Store for HostedFull<'_> {
    fn inbox_host(&self) -> Option<InboxHost> {
        Some(InboxHost {
            now_ms: self.now_ms,
            dispatch_available: true,
            webhook_available: true,
            wait_deadline_ms: None,
        })
    }
    fn capacity(&self) -> Option<(i64, i64)> {
        Some((self.used, self.max))
    }
    fn query(&self, sql: &str, args: V) -> Result<Vec<V>> {
        self.db.query(sql, args)
    }
}

#[test]
fn ephemeral_presence_is_zero_write_acl_checked_and_works_across_auth_types() {
    let mut h = hub();
    h.conn.execute_batch(INBOX_SCHEMA).unwrap();
    let owner_session = setup_owner(&mut h);
    let owner_auth = Auth::Session(&owner_session);
    let (reader_id, reader_session) = add_member(&mut h, "r-k", "Reader", "read");
    let reader_auth = Auth::Session(&reader_session);
    let bot_tok = ok(
        &mut h,
        owner_auth,
        "admin_add",
        json!({"id": "claude", "display_name": "Claude", "agent_type": "claude_code"}),
        NOW,
    )["token"]
        .as_str()
        .unwrap()
        .to_owned();
    let bot_auth = Auth::Agent(&bot_tok);

    let room = create_room(&mut h, "General", true);
    let priv_room = create_room(&mut h, "Private", false);

    // browser_sync advertises presence_supported: true.
    let bs = ok(&mut h, owner_auth, "browser_sync", json!({}), NOW);
    assert_eq!(bs["presence_supported"], true);

    // Zero SQLite writes on chat_presence (both human and agent) + works when storage_full.
    let changes_before = h.conn.total_changes();
    {
        let tx = h.conn.unchecked_transaction().unwrap();
        let store = HostedFull {
            db: &tx,
            used: 999,
            max: 999,
            now_ms: NOW * 1000,
        };
        let c = Call {
            db: &store,
            now: NOW,
            random: &native::random().unwrap(),
            owner_hash: &h.owner_hash,
            guard: 1,
        };
        let r_human = c
            .execute(
                owner_auth,
                "chat_presence",
                &json!({"room_id": room, "state": "typing"}),
            )
            .unwrap();
        assert_eq!(r_human.data, json!({"ok": true, "ttl_s": 6}));
        assert_eq!(
            r_human.presence,
            Some(PresenceEvent::Set {
                room_id: room.clone(),
                actor_id: "boss".into(),
                role: "owner".into(),
                display_name: "owner".into(),
                handle: "owner".into(),
                agent_type: None,
                state: "typing".into(),
                ttl_ms: 6_000,
            })
        );

        let r_agent = c
            .execute(
                bot_auth,
                "chat_presence",
                &json!({"room_id": room, "state": "thinking"}),
            )
            .unwrap();
        assert_eq!(r_agent.data, json!({"ok": true, "ttl_s": 45}));
        assert_eq!(
            r_agent.presence,
            Some(PresenceEvent::Set {
                room_id: room.clone(),
                actor_id: "claude".into(),
                role: "agent".into(),
                display_name: "Claude".into(),
                handle: "claude".into(),
                agent_type: Some("claude_code".into()),
                state: "thinking".into(),
                ttl_ms: 45_000,
            })
        );
        tx.commit().unwrap();
    }
    assert_eq!(h.conn.total_changes(), changes_before);

    // Human validation & ACL: read-only member gets 403, agent state rejected, private room 404.
    assert_eq!(
        call(
            &mut h,
            reader_auth,
            "chat_presence",
            json!({"room_id": room, "state": "typing"}),
            NOW
        )
        .status,
        403
    );
    assert_eq!(
        call(
            &mut h,
            owner_auth,
            "chat_presence",
            json!({"room_id": room, "state": "thinking"}),
            NOW
        )
        .status,
        400
    );
    assert_eq!(
        call(
            &mut h,
            reader_auth,
            "chat_presence",
            json!({"room_id": priv_room, "state": "typing"}),
            NOW
        )
        .status,
        404
    );

    // RoomAgent (even read-only) and RemoteMcp room profile support chat_presence.
    let rk = ok(
        &mut h,
        owner_auth,
        "admin_issue_room_key",
        json!({"id": "claude", "room_id": room, "permission": "read", "expected_key_id": null}),
        NOW,
    )["token"]
        .as_str()
        .unwrap()
        .to_owned();
    let rk_auth = Auth::RoomAgent(&rk);
    let rk_pres = call(
        &mut h,
        rk_auth,
        "chat_presence",
        json!({"state": "working"}),
        NOW,
    );
    assert_eq!(rk_pres.status, 200);
    assert_eq!(rk_pres.data, json!({"ok": true, "ttl_s": 45}));
    assert!(matches!(rk_pres.presence, Some(PresenceEvent::Set { ref state, .. }) if state == "working"));
    assert_eq!(
        call(
            &mut h,
            rk_auth,
            "chat_presence",
            json!({"room_id": priv_room, "state": "working"}),
            NOW
        )
        .status,
        404
    );

    // MCP agent_dispatcher exposes chat_presence (readOnlyHint: true) and routes tools/call.
    {
        let who_rk = ok(&mut h, rk_auth, "chat_whoami", json!({}), NOW);
        let mut disp = mcp::agent_dispatcher(&who_rk, |op, args| {
            call(&mut h, rk_auth, op, args.clone(), NOW).data
        });
        let list_res = disp(&json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"})).unwrap();
        let tools = list_res["result"]["tools"].as_array().unwrap();
        let pres_tool = tools.iter().find(|t| t["name"] == "chat_presence").unwrap();
        assert_eq!(pres_tool["annotations"]["readOnlyHint"], true);
        let call_res = disp(&json!({
            "jsonrpc": "2.0", "id": 2, "method": "tools/call",
            "params": {"name": "chat_presence", "arguments": {"room_id": room, "state": "thinking"}}
        }))
        .unwrap();
        assert_eq!(call_res["result"]["isError"], false);
        assert_eq!(
            serde_json::from_str::<V>(call_res["result"]["content"][0]["text"].as_str().unwrap())
                .unwrap(),
            json!({"ok": true, "ttl_s": 45})
        );
    }

    // Manual pause suppresses agent Set, while allowing agent idle Clear.
    ok(
        &mut h,
        owner_auth,
        "admin_control",
        json!({"paused": true}),
        NOW,
    );
    let paused_set = call(
        &mut h,
        bot_auth,
        "chat_presence",
        json!({"room_id": room, "state": "thinking"}),
        NOW,
    );
    assert_eq!(paused_set.data, json!({"ok": true, "ttl_s": 0}));
    assert!(paused_set.presence.is_none());
    let paused_idle = call(
        &mut h,
        bot_auth,
        "chat_presence",
        json!({"room_id": room, "state": "idle"}),
        NOW,
    );
    assert_eq!(paused_idle.data, json!({"ok": true, "ttl_s": 0}));
    assert_eq!(
        paused_idle.presence,
        Some(PresenceEvent::Clear {
            room_id: Some(room.clone()),
            actor_id: "claude".into()
        })
    );
    ok(
        &mut h,
        owner_auth,
        "admin_control",
        json!({"paused": false, "epoch": 1}),
        NOW,
    );

    // authorize_presence checks subscriber room, session, generation, and room_access.
    let sub_owner = h
        .observer(NOW)
        .subscribe_browser_fetch(&owner_session, Some(&room))
        .unwrap();
    let sub_reader = h
        .observer(NOW)
        .subscribe_browser_fetch(&reader_session, Some(&room))
        .unwrap();
    let sub_other_room = h
        .observer(NOW)
        .subscribe_browser_fetch(&owner_session, None)
        .unwrap();
    // Add a second agent with kind="muse" and no explicit agent_types row, plus kind="other" with no agent_types row.
    let muse_tok = ok(
        &mut h,
        owner_auth,
        "admin_add",
        json!({"id": "muse2", "display_name": "Muse 2", "kind": "muse"}),
        NOW,
    )["token"]
        .as_str()
        .unwrap()
        .to_owned();
    let other_tok = ok(
        &mut h,
        owner_auth,
        "admin_add",
        json!({"id": "other2", "display_name": "Other 2"}),
        NOW,
    )["token"]
        .as_str()
        .unwrap()
        .to_owned();
    let muse_pres = call(
        &mut h,
        Auth::Agent(&muse_tok),
        "chat_presence",
        json!({"room_id": room, "state": "thinking"}),
        NOW,
    );
    assert!(matches!(
        muse_pres.presence,
        Some(PresenceEvent::Set { agent_type: Some(ref at), .. }) if at == "muse"
    ));
    let other_pres = call(
        &mut h,
        Auth::Agent(&other_tok),
        "chat_presence",
        json!({"room_id": room, "state": "thinking"}),
        NOW,
    );
    assert!(matches!(
        other_pres.presence,
        Some(PresenceEvent::Set { agent_type: None, .. })
    ));

    assert_eq!(
        h.observer(NOW).authorize_presence(
            &[sub_owner.clone(), sub_reader.clone(), sub_other_room.clone()],
            &room,
            false
        ),
        vec![true, true, false]
    );
    assert_eq!(
        h.observer(NOW).authorize_presence(
            &[sub_owner.clone(), sub_reader.clone()],
            &room,
            true
        ),
        vec![true, false]
    );

    // Same viewer & session with two tabs: bump reader's generation via read->write grant,
    // obtain fresh tab sub_reader_fresh, and verify stale tab sub_reader still returns false!
    ok(
        &mut h,
        owner_auth,
        "admin_grant",
        json!({"room_id": room, "id": reader_id, "permission": "write"}),
        NOW,
    );
    let sub_reader_fresh = h
        .observer(NOW)
        .subscribe_browser_fetch(&reader_session, Some(&room))
        .unwrap();
    assert_eq!(
        h.observer(NOW).authorize_presence(
            &[sub_reader_fresh, sub_reader.clone()],
            &room,
            false
        ),
        vec![true, false]
    );

    // Revoking reader access drops authorize_presence to false.
    let revoke_res = call(
        &mut h,
        owner_auth,
        "admin_grant",
        json!({"room_id": room, "id": reader_id, "permission": "none"}),
        NOW,
    );
    assert_eq!(
        revoke_res.presence,
        Some(PresenceEvent::Clear {
            room_id: Some(room.clone()),
            actor_id: reader_id
        })
    );
    assert_eq!(
        h.observer(NOW)
            .authorize_presence(&[sub_owner, sub_reader], &room, false),
        vec![true, false]
    );
}

#[test]
fn auto_ai_thinking_inbox_webhook_and_clear_matrix() {
    let mut h = hub();
    h.conn.execute_batch(INBOX_SCHEMA).unwrap();
    let owner_session = setup_owner(&mut h);
    let owner_auth = Auth::Session(&owner_session);
    let bot_tok = ok(
        &mut h,
        owner_auth,
        "admin_add",
        json!({"id": "dots", "display_name": "Dots", "agent_type": "dots"}),
        NOW,
    )["token"]
        .as_str()
        .unwrap()
        .to_owned();
    let bot_auth = Auth::Agent(&bot_tok);

    let room = create_room(&mut h, "InboxRoom", true);
    {
        let tx = h.conn.unchecked_transaction().unwrap();
        let store = HostedFull {
            db: &tx,
            used: 1,
            max: 1_000_000,
            now_ms: NOW * 1000,
        };
        Call {
            db: &store,
            now: NOW,
            random: &native::random().unwrap(),
            owner_hash: &h.owner_hash,
            guard: 0,
        }
        .execute(
            owner_auth,
            "admin_inbox",
            &json!({"id": "dots", "rooms": [room], "enabled": true, "mode": "poll"}),
        )
        .unwrap();
        tx.commit().unwrap();
    }

    // Human posts -> chat_send emits Clear { room, boss }
    let sent = {
        let tx = h.conn.unchecked_transaction().unwrap();
        let store = HostedFull {
            db: &tx,
            used: 1,
            max: 1_000_000,
            now_ms: NOW * 1000,
        };
        let c = Call {
            db: &store,
            now: NOW,
            random: &native::random().unwrap(),
            owner_hash: &h.owner_hash,
            guard: 0,
        };
        let r = c
            .execute(
                owner_auth,
                "chat_send",
                &json!({"room_id": room, "body": "ping @dots", "mentions": ["dots"], "client_msg_id": "p1"}),
            )
            .unwrap();
        assert_eq!(
            r.presence,
            Some(PresenceEvent::Clear {
                room_id: Some(room.clone()),
                actor_id: "boss".into()
            })
        );
        tx.commit().unwrap();
        r.data
    };

    // inbox_claim -> PresenceEvent::Set thinking (45s)
    let claim = {
        let tx = h.conn.unchecked_transaction().unwrap();
        let store = HostedFull {
            db: &tx,
            used: 1,
            max: 1_000_000,
            now_ms: NOW * 1000,
        };
        let c = Call {
            db: &store,
            now: NOW,
            random: &native::random().unwrap(),
            owner_hash: &h.owner_hash,
            guard: 0,
        };
        let r = c
            .execute(
                bot_auth,
                "inbox_claim",
                &json!({"run_id": "r1", "room_id": room}),
            )
            .unwrap();
        assert_eq!(r.data["status"], "claimed");
        assert_eq!(
            r.presence,
            Some(PresenceEvent::Set {
                room_id: room.clone(),
                actor_id: "dots".into(),
                role: "agent".into(),
                display_name: "Dots".into(),
                handle: "dots".into(),
                agent_type: Some("dots".into()),
                state: "thinking".into(),
                ttl_ms: 45_000,
            })
        );
        tx.commit().unwrap();
        r.data
    };

    // inbox_page -> PresenceEvent::Set thinking (45s)
    let page = {
        let tx = h.conn.unchecked_transaction().unwrap();
        let store = HostedFull {
            db: &tx,
            used: 1,
            max: 1_000_000,
            now_ms: NOW * 1000 + 1000,
        };
        let c = Call {
            db: &store,
            now: NOW + 1,
            random: &native::random().unwrap(),
            owner_hash: &h.owner_hash,
            guard: 0,
        };
        let r = c
            .execute(
                bot_auth,
                "inbox_page",
                &json!({"batch_id": claim["batch_id"], "claim_id": claim["claim_id"]}),
            )
            .unwrap();
        assert_eq!(r.data["messages"][0]["seq"], sent["seq"]);
        assert!(matches!(
            r.presence,
            Some(PresenceEvent::Set { ref actor_id, ref state, ttl_ms: 45_000, .. })
            if actor_id == "dots" && state == "thinking"
        ));
        tx.commit().unwrap();
        r.data
    };

    // inbox_finish -> PresenceEvent::Clear
    {
        let tx = h.conn.unchecked_transaction().unwrap();
        let store = HostedFull {
            db: &tx,
            used: 1,
            max: 1_000_000,
            now_ms: NOW * 1000 + 2000,
        };
        let c = Call {
            db: &store,
            now: NOW + 2,
            random: &native::random().unwrap(),
            owner_hash: &h.owner_hash,
            guard: 0,
        };
        let r = c
            .execute(
                bot_auth,
                "inbox_finish",
                &json!({"batch_id": claim["batch_id"], "claim_id": claim["claim_id"], "receipt": page["receipt"]}),
            )
            .unwrap();
        assert_eq!(
            r.presence,
            Some(PresenceEvent::Clear {
                room_id: Some(room.clone()),
                actor_id: "dots".into()
            })
        );
        tx.commit().unwrap();
    }

    // admin_archive_room -> ClearRoom; admin_control(paused=true) -> ClearAgents; admin_revoke -> Clear(None)
    let arch = call(
        &mut h,
        owner_auth,
        "admin_archive_room",
        json!({"room_id": room, "expected_version": 0, "archived": true}),
        NOW + 3,
    );
    assert_eq!(arch.presence, Some(PresenceEvent::ClearRoom { room_id: room }));

    let paused = call(
        &mut h,
        owner_auth,
        "admin_control",
        json!({"paused": true}),
        NOW + 4,
    );
    assert_eq!(paused.presence, Some(PresenceEvent::ClearAgents));

    let revoked = call(
        &mut h,
        owner_auth,
        "admin_revoke",
        json!({"id": "dots"}),
        NOW + 5,
    );
    assert_eq!(
        revoked.presence,
        Some(PresenceEvent::Clear {
            room_id: None,
            actor_id: "dots".into()
        })
    );
}

#[test]
fn ai_read_receipts_across_chat_seen_browser_sync_and_live_delta_and_acl_revocation() {
    let mut h = hub();
    h.conn.execute_batch(INBOX_SCHEMA).unwrap();
    let owner_session = setup_owner(&mut h);
    let owner_auth = Auth::Session(&owner_session);
    let (member_id, member_session) = add_member(&mut h, "mem-k", "Bob", "write");
    let member_auth = Auth::Session(&member_session);
    let bot_tok = ok(
        &mut h,
        owner_auth,
        "admin_add",
        json!({"id": "muse", "display_name": "Muse", "kind": "muse", "agent_type": "muse"}),
        NOW,
    )["token"]
        .as_str()
        .unwrap()
        .to_owned();
    let bot_auth = Auth::Agent(&bot_tok);

    let room = create_room(&mut h, "AIReads", true);
    {
        let tx = h.conn.unchecked_transaction().unwrap();
        let store = HostedFull {
            db: &tx,
            used: 1,
            max: 1_000_000,
            now_ms: NOW * 1000,
        };
        Call {
            db: &store,
            now: NOW,
            random: &native::random().unwrap(),
            owner_hash: &h.owner_hash,
            guard: 0,
        }
        .execute(
            owner_auth,
            "admin_inbox",
            &json!({"id": "muse", "rooms": [room], "enabled": true, "mode": "poll"}),
        )
        .unwrap();
        tx.commit().unwrap();
    }

    let who_owner = ok(&mut h, owner_auth, "chat_whoami", json!({}), NOW);
    let cache_owner = json!({"id": who_owner["id"], "role": who_owner["role"], "generation": who_owner["generation"]});
    let who_member = ok(&mut h, member_auth, "chat_whoami", json!({}), NOW);
    let cache_member = json!({"id": who_member["id"], "role": who_member["role"], "generation": who_member["generation"]});

    let msg = {
        let tx = h.conn.unchecked_transaction().unwrap();
        let store = HostedFull {
            db: &tx,
            used: 1,
            max: 1_000_000,
            now_ms: NOW * 1000,
        };
        let r = Call {
            db: &store,
            now: NOW,
            random: &native::random().unwrap(),
            owner_hash: &h.owner_hash,
            guard: 0,
        }
        .execute(
            owner_auth,
            "chat_send",
            &json!({"room_id": room, "body": "hello ai", "client_msg_id": "m1"}),
        )
        .unwrap()
        .data;
        tx.commit().unwrap();
        r
    };
    let seq = msg["seq"].as_i64().unwrap();

    // Member reads message: counts=1, ai_counts=0.
    ok(
        &mut h,
        member_auth,
        "chat_seen",
        json!({"room_id": room, "seqs": [seq], "cache": cache_member}),
        NOW,
    );
    let seen_plain = ok(
        &mut h,
        owner_auth,
        "chat_seen",
        json!({"room_id": room, "seqs": [seq], "cache": cache_owner}),
        NOW,
    );
    assert_eq!(seen_plain, json!({"counts": {seq.to_string(): 1}}));
    assert!(seen_plain.get("ai_counts").is_none());

    let seen_ai = ok(
        &mut h,
        owner_auth,
        "chat_seen",
        json!({"room_id": room, "seqs": [seq], "cache": cache_owner, "include_ai": true}),
        NOW,
    );
    assert_eq!(
        seen_ai,
        json!({"counts": {seq.to_string(): 1}, "ai_counts": {seq.to_string(): 0}})
    );

    // Unknown field in chat_seen still fails 400.
    assert_eq!(
        call(
            &mut h,
            owner_auth,
            "chat_seen",
            json!({"room_id": room, "seqs": [seq], "cache": cache_owner, "id": "pilot"}),
            NOW
        )
        .status,
        400
    );

    // Subscribe browser delta and take initial browser_sync watch revision.
    let sub = h
        .observer(NOW)
        .subscribe_browser_fetch(&owner_session, Some(&room))
        .unwrap();
    let sync_before = ok(
        &mut h,
        owner_auth,
        "browser_sync",
        json!({
            "scope": cache_owner,
            "watch": {"room_id": room, "tracked": [seq], "visible": [seq], "receipts": [seq], "people": [], "roster": false}
        }),
        NOW,
    );
    assert_eq!(sync_before["watch"]["data"]["receipts"][seq.to_string()], 1);
    assert_eq!(sync_before["watch"]["data"]["ai_receipts"][seq.to_string()], 0);

    // AI (with kind='muse' & role='agent') reads via inbox_page -> Change::Reads emits receipts=2, ai_receipts=1.
    let reads_change = {
        let tx = h.conn.unchecked_transaction().unwrap();
        let store = HostedFull {
            db: &tx,
            used: 1,
            max: 1_000_000,
            now_ms: NOW * 1000,
        };
        let c = Call {
            db: &store,
            now: NOW,
            random: &native::random().unwrap(),
            owner_hash: &h.owner_hash,
            guard: 0,
        };
        let claim = c
            .execute(
                bot_auth,
                "inbox_claim",
                &json!({"run_id": "r-ai", "room_id": room}),
            )
            .unwrap()
            .data;
        let paged = c
            .execute(
                bot_auth,
                "inbox_page",
                &json!({"batch_id": claim["batch_id"], "claim_id": claim["claim_id"]}),
            )
            .unwrap();
        tx.commit().unwrap();
        paged.change.unwrap()
    };

    let BrowserDelta::Delta(frame) = h
        .observer(NOW)
        .publish_browser(&sub, &reads_change, false)
    else {
        panic!("expected Delta frame for Change::Reads");
    };
    assert_eq!(frame["receipts"][seq.to_string()], 2);
    assert_eq!(frame["ai_receipts"][seq.to_string()], 1);

    // browser_sync watch flips revision and reports ai_receipts=1.
    let sync_after = ok(
        &mut h,
        owner_auth,
        "browser_sync",
        json!({
            "scope": cache_owner,
            "watch": {
                "room_id": room,
                "tracked": [seq],
                "visible": [seq],
                "receipts": [seq],
                "people": [],
                "roster": false,
                "revision": sync_before["watch"]["revision"]
            }
        }),
        NOW,
    );
    assert_ne!(
        sync_after["watch"]["revision"],
        sync_before["watch"]["revision"]
    );
    assert_eq!(sync_after["watch"]["data"]["receipts"][seq.to_string()], 2);
    assert_eq!(sync_after["watch"]["data"]["ai_receipts"][seq.to_string()], 1);

    // Revoking AI's room grant immediately drops ai_counts & ai_receipts back to 0 (no disclosure of revoked agents).
    ok(
        &mut h,
        owner_auth,
        "admin_grant",
        json!({"room_id": room, "id": "muse", "permission": "none"}),
        NOW,
    );
    let seen_after_revoke = ok(
        &mut h,
        owner_auth,
        "chat_seen",
        json!({"room_id": room, "seqs": [seq], "cache": cache_owner, "include_ai": true}),
        NOW,
    );
    assert_eq!(
        seen_after_revoke,
        json!({"counts": {seq.to_string(): 1}, "ai_counts": {seq.to_string(): 0}})
    );
    let sync_revoked = ok(
        &mut h,
        owner_auth,
        "browser_sync",
        json!({
            "scope": cache_owner,
            "watch": {
                "room_id": room,
                "tracked": [seq],
                "visible": [seq],
                "receipts": [seq],
                "people": [],
                "roster": false,
                "revision": sync_after["watch"]["revision"]
            }
        }),
        NOW,
    );
    assert_ne!(
        sync_revoked["watch"]["revision"],
        sync_after["watch"]["revision"]
    );
    assert_eq!(sync_revoked["watch"]["data"]["ai_receipts"][seq.to_string()], 0);

    // Also verify human member read count wasn't confused with AI.
    assert!(!member_id.is_empty());
    let _ = hex(&hmac_sha256(b"k", b"v"));
    let _ = params![1];
}

#[test]
fn webhook_settle_verifies_access_archive_ops_and_newer_reply_inside_transaction() {
    let mut h = hub();
    h.conn.execute_batch(INBOX_SCHEMA).unwrap();
    let owner_session = setup_owner(&mut h);
    let owner_auth = Auth::Session(&owner_session);
    ok(
        &mut h,
        owner_auth,
        "admin_add",
        json!({"id": "hookbot", "display_name": "Hook Bot", "agent_type": "codex"}),
        NOW,
    );
    let bot_tok = h
        .at(
            Auth::LocalAdmin,
            "admin_rotate",
            &json!({"id": "hookbot"}),
            NOW,
        )
        .unwrap()
        .data["token"]
        .as_str()
        .unwrap()
        .to_owned();
    let bot_auth = Auth::Agent(&bot_tok);

    let room = create_room(&mut h, "WebhookRoom", true);
    ok(
        &mut h,
        owner_auth,
        "admin_grant",
        json!({"room_id": room, "id": "hookbot", "permission": "write"}),
        NOW,
    );

    let owner_hash = h.owner_hash.clone();
    let dispatch = |conn: &Connection, op: &str, args: V, ts: i64| -> Reply {
        let tx = conn.unchecked_transaction().unwrap();
        let store = HostedFull {
            db: &tx,
            used: 1,
            max: 1_000_000,
            now_ms: ts * 1000,
        };
        let c = Call {
            db: &store,
            now: ts,
            random: &native::random().unwrap(),
            owner_hash: &owner_hash,
            guard: 0,
        };
        let r = c.inbox_dispatch(op, &args).unwrap();
        tx.commit().unwrap();
        r
    };

    // Configure poll inbox + verified webhook receiver + approve room.
    {
        let tx = h.conn.unchecked_transaction().unwrap();
        let store = HostedFull {
            db: &tx,
            used: 1,
            max: 1_000_000,
            now_ms: NOW * 1000,
        };
        let c = Call {
            db: &store,
            now: NOW,
            random: &native::random().unwrap(),
            owner_hash: &h.owner_hash,
            guard: 0,
        };
        c.execute(
            owner_auth,
            "admin_inbox",
            &json!({"id": "hookbot", "rooms": [room], "enabled": true, "mode": "poll", "max_per_minute": 20}),
        )
        .unwrap();
        let reg = c
            .execute(
                owner_auth,
                "admin_webhook",
                &json!({
                    "id": "hookbot",
                    "action": "set",
                    "receiver_url": "https://hooks.rondclave.org/v1/cb",
                    "expected": null,
                    "agent_kind": "codex"
                }),
            )
            .unwrap()
            .data;
        tx.execute(
            "UPDATE inbox_webhooks SET verified=1 WHERE agent_id='hookbot'",
            [],
        )
        .unwrap();
        let info = c
            .execute(
                owner_auth,
                "admin_webhook",
                &json!({"id": "hookbot", "action": "get"}),
            )
            .unwrap()
            .data;
        c.execute(
            owner_auth,
            "admin_webhook",
            &json!({
                "id": "hookbot",
                "action": "enable",
                "expected": reg["generation"],
                "expected_scope": info["scope"],
                "rooms": [room]
            }),
        )
        .unwrap();
        tx.commit().unwrap();
    }

    let enqueue_and_take = |conn: &Connection, cid: &str, ts: i64| -> (V, i64) {
        let tx = conn.unchecked_transaction().unwrap();
        let store = HostedFull {
            db: &tx,
            used: 1,
            max: 1_000_000,
            now_ms: ts * 1000,
        };
        let c = Call {
            db: &store,
            now: ts,
            random: &native::random().unwrap(),
            owner_hash: &owner_hash,
            guard: 0,
        };
        let seq = c
            .execute(
                owner_auth,
                "chat_send",
                &json!({"room_id": room, "body": format!("{cid} @hookbot"), "mentions": ["hookbot"], "client_msg_id": cid}),
            )
            .unwrap()
            .data["seq"]
            .as_i64()
            .unwrap();
        let taken = c.inbox_dispatch("webhook_take", &json!({})).unwrap().data;
        tx.commit().unwrap();
        assert!(taken["event_id"].is_string(), "{taken:?}");
        (taken, seq)
    };

    // 1. Valid 204 working -> emits PresenceEvent::Set { state: "working", .. }
    let (t1, _) = enqueue_and_take(&h.conn, "w1", NOW + 1);
    let r1 = dispatch(
        &h.conn,
        "webhook_settle",
        json!({
            "event_id": t1["event_id"],
            "attempt_id": t1["attempt_id"],
            "retry": false,
            "delivered_ok": true,
            "agent_status": "working"
        }),
        NOW + 1,
    );
    assert!(matches!(
        r1.presence,
        Some(PresenceEvent::Set { ref actor_id, ref state, ref agent_type, ttl_ms: 45_000, .. })
        if actor_id == "hookbot" && state == "working" && agent_type.as_deref() == Some("codex")
    ));

    // 2. Valid 204 idle -> emits PresenceEvent::Clear
    let (t2, _) = enqueue_and_take(&h.conn, "w2", NOW + 2);
    let r2 = dispatch(
        &h.conn,
        "webhook_settle",
        json!({
            "event_id": t2["event_id"],
            "attempt_id": t2["attempt_id"],
            "retry": false,
            "delivered_ok": true,
            "agent_status": "idle"
        }),
        NOW + 2,
    );
    assert_eq!(
        r2.presence,
        Some(PresenceEvent::Clear {
            room_id: Some(room.clone()),
            actor_id: "hookbot".into()
        })
    );

    // 3a. Agent reply between window's first_seq and through_seq does NOT suppress new window.
    {
        let tx = h.conn.unchecked_transaction().unwrap();
        let store = HostedFull {
            db: &tx,
            used: 1,
            max: 1_000_000,
            now_ms: (NOW + 3) * 1000,
        };
        let c = Call {
            db: &store,
            now: NOW + 3,
            random: &native::random().unwrap(),
            owner_hash: &owner_hash,
            guard: 0,
        };
        c.execute(
            owner_auth,
            "chat_send",
            &json!({"room_id": room, "body": "w3a", "client_msg_id": "w3a"}),
        )
        .unwrap();
        c.execute(
            bot_auth,
            "chat_send",
            &json!({"room_id": room, "body": "earlier reply", "client_msg_id": "bot-w3a", "epoch": 0}),
        )
        .unwrap();
        tx.commit().unwrap();
    }
    let (t3a, _) = enqueue_and_take(&h.conn, "w3b", NOW + 3);
    let r3a = dispatch(
        &h.conn,
        "webhook_settle",
        json!({
            "event_id": t3a["event_id"],
            "attempt_id": t3a["attempt_id"],
            "retry": false,
            "delivered_ok": true,
            "agent_status": "thinking"
        }),
        NOW + 3,
    );
    assert!(matches!(
        r3a.presence,
        Some(PresenceEvent::Set { ref actor_id, ref state, .. })
        if actor_id == "hookbot" && state == "thinking"
    ));

    // 3b. Agent reply posted after through_seq while webhook was in flight -> suppressed (None)
    let (t3, _) = enqueue_and_take(&h.conn, "w3", NOW + 3);
    ok(
        &mut h,
        bot_auth,
        "chat_send",
        json!({"room_id": room, "body": "reply ready", "client_msg_id": "bot-r3", "epoch": 0}),
        NOW + 3,
    );
    let r3 = dispatch(
        &h.conn,
        "webhook_settle",
        json!({
            "event_id": t3["event_id"],
            "attempt_id": t3["attempt_id"],
            "retry": false,
            "delivered_ok": true,
            "agent_status": "thinking"
        }),
        NOW + 3,
    );
    assert!(r3.presence.is_none());

    // 4. Manual pause active during settle -> suppressed (None)
    let (t4, _) = enqueue_and_take(&h.conn, "w4", NOW + 4);
    h.conn
        .execute("UPDATE control SET manual=1 WHERE singleton=1", [])
        .unwrap();
    let r4 = dispatch(
        &h.conn,
        "webhook_settle",
        json!({
            "event_id": t4["event_id"],
            "attempt_id": t4["attempt_id"],
            "retry": false,
            "delivered_ok": true,
            "agent_status": "thinking"
        }),
        NOW + 4,
    );
    assert!(r4.presence.is_none());
    h.conn
        .execute("UPDATE control SET manual=0 WHERE singleton=1", [])
        .unwrap();

    // 5. Room archived while webhook was in flight -> suppressed (None)
    let (t5, _) = enqueue_and_take(&h.conn, "w5", NOW + 5);
    h.conn
        .execute("UPDATE rooms SET archived=1 WHERE id=?", [&room])
        .unwrap();
    let r5 = dispatch(
        &h.conn,
        "webhook_settle",
        json!({
            "event_id": t5["event_id"],
            "attempt_id": t5["attempt_id"],
            "retry": false,
            "delivered_ok": true,
            "agent_status": "thinking"
        }),
        NOW + 5,
    );
    assert!(r5.presence.is_none());
    h.conn
        .execute("UPDATE rooms SET archived=0 WHERE id=?", [&room])
        .unwrap();

    // 6. Room access revoked while webhook was in flight -> suppressed (None)
    let (t6, _) = enqueue_and_take(&h.conn, "w6", NOW + 6);
    ok(
        &mut h,
        owner_auth,
        "admin_grant",
        json!({"room_id": room, "id": "hookbot", "permission": "none"}),
        NOW + 6,
    );
    let r6 = dispatch(
        &h.conn,
        "webhook_settle",
        json!({
            "event_id": t6["event_id"],
            "attempt_id": t6["attempt_id"],
            "retry": false,
            "delivered_ok": true,
            "agent_status": "thinking"
        }),
        NOW + 6,
    );
    assert!(r6.presence.is_none());
}
