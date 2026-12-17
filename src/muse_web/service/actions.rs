//! Explicit room-scoped equivalents of agent operations. No dynamic operation
//! names or caller-supplied rooms reach the shared dispatcher.
use super::*;

pub(super) struct Paired<'a> {
    pub agent: &'a str,
    pub room: &'a str,
    pub chat_hash: &'a str,
    pub after: i64,
    pub actions: bool,
}

pub(super) fn is_room_op(op: &str) -> bool {
    matches!(
        op,
        "read" | "wait" | "participants" | "reactions" | "attachment" | "send" | "react" | "delete"
    )
}

impl Call<'_> {
    fn muse_seqs(&self, paired: &Paired<'_>, seqs: &[V]) -> Result<()> {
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

    pub(super) fn muse_room_action(
        &self,
        paired: Paired<'_>,
        op: &str,
        a: &V,
        state: &V,
    ) -> Result<Reply> {
        strict(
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
                self.muse_seqs(&paired, a["seqs"].as_array().ok_or(INVALID)?)?;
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
                        self.muse_seqs(&paired, std::slice::from_ref(&a[field]))?;
                    }
                }
                let key = text(a, "client_msg_id", 128)?;
                // The same key can be used in two side chats without seeing
                // the other route's send, and key rotation preserves retries.
                // A retired chat UUID may never be rebound to an older floor.
                let material = json!(["muse-service-message/v2", paired.chat_hash, key]);
                let scoped_key = format!("muse:{}", hash(&material.to_string()));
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
                self.muse_seqs(&paired, std::slice::from_ref(&a["seq"]))?;
                if op == "react" {
                    "chat_react"
                } else {
                    "chat_delete"
                }
            }
            _ => return Err(NOT_FOUND),
        };
        self.execute_as(actor, tool, &args)
    }
}
