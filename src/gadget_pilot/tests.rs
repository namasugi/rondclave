use super::*;
use rusqlite::Connection;
use std::path::Path;

const ROOM: &str = "00000000000000000000000000000001";
const OTHER: &str = "00000000000000000000000000000002";
const MARKER: &str = "Muse disposable proof";
const AGENT: &str = "muse-pilot-fixture";

struct Fixture(Connection);
impl Store for Fixture {
    fn inbox_host(&self) -> Option<InboxHost> {
        Some(InboxHost {
            now_ms: 1_000_000,
            dispatch_available: true,
            webhook_available: false,
            wait_deadline_ms: None,
        })
    }
    fn query(&self, sql: &str, args: V) -> Result<Vec<V>> {
        self.0.query(sql, args)
    }
}

fn setup() -> (Fixture, String, String, String, V) {
    let db = Fixture(native::open(Path::new(":memory:")).unwrap());
    db.0.execute_batch(INBOX_SCHEMA).unwrap();
    let owner = hash("synthetic owner");
    let session = hash("synthetic browser");
    db.0.execute_batch(
        "INSERT INTO passkeys(id,identity_id,user_id,credential,stamp,created_at)
        VALUES('p','boss','u','fixture','fixture',0);",
    )
    .unwrap();
    db.run(
        "INSERT INTO browser_sessions VALUES(?,'p',999,2000)",
        json!([sign(&owner, json!(["browser-session", session]))]),
    )
    .unwrap();
    for room in [ROOM, OTHER] {
        db.run(
            "INSERT INTO rooms(id,name,topic,created_by,created_at,client_room_id)
            VALUES(?,'Private','','boss',0,?)",
            json!([room, room]),
        )
        .unwrap();
        db.run("INSERT INTO room_policy VALUES(?,'private')", json!([room]))
            .unwrap();
    }
    let key = format!("mg1_{}", hash("ephemeral gadget fixture key"));
    let cfg = json!({"agent":AGENT,"room":ROOM,"key_hash":hash(&key),"marker_hash":hash(MARKER),
        "side_chat_hash":hash("synthetic side chat"),"issued":990,"expires":1050});
    (db, owner, session, key, cfg)
}

