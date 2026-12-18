use super::*;

use super::features::{list_json, Extra};

// No join to attachment_data here. Body bytes are read only on explicit fetch.
// Roles come from membership, not from the legacy identities.role column.
pub(super) const MESSAGE: &str = "SELECT m.seq,m.room_id,m.kind,m.body,m.reply_to,m.created_at,
    i.id AS author_id,i.handle AS author_handle,i.display_name,i.kind AS author_kind,h.role AS author_role,
    x.quote_of,x.mentions_json,x.files_json,r.reactions_json,
    (SELECT handles_json FROM message_handles WHERE seq=x.seq) AS handles_json,
    ref.seq AS ref_seq,ref.kind AS ref_kind,substr(ref.body,1,241) AS ref_body,
    ref.author_id AS ref_id,writer.display_name AS ref_name,writer.handle AS ref_handle,
    quoted.role AS ref_role
    FROM messages m JOIN public_profiles i ON i.id=m.author_id
    JOIN membership h ON h.id=m.author_id
    JOIN room_access acl ON acl.viewer=? AND acl.room_id=m.room_id AND m.seq>acl.since_seq
    LEFT JOIN message_features x ON x.seq=m.seq
    LEFT JOIN message_reactions r ON r.seq=m.seq
    LEFT JOIN messages ref ON ref.seq=COALESCE(m.reply_to,x.quote_of) AND ref.room_id=m.room_id AND ref.seq>acl.since_seq
    LEFT JOIN public_profiles writer ON writer.id=ref.author_id
    LEFT JOIN membership quoted ON quoted.id=ref.author_id";
const ROOM: &str = "SELECT r.id,r.name,r.topic,r.created_by,r.created_at,r.archived,COALESCE(p.visibility,'private') AS visibility
    FROM rooms r LEFT JOIN room_policy p ON p.room_id=r.id";
pub(super) const BYTE_LIMIT: usize = 120 * 1024;

pub(super) fn limit(a: &V, default: i64, max: i64) -> Result<i64> {
    if a["limit"].is_null() {
        return Ok(default);
    }
    let n = number(&a["limit"])?;
    if n == 0 || n > max {
        return Err(INVALID);
    }
    Ok(n)
}
fn optional(v: &V, default: i64) -> Result<i64> {
    if v.is_null() {
        Ok(default)
    } else {
        number(v)
    }
}
pub(super) fn message(mut v: V) -> Result<V> {
    let reference = if v["ref_seq"].is_null() {
        V::Null
    } else {
        let (body, truncated) = {
            let mut chars = v["ref_body"].as_str().ok_or(DB)?.chars();
            let body = chars.by_ref().take(240).collect::<String>();
            (body, chars.next().is_some())
        };
        let mut reference = json!({"seq":v["ref_seq"].take(),"author":{"id":v["ref_id"].take(),"handle":v["ref_handle"].take(),"display_name":v["ref_name"].take(),"role":v["ref_role"].take()},
            "body":body,"truncated":truncated});
        if v["ref_kind"] == "deleted" {
            reference["deleted"] = json!(true);
        }
        reference
    };
    let reply_to = if reference.is_null() {
        V::Null
    } else {
        v["reply_to"].take()
    };
    let quote_of = if reference.is_null() {
        V::Null
    } else {
        v["quote_of"].take()
    };
    let mentions = list_json(&v["mentions_json"])?;
    let attachments = list_json(&v["files_json"])?;
    let reactions = list_json(&v["reactions_json"])?;
    let created_at = iso(number(&v["created_at"])?)?;
    let handles = v["handles_json"].take();
    let mut result = json!({
        "seq":v["seq"].take(),"room_id":v["room_id"].take(),"kind":v["kind"].take(),"body":v["body"].take(),
        "reply_to":reply_to,
        "quote_of":quote_of,"reference":reference,
        "mentions":mentions,
        "attachments":attachments,
        "reactions":reactions,
        "created_at":created_at,
        "author":{"id":v["author_id"].take(),"handle":v["author_handle"].take(),"display_name":v["display_name"].take(),"kind":v["author_kind"].take(),"role":v["author_role"].take()}
    });
    if let Some(handles) = handles.as_str() {
        result["mention_handles"] = serde_json::from_str(handles).map_err(|_| DB)?;
    }
    Ok(result)
}
/// The byte cap applies to the serialized message array. Do not first hydrate all
/// 201 maximum-length messages across the Wasm boundary. Each query resumes at a
/// strict seq boundary in the same transaction, including the lookahead row.
pub(super) fn page(
    mut edge: i64,
    max: i64,
    mut fetch: impl FnMut(i64, i64) -> Result<Vec<V>>,
) -> Result<(Vec<V>, bool)> {
    let mut result = Vec::new();
    let mut bytes = 2; // brackets
    loop {
        let count = (max + 1 - result.len() as i64).min(16);
        let rows = fetch(edge, count)?;
        let exhausted = rows.len() < count as usize;
        for row in rows {
            if result.len() == max as usize {
                return Ok((result, true));
            }
            let msg = message(row)?;
            bytes += json_byte_len(&msg) + usize::from(!result.is_empty());
            if bytes > BYTE_LIMIT {
                if result.is_empty() {
                    return Err(Fault("TOO_LONG", "Single message exceeds page budget"));
                }
                return Ok((result, true));
            }
            edge = number(&msg["seq"])?;
            result.push(msg);
        }
        if exhausted {
            return Ok((result, false));
        }
    }
}

