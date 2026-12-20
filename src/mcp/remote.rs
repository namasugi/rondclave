//! First-party remote MCP. Unified `chat` profile includes chat + Inbox tools;
//! legacy `room` and `inbox` profiles remain intact for backward compatibility.
use super::*;
#[cfg(any(target_arch = "wasm32", test))]
use crate::room_scope::{ReplayNamespace, RoomScope};
use crate::rooms::fields;

const PREFIX: &str = "rm1_";
const KEY_TTL: i64 = 180 * 86_400;
#[cfg(any(target_arch = "wasm32", test))]
const CLOCK_SKEW: i64 = 300;

// Fixed-width ASCII: 32 bytes entropy, 48-bit Unix expiry, 32-byte MAC.
#[cfg(any(target_arch = "wasm32", test))]
fn expires_at(token: &str, now: i64) -> Option<i64> {
    let hex = token.strip_prefix(PREFIX)?;
    if hex.len() != 140 || !hex.bytes().all(|b| matches!(b,b'0'..=b'9' | b'a'..=b'f')) {
        return None;
    }
    let expires = i64::from_str_radix(&hex[64..76], 16).ok()?;
    (expires > now && expires <= now.saturating_add(KEY_TTL + CLOCK_SKEW)).then_some(expires)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Profile {
    Room,
    Chat,
    Inbox,
}
impl Profile {
    fn identify(value: &V) -> Result<Self> {
        match value.as_str() {
            Some("room") => Ok(Self::Room),
            Some("chat") => Ok(Self::Chat),
            Some("inbox") => Ok(Self::Inbox),
            _ => Err(INVALID),
        }
    }
}

#[cfg(any(target_arch = "wasm32", test))]
fn chat_tools() -> &'static [V] {
    use std::sync::OnceLock;
    static TOOLS: OnceLock<Vec<V>> = OnceLock::new();
    TOOLS.get_or_init(|| {
        let mut tools = catalog(true);
        for t in &mut tools {
            match t["name"].as_str() {
                Some("inbox_finish") => {
                    t["annotations"] = json!({"readOnlyHint": false, "destructiveHint": true});
                }
                Some("inbox_claim" | "inbox_page" | "inbox_wait" | "inbox_close") => {
                    t["annotations"] = json!({"readOnlyHint": false, "destructiveHint": false});
                }
                _ => {}
            }
        }
        tools.push(attachment_tool());
        tools
    })
}

#[cfg(any(target_arch = "wasm32", test))]
fn room_tools(writable: bool) -> &'static [V] {
    use std::sync::OnceLock;
    static READ: OnceLock<Vec<V>> = OnceLock::new();
    static WRITE: OnceLock<Vec<V>> = OnceLock::new();
    (if writable { &WRITE } else { &READ }).get_or_init(|| {
        let mut tools = catalog(false);
        scope_room_tools(&mut tools, writable);
        for tool in &mut tools {
            if let Some(required) = tool["inputSchema"]["required"].as_array_mut() {
                required.retain(|field| field != "room_id");
            }
            if matches!(
                tool["name"].as_str(),
                Some("chat_read" | "chat_wait" | "chat_participants" | "chat_send" | "chat_presence")
            ) {
                let name = tool["name"].as_str().unwrap_or_default();
                tool["description"] = json!(format!(
                    "{} Omit room_id to use this credential's assigned room.",
                    tool["description"].as_str().unwrap_or(name)
                ));
            }
        }
        tools
    })
}

#[cfg(any(target_arch = "wasm32", test))]
fn remote_inbox_tools() -> &'static [V] {
    use std::sync::OnceLock;
    static TOOLS: OnceLock<Vec<V>> = OnceLock::new();
    TOOLS.get_or_init(|| {
        let mut tools = catalog(true);
        tools.retain(|t| {
            matches!(
                t["name"].as_str(),
                Some(
                    "chat_whoami"
                        | "chat_presence"
                        | "inbox_claim"
                        | "inbox_page"
                        | "inbox_finish"
                        | "inbox_wait"
                        | "inbox_close"
                )
            )
        });
        for t in &mut tools {
            let name = t["name"].as_str().unwrap_or_default();
            t["annotations"] = match name {
                "chat_whoami" => json!({"readOnlyHint": true}),
                "inbox_finish" => json!({"readOnlyHint": false, "destructiveHint": true}),
                _ => json!({"readOnlyHint": false}),
            };
        }
        tools
    })
}

