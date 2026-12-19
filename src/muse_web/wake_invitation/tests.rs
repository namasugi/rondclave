use super::*;
use rusqlite::Connection;
use std::path::Path;

const ROOM: &str = "00000000000000000000000000000001";
const OTHER: &str = "00000000000000000000000000000002";
const NEW: &str = "00000000000000000000000000000003";
const LATER: &str = "00000000000000000000000000000004";
const AGENT: &str = "product-muse";
const ORIGIN: &str = "https://chat.fixture.invalid";

struct Fixture(Connection);
impl Store for Fixture {
    fn inbox_host(&self) -> Option<InboxHost> {
        Some(InboxHost {
            now_ms: 1_000_000,
            dispatch_available: false,
            webhook_available: false,
            wait_deadline_ms: None,
        })
    }
    fn query(&self, sql: &str, args: V) -> Result<Vec<V>> {
        self.0.query(sql, args)
    }
}

fn setup() -> (Fixture, String, String) {
    let db = Fixture(native::open(Path::new(":memory:")).unwrap());
    db.0.execute_batch(INBOX_SCHEMA).unwrap();
    db.0.execute_batch(include_str!("../../muse_wake_invite_triggers.sql"))
        .unwrap();
    let owner = hash("owner fixture");
    let session = hash("owner browser fixture");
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
    db.run(
        "INSERT INTO identities(id,display_name,role,kind,created_at,token_hash)
        VALUES(?,'Muse','agent','muse',0,'ordinary-key-hash')",
        json!([AGENT]),
    )
    .unwrap();
    db.run(
        "INSERT INTO membership(id,role,permission,since_seq) VALUES(?,'agent','read',0)",
        json!([AGENT]),
    )
    .unwrap();
    db.run(
        "INSERT INTO inbox_agents VALUES(?,'r',0,'poll',3)",
        json!([AGENT]),
    )
    .unwrap();
    db.run(
        "INSERT INTO muse_services VALUES(?,'v2-key-hash','ordinary-key-hash',?,NULL,2000,'v2')",
        json!([AGENT, ORIGIN]),
    )
    .unwrap();
    for room in [ROOM, OTHER, NEW, LATER] {
        db.run(
            "INSERT INTO rooms(id,name,topic,created_by,created_at,client_room_id)
            VALUES(?,'Private','','boss',0,?)",
            json!([room, room]),
        )
        .unwrap();
        db.run("INSERT INTO room_policy VALUES(?,'private')", json!([room]))
            .unwrap();
    }
    for (i, room) in [ROOM, OTHER].iter().enumerate() {
        db.run(
            "INSERT INTO room_grants VALUES(?,?,'read',0)",
            json!([room, AGENT]),
        )
        .unwrap();
        let channel = hash(&format!("channel/{i}"));
        let chat = hash(&format!("chat/{i}"));
        db.run(
            "INSERT INTO inbox_channels(channel_id,agent_id,room_id) VALUES(?,?,?)",
            json!([channel, AGENT, room]),
        )
        .unwrap();
        db.run(
            "INSERT INTO muse_service_routes VALUES(?,?,?,'old-approval','read',0)",
            json!([channel, AGENT, chat]),
        )
        .unwrap();
    }
    (db, owner, session)
}

