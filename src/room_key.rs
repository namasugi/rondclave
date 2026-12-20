//! Provider-neutral, single-room credentials for the ordinary chat API.
use crate::{
    room_scope::{ReplayNamespace, RoomScope},
    rooms::fields,
    *,
};

const PREFIX: &str = "rclv_room_";

pub fn is_room_key(token: &str) -> bool {
    token.strip_prefix(PREFIX).is_some_and(|value| {
        value.len() == 64 && value.bytes().all(|c| matches!(c,b'0'..=b'9' | b'a'..=b'f'))
    })
}

pub(super) fn scoped_command(op: &str, write: bool) -> bool {
    matches!(
        op,
        "chat_whoami"
            | "chat_read"
            | "chat_wait"
            | "chat_participants"
            | "chat_attachment"
            | "chat_reactions"
            | "chat_presence"
    ) || (write && matches!(op, "chat_send" | "chat_react" | "chat_delete"))
}

impl Call<'_> {
    pub(super) fn room_key_api(&self, token: &str, op: &str, input: &V) -> Result<Reply> {
        if !is_room_key(token) {
            return Err(UNAUTH);
        }
        // The key and today's real room ACL are checked together on each call,
        // including after any long-poll wake. No owner-like actor is constructed.
        let row=self.db.query(
            "SELECT k.agent_id,k.key_id,k.room_id,k.permission AS granted,k.after_seq,a.permission,a.since_seq
             FROM room_agent_keys k JOIN room_access a ON a.room_id=k.room_id AND a.viewer=k.agent_id
             JOIN identities i ON i.id=k.agent_id AND i.token_hash=k.parent_token_hash
             JOIN membership h ON h.id=k.agent_id AND h.generation=k.agent_generation
             WHERE k.token_hash=? AND a.role='agent'",json!([hash(token)]),
        )?.into_iter().next().ok_or(UNAUTH)?;
        if row["granted"] == "write" && row["permission"] != "write" {
            // A derived write credential can never linger as a wider standing grant.
            return Err(UNAUTH);
        }
        let room = text(&row, "room_id", 64)?;
        let id = text(&row, "agent_id", 48)?;
        let writable = row["granted"] == "write";
        self.room_key_dispatch(
            RoomScope {
                agent: id,
                room,
                namespace: ReplayNamespace::RoomKey(text(&row, "key_id", 64)?),
                after: number(&row["after_seq"])?.max(number(&row["since_seq"])?),
                actions: writable,
            },
            op,
            input,
        )
    }

    pub(super) fn room_key_dispatch(&self, scope: RoomScope, op: &str, input: &V) -> Result<Reply> {
        if !scoped_command(op, scope.actions) {
            return Err(FORBIDDEN);
        }
        let state = self.state()?;
        if op == "chat_whoami" {
            fields(input, &[])?;
            let info = self.db.one(
                "SELECT id,handle,display_name,kind FROM public_profiles WHERE id=?",
                json!([scope.agent]),
            )?;
            return Ok(Reply::ok(json!({
                "id":info["id"],"handle":info["handle"],"display_name":info["display_name"],"kind":info["kind"],
                "role":"agent","scope":"room","room_id":scope.room,
                "permission":if scope.actions {"write"} else {"read"},
                "epoch":state["epoch"],"paused":state["paused"]
            })));
        }
        let mut input = input.clone();
        if matches!(
            op,
            "chat_read" | "chat_wait" | "chat_participants" | "chat_send" | "chat_presence"
        ) {
            if let Some(requested) = input.as_object_mut().ok_or(INVALID)?.remove("room_id") {
                if requested != scope.room {
                    return Err(NOT_FOUND);
                }
            }
        }
        self.scoped_room_action(
            scope,
            op.strip_prefix("chat_").ok_or(FORBIDDEN)?,
            &input,
            &state,
        )
    }

    pub(super) fn administer_room_key(
        &self,
        session: Option<&str>,
        op: &str,
        a: &V,
        state: &V,
        cost: &mut i64,
    ) -> Result<V> {
        // Same owner browser authentication and same-origin checks as the
        // existing registration API. LocalAdmin and bearer clients cannot
        // create, inspect, rekey or revoke a derived credential.
        if self.session_by_key(session.ok_or(FORBIDDEN)?, false)? != OWNER {
            return Err(FORBIDDEN);
        }
        let id = text(a, "id", 48)?;
        if op == "admin_room_key_rooms" {
            fields(a, &["id"])?;
            return Ok(V::Array(self.db.query(
                "SELECT r.id,r.name,a.permission,k.key_id,k.permission AS key_permission
                 FROM room_access a JOIN rooms r ON r.id=a.room_id
                 JOIN identities i ON i.id=a.viewer AND i.token_hash IS NOT NULL
                 JOIN membership h ON h.id=a.viewer
                 LEFT JOIN room_agent_keys k ON k.agent_id=a.viewer AND k.room_id=a.room_id
                  AND k.agent_generation=h.generation AND k.parent_token_hash=i.token_hash
                 WHERE a.viewer=? AND a.role='agent' ORDER BY r.name,r.id",
                json!([id]),
            )?));
        }
        let room = text(a, "room_id", 64)?;
        let acl = self.db.one(
            "SELECT a.permission,a.since_seq,h.generation,i.token_hash FROM room_access a
             JOIN identities i ON i.id=a.viewer AND i.token_hash IS NOT NULL
             JOIN membership h ON h.id=a.viewer
             WHERE a.viewer=? AND a.room_id=? AND a.role='agent'",
            json!([id, room]),
        )?;
        let current = self
            .db
            .query(
                "SELECT key_id,permission,created_at FROM room_agent_keys
             WHERE agent_id=? AND room_id=? AND agent_generation=? AND parent_token_hash=?",
                json!([id, room, acl["generation"], acl["token_hash"]]),
            )?
            .into_iter()
            .next()
            .unwrap_or(V::Null);
        if op == "admin_room_key" {
            fields(a, &["id", "room_id"])?;
            return Ok(
                json!({"id":id,"room_id":room,"room_permission":acl["permission"],"key":current}),
            );
        }
        fields(
            a,
            if op == "admin_issue_room_key" {
                &["id", "room_id", "permission", "expected_key_id"]
            } else {
                &["id", "room_id", "expected_key_id"]
            },
        )?;
        if !a
            .as_object()
            .ok_or(INVALID)?
            .contains_key("expected_key_id")
            || a["expected_key_id"] != current["key_id"]
        {
            return Err(CONFLICT);
        }
        if op == "admin_revoke_room_key" {
            *cost += 3 * self
                .db
                .query(
                    "DELETE FROM room_agent_keys WHERE agent_id=? AND room_id=? RETURNING 1",
                    json!([id, room]),
                )?
                .len() as i64;
            return Ok(json!({"id":id,"room_id":room,"key":null}));
        }
        if op != "admin_issue_room_key" {
            return Err(NOT_FOUND);
        }
        let permission = match a["permission"].as_str() {
            Some("read") => "read",
            Some("write") if acl["permission"] == "write" => "write",
            Some("write") => return Err(FORBIDDEN),
            _ => return Err(INVALID),
        };
        self.check_write(OWNER, a, state)?;
        let token = format!("{PREFIX}{}", self.random);
        let key_id = hash(&format!("room-api-key-id/v1:{}", self.random));
        let floor = self.head()?.max(number(&acl["since_seq"])?);
        self.db.run(
            "INSERT INTO room_agent_keys(agent_id,room_id,key_id,token_hash,agent_generation,parent_token_hash,permission,after_seq,created_at)
             VALUES(?,?,?,?,?,?,?,?,?) ON CONFLICT(agent_id,room_id) DO UPDATE SET key_id=excluded.key_id,
             token_hash=excluded.token_hash,agent_generation=excluded.agent_generation,parent_token_hash=excluded.parent_token_hash,
             permission=excluded.permission,after_seq=excluded.after_seq,created_at=excluded.created_at",
            json!([id,room,key_id,hash(&token),acl["generation"],acl["token_hash"],permission,floor,self.now]),
        )?;
        *cost += 4;
        Ok(json!({"id":id,"room_id":room,"token":token,
            "key":{"key_id":key_id,"permission":permission,"created_at":self.now}}))
    }

    // The existing membership epoch also fences credentials across older
    // release rollbacks. In a known, single-room ACL transaction, carried
    // credentials in other rooms may advance only from the current epoch.
    pub(super) fn advance_unaffected_room_keys(&self, id: Option<&str>, room: &str) -> Result<i64> {
        let rows=self.db.query(
            "UPDATE room_agent_keys AS k SET agent_generation=agent_generation+1
             WHERE k.room_id<>?1 AND k.agent_generation=(SELECT h.generation FROM membership h WHERE h.id=k.agent_id)
             AND ((?2 IS NOT NULL AND k.agent_id=?2) OR (?2 IS NULL AND EXISTS(
                 SELECT 1 FROM room_access r WHERE r.room_id=?1 AND r.viewer=k.agent_id
             ))) RETURNING 1",json!([room,id]),
        )?;
        let remote = self.db.query(
            "UPDATE remote_mcp_keys AS k SET agent_generation=agent_generation+1
             WHERE k.profile='room' AND k.room_id<>?1
             AND k.agent_generation=(SELECT h.generation FROM membership h WHERE h.id=k.agent_id)
             AND ((?2 IS NOT NULL AND k.agent_id=?2) OR (?2 IS NULL AND EXISTS(
                 SELECT 1 FROM room_access r WHERE r.room_id=?1 AND r.viewer=k.agent_id
             ))) RETURNING 1",
            json!([room, id]),
        )?;
        Ok((rows.len() + remote.len()) as i64)
    }

    pub(super) fn retire_room_keys(&self, id: Option<&str>, room: Option<&str>) -> Result<i64> {
        let rows = match (id, room) {
            (Some(id), Some(room)) => self.db.query(
                "DELETE FROM room_agent_keys WHERE agent_id=? AND room_id=? RETURNING 1",
                json!([id, room]),
            )?,
            (None, Some(room)) => self.db.query(
                "DELETE FROM room_agent_keys WHERE room_id=? RETURNING 1",
                json!([room]),
            )?,
            (Some(id), None) => self.db.query(
                "DELETE FROM room_agent_keys WHERE agent_id=? RETURNING 1",
                json!([id]),
            )?,
            (None, None) => return Err(INVALID),
        };
        let remote = match (id, room) {
            (Some(id), Some(room)) => self.db.query(
                "DELETE FROM remote_mcp_keys WHERE agent_id=? AND room_id=? RETURNING 1",
                json!([id, room]),
            )?,
            (None, Some(room)) => self.db.query(
                "DELETE FROM remote_mcp_keys WHERE room_id=? RETURNING 1",
                json!([room]),
            )?,
            (Some(id), None) => self.db.query(
                "DELETE FROM remote_mcp_keys WHERE agent_id=? RETURNING 1",
                json!([id]),
            )?,
            (None, None) => unreachable!(),
        };
        Ok(3 * rows.len() as i64 + 4 * remote.len() as i64)
    }
}