#[test]
fn pin_only_the_new_owner_mention_and_ack_one_attempt() {
    let (db, owner, session, key, cfg) = setup();
    let at = |label: &str, now: i64, f: &dyn Fn(Call<'_>) -> Result<Reply>| {
        db.0.execute_batch("BEGIN").unwrap();
        let entropy = hash(label);
        let result = f(Call {
            db: &db,
            now,
            owner_hash: &owner,
            random: &entropy,
            guard: 0,
        });
        db.0.execute_batch(if result.is_ok() { "COMMIT" } else { "ROLLBACK" })
            .unwrap();
        result
    };
    fn msg(room: &str, id: &str, mentions: V) -> V {
        json!({"room_id":room,"body":MARKER,"client_msg_id":id,"mentions":mentions,"epoch":0})
    }
    let put = |label: &str, a: &V| {
        at(label, 1000, &|c| {
            c.execute(Auth::LocalAdmin, "chat_send", a)
        })
        .unwrap()
        .data
    };
    put("older", &msg(ROOM, "older", json!([])));
    assert_eq!(
        at("owner setup shell", 1000, &|c| c.gadget_shell(
            &cfg,
            &session,
            &json!({})
        ))
        .unwrap()
        .data,
        json!({"ready":true})
    );
    assert!(at("anonymous setup shell", 1000, &|c| c.gadget_shell(
        &cfg,
        "invalid",
        &json!({})
    ))
    .is_err());
    assert!(at("unknown", 1000, &|c| c.gadget_prepare(
        &cfg,
        "invalid",
        &json!({})
    ))
    .is_err());
    assert!(at("wrong room", 1000, &|c| c.gadget_prepare(
        &cfg,
        &session,
        &json!({"room":OTHER})
    ))
    .is_err());
    for label in ["prepare", "retry"] {
        assert_eq!(
            at(label, 1000, &|c| c.gadget_prepare(
                &cfg,
                &session,
                &json!({})
            ))
            .unwrap()
            .data["prepared"],
            true
        );
    }
    let scopes=db.query("SELECT a.room_id,a.permission,i.token_hash FROM room_access a JOIN identities i ON i.id=a.viewer
      WHERE viewer=?",json!([AGENT])).unwrap();
    assert_eq!(
        scopes,
        vec![json!({"room_id":ROOM,"permission":"read","token_hash":null})]
    );
    put("foreign", &msg(OTHER, "other", json!([])));
    assert!(at("no schedule", 1000, &|c| c.gadget_schedule(&cfg, true))
        .unwrap()
        .data
        .is_null());
    let synthetic = put("new", &msg(ROOM, "new", json!([AGENT])));
    let event = at("take", 1000, &|c| c.gadget_schedule(&cfg, true))
        .unwrap()
        .data;
    assert_eq!(event["type"], "inbox.ready");
    assert_eq!(event["agent_id"], AGENT);
    assert_eq!(event.as_object().unwrap().len(), 4);
    assert!(at("again", 1000, &|c| c.gadget_schedule(&cfg, true))
        .unwrap()
        .data
        .is_null());
    let input = json!({"batch_id":event["batch_id"],"run_id":"event"});
    assert_eq!(
        at("expiry", 1050, &|c| c
            .gadget_call(&cfg, &key, "claim", &input))
        .err()
        .unwrap()
        .0,
        "UNAUTHORIZED"
    );
    let claim = at("lease", 1000, &|c| {
        c.gadget_call(&cfg, &key, "claim", &input)
    })
    .unwrap()
    .data;
    let args = json!({"batch_id":event["batch_id"],"run_id":"event","claim_id":claim["claim_id"]});
    let page = at("page", 1000, &|c| c.gadget_call(&cfg, &key, "page", &args))
        .unwrap()
        .data;
    assert_eq!(
        page,
        json!({"status":"page","body":MARKER,"receipt":page["receipt"]})
    );
    // "authorize" cannot extend/replace an expired claim and cannot record reads.
    db.run(
        "UPDATE inbox_batches SET claim_until=1000000 WHERE batch_id=?",
        json!([event["batch_id"]]),
    )
    .unwrap();
    assert_eq!(
        at("expired compare", 1000, &|c| c.gadget_call(
            &cfg,
            &key,
            "authorize",
            &args
        ))
        .err()
        .unwrap()
        .0,
        "CONFLICT"
    );
    assert_eq!(
        db.one(
            "SELECT claim_until FROM inbox_batches WHERE batch_id=?",
            json!([event["batch_id"]])
        )
        .unwrap()["claim_until"],
        1000000
    );
    db.run(
        "UPDATE inbox_batches SET claim_until=1120000 WHERE batch_id=?",
        json!([event["batch_id"]]),
    )
    .unwrap();
    assert_eq!(
        at("same live claim", 1000, &|c| c.gadget_call(
            &cfg,
            &key,
            "authorize",
            &args
        ))
        .unwrap()
        .data["claim_id"],
        claim["claim_id"]
    );
    let mut finish = args.clone();
    finish["receipt"] = page["receipt"].clone();
    let mut reply = finish.clone();
    reply["reply"] = json!({"body":"denied"});
    assert_eq!(
        at("denied", 1000, &|c| c
            .gadget_call(&cfg, &key, "finish", &reply))
        .err()
        .unwrap()
        .0,
        "INVALID_INPUT"
    );
    for _ in 0..2 {
        assert_eq!(
            at("done", 1000, &|c| c
                .gadget_call(&cfg, &key, "finish", &finish))
            .unwrap()
            .data,
            json!({"status":"finished"})
        );
    }
    assert_eq!(
        db.query(
            "SELECT seq FROM message_reads WHERE viewer=?",
            json!([AGENT])
        )
        .unwrap(),
        vec![json!({"seq":synthetic["seq"]})]
    );
    at("revoke", 1000, &|c| {
        c.execute(
            Auth::LocalAdmin,
            "admin_grant",
            &json!({"id":AGENT,"room_id":ROOM,"permission":"none"}),
        )
    })
    .unwrap();
    at("restore", 1000, &|c| {
        c.execute(
            Auth::LocalAdmin,
            "admin_grant",
            &json!({"id":AGENT,"room_id":ROOM,"permission":"read"}),
        )
    })
    .unwrap();
    let current = at("status", 1000, &|c| {
        c.execute(Auth::LocalAdmin, "admin_inbox", &json!({"id":AGENT}))
    })
    .unwrap()
    .data;
    at("new channel",1000,&|c|c.execute(Auth::LocalAdmin,"admin_inbox",
        &json!({"id":AGENT,"enabled":true,"rooms":[ROOM],"mode":"poll","version":current["version"]}))).unwrap();
    assert_eq!(
        at("no reuse", 1000, &|c| c
            .gadget_call(&cfg, &key, "finish", &finish))
        .err()
        .unwrap()
        .0,
        "UNAUTHORIZED"
    );
    assert!(at("no new seat", 1000, &|c| c.gadget_prepare(
        &cfg,
        &session,
        &json!({})
    ))
    .is_err());
}

#[test]
fn ordinary_chat_does_not_wake_and_dedicated_agent_is_never_default_notify() {
    let (db, owner, session, _key, cfg) = setup();
    let entropy = hash("fixture entropy");
    let at = Call {
        db: &db,
        now: 1000,
        owner_hash: &owner,
        random: &entropy,
        guard: 0,
    };
    at.gadget_prepare(&cfg, &session, &json!({})).unwrap();
    at.execute(
        Auth::LocalAdmin,
        "chat_send",
        &json!({"room_id":ROOM,"body":MARKER,"client_msg_id":"not a mention","epoch":0}),
    )
    .unwrap();
    assert!(at.gadget_schedule(&cfg, true).unwrap().data.is_null());
    assert!(at
        .inbox_dispatch("take", &json!({}))
        .unwrap()
        .data
        .is_null());
}

#[test]
fn grant_or_mode_restore_on_same_channel_does_not_revive_pilot() {
    for edit_grant in [true, false] {
        let (db, owner, session, key, cfg) = setup();
        let context = |entropy: &str, f: &dyn Fn(Call<'_>) -> Result<Reply>| {
            let entropy = hash(entropy);
            f(Call {
                db: &db,
                now: 1000,
                owner_hash: &owner,
                random: &entropy,
                guard: 0,
            })
        };
        let prepared = context("owner prepare", &|c| {
            c.gadget_prepare(&cfg, &session, &json!({}))
        })
        .unwrap()
        .data;
        context("owner marker", &|c| {
            c.execute(Auth::LocalAdmin,"chat_send",&json!({
            "room_id":ROOM,"body":MARKER,"client_msg_id":"approved","mentions":[AGENT],"epoch":0,
        }))
        })
        .unwrap();
        let event = context("scheduled wake", &|c| c.gadget_schedule(&cfg, true))
            .unwrap()
            .data;
        assert_eq!(event["channel_id"], prepared["channel_id"]);
        let claim_args = json!({"run_id":"run","batch_id":event["batch_id"]});
        let claim = context("claim", &|c| {
            c.gadget_call(&cfg, &key, "claim", &claim_args)
        })
        .unwrap()
        .data;
        let lease =
            json!({"run_id":"run","batch_id":event["batch_id"],"claim_id":claim["claim_id"]});
        if edit_grant {
            for permission in ["write", "read"] {
                context(permission, &|c| {
                    c.execute(
                        Auth::LocalAdmin,
                        "admin_grant",
                        &json!({
                            "id":AGENT,"room_id":ROOM,"permission":permission,
                        }),
                    )
                })
                .unwrap();
            }
        } else {
            for mode in ["notify", "poll"] {
                context(mode, &|c| {
                    c.execute(
                        Auth::LocalAdmin,
                        "admin_inbox",
                        &json!({
                            "id":AGENT,"enabled":true,"rooms":[ROOM],"mode":mode,
                        }),
                    )
                })
                .unwrap();
            }
        }
        assert_eq!(
            db.one(
                "SELECT channel_id FROM inbox_channels WHERE agent_id=? AND room_id=?",
                json!([AGENT, ROOM])
            )
            .unwrap()["channel_id"],
            prepared["channel_id"]
        );
        assert_eq!(
            context("reader blocked", &|c| c
                .gadget_call(&cfg, &key, "page", &lease))
            .err()
            .unwrap()
            .0,
            "UNAUTHORIZED"
        );
        assert_eq!(
            context("claim blocked", &|c| c.gadget_call(
                &cfg,
                &key,
                "claim",
                &claim_args
            ))
            .err()
            .unwrap()
            .0,
            "UNAUTHORIZED"
        );
        assert!(context("prepare blocked", &|c| c.gadget_prepare(
            &cfg,
            &session,
            &json!({})
        ))
        .is_err());
        assert!(context("wake blocked", &|c| c.gadget_schedule(&cfg, true))
            .unwrap()
            .data
            .is_null());
    }
}