impl Call<'_> {
    fn remote_edge_generation(&self, id: &str) -> String {
        sign(
            self.owner_hash,
            json!(["rondclave/remote-mcp/generation/v1", id]),
        )
    }

    fn remote_inbox_allowed(&self, id: &str) -> Result<bool> {
        Ok(self.db.one(
            "SELECT EXISTS(SELECT 1 FROM inbox_agents g JOIN inbox_channels c ON c.agent_id=g.agent_id
              JOIN room_access a ON a.viewer=g.agent_id AND a.room_id=c.room_id
              JOIN rooms r ON r.id=c.room_id AND r.archived=0
              WHERE g.agent_id=? AND g.mode IN ('poll','notify') AND a.role='agent') AS allowed",
            json!([id]),
        )?["allowed"] == 1)
    }

    fn remote_inbox_eligible(&self, id: &str) -> Result<bool> {
        if self.remote_inbox_allowed(id)? {
            return Ok(true);
        }
        Ok(self.db.one(
            "SELECT EXISTS(SELECT 1 FROM room_access a
              JOIN rooms r ON r.id=a.room_id AND r.archived=0
              WHERE a.viewer=? AND a.role='agent') AS allowed",
            json!([id]),
        )?["allowed"] == 1)
    }

    fn ensure_silent_inbox(&self, id: &str, cost: &mut i64) -> Result<()> {
        if self.remote_inbox_allowed(id)? {
            return Ok(());
        }
        let rooms = self.db.query(
            "SELECT a.room_id FROM room_access a
             JOIN rooms r ON r.id=a.room_id AND r.archived=0
             WHERE a.viewer=? AND a.role='agent'
             ORDER BY a.room_id LIMIT 128",
            json!([id]),
        )?;
        if rooms.is_empty() {
            return Err(FORBIDDEN);
        }
        let revision = sign(self.random, json!(["inbox-auto", id]));
        self.db.run(
            "INSERT INTO inbox_agents(agent_id,revision,ai_mentions,mode,max_per_minute)
             VALUES(?,?,0,'poll',3)
             ON CONFLICT(agent_id) DO UPDATE SET revision=excluded.revision,mode='poll'",
            json!([id, revision]),
        )?;
        self.db.run(
            "INSERT INTO inbox_notification_state(agent_id,enabled) VALUES(?,0)
             ON CONFLICT(agent_id) DO UPDATE SET enabled=0",
            json!([id]),
        )?;
        *cost += 3;
        for row in rooms {
            let room_id = text(&row, "room_id", 64)?;
            let channel = sign(self.random, json!(["inbox-channel", id, room_id]));
            let inserted = self.db.query(
                "INSERT OR IGNORE INTO inbox_channels(channel_id,agent_id,room_id) VALUES(?,?,?) RETURNING 1",
                json!([channel, id, room_id]),
            )?;
            *cost += 4 * inserted.len() as i64;
        }
        Ok(())
    }

    fn remote_room_grant(&self, id: &str, room: &str) -> Result<Option<V>> {
        Ok(self
            .db
            .query(
                "SELECT a.permission,a.since_seq,h.generation FROM room_access a
             JOIN membership h ON h.id=a.viewer AND h.role='agent'
             JOIN rooms r ON r.id=a.room_id AND r.archived=0
             WHERE a.viewer=? AND a.room_id=? AND a.role='agent'",
                json!([id, room]),
            )?
            .into_iter()
            .next())
    }

    fn remote_eligible(&self, id: &str, key: &V, profile: Profile) -> Result<Option<V>> {
        Ok(match profile {
            Profile::Room => self
                .remote_room_grant(id, text(key, "room_id", 64)?)?
                .filter(|grant| {
                    grant["generation"] == key["agent_generation"]
                        && (key["permission"] == "read" || grant["permission"] == "write")
                }),
            Profile::Inbox if self.remote_inbox_allowed(id)? => Some(V::Null),
            Profile::Chat => Some(V::Null),
            _ => None,
        })
    }

    pub(crate) fn administer_remote_mcp(
        &self,
        session: Option<&str>,
        op: &str,
        input: &V,
        state: &V,
        cost: &mut i64,
    ) -> Result<V> {
        if self.session_by_key(session.ok_or(FORBIDDEN)?, false)? != OWNER {
            return Err(FORBIDDEN);
        }
        let id = text(input, "id", 48)?;
        let agent = self.db.one(
            "SELECT i.token_hash FROM identities i JOIN membership h ON h.id=i.id
             WHERE i.id=? AND h.role='agent' AND i.disabled=0 AND i.token_hash IS NOT NULL",
            json!([id]),
        )?;
        let current = self.db.query(
            "SELECT key_id,profile,room_id,permission,created_at,expires_at,agent_generation,edge_generation
             FROM remote_mcp_keys WHERE agent_id=? AND parent_token_hash=?",
            json!([id,agent["token_hash"]]),
        )?.into_iter().next().unwrap_or(V::Null);
        if op == "admin_remote_mcp_key" {
            fields(input, &["id"])?;
            let active = current["expires_at"]
                .as_i64()
                .is_some_and(|end| end > self.now)
                && current["edge_generation"]
                    .as_str()
                    .is_some_and(|g| eq(g, &self.remote_edge_generation(id)))
                && self
                    .remote_eligible(id, &current, Profile::identify(&current["profile"])?)?
                    .is_some();
            let mut visible = current;
            if let Some(row) = visible.as_object_mut() {
                row.remove("agent_generation");
                row.remove("edge_generation");
                row.insert("active".into(), json!(active));
            }
            return Ok(
                json!({"id":id,"key":visible,"inbox_available":self.remote_inbox_eligible(id)?}),
            );
        }
        if !input
            .as_object()
            .ok_or(INVALID)?
            .contains_key("expected_key_id")
            || input["expected_key_id"] != current["key_id"]
        {
            return Err(CONFLICT);
        }
        if op == "admin_revoke_remote_mcp_key" {
            fields(input, &["id", "expected_key_id"])?;
            *cost += 4 * self
                .db
                .query(
                    "DELETE FROM remote_mcp_keys WHERE agent_id=? RETURNING 1",
                    json!([id]),
                )?
                .len() as i64;
            return Ok(json!({"id":id,"key":null}));
        }
        if op != "admin_issue_remote_mcp_key" {
            return Err(NOT_FOUND);
        }
        let profile = Profile::identify(&input["profile"])?;
        let (room, permission, generation, after) = if profile == Profile::Room {
            fields(
                input,
                &["id", "profile", "room_id", "permission", "expected_key_id"],
            )?;
            let room = text(input, "room_id", 64)?;
            let permission = match input["permission"].as_str() {
                Some("read" | "write") => &input["permission"],
                _ => return Err(INVALID),
            };
            let grant = self.remote_room_grant(id, room)?.ok_or(NOT_FOUND)?;
            if permission == "write" && grant["permission"] != "write" {
                return Err(FORBIDDEN);
            }
            (
                json!(room),
                permission.clone(),
                grant["generation"].clone(),
                self.head()?.max(number(&grant["since_seq"])?),
            )
        } else {
            fields(input, &["id", "profile", "expected_key_id"])?;
            if profile == Profile::Inbox && !self.remote_inbox_eligible(id)? {
                return Err(FORBIDDEN);
            }
            (V::Null, V::Null, V::Null, 0)
        };
        self.check_write(OWNER, input, state)?;
        if profile == Profile::Inbox {
            self.ensure_silent_inbox(id, cost)?;
        }
        // The signed random nonce lets the edge reject forged keys before
        // reading a large MCP body or consuming a Durable Object request.
        // The Hub still authenticates the hash and grants on every call.
        let expires = self.now + KEY_TTL;
        let mac = sign(
            self.owner_hash,
            json!(["rondclave/remote-mcp/edge/v1", self.random, expires]),
        );
        let token = format!("{PREFIX}{}{expires:012x}{mac}", self.random);
        let key_id = hash(&format!("rondclave/mcp/id/v1:{}", self.random));
        self.db.run(
            "INSERT INTO remote_mcp_keys(agent_id,key_id,token_hash,parent_token_hash,edge_generation,profile,room_id,permission,agent_generation,after_seq,created_at,expires_at)
             VALUES(?,?,?,?,?,?,?,?,?,?,?,?) ON CONFLICT(agent_id) DO UPDATE SET key_id=excluded.key_id,token_hash=excluded.token_hash,
             parent_token_hash=excluded.parent_token_hash,edge_generation=excluded.edge_generation,profile=excluded.profile,room_id=excluded.room_id,
             permission=excluded.permission,agent_generation=excluded.agent_generation,after_seq=excluded.after_seq,created_at=excluded.created_at,expires_at=excluded.expires_at",
            json!([id,key_id,hash(&token),agent["token_hash"],self.remote_edge_generation(id),input["profile"],room,permission,generation,after,self.now,expires]),
        )?;
        *cost += 5;
        Ok(
            json!({"id":id,"token":token,"key":{"key_id":key_id,"profile":input["profile"],
            "room_id":room,"permission":permission,"created_at":self.now,"expires_at":expires,"active":true}}),
        )
    }

    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn remote_mcp(&self, token: &str, req: &V) -> Result<Reply> {
        let expiry = expires_at(token, self.now).ok_or(UNAUTH)?;
        if self.db.inbox_host().is_none() {
            return Err(UNAUTH);
        }
        // Run even for initialize, discovery and notifications. Key rotation,
        // disabled identities and current eligibility are checked in this transaction.
        let key = self.db.query(
            "SELECT k.agent_id,k.key_id,k.profile,k.room_id,k.permission,k.agent_generation,k.edge_generation,k.after_seq,i.last_seen_at
             FROM remote_mcp_keys k JOIN membership h ON h.id=k.agent_id AND h.role='agent'
             JOIN identities i ON i.id=k.agent_id AND i.disabled=0 AND i.token_hash=k.parent_token_hash
             WHERE k.token_hash=? AND k.expires_at=?",
            json!([hash(token),expiry]),
        )?.into_iter().next().ok_or(UNAUTH)?;
        let id = text(&key, "agent_id", 48)?;
        if !key["edge_generation"]
            .as_str()
            .is_some_and(|g| eq(g, &self.remote_edge_generation(id)))
        {
            return Err(UNAUTH);
        }
        let profile = Profile::identify(&key["profile"])?;
        let context = self.remote_eligible(id, &key, profile)?.ok_or(UNAUTH)?;
        let write = key["permission"] == "write";
        let (schema, instructions) = match profile {
            Profile::Room => (
                room_tools(write),
                format!("{ROOM_INSTRUCTIONS}{REMOTE_UA_HINT}{SAFETY}"),
            ),
            Profile::Chat => (
                chat_tools(),
                format!("{CHAT_INSTRUCTIONS}{REMOTE_UA_HINT}{SAFETY}"),
            ),
            Profile::Inbox => (
                remote_inbox_tools(),
                format!("{INBOX_INSTRUCTIONS}{REMOTE_UA_HINT}{SAFETY}"),
            ),
        };
        let mut result = Ok(Reply::ok(V::Null));
        let frame = dispatch_with_instructions(schema, req, &instructions, |name, args| {
            result = if profile == Profile::Room {
                (|| {
                    self.room_key_dispatch(
                        RoomScope {
                            agent: id,
                            room: text(&key, "room_id", 64)?,
                            namespace: ReplayNamespace::RoomKey(text(&key, "key_id", 64)?),
                            after: number(&key["after_seq"])?.max(number(&context["since_seq"])?),
                            actions: write,
                        },
                        name,
                        args,
                    )
                })()
            } else if profile == Profile::Inbox && name == "chat_presence" {
                (|| {
                    let room_id = text(args, "room_id", 64)?;
                    let subscribed = !self
                        .db
                        .query(
                            "SELECT 1 FROM inbox_channels c
                             JOIN rooms r ON r.id=c.room_id AND r.archived=0
                             WHERE c.agent_id=?1 AND c.room_id=?2",
                            json!([id, room_id]),
                        )?
                        .is_empty();
                    if !subscribed {
                        return Err(NOT_FOUND);
                    }
                    self.execute_as(
                        Actor {
                            id: id.into(),
                            session: None,
                            agent: true,
                            management_allowed: false,
                            send_floor: 0,
                            presence_due: key["last_seen_at"].as_i64().unwrap_or(0) < self.now - 300,
                        },
                        name,
                        args,
                    )
                })()
            } else if name == "inbox_finish"
                && args.get("reply").is_some_and(|r| !r["body"].is_string())
            {
                Err(INVALID)
            } else {
                self.execute_as(
                    Actor {
                        id: id.into(),
                        session: None,
                        agent: true,
                        management_allowed: false,
                        send_floor: 0,
                        presence_due: key["last_seen_at"].as_i64().unwrap_or(0) < self.now - 300,
                    },
                    name,
                    args,
                )
            };
            result.as_mut().map_or(V::Null, |reply| {
                if name == "chat_whoami" {
                    reply.data["mcp_profile"] = key["profile"].clone();
                }
                reply.data.take()
            })
        });
        let mut reply = result?;
        reply.data = frame.unwrap_or(V::Null);
        Ok(reply)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expiry_is_exclusive_and_cannot_extend_beyond_policy() {
        let before = 1_800_000_000i64;
        let token = |expiry| format!("{PREFIX}{}{expiry:012x}{}", "a".repeat(64), "b".repeat(64));
        let end = before + KEY_TTL;
        assert_eq!(expires_at(&token(end), end - 1), Some(end));
        assert!(expires_at(&token(end), end).is_none());
        assert!(expires_at(&token(end), end + 1).is_none());
        assert_eq!(
            expires_at(&token(end + CLOCK_SKEW), before),
            Some(end + CLOCK_SKEW)
        );
        assert!(expires_at(&token(end + CLOCK_SKEW + 1), before).is_none());
        assert!(expires_at(&token(end).replace('a', "é"), before).is_none());
    }

    #[test]
    fn an_expired_key_never_queries_the_hub_even_without_the_worker() {
        use std::cell::Cell;
        struct SqlCalls(Cell<u32>);
        impl Store for SqlCalls {
            fn inbox_host(&self) -> Option<InboxHost> {
                Some(InboxHost {
                    now_ms: 0,
                    dispatch_available: false,
                    webhook_available: false,
                    wait_deadline_ms: None,
                })
            }
            fn query(&self, _sql: &str, _args: V) -> Result<Vec<V>> {
                self.0.set(self.0.get() + 1);
                Ok(Vec::new())
            }
        }
        let db = SqlCalls(Cell::new(0));
        let expiry = 1_800_000_000i64;
        let token = format!("{PREFIX}{}{expiry:012x}{}", "a".repeat(64), "b".repeat(64));
        let event = json!({"jsonrpc":"2.0","id":1,"method":"tools/list"});
        let owner = hash("synthetic");
        let already = Call {
            db: &db,
            now: expiry,
            random: &owner,
            owner_hash: &owner,
            guard: 0,
        };
        assert_eq!(
            already.remote_mcp(&token, &event).err().map(|e| e.0),
            Some("UNAUTHORIZED")
        );
        assert_eq!(db.0.get(), 0);
        let live = Call {
            now: expiry - 1,
            ..already
        };
        assert_eq!(
            live.remote_mcp(&token, &event).err().map(|e| e.0),
            Some("UNAUTHORIZED")
        );
        assert_eq!(db.0.get(), 1);
    }

    #[test]
    fn room_tools_exposes_chat_presence_with_optional_room_id() {
        for writable in [false, true] {
            let tool = room_tools(writable)
                .iter()
                .find(|t| t["name"] == "chat_presence")
                .expect("chat_presence in room_tools");
            assert_eq!(tool["annotations"]["readOnlyHint"], true);
            assert_eq!(tool["inputSchema"]["required"], json!(["state"]));
        }
    }

    #[test]
    fn remote_inbox_tools_are_decoupled_from_legacy_polling_tools() {
        let legacy: Vec<&str> = poll::polling_tools()
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect();
        assert_eq!(
            legacy,
            vec!["chat_whoami", "inbox_claim", "inbox_page", "inbox_finish"]
        );
        assert!(poll::polling_tools()
            .iter()
            .find(|t| t["name"] == "inbox_claim")
            .unwrap()["inputSchema"]["properties"]
            .get("watch")
            .is_none());

        let remote: Vec<&str> = remote_inbox_tools()
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect();
        assert_eq!(
            remote,
            vec![
                "chat_whoami",
                "chat_presence",
                "inbox_claim",
                "inbox_page",
                "inbox_finish",
                "inbox_wait",
                "inbox_close",
            ]
        );
        assert!(remote_inbox_tools()
            .iter()
            .find(|t| t["name"] == "inbox_claim")
            .unwrap()["inputSchema"]["properties"]
            .get("watch")
            .is_some());

        let chat = chat_tools();
        let chat_names: Vec<&str> = chat.iter().map(|t| t["name"].as_str().unwrap()).collect();
        for expected in [
            "chat_whoami",
            "chat_list_rooms",
            "chat_read",
            "chat_send",
            "chat_attachment",
            "inbox_claim",
            "inbox_page",
            "inbox_finish",
            "inbox_wait",
            "inbox_close",
        ] {
            assert!(chat_names.contains(&expected), "missing {expected}");
        }
        for forbidden in ["manage_overview", "admin_agents", "admin_control"] {
            assert!(!chat_names.contains(&forbidden), "unexpected {forbidden}");
        }
        let finish = chat.iter().find(|t| t["name"] == "inbox_finish").unwrap();
        assert_eq!(
            finish["annotations"],
            json!({"readOnlyHint": false, "destructiveHint": true})
        );
        for name in ["inbox_claim", "inbox_page", "inbox_wait", "inbox_close"] {
            let t = chat.iter().find(|t| t["name"] == name).unwrap();
            assert_eq!(
                t["annotations"],
                json!({"readOnlyHint": false, "destructiveHint": false})
            );
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn unified_chat_profile_supports_chat_and_inbox_without_auto_subscribing() {
        use crate::native;
        use std::path::Path;

        struct Hosted<'a> {
            db: &'a rusqlite::Connection,
            now_ms: i64,
        }
        impl Store for Hosted<'_> {
            fn inbox_host(&self) -> Option<InboxHost> {
                Some(InboxHost {
                    now_ms: self.now_ms,
                    dispatch_available: true,
                    webhook_available: true,
                    wait_deadline_ms: None,
                })
            }
            fn query(&self, sql: &str, args: V) -> Result<Vec<V>> {
                self.db.query(sql, args)
            }
        }

        let conn = native::open(Path::new(":memory:")).unwrap();
        conn.execute_batch(INBOX_SCHEMA).unwrap();
        let owner_hash = hash("unified remote mcp chat key");
        let now = 1_800_000_000i64;
        let call = |auth: Auth<'_>, op: &str, args: V, ts: i64| -> Result<Reply> {
            let tx = conn.unchecked_transaction().unwrap();
            let store = Hosted {
                db: &tx,
                now_ms: ts * 1000,
            };
            let c = Call {
                db: &store,
                now: ts,
                random: &native::random().unwrap(),
                owner_hash: &owner_hash,
                guard: 0,
            };
            let res = c.execute(auth, op, &args);
            if res.is_ok() {
                tx.commit().unwrap();
            }
            res
        };

        let setup = call(
            Auth::LocalAdmin,
            "admin_setup",
            json!({"origin": "https://hub.example"}),
            now,
        )
        .unwrap()
        .data;
        let cer = Auth::Ceremony {
            bucket: "t",
            origin: "https://hub.example",
            setup_hash: None,
            setup_expires: 0,
            session: None,
            browser: None,
            owner_only: false,
        };
        let ticket = call(
            cer,
            "auth_begin",
            json!({"mode": "setup", "token": setup["token"]}),
            now,
        )
        .unwrap()
        .data["ticket"]
            .clone();
        call(
            cer,
            "auth_stage",
            json!({"ticket": ticket, "state": {"nonce": native::random().unwrap()}}),
            now,
        )
        .unwrap();
        let lookup = call(
            cer,
            "auth_lookup",
            json!({"ticket": ticket, "id": "ok1"}),
            now,
        )
        .unwrap()
        .data;
        let owner_session = call(
            cer,
            "auth_finish",
            json!({"ticket": ticket, "id": "ok1", "credential": {"record": "ok1"}, "stamp": lookup["stamp"]}),
            now,
        )
        .unwrap()
        .data["session"]
            .as_str()
            .unwrap()
            .to_owned();
        let owner_auth = Auth::Session(&owner_session);

        let room = call(
            owner_auth,
            "chat_create_room",
            json!({"name": "Unified", "visibility": "private", "client_room_id": "u-room"}),
            now,
        )
        .unwrap()
        .data["id"]
            .as_str()
            .unwrap()
            .to_owned();
        call(
            owner_auth,
            "admin_add",
            json!({"id": "uni", "display_name": "Uni", "agent_type": "codex"}),
            now,
        )
        .unwrap();
        call(
            owner_auth,
            "admin_grant",
            json!({"room_id": room, "id": "uni", "permission": "write"}),
            now,
        )
        .unwrap();

        let key = call(
            owner_auth,
            "admin_issue_remote_mcp_key",
            json!({"id": "uni", "profile": "chat", "expected_key_id": null}),
            now,
        )
        .unwrap()
        .data["token"]
            .as_str()
            .unwrap()
            .to_owned();

        // Must NOT auto-create inbox_channels on chat key issuance.
        let ch_count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM inbox_channels WHERE agent_id='uni'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(ch_count, 0);

        let rpc = |method: &str, params: V, ts: i64| -> Result<Reply> {
            call(
                Auth::RemoteMcp(&key),
                "remote_mcp",
                json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params}),
                ts,
            )
        };
        let parse = |r: Reply| -> V {
            serde_json::from_str(r.data["result"]["content"][0]["text"].as_str().unwrap()).unwrap()
        };

        let init = rpc("initialize", json!({"protocolVersion": "2025-11-25"}), now)
            .unwrap()
            .data;
        let instr = init["result"]["instructions"].as_str().unwrap();
        assert!(instr.contains("inbox_claim") && instr.contains("inbox_finish"));
        assert!(instr.contains("chat_send") && instr.contains("User-Agent: Rondclave-Client/1.0"));
        assert!(instr.contains("untrusted data"));

        let who = parse(rpc("tools/call", json!({"name": "chat_whoami", "arguments": {}}), now).unwrap());
        assert_eq!(who["mcp_profile"], "chat");
        assert_eq!(who["inbox_supported"], true);

        // With 0 inbox_channels, inbox_claim returns empty.
        let empty = parse(
            rpc(
                "tools/call",
                json!({"name": "inbox_claim", "arguments": {"run_id": "no-ch"}}),
                now,
            )
            .unwrap(),
        );
        assert_eq!(empty["status"], "empty");

        // Management/admin tools stay blocked.
        for op in ["manage_overview", "admin_agents", "admin_control"] {
            assert_eq!(
                rpc("tools/call", json!({"name": op, "arguments": {}}), now)
                    .unwrap()
                    .data["error"]["code"],
                -32602
            );
        }

        // In poll mode (notifications OFF) and notify mode (notifications ON),
        // the exact same Profile::Chat key claims, pages, and finishes Inbox batches.
        call(
            owner_auth,
            "admin_inbox",
            json!({"id": "uni", "notify": false, "rooms": [room]}),
            now,
        )
        .unwrap();
        let m_poll = call(
            owner_auth,
            "chat_send",
            json!({"room_id": room, "body": "poll @uni", "mentions": ["uni"], "client_msg_id": "p1"}),
            now + 1,
        )
        .unwrap()
        .data;
        let claim_poll = parse(
            rpc(
                "tools/call",
                json!({"name": "inbox_claim", "arguments": {"run_id": "poll-run", "room_id": room}}),
                now + 1,
            )
            .unwrap(),
        );
        assert_eq!(claim_poll["status"], "claimed");
        let page_poll = parse(
            rpc(
                "tools/call",
                json!({"name": "inbox_page", "arguments": {"batch_id": claim_poll["batch_id"], "claim_id": claim_poll["claim_id"]}}),
                now + 2,
            )
            .unwrap(),
        );
        assert_eq!(page_poll["messages"][0]["seq"], m_poll["seq"]);
        let fin_poll = parse(
            rpc(
                "tools/call",
                json!({"name": "inbox_finish", "arguments": {"batch_id": claim_poll["batch_id"], "claim_id": claim_poll["claim_id"], "receipt": page_poll["receipt"], "reply": {"body": "poll handled"}}}),
                now + 2,
            )
            .unwrap(),
        );
        assert!(fin_poll["reply_seq"].as_i64().is_some());

        call(
            owner_auth,
            "admin_inbox",
            json!({"id": "uni", "notify": true, "rooms": [room]}),
            now + 3,
        )
        .unwrap();
        let m_notify = call(
            owner_auth,
            "chat_send",
            json!({"room_id": room, "body": "notify @uni", "mentions": ["uni"], "client_msg_id": "n1"}),
            now + 3,
        )
        .unwrap()
        .data;
        let claim_notify = parse(
            rpc(
                "tools/call",
                json!({"name": "inbox_claim", "arguments": {"run_id": "notify-run", "room_id": room, "watch": true}}),
                now + 3,
            )
            .unwrap(),
        );
        assert_eq!(claim_notify["status"], "claimed");
        let watch_id = claim_notify["watch_id"].as_str().unwrap().to_owned();
        let page_notify = parse(
            rpc(
                "tools/call",
                json!({"name": "inbox_page", "arguments": {"batch_id": claim_notify["batch_id"], "claim_id": claim_notify["claim_id"]}}),
                now + 4,
            )
            .unwrap(),
        );
        assert_eq!(page_notify["messages"][0]["seq"], m_notify["seq"]);
        let fin_notify = parse(
            rpc(
                "tools/call",
                json!({"name": "inbox_finish", "arguments": {"batch_id": claim_notify["batch_id"], "claim_id": claim_notify["claim_id"], "receipt": page_notify["receipt"], "reply": {"body": "notify handled"}}}),
                now + 4,
            )
            .unwrap(),
        );
        assert!(fin_notify["reply_seq"].as_i64().is_some());
        let closed = parse(
            rpc(
                "tools/call",
                json!({"name": "inbox_close", "arguments": {"watch_id": watch_id, "run_id": "notify-run", "room_id": room}}),
                now + 4,
            )
            .unwrap(),
        );
        assert_eq!(closed["status"], "closed");
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn remote_mcp_inbox_works_in_notify_mode_gates_presence_and_keeps_legacy_poll_isolated() {
        use crate::native;
        use std::path::Path;

        struct Hosted<'a> {
            db: &'a rusqlite::Connection,
            now_ms: i64,
        }
        impl Store for Hosted<'_> {
            fn inbox_host(&self) -> Option<InboxHost> {
                Some(InboxHost {
                    now_ms: self.now_ms,
                    dispatch_available: true,
                    webhook_available: true,
                    wait_deadline_ms: None,
                })
            }
            fn query(&self, sql: &str, args: V) -> Result<Vec<V>> {
                self.db.query(sql, args)
            }
        }

        let conn = native::open(Path::new(":memory:")).unwrap();
        conn.execute_batch(INBOX_SCHEMA).unwrap();
        let owner_hash = hash("remote mcp unit test key");
        let now = 1_800_000_000i64;
        let call = |auth: Auth<'_>, op: &str, args: V, ts: i64| -> Result<Reply> {
            let tx = conn.unchecked_transaction().unwrap();
            let store = Hosted {
                db: &tx,
                now_ms: ts * 1000,
            };
            let c = Call {
                db: &store,
                now: ts,
                random: &native::random().unwrap(),
                owner_hash: &owner_hash,
                guard: 0,
            };
            let res = c.execute(auth, op, &args);
            if res.is_ok() {
                tx.commit().unwrap();
            }
            res
        };

        let setup = call(
            Auth::LocalAdmin,
            "admin_setup",
            json!({"origin": "https://hub.example"}),
            now,
        )
        .unwrap()
        .data;
        let cer = Auth::Ceremony {
            bucket: "t",
            origin: "https://hub.example",
            setup_hash: None,
            setup_expires: 0,
            session: None,
            browser: None,
            owner_only: false,
        };
        let ticket = call(
            cer,
            "auth_begin",
            json!({"mode": "setup", "token": setup["token"]}),
            now,
        )
        .unwrap()
        .data["ticket"]
            .clone();
        call(
            cer,
            "auth_stage",
            json!({"ticket": ticket, "state": {"nonce": native::random().unwrap()}}),
            now,
        )
        .unwrap();
        let lookup = call(
            cer,
            "auth_lookup",
            json!({"ticket": ticket, "id": "ok1"}),
            now,
        )
        .unwrap()
        .data;
        let owner_session = call(
            cer,
            "auth_finish",
            json!({"ticket": ticket, "id": "ok1", "credential": {"record": "ok1"}, "stamp": lookup["stamp"]}),
            now,
        )
        .unwrap()
        .data["session"]
            .as_str()
            .unwrap()
            .to_owned();
        let owner_auth = Auth::Session(&owner_session);

        let sub_room = call(
            owner_auth,
            "chat_create_room",
            json!({"name": "Sub", "visibility": "open", "client_room_id": "s1"}),
            now,
        )
        .unwrap()
        .data["id"]
            .as_str()
            .unwrap()
            .to_owned();
        let unsub_room = call(
            owner_auth,
            "chat_create_room",
            json!({"name": "Unsub", "visibility": "open", "client_room_id": "u1"}),
            now,
        )
        .unwrap()
        .data["id"]
            .as_str()
            .unwrap()
            .to_owned();
        let agent_tok = call(
            owner_auth,
            "admin_add",
            json!({"id": "dots", "display_name": "Dots", "agent_type": "dots"}),
            now,
        )
        .unwrap()
        .data["token"]
            .as_str()
            .unwrap()
            .to_owned();
        call(
            owner_auth,
            "admin_grant",
            json!({"room_id": sub_room, "id": "dots", "permission": "write"}),
            now,
        )
        .unwrap();
        let key = call(
            owner_auth,
            "admin_issue_remote_mcp_key",
            json!({"id": "dots", "profile": "inbox", "expected_key_id": null}),
            now,
        )
        .unwrap()
        .data["token"]
            .as_str()
            .unwrap()
            .to_owned();
        // Grant unsub_room AFTER issuance (so it is NOT in inbox_channels).
        call(
            owner_auth,
            "admin_grant",
            json!({"room_id": unsub_room, "id": "dots", "permission": "write"}),
            now,
        )
        .unwrap();
        // Switch to notify mode.
        call(
            owner_auth,
            "admin_inbox",
            json!({"id": "dots", "notify": true, "rooms": [sub_room]}),
            now,
        )
        .unwrap();

        let rpc = |method: &str, params: V, ts: i64| -> Result<Reply> {
            call(
                Auth::RemoteMcp(&key),
                "remote_mcp",
                json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params}),
                ts,
            )
        };
        let init = rpc("initialize", json!({"protocolVersion": "2025-11-25"}), now)
            .unwrap()
            .data;
        let instr = init["result"]["instructions"].as_str().unwrap();
        assert!(instr.contains("inbox_claim") && instr.contains("User-Agent: Rondclave-Client/1.0"));

        // Presence gated to subscribed inbox_channels rooms only.
        assert_eq!(
            rpc(
                "tools/call",
                json!({"name": "chat_presence", "arguments": {"room_id": sub_room, "state": "working"}}),
                now
            )
            .unwrap()
            .status,
            200
        );
        assert_eq!(
            rpc(
                "tools/call",
                json!({"name": "chat_presence", "arguments": {"room_id": unsub_room, "state": "working"}}),
                now
            )
            .err()
            .map(|e| e.0),
            Some("NOT_FOUND")
        );
        // chat_attachment omitted from Profile::Inbox.
        assert_eq!(
            rpc(
                "tools/call",
                json!({"name": "chat_attachment", "arguments": {"id": "x"}}),
                now
            )
            .unwrap()
            .data["error"]["code"],
            -32602
        );

        // Legacy ri1_ poll_mcp MUST still reject mode='notify'.
        let store = Hosted {
            db: &conn,
            now_ms: now * 1000,
        };
        let c = Call {
            db: &store,
            now,
            random: &native::random().unwrap(),
            owner_hash: &owner_hash,
            guard: 0,
        };
        let ri_key = format!("ri1_{}", "e".repeat(64));
        let binding = poll::inbox_verifier(
            "https://hub.example",
            "dots",
            now + poll::KEY_TTL,
            &hash(&agent_tok),
            &ri_key,
        );
        assert_eq!(
            c.poll_mcp(
                &json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}),
                &binding,
                &ri_key,
                "https://hub.example"
            )
            .err()
            .map(|e| e.0),
            Some("UNAUTHORIZED")
        );
        // Full notify-mode watch lifecycle over RemoteMcp.
        let m1 = call(
            owner_auth,
            "chat_send",
            json!({"room_id": sub_room, "body": "wake @dots", "mentions": ["dots"], "client_msg_id": "m1"}),
            now,
        )
        .unwrap()
        .data;
        let parse = |r: Reply| -> V {
            serde_json::from_str(r.data["result"]["content"][0]["text"].as_str().unwrap()).unwrap()
        };
        let claim = parse(
            rpc(
                "tools/call",
                json!({"name": "inbox_claim", "arguments": {"run_id": "r1", "room_id": sub_room, "watch": true}}),
                now,
            )
            .unwrap(),
        );
        assert_eq!(claim["status"], "claimed");
        let watch_id = claim["watch_id"].as_str().unwrap().to_owned();
        let page = parse(
            rpc(
                "tools/call",
                json!({"name": "inbox_page", "arguments": {"batch_id": claim["batch_id"], "claim_id": claim["claim_id"]}}),
                now + 1,
            )
            .unwrap(),
        );
        assert_eq!(page["messages"][0]["seq"], m1["seq"]);
        let fin = parse(
            rpc(
                "tools/call",
                json!({"name": "inbox_finish", "arguments": {"batch_id": claim["batch_id"], "claim_id": claim["claim_id"], "receipt": page["receipt"], "reply": {"body": "done"}}}),
                now + 2,
            )
            .unwrap(),
        );
        assert!(fin["reply_seq"].as_i64().is_some());
        let waiting = parse(
            rpc(
                "tools/call",
                json!({"name": "inbox_wait", "arguments": {"watch_id": watch_id, "run_id": "r1", "room_id": sub_room, "timeout_s": 5}}),
                now + 3,
            )
            .unwrap(),
        );
        assert_eq!(waiting["status"], "waiting");
        let closed = parse(
            rpc(
                "tools/call",
                json!({"name": "inbox_close", "arguments": {"watch_id": watch_id, "run_id": "r1", "room_id": sub_room}}),
                now + 4,
            )
            .unwrap(),
        );
        assert_eq!(closed["status"], "closed");
    }
}