#[test]
fn only_explicit_invitation_reuses_a_proven_room_and_revocation_is_individual() {
    let (db, owner, session) = setup();
    let digest = hash("dedicated launcher digest");
    let p = InstallScope {
        agent: AGENT,
        origin: ORIGIN,
        digest: &digest,
        provision_enabled: false,
    };
    let at = |label: &str, f: &dyn Fn(Call<'_>) -> Result<Reply>| {
        db.0.execute_batch("BEGIN").unwrap();
        let entropy = hash(label);
        let result = f(Call {
            db: &db,
            now: 1000,
            owner_hash: &owner,
            random: &entropy,
            guard: 0,
        });
        db.0.execute_batch(if result.is_ok() { "COMMIT" } else { "ROLLBACK" })
            .unwrap();
        result
    };
    let (channel, chat) = (hash("channel/0"), hash("chat/0"));
    let (other_channel, other_chat) = (hash("channel/1"), hash("chat/1"));
    assert!(at("no install", &|c| c
        .product_muse_pin(&p, &channel, &chat)
        .map(Reply::ok))
    .is_err());
    assert!(at("no session", &|c| c.product_muse_install(&p, "malformed")).is_err());
    db.run("UPDATE muse_services SET room_cap=?", json!([ROOM]))
        .unwrap();
    assert!(at("old capped v2", &|c| c.product_muse_install(&p, &session)).is_err());
    db.run("UPDATE muse_services SET room_cap=NULL", json!([]))
        .unwrap();
    assert_eq!(
        at("new installation", &|c| c
            .product_muse_install(&p, &session))
        .unwrap()
        .data,
        json!({"registered":true})
    );
    assert!(at("old generic invite", &|c| c
        .product_muse_pin(&p, &channel, &chat)
        .map(Reply::ok))
    .is_err());
    let invite = |room, p| json!({"room_id":room,"permission":"read","expected_permission":p});
    assert_eq!(
        at("qualified invitation", &|c| c.product_muse_invite(
            &p,
            &session,
            &invite(ROOM, "read")
        ))
        .unwrap()
        .data,
        json!({"invited":true,"mapping_pending":false})
    );
    assert!(at("mismatch", &|c| c
        .product_muse_pin(&p, &channel, &other_chat)
        .map(Reply::ok))
    .is_err());
    assert_eq!(
        at("positive", &|c| c
            .product_muse_pin(&p, &channel, &chat)
            .map(Reply::ok))
        .unwrap()
        .data["room_id"],
        ROOM
    );
    assert!(at("neighbor not implicitly granted", &|c| c
        .product_muse_pin(&p, &other_channel, &other_chat)
        .map(Reply::ok))
    .is_err());
    at("invite neighbor", &|c| {
        c.product_muse_invite(&p, &session, &invite(OTHER, "read"))
    })
    .unwrap();
    db.run(
        "UPDATE room_grants SET permission='none' WHERE room_id=? AND id=?",
        json!([ROOM, AGENT]),
    )
    .unwrap();
    assert!(at("revoked", &|c| c
        .product_muse_pin(&p, &channel, &chat)
        .map(Reply::ok))
    .is_err());
    assert!(at("neighbor survives", &|c| c
        .product_muse_pin(&p, &other_channel, &other_chat)
        .map(Reply::ok))
    .is_ok());
    db.run(
        "UPDATE room_grants SET permission='read' WHERE room_id=? AND id=?",
        json!([ROOM, AGENT]),
    )
    .unwrap();
    assert!(at("plain regrant does not revive", &|c| c
        .product_muse_pin(&p, &channel, &chat)
        .map(Reply::ok))
    .is_err());
    assert_eq!(
        at("pending new room", &|c| c.product_muse_invite(
            &p,
            &session,
            &invite(NEW, "none")
        ))
        .unwrap()
        .data,
        json!({"invited":true,"mapping_pending":true})
    );
    assert!(db
        .query("SELECT * FROM inbox_channels WHERE room_id=?", json!([NEW]))
        .unwrap()
        .is_empty());
    let pending = db
        .one(
            "SELECT generation FROM muse_wake_room_invites WHERE agent_id=? AND room_id=?",
            json!([AGENT, NEW]),
        )
        .unwrap()["generation"]
        .clone();
    let cancel_reply = at("cancel new", &|c| c.product_muse_cancel(
        &p,
        &session,
        &json!({"room_id":NEW,"invite_id":pending})
    ))
    .unwrap();
    assert_eq!(cancel_reply.data, json!({"invited":false}));
    assert_eq!(
        cancel_reply.presence,
        Some(live::PresenceEvent::Clear {
            room_id: Some(NEW.into()),
            actor_id: AGENT.into(),
        })
    );
    assert_eq!(
        db.one(
            "SELECT permission FROM room_grants WHERE room_id=?",
            json!([NEW])
        )
        .unwrap()["permission"],
        "none"
    );

    let unbound = at("second pending room", &|c| {
        c.product_muse_invite(&p, &session, &invite(LATER, "none"))
    })
    .unwrap()
    .data;
    assert_eq!(unbound, json!({"invited":true,"mapping_pending":true}));
    let status = at("V2 list", &|c| {
        c.muse_service_admin(
            Some(Target {
                agent: AGENT,
                room: None,
            }),
            ORIGIN,
            &session,
            "status",
            &json!({}),
        )
    })
    .unwrap()
    .data;
    let later_chat = "23c34662-88f4-4942-8329-e18ec2d4a344";
    at("owner binds exact newly invited room via V2", &|c| {
        c.muse_service_admin(
            Some(Target {
                agent: AGENT,
                room: None,
            }),
            ORIGIN,
            &session,
            "bind",
            &json!({"expected_version":status["version"],"room_id":LATER,
            "chat_id":later_chat,"subscribe":true}),
        )
    })
    .unwrap();
    let linked = db
        .one(
            "SELECT channel_id FROM muse_wake_room_invites WHERE agent_id=? AND room_id=?",
            json!([AGENT, LATER]),
        )
        .unwrap();
    let channel = text(&linked, "channel_id", 64).unwrap();
    let expected = hash(later_chat);
    assert_eq!(
        at("pending became exact mapped", &|c| c
            .product_muse_pin(&p, channel, &expected)
            .map(Reply::ok))
        .unwrap()
        .data["room_id"],
        LATER
    );
    assert!(at("other thread cannot receive newly linked room", &|c| c
        .product_muse_pin(&p, channel, &chat)
        .map(Reply::ok))
    .is_err());
    assert!(at("neighbor still current", &|c| c
        .product_muse_pin(&p, &other_channel, &other_chat)
        .map(Reply::ok))
    .is_ok());
}