impl Call<'_> {
    /// Test the final serialized representation before a reaction can turn
    /// a previously readable message into a page too large to return.
    pub(super) fn reaction_fits(&self, seq: i64, reaction_bytes: usize) -> Result<bool> {
        let q = format!("{MESSAGE} WHERE m.seq=?");
        let mut row = self.db.one(&q, json!([OWNER, seq]))?;
        row["reactions_json"] = V::Null;
        // The empty [] in the skeleton and the outer page brackets cancel.
        Ok(json_byte_len(&message(row)?) + reaction_bytes <= BYTE_LIMIT)
    }
    pub(super) fn head(&self) -> Result<i64> {
        number(
            &self
                .db
                .one("SELECT COALESCE(MAX(seq),0) AS n FROM messages", json!([]))?["n"],
        )
    }
    pub(super) fn cursor(&self, id: &str) -> Result<i64> {
        number(
            &self
                .db
                .one("SELECT cursor FROM identities WHERE id=?", json!([id]))?["cursor"],
        )
    }
    fn visible_head(&self, id: &str, cursor: i64) -> Result<i64> {
        // Hidden rooms must not advance an otherwise idle agent's cursor.
        let max = self.db.one(
            "SELECT COALESCE(MAX((SELECT MAX(m.seq) FROM messages m
             WHERE m.room_id=a.room_id AND m.seq>a.since_seq)),0) AS head
             FROM room_access a WHERE a.viewer=?",
            json!([id]),
        )?;
        Ok(cursor.max(number(&max["head"])?))
    }
    pub(super) fn create(
        &self,
        id: &str,
        member: bool,
        a: &V,
        state: &V,
        cost: &mut i64,
    ) -> Result<V> {
        let key = text(a, "client_room_id", 128)?;
        let name = profile::label(text(a, "name", 80)?)?;
        let topic = if a["topic"].is_null() || a["topic"] == "" {
            ""
        } else {
            text(a, "topic", 500)?
        };
        let visibility = match a.get("visibility").map(V::as_str) {
            None | Some(Some("private")) => "private",
            Some(Some("open")) => "open",
            _ => return Err(INVALID),
        };
        let q = format!("{ROOM} WHERE r.created_by=? AND r.client_room_id=?");
        if let Some(mut old) = self.db.query(&q, json!([id, key]))?.into_iter().next() {
            let grant = self.room_access(id, old["id"].as_str().ok_or(DB)?, false)?;
            return if old["name"] == name
                && old["topic"] == topic
                && old["visibility"] == visibility
            {
                old["can_write"] = json!(grant["permission"] == "write" && old["archived"] == 0);
                old["archived"] = json!(old["archived"] == 1);
                Ok(old)
            } else {
                Err(CONFLICT)
            };
        }
        self.check_write(id, a, state)?;
        let room = &self.random[..32];
        self.db.run("INSERT INTO rooms(id,name,topic,created_by,created_at,client_room_id) VALUES(?,?,?,?,?,?)",json!([room,name,topic,id,self.now,key]))?;
        self.db.run(
            "INSERT INTO room_policy(room_id,visibility) VALUES(?,?)",
            json!([room, visibility]),
        )?;
        *cost = 5;
        // Members get a revocable posting seat in their own new room, even
        // with a read-only hub default. Never re-grant this seat on a retry.
        if member || (visibility == "private" && id != OWNER) {
            self.db.run(
                "INSERT INTO room_grants(room_id,id,permission,since_seq) VALUES(?,?,'write',?)",
                json!([room, id, self.head()?]),
            )?;
            *cost += 3;
        }
        let mut row = self.db.one(&q, json!([id, key]))?;
        row["can_write"] = json!(true);
        row["archived"] = json!(false);
        Ok(row)
    }
    pub(super) fn send(
        &self,
        id: &str,
        session: Option<&str>,
        a: &V,
        state: &V,
        cost: &mut i64,
    ) -> Result<V> {
        self.send_after_floor(id, session, a, state, cost, 0)
    }

    pub(super) fn send_after_floor(
        &self,
        id: &str,
        session: Option<&str>,
        a: &V,
        state: &V,
        cost: &mut i64,
        dedup_floor: i64,
    ) -> Result<V> {
        let room = text(a, "room_id", 64)?;
        self.room_access(id, room, true)?;
        let key = text(a, "client_msg_id", 128)?;
        let extra = Extra::parse(self, id, session, a)?;
        let reply = if a["reply_to"].is_null() {
            None
        } else {
            Some(number(&a["reply_to"])?)
        };
        let allow_empty = extra.quote.is_some() || !extra.metadata.is_empty();
        let body = match a.get("body") {
            None if allow_empty => "",
            Some(V::String(s))
                if allow_empty && s.trim().is_empty() && s.chars().count() <= 8000 =>
            {
                ""
            }
            _ => text(a, "body", 8000)?,
        };
        let q = format!("{MESSAGE} WHERE m.author_id=? AND m.client_msg_id=?");
        let same = |old: &V| -> Result<bool> {
            Ok(old["room_id"] == room
                && old["body"] == body
                && old["reply_to"] == json!(reply)
                && extra.matches(old)?)
        };
        if !self
            .db
            .query(
                "SELECT 1 FROM messages WHERE author_id=? AND client_msg_id=?",
                json!([id, key]),
            )?
            .is_empty()
        {
            let old = self
                .db
                .query(&q, json!([id, id, key]))?
                .into_iter()
                .next()
                .ok_or(CONFLICT)?;
            return if old["kind"] == "text" && same(&old)? {
                message(old)
            } else {
                Err(CONFLICT)
            };
        }
        self.check_write(id, a, state)?;
        if let Some(target) = reply.or(extra.quote) {
            self.db.one(
                "SELECT m.seq FROM messages m JOIN room_access r ON r.room_id=m.room_id
                 AND m.seq>r.since_seq WHERE r.viewer=? AND m.seq=? AND m.room_id=? AND m.kind='text'",
                json!([id, target, room]),
            )?;
        }
        extra.check_mentions(self.db, room)?;
        if id != OWNER {
            if let Some(mut old) = self
                .db
                .query(
                    "SELECT m.room_id,m.body,m.reply_to,x.quote_of,x.mentions_json,x.files_json,ref.seq AS ref_seq
                     FROM messages m
                     JOIN room_access acl ON acl.viewer=? AND acl.room_id=m.room_id AND m.seq>acl.since_seq
                     LEFT JOIN message_features x ON x.seq=m.seq
                     LEFT JOIN messages ref ON ref.seq=COALESCE(m.reply_to,x.quote_of) AND ref.room_id=m.room_id AND ref.seq>acl.since_seq
                     WHERE m.author_id=? AND m.room_id=? AND m.seq>? ORDER BY m.seq DESC LIMIT 1",
                    json!([id, id, room, dedup_floor]),
                )?
                .into_iter()
                .next()
            {
                // Equality itself must not disclose a masked reference on
                // an otherwise visible post from the same AI identity.
                if dedup_floor > 0 && old["ref_seq"].as_i64().is_none_or(|seq| seq <= dedup_floor) {
                    old["reply_to"] = V::Null;
                    old["quote_of"] = V::Null;
                }
                if same(&old)? {
                    return Err(Fault("INVALID_INPUT", "Repeated post"));
                }
            }
        }
        let seq = number(
            &self.db.one(
                "INSERT INTO messages(room_id,author_id,body,reply_to,client_msg_id,created_at) VALUES(?,?,?,?,?,?) RETURNING seq",
                json!([room,id,body,reply,key,self.now]),
            )?["seq"],
        )?;
        *cost = 5;
        if !extra.metadata.is_empty() || extra.quote.is_some() || !extra.mentions.is_empty() {
            // Append and all sidecars share one transaction; a failed insert leaves no orphan.
            extra.save(self, seq, cost)?;
        }
        let by_seq = format!("{MESSAGE} WHERE m.seq=?");
        let sent = message(self.db.one(&by_seq, json!([id, seq]))?)?;
        if json_byte_len(&sent) + 2 > BYTE_LIMIT {
            return Err(Fault("TOO_LONG", "Message metadata too large"));
        }
        // Never enqueue on a chat_send retry. Message and Inbox commit together.
        self.enqueue(&sent, state, cost)?;
        self.push_message(&sent, cost)?;
        Ok(sent)
    }
    pub(super) fn delete(&self, id: &str, a: &V, state: &V, cost: &mut i64) -> Result<V> {
        let seq = number(&a["seq"])?;
        if seq == 0
            || a.as_object()
                .ok_or(INVALID)?
                .keys()
                .any(|k| !matches!(k.as_str(), "seq" | "epoch"))
        {
            return Err(INVALID);
        }
        // Check today's grant and join boundary even for a retry. Being the
        // owner never grants a right to remove somebody else's words.
        let row = self.db.one(
            "SELECT m.room_id,m.author_id,m.kind,a.role,a.permission,r.archived
             FROM messages m JOIN rooms r ON r.id=m.room_id
             JOIN room_access a ON a.room_id=m.room_id AND m.seq>a.since_seq
             WHERE a.viewer=? AND m.seq=?",
            json!([id, seq]),
        )?;
        if row["author_id"] != id || row["permission"] != "write" || row["archived"] != 0 {
            return Err(FORBIDDEN);
        }
        let deleted = json!({"seq":seq,"deleted":true});
        if row["kind"] == "deleted" {
            return Ok(deleted);
        }
        if row["kind"] != "text" {
            return Err(FORBIDDEN);
        }
        // Humans can remove content even at the storage watermark; an AI
        // still needs the current epoch and must honor every stop condition.
        if row["role"] == "agent" {
            self.check_write(id, a, state)?;
        }
        // Check Inbox eligibility before removing mentions and references.
        self.retract_inbox(&row, seq, &state["epoch"], cost)?;
        // The row keeps the sequence, foreign keys and idempotency key. A
        // late send retry cannot re-create the post under a fresh sequence.
        self.db.run(
            "UPDATE messages SET kind='deleted',body='',reply_to=NULL WHERE seq=?",
            json!([seq]),
        )?;
        // The same FK cascade removes the thumbnail and any segmented data.
        *cost += self.segment_removal_cost(seq)?;
        let files = self.db.query(
            "DELETE FROM attachment_data WHERE message_seq=? RETURNING id",
            json!([seq]),
        )?;
        self.db
            .run("DELETE FROM message_features WHERE seq=?", json!([seq]))?;
        self.db
            .run("DELETE FROM message_reactions WHERE seq=?", json!([seq]))?;
        let readers = self.db.query(
            "DELETE FROM message_reads WHERE seq=? RETURNING 1 AS removed",
            json!([seq]),
        )?;
        *cost += 3 + 5 * files.len() as i64 + readers.len() as i64;
        Ok(deleted)
    }
    pub(super) fn read(&self, id: &str, a: &V, wait: bool, state: &V) -> Result<V> {
        self.read_after_floor(id, a, wait, state, 0)
    }

    pub(super) fn read_after_floor(
        &self,
        id: &str,
        a: &V,
        wait: bool,
        state: &V,
        floor: i64,
    ) -> Result<V> {
        let n = limit(a, 50, 100)?;
        let room = if wait && a["room_id"].is_null() {
            None
        } else {
            Some(text(a, "room_id", 64)?)
        };
        if wait {
            if optional(&a["timeout_s"], 20)? > 20 {
                return Err(INVALID);
            }
            if state["paused"] == true {
                self.check_write(id, &json!({"epoch":state["epoch"]}), state)?
            }
        }
        if let Some(r) = room {
            self.room_access(id, r, false)?;
        }
        let forward = !a["after_seq"].is_null();
        if (forward && !a["before_seq"].is_null()) || (wait && !forward) {
            return Err(INVALID);
        }
        let edge = if forward {
            number(&a["after_seq"])?
        } else {
            optional(&a["before_seq"], 9_007_199_254_740_991)?
        };
        let room_filter = if room.is_some() {
            "m.room_id=? AND"
        } else {
            ""
        };
        let comparison = if forward { ">" } else { "<" };
        let order = if forward { "ASC" } else { "DESC" };
        let live_filter = if wait { "m.kind<>'deleted' AND" } else { "" };
        let q=format!("{MESSAGE} WHERE {room_filter} {live_filter} m.seq>? AND m.seq {comparison} ? AND m.author_id<>? ORDER BY m.seq {order} LIMIT ?");
        let exclude = if wait { id } else { "" };
        let (mut items, more) = page(edge, n, |boundary, count| {
            let args = if let Some(r) = room {
                json!([id, r, floor, boundary, exclude, count])
            } else {
                json!([id, floor, boundary, exclude, count])
            };
            let mut rows = self.db.query(&q, args)?;
            // Mask references before the page byte budget is calculated.
            if floor > 0 {
                for row in &mut rows {
                    if row["ref_seq"].as_i64().is_some_and(|seq| seq <= floor) {
                        row["ref_seq"] = V::Null;
                    }
                }
            }
            Ok(rows)
        })?;
        if !forward {
            items.reverse();
        }
        let after = items.last().map_or(V::Null, |v| v["seq"].clone());
        let before = items.first().map_or(V::Null, |v| v["seq"].clone());
        Ok(
            json!({"messages":items,"has_more":more,"next_after_seq":after,"next_before_seq":before,"epoch":state["epoch"]}),
        )
    }
    fn proof(&self, id: &str, base: i64, to: i64, through: i64) -> Result<V> {
        // The token fingerprint is signed, never returned. Rotation invalidates
        // in-flight receipts even if the new token has the same logical identity.
        let key = self
            .db
            .one("SELECT i.token_hash,h.generation FROM identities i JOIN membership h ON h.id=i.id WHERE i.id=?", json!([id]))?;
        let mac = sign(
            self.owner_hash,
            json!([
                "receipt-v3",
                id,
                key["token_hash"],
                key["generation"],
                base,
                to,
                through
            ]),
        );
        Ok(json!({"base":base,"to":to,"through":through,"mac":mac}))
    }
    fn validate(&self, id: &str, proof: &V, to: i64) -> Result<(i64, i64)> {
        let base = number(&proof["base"])?;
        let through = number(&proof["through"])?;
        let expected = self.proof(id, base, to, through)?;
        if !eq(text(proof, "mac", 64)?, text(&expected, "mac", 64)?) || proof["to"] != to {
            return Err(INVALID);
        }
        Ok((base, through))
    }
    pub(super) fn updates(&self, id: &str, a: &V, state: &V) -> Result<V> {
        let n = limit(a, 100, 200)?;
        let cursor = self.cursor(id)?;
        let since = optional(&a["since_seq"], cursor)?;
        let head = self.visible_head(id, cursor)?;
        let through = optional(&a["through_seq"], head)?;
        if through > head || since > through {
            return Err(INVALID);
        }
        // A manual historical jump is readable but cannot advance a stored cursor.
        let can_ack = if since == cursor {
            true
        } else if a["receipt"].is_null() {
            false
        } else {
            self.validate(id, &a["receipt"], since)? == (cursor, through)
        };
        let q = format!(
            "{MESSAGE} WHERE m.seq>? AND m.seq<=? AND m.author_id<>? AND m.kind<>'deleted' ORDER BY m.seq LIMIT ?"
        );
        let (items, more) = page(since, n, |edge, count| {
            self.db.query(&q, json!([id, edge, through, id, count]))
        })?;
        let next = if more {
            number(&items.last().ok_or(DB)?["seq"])?
        } else {
            through
        };
        let receipt = if can_ack {
            self.proof(id, cursor, next, through)?
        } else {
            V::Null
        };
        Ok(
            json!({"messages":items,"has_more":more,"next_since_seq":next,"through_seq":through,"receipt":receipt,"epoch":state["epoch"]}),
        )
    }
    pub(super) fn mark(&self, id: &str, a: &V, cost: &mut i64) -> Result<V> {
        let to = number(&a["up_to_seq"])?;
        let (base, _) = self.validate(id, &a["receipt"], to)?;
        let cursor = self.cursor(id)?;
        if to <= cursor {
            return Ok(json!({"cursor":cursor}));
        }
        if base != cursor || to > self.visible_head(id, cursor)? {
            return Err(CONFLICT);
        }
        self.db.run(
            "UPDATE identities SET cursor=? WHERE id=? AND cursor=?",
            json!([to, id, base]),
        )?;
        *cost = 1;
        Ok(json!({"cursor":to}))
    }
    pub(super) fn owner_mark(&self, id: &str, a: &V) -> Result<V> {
        let room = text(a, "room_id", 64)?;
        let seq = number(&a["up_to_seq"])?;
        self.message_access(id, seq, false)?;
        self.db.one(
            "SELECT seq FROM messages WHERE room_id=? AND seq=?",
            json!([room, seq]),
        )?;
        if id != OWNER {
            self.db.run("INSERT INTO member_read(id,room_id,last_seq) VALUES(?,?,?)
                ON CONFLICT(id,room_id) DO UPDATE SET last_seq=excluded.last_seq WHERE excluded.last_seq>member_read.last_seq",json!([id,room,seq]))?;
            return self.db.one(
                "SELECT last_seq FROM member_read WHERE id=? AND room_id=?",
                json!([id, room]),
            );
        }
        self.db.run("INSERT INTO owner_read VALUES(?,?) ON CONFLICT(room_id) DO UPDATE SET last_seq=excluded.last_seq WHERE excluded.last_seq>owner_read.last_seq",json!([room,seq]))?;
        self.db.one(
            "SELECT last_seq FROM owner_read WHERE room_id=?",
            json!([room]),
        )
    }
    pub(super) fn search(&self, id: &str, a: &V) -> Result<V> {
        let query = text(a, "query", 100)?;
        let q =
            format!("{MESSAGE} WHERE m.seq<? AND m.kind<>'deleted' AND instr(m.body,?)>0 ORDER BY m.seq DESC LIMIT ?");
        let (items, more) = page(9_007_199_254_740_991, 50, |edge, count| {
            self.db.query(&q, json!([id, edge, query, count]))
        })?;
        Ok(json!({"messages":items,"has_more":more}))
    }
    pub(super) fn export(&self, a: &V) -> Result<V> {
        let after = optional(&a["after_seq"], 0)?;
        let head = self.head()?;
        let through = optional(&a["through_seq"], head)?;
        if through > head || after > through {
            return Err(INVALID);
        }
        let q = format!("{MESSAGE} WHERE m.seq>? AND m.seq<=? ORDER BY m.seq LIMIT ?");
        let (items, more) = page(after, 200, |edge, count| {
            self.db.query(&q, json!([OWNER, edge, through, count]))
        })?;
        let next = if more {
            number(&items.last().ok_or(DB)?["seq"])?
        } else {
            through
        };
        let mut out =
            json!({"messages":items,"has_more":more,"next_after_seq":next,"through_seq":through});
        if after == 0 {
            out["rooms"] = json!(self.db.query(
                &format!("{ROOM} JOIN room_access a ON a.room_id=r.id AND a.viewer=?"),
                json!([OWNER])
            )?);
            out["identities"] = json!(self.db.query(
                "SELECT i.id,i.handle,i.display_name,i.kind,h.role,i.disabled,i.created_at FROM public_profiles i JOIN membership h ON h.id=i.id",
                json!([])
            )?);
            out["events"] = json!(self.db.query(
                "SELECT * FROM events WHERE substr(action,1,6)<>'grant:' OR EXISTS (
                     SELECT 1 FROM room_access a WHERE a.viewer='boss'
                     AND substr(action,7,length(a.room_id)+1)=a.room_id||':'
                 ) ORDER BY id",
                json!([])
            )?);
        }
        Ok(out)
    }
}
