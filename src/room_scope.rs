//! Positive allowlist for existing chat operations within one room and floor.
use super::*;

pub(super) enum ReplayNamespace<'a> {
    #[cfg(any(target_arch = "wasm32", test))]
    Muse(&'a str),
    RoomKey(&'a str),
}

pub(super) struct RoomScope<'a> {
    pub agent: &'a str,
    pub room: &'a str,
    pub namespace: ReplayNamespace<'a>,
    pub after: i64,
    pub actions: bool,
}

impl Call<'_> {
    fn scoped_room_seqs(&self, paired: &RoomScope<'_>, seqs: &[V]) -> Result<()> {
        if seqs.len() > 100 {
            return Err(Fault("TOO_LONG", "At most 100 message ids"));
        }
        let mut unique = std::collections::BTreeSet::new();
        for seq in seqs {
            let seq = number(seq)?;
            if seq == 0 || !unique.insert(seq) {
                return Err(INVALID);
            }
        }
        if unique.is_empty() {
            return Ok(());
        }
        let count = self.db.one(
            "SELECT COUNT(*) AS count FROM messages m
             JOIN room_access r ON r.room_id=m.room_id AND m.seq>r.since_seq
             WHERE r.viewer=? AND m.room_id=? AND m.seq>?
               AND m.seq IN (SELECT value FROM json_each(?))",
            json!([
                paired.agent,
                paired.room,
                paired.after,
                json!(seqs).to_string()
            ]),
        )?;
        if count["count"] != seqs.len() {
            return Err(NOT_FOUND);
        }
        Ok(())
    }

    pub(super) fn scoped_room_action(
        &self,
        paired: RoomScope<'_>,
        op: &str,
        a: &V,
        state: &V,
    ) -> Result<Reply> {
        crate::rooms::fields(
            a,
            match op {
                "read" => &["after_seq", "before_seq", "limit"],
                "wait" => &["after_seq", "timeout_s"],
                "participants" => &[],
                "reactions" => &["seqs", "deleted_only"],
                "attachment" => &["id", "variant", "part"],
                "send" => &[
                    "epoch",
                    "client_msg_id",
                    "body",
                    "reply_to",
                    "quote_of",
                    "mentions",
                    "attachments",
                ],
                "react" => &["epoch", "seq", "emoji", "active"],
                "delete" => &["epoch", "seq"],
                "presence" => &["state"],
                _ => return Err(NOT_FOUND),
            },
        )?;
        if matches!(op, "send" | "react" | "delete") && !paired.actions {
            return Err(FORBIDDEN);
        }
        let actor = Actor {
            id: paired.agent.into(),
            session: None,
            agent: true,
            management_allowed: false,
            send_floor: match &paired.namespace {
                ReplayNamespace::RoomKey(_) => paired.after,
                // Keep the existing paired connector's behavior independent
                // of the provider-neutral credential's new policy.
                #[cfg(any(target_arch = "wasm32", test))]
                ReplayNamespace::Muse(_) => 0,
            },
            presence_due: false,
        };
        let mut args = a.clone();
        let tool = match op {
            "read" | "wait" => {
                args["room_id"] = json!(paired.room);
                return self
                    .read_after_floor(paired.agent, &args, op == "wait", state, paired.after)
                    .map(Reply::ok);
            }
            "participants" => {
                args["room_id"] = json!(paired.room);
                "chat_participants"
            }
            "reactions" => {
                self.scoped_room_seqs(&paired, a["seqs"].as_array().ok_or(INVALID)?)?;
                "chat_reactions"
            }
            "attachment" => {
                let id = text(a, "id", 64)?;
                let table = match a.get("variant").map(V::as_str) {
                    None | Some(Some("original")) => "attachment_data",
                    Some(Some("thumbnail")) => "attachment_thumbnails",
                    _ => return Err(INVALID),
                };
                self.db.one(
                    &format!(
                        "SELECT m.seq FROM {table} d JOIN messages m ON m.seq=d.message_seq
                         JOIN room_access r ON r.room_id=m.room_id AND m.seq>r.since_seq
                         WHERE d.id=? AND r.viewer=? AND m.room_id=? AND m.seq>? AND m.kind='text'"
                    ),
                    json!([id, paired.agent, paired.room, paired.after]),
                )?;
                "chat_attachment"
            }
            "send" => {
                for field in ["reply_to", "quote_of"] {
                    if !a[field].is_null() {
                        self.scoped_room_seqs(&paired, std::slice::from_ref(&a[field]))?;
                    }
                }
                let key = text(a, "client_msg_id", 128)?;
                // The same key can be used in two side chats without seeing
                // the other route's send, and key rotation preserves retries.
                // A retired chat UUID may never be rebound to an older floor.
                let (purpose, scope, prefix) = match paired.namespace {
                    #[cfg(any(target_arch = "wasm32", test))]
                    ReplayNamespace::Muse(chat) => ("muse-service-message/v2", chat, "muse:"),
                    ReplayNamespace::RoomKey(id) => ("room-key-message/v1", id, "room-key:"),
                };
                let material = json!([purpose, scope, key]);
                let scoped_key = format!("{prefix}{}", hash(&material.to_string()));
                // Even a key intentionally shared by another transport must
                // not unlock a record outside this route's visibility window.
                if let Some(existing) = self
                    .db
                    .query(
                        "SELECT room_id,seq FROM messages WHERE author_id=? AND client_msg_id=?",
                        json!([paired.agent, scoped_key]),
                    )?
                    .first()
                {
                    if existing["room_id"] != paired.room
                        || number(&existing["seq"])? <= paired.after
                    {
                        return Err(CONFLICT);
                    }
                }
                args["room_id"] = json!(paired.room);
                args["client_msg_id"] = json!(scoped_key);
                "chat_send"
            }
            "react" | "delete" => {
                self.scoped_room_seqs(&paired, std::slice::from_ref(&a["seq"]))?;
                if op == "react" {
                    "chat_react"
                } else {
                    "chat_delete"
                }
            }
            "presence" => {
                args["room_id"] = json!(paired.room);
                "chat_presence"
            }
            _ => return Err(NOT_FOUND),
        };
        self.execute_as(actor, tool, &args)
    }
}