#[test]
fn lazy_sidechat_reserves_once_and_retires_after_ticket_boundary() {
    let (db, owner, session) = setup();
    let digest = hash("test launcher");
    let cfg = InstallScope {
        agent: AGENT,
        origin: ORIGIN,
        digest: &digest,
        provision_enabled: true,
    };
    let phase = |label: &str, now: i64, f: &dyn Fn(Call<'_>) -> Result<Reply>| {
        db.0.execute_batch("BEGIN").unwrap();
        let entropy = hash(label);
        let value = f(Call {
            db: &db,
            now,
            owner_hash: &owner,
            random: &entropy,
            guard: 0,
        });
        db.0.execute_batch(if value.is_ok() { "COMMIT" } else { "ROLLBACK" })
            .unwrap();
        value
    };
    phase("new app", 1000, &|c| c.product_muse_install(&cfg, &session)).unwrap();
    let room = "00000000000000000000000000000005";
    db.run(
        "INSERT INTO rooms(id,name,topic,created_by,created_at,client_room_id)
        VALUES(?,'Fresh','','boss',1001,?)",
        json!([room, room]),
    )
    .unwrap();
    db.run("INSERT INTO room_policy VALUES(?,'private')", json!([room]))
        .unwrap();
    phase("invite genuinely new", 1002, &|c| {
        c.product_muse_invite(
            &cfg,
            &session,
            &json!({"room_id":room,"permission":"read","expected_permission":"none"}),
        )
    })
    .unwrap();
    assert_eq!(
        phase("no post", 1002, &|c| c.product_provision_jobs(&cfg))
            .unwrap()
            .data,
        json!({"jobs":[]})
    );
    phase("ordinary mention",1002,&|c|c.execute(Auth::LocalAdmin,"chat_send",&json!({
        "room_id":room,"client_msg_id":"start","body":"Useful first message","mentions":[AGENT],"epoch":0
    }))).unwrap();
    let id = phase("list pending", 1002, &|c| c.product_provision_jobs(&cfg))
        .unwrap()
        .data["jobs"][0]["invite_id"]
        .clone();
    let claim = phase("fresh claim", 1002, &|c| {
        c.product_provision_claim(&cfg, &json!({"invite_id":id}))
    })
    .unwrap()
    .data;
    let ticket = text(&claim, "ticket", 180).unwrap();
    let a =
        json!({"invite_id":id,"attempt_id":claim["attempt_id"],"session_id":claim["session_id"]});
    assert!(phase("other lease refused", 1002, &|c| c
        .product_provision_claim(&cfg, &json!({"invite_id":id})))
    .is_err());
    assert!(phase("premature receipt", 1002, &|c| c
        .product_provision_ticket(&cfg, ticket, "receipt", &a))
    .is_err());
    assert_eq!(
        phase("just before expiry", 1181, &|c| c.product_provision_ticket(
            &cfg,
            ticket,
            "authorize",
            &a
        ))
        .unwrap()
        .data,
        json!({"authorized":true})
    );
    assert!(phase("at expiry", 1182, &|c| c
        .product_provision_ticket(&cfg, ticket, "receipt", &a))
    .is_err());
    let chat = text(&claim, "session_id", 36).unwrap();
    assert!(phase("late connector proof at expiry", 1182, &|c| c
        .product_provision_confirm(
            &cfg,
            chat,
            &json!({"invite_id":id,"challenge":claim["challenge"]})
        ))
    .is_err());
    assert!(db
        .query(
            "SELECT channel_id FROM muse_service_routes WHERE chat_hash=?",
            json!([hash(text(&claim, "session_id", 36).unwrap())])
        )
        .unwrap()
        .is_empty());
}
