//! First-party remote chat. Three non-combining profiles, one explicit key per AI.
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
        let mut tools = catalog(false);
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
              WHERE g.agent_id=? AND g.mode='poll' AND a.role='agent') AS allowed",
            json!([id]),
        )?["allowed"] == 1)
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
                json!({"id":id,"key":visible,"inbox_available":self.remote_inbox_allowed(id)?}),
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
            if profile == Profile::Inbox && !self.remote_inbox_allowed(id)? {
                return Err(FORBIDDEN);
            }
            (V::Null, V::Null, V::Null, 0)
        };
        self.check_write(OWNER, input, state)?;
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
        let schema = match profile {
            Profile::Room => room_tools(write),
            Profile::Chat => chat_tools(),
            Profile::Inbox => poll::polling_tools(),
        };
        let mut result = Ok(Reply::ok(V::Null));
        let frame = dispatch_with(schema, req, |name, args| {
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
                    if profile == Profile::Chat {
                        reply.data["inbox_supported"] = json!(false);
                    }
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
}
