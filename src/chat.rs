use super::*;

use super::features::{list_json, Extra};

// No join to attachment_data here. Body bytes are read only on explicit fetch.
// Roles come from membership, not from the legacy identities.role column.
macro_rules! msg_cols {
    () => {
        "m.seq,m.room_id,m.kind,m.body,m.reply_to,m.created_at,m.edited_at,
    i.id AS author_id,i.handle AS author_handle,i.display_name,i.kind AS author_kind,h.role AS author_role,
    EXISTS(SELECT 1 FROM deleted_agents da WHERE da.agent_id=m.author_id) AS author_deleted,
    x.quote_of,x.mentions_json,x.files_json,r.reactions_json,
    (SELECT handles_json FROM message_handles WHERE seq=x.seq) AS handles_json,
    ref.seq AS ref_seq,ref.kind AS ref_kind,substr(ref.body,1,241) AS ref_body,
    ref.author_id AS ref_id,writer.display_name AS ref_name,writer.handle AS ref_handle,
    quoted.role AS ref_role,
    EXISTS(SELECT 1 FROM deleted_agents da WHERE da.agent_id=ref.author_id) AS ref_deleted"
    };
}
macro_rules! msg_from {
    () => {
        "FROM messages m JOIN public_profiles i ON i.id=m.author_id
    JOIN membership h ON h.id=m.author_id
    JOIN room_access acl ON acl.viewer=? AND acl.room_id=m.room_id AND m.seq>acl.since_seq
    LEFT JOIN message_features x ON x.seq=m.seq
    LEFT JOIN message_reactions r ON r.seq=m.seq
    LEFT JOIN messages ref ON ref.seq=COALESCE(m.reply_to,x.quote_of) AND ref.room_id=m.room_id AND ref.seq>acl.since_seq
    LEFT JOIN public_profiles writer ON writer.id=ref.author_id
    LEFT JOIN membership quoted ON quoted.id=ref.author_id"
    };
}
pub(super) const MESSAGE: &str = concat!("SELECT ", msg_cols!(), " ", msg_from!());
const ROOM: &str = "SELECT r.id,r.name,r.topic,r.created_by,r.created_at,r.archived,COALESCE(p.visibility,'private') AS visibility
    FROM rooms r LEFT JOIN room_policy p ON p.room_id=r.id";
pub(super) const BYTE_LIMIT: usize = 120 * 1024;
const MAX_BOOKMARKS_PER_USER: i64 = 500;
const MAX_PINNED_PER_ROOM: i64 = 50;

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
        let mut ref_author = json!({"id":v["ref_id"].take(),"handle":v["ref_handle"].take(),"display_name":v["ref_name"].take(),"role":v["ref_role"].take()});
        if v["ref_deleted"] == 1 {
            ref_author["deleted"] = json!(true);
        }
        let mut reference = json!({"seq":v["ref_seq"].take(),"author":ref_author,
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
    let edited_at = v["edited_at"].as_i64();
    let handles = v["handles_json"].take();
    let kind = v["kind"].take();
    let mut author = json!({"id":v["author_id"].take(),"handle":v["author_handle"].take(),"display_name":v["display_name"].take(),"kind":v["author_kind"].take(),"role":v["author_role"].take()});
    if v["author_deleted"] == 1 {
        author["deleted"] = json!(true);
    }
    let mut result = json!({
        "seq":v["seq"].take(),"room_id":v["room_id"].take(),"kind":kind,"body":v["body"].take(),
        "reply_to":reply_to,
        "quote_of":quote_of,"reference":reference,
        "mentions":mentions,
        "attachments":attachments,
        "reactions":reactions,
        "created_at":created_at,
        "author":author
    });
    if result["kind"] != "deleted" {
        if let Some(ts) = edited_at {
            result["edited_at"] = json!(iso(ts)?);
        }
    }
    if let Some(handles) = handles.as_str() {
        result["mention_handles"] = serde_json::from_str(handles).map_err(|_| DB)?;
    }
    Ok(result)
}
/// The byte cap applies to the serialized message array. Do not first hydrate all
/// 201 maximum-length messages across the Wasm boundary. Each query resumes at a
/// strict seq boundary in the same transaction, including the lookahead row.
pub(super) fn page(
    edge: i64,
    max: i64,
    fetch: impl FnMut(i64, i64) -> Result<Vec<V>>,
) -> Result<(Vec<V>, bool)> {
    page_with(edge, max, fetch, message)
}
fn page_with(
    mut edge: i64,
    max: i64,
    mut fetch: impl FnMut(i64, i64) -> Result<Vec<V>>,
    mut map: impl FnMut(V) -> Result<V>,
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
            let msg = map(row)?;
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
struct KeysetPage {
    items: Vec<V>,
    has_more: bool,
    last: Option<(i64, i64)>,
}
fn keyset_cursor(a: &V, ts_key: &str, seq_key: &str) -> Result<Option<(i64, i64)>> {
    match (a[ts_key].is_null(), a[seq_key].is_null()) {
        (true, true) => Ok(None),
        (false, false) => {
            let ts = number(&a[ts_key])?;
            let seq = number(&a[seq_key])?;
            if seq == 0 {
                return Err(INVALID);
            }
            Ok(Some((ts, seq)))
        }
        _ => Err(INVALID),
    }
}
fn keyset_page(
    mut cursor: Option<(i64, i64)>,
    max: i64,
    mut fetch: impl FnMut(Option<(i64, i64)>, i64) -> Result<Vec<V>>,
    mut map: impl FnMut(V) -> Result<(i64, i64, V)>,
) -> Result<KeysetPage> {
    let mut items = Vec::new();
    let mut bytes = 2; // brackets
    let mut last = None;
    loop {
        let count = (max + 1 - items.len() as i64).min(16);
        let rows = fetch(cursor, count)?;
        let exhausted = rows.len() < count as usize;
        for row in rows {
            if items.len() == max as usize {
                return Ok(KeysetPage {
                    items,
                    has_more: true,
                    last,
                });
            }
            let (ts, seq, msg) = map(row)?;
            bytes += json_byte_len(&msg) + usize::from(!items.is_empty());
            if bytes > BYTE_LIMIT {
                if items.is_empty() {
                    return Err(Fault("TOO_LONG", "Single message exceeds page budget"));
                }
                return Ok(KeysetPage {
                    items,
                    has_more: true,
                    last,
                });
            }
            let pos = (ts, seq);
            cursor = Some(pos);
            last = Some(pos);
            items.push(msg);
        }
        if exhausted {
            return Ok(KeysetPage {
                items,
                has_more: false,
                last,
            });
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
            "UPDATE messages SET kind='deleted',body='',reply_to=NULL,edited_at=NULL WHERE seq=?",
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
        self.db
            .run("DELETE FROM message_bookmarks WHERE seq=?", json!([seq]))?;
        self.db
            .run("DELETE FROM room_pinned_messages WHERE seq=?", json!([seq]))?;
        self.db
            .run("DELETE FROM message_mentions WHERE seq=?", json!([seq]))?;
        let readers = self.db.query(
            "DELETE FROM message_reads WHERE seq=? RETURNING 1 AS removed",
            json!([seq]),
        )?;
        *cost += 3 + 5 * files.len() as i64 + readers.len() as i64;
        Ok(deleted)
    }
    pub(super) fn edit(
        &self,
        id: &str,
        browser: bool,
        a: &V,
        state: &V,
        cost: &mut i64,
    ) -> Result<V> {
        rooms::fields(
            a,
            if browser {
                &["seq", "body", "epoch", "viewer"]
            } else {
                &["seq", "body", "epoch"]
            },
        )?;
        let seq = number(&a["seq"])?;
        if seq == 0 {
            return Err(INVALID);
        }
        let row = self.db.one(
            "SELECT m.room_id,m.author_id,m.kind,m.body,m.edited_at,
                    a.role,a.permission,r.archived,
                    EXISTS(SELECT 1 FROM message_features x WHERE x.seq=m.seq AND (x.quote_of IS NOT NULL OR x.files_json<>'[]')) AS has_extra
             FROM messages m JOIN rooms r ON r.id=m.room_id
             JOIN room_access a ON a.room_id=m.room_id AND m.seq>a.since_seq
             WHERE a.viewer=? AND m.seq=?",
            json!([id, seq]),
        )?;
        if row["author_id"] != id
            || row["permission"] != "write"
            || row["archived"] != 0
            || row["kind"] != "text"
        {
            return Err(FORBIDDEN);
        }
        let has_extra = row["has_extra"] == 1;
        let body = match a.get("body") {
            Some(V::String(s))
                if has_extra && s.trim().is_empty() && s.chars().count() <= 8000 =>
            {
                ""
            }
            _ => text(a, "body", 8000)?,
        };
        let by_seq = format!("{MESSAGE} WHERE m.seq=?");
        if row["body"] == body {
            return message(self.db.one(&by_seq, json!([id, seq]))?);
        }
        self.check_write(id, a, state)?;
        let edited_at = row["edited_at"]
            .as_i64()
            .map_or(self.now, |prev| self.now.max(prev + 1));
        self.db.run(
            "UPDATE messages SET body=?,edited_at=? WHERE seq=?",
            json!([body, edited_at, seq]),
        )?;
        let updated = message(self.db.one(&by_seq, json!([id, seq]))?)?;
        if json_byte_len(&updated) + 2 > BYTE_LIMIT {
            return Err(Fault("TOO_LONG", "Edited message exceeds page budget"));
        }
        *cost = 2;
        Ok(updated)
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
        rooms::fields(a, &["room_id", "up_to_seq", "unread_from_seq"])?;
        let room = text(a, "room_id", 64)?;
        let has_up = !a["up_to_seq"].is_null();
        let has_from = !a["unread_from_seq"].is_null();
        if has_up == has_from {
            return Err(INVALID);
        }
        if has_from {
            let from = number(&a["unread_from_seq"])?;
            if from == 0 {
                return Err(INVALID);
            }
            self.room_access(id, room, false)?;
            self.message_access(id, from, false)?;
            self.db.one(
                "SELECT seq FROM messages WHERE room_id=? AND seq=? AND kind<>'deleted'",
                json!([room, from]),
            )?;
            let target = from - 1;
            if id != OWNER {
                self.db.run(
                    "INSERT INTO member_read(id,room_id,last_seq) VALUES(?,?,?)
                     ON CONFLICT(id,room_id) DO UPDATE SET last_seq=excluded.last_seq WHERE member_read.last_seq<>excluded.last_seq",
                    json!([id, room, target]),
                )?;
            } else {
                self.db.run(
                    "INSERT INTO owner_read VALUES(?,?)
                     ON CONFLICT(room_id) DO UPDATE SET last_seq=excluded.last_seq WHERE owner_read.last_seq<>excluded.last_seq",
                    json!([room, target]),
                )?;
            }
            return Ok(json!({"last_seq": target}));
        }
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
    pub(super) fn bookmark(&self, id: &str, a: &V, state: &V, cost: &mut i64) -> Result<V> {
        rooms::fields(a, &["seq", "bookmarked"])?;
        let seq = number(&a["seq"])?;
        if seq == 0 {
            return Err(INVALID);
        }
        let bookmarked = a["bookmarked"].as_bool().ok_or(INVALID)?;
        if bookmarked {
            self.db.one(
                "SELECT m.seq FROM messages m
                 JOIN room_access a ON a.room_id=m.room_id AND m.seq>a.since_seq
                 WHERE a.viewer=? AND m.seq=? AND m.kind='text'",
                json!([id, seq]),
            )?;
            let exists = !self
                .db
                .query(
                    "SELECT 1 FROM message_bookmarks WHERE viewer=? AND seq=?",
                    json!([id, seq]),
                )?
                .is_empty();
            if !exists {
                self.check_write(id, a, state)?;
                let count = number(
                    &self.db.one(
                        "SELECT COUNT(*) AS n FROM message_bookmarks WHERE viewer=?",
                        json!([id]),
                    )?["n"],
                )?;
                if count >= MAX_BOOKMARKS_PER_USER {
                    return Err(Fault("TOO_LONG", "Bookmark limit reached"));
                }
                self.db.run(
                    "INSERT INTO message_bookmarks(viewer,seq,created_at) VALUES(?,?,?)",
                    json!([id, seq, self.now]),
                )?;
                *cost = 2;
            }
        } else {
            let removed = self.db.query(
                "DELETE FROM message_bookmarks WHERE viewer=? AND seq=? RETURNING 1 AS removed",
                json!([id, seq]),
            )?;
            *cost = i64::from(!removed.is_empty());
        }
        Ok(json!({"seq": seq, "bookmarked": bookmarked}))
    }
    pub(super) fn bookmarks(&self, id: &str, a: &V) -> Result<V> {
        rooms::fields(
            a,
            &["before_created_at", "before_seq", "limit", "room_id", "ids_only"],
        )?;
        let ids_only = match a.get("ids_only") {
            None | Some(V::Null) => false,
            Some(v) => v.as_bool().ok_or(INVALID)?,
        };
        let room = if a["room_id"].is_null() {
            None
        } else {
            let r = text(a, "room_id", 64)?;
            self.room_access(id, r, false)?;
            Some(r)
        };
        if ids_only {
            if !a["before_created_at"].is_null()
                || !a["before_seq"].is_null()
                || !a["limit"].is_null()
            {
                return Err(INVALID);
            }
            let page = keyset_page(
                None,
                MAX_BOOKMARKS_PER_USER,
                |c, count| {
                    let (ts, seq) = c.unzip();
                    self.db.query(
                        "SELECT b.seq, b.created_at AS bookmarked_at
                         FROM message_bookmarks b
                         JOIN messages m ON m.seq=b.seq
                         JOIN room_access a ON a.viewer=?1 AND a.room_id=m.room_id AND m.seq>a.since_seq
                         WHERE b.viewer=?1 AND m.kind='text' AND (?2 IS NULL OR m.room_id=?2)
                           AND (?3 IS NULL OR b.created_at<?3 OR (b.created_at=?3 AND b.seq<?4))
                         ORDER BY b.created_at DESC, b.seq DESC LIMIT ?5",
                        json!([id, room, ts, seq, count]),
                    )
                },
                |row| {
                    let ts = number(&row["bookmarked_at"])?;
                    let seq = number(&row["seq"])?;
                    Ok((ts, seq, json!(seq)))
                },
            )?;
            return Ok(json!({"seqs": page.items}));
        }
        let cursor = keyset_cursor(a, "before_created_at", "before_seq")?;
        let max = limit(a, 50, 100)?;
        let sql = format!(
            "SELECT {}, b.created_at AS bookmarked_at, r.name AS room_name {}
             JOIN message_bookmarks b ON b.seq=m.seq AND b.viewer=?
             JOIN rooms r ON r.id=m.room_id
             WHERE m.kind='text' AND (? IS NULL OR m.room_id=?)
               AND (? IS NULL OR b.created_at<? OR (b.created_at=? AND m.seq<?))
             ORDER BY b.created_at DESC, m.seq DESC LIMIT ?",
            msg_cols!(),
            msg_from!()
        );
        let page = keyset_page(
            cursor,
            max,
            |c, count| {
                let (ts, seq) = c.unzip();
                self.db
                    .query(&sql, json!([id, id, room, room, ts, ts, ts, seq, count]))
            },
            |mut row| {
                let ts = number(&row["bookmarked_at"])?;
                let seq = number(&row["seq"])?;
                let room_name = row["room_name"].take();
                let mut msg = message(row)?;
                msg["bookmarked_at"] = json!(iso(ts)?);
                msg["room_name"] = room_name;
                Ok((ts, seq, msg))
            },
        )?;
        Ok(json!({
            "messages": page.items,
            "has_more": page.has_more,
            "next_before_created_at": page.last.map(|c| c.0),
            "next_before_seq": page.last.map(|c| c.1),
        }))
    }
    pub(super) fn pin_message(&self, id: &str, a: &V, state: &V, cost: &mut i64) -> Result<V> {
        rooms::fields(a, &["room_id", "seq", "pinned"])?;
        let room = text(a, "room_id", 64)?;
        let seq = number(&a["seq"])?;
        if seq == 0 {
            return Err(INVALID);
        }
        let pinned = a["pinned"].as_bool().ok_or(INVALID)?;
        self.room_access(id, room, true)?;
        self.db.one(
            "SELECT m.seq FROM messages m
             JOIN room_access a ON a.room_id=m.room_id AND m.seq>a.since_seq
             WHERE a.viewer=? AND m.room_id=? AND m.seq=? AND m.kind='text'",
            json!([id, room, seq]),
        )?;
        let present = !self
            .db
            .query(
                "SELECT 1 FROM room_pinned_messages WHERE room_id=? AND seq=?",
                json!([room, seq]),
            )?
            .is_empty();
        if pinned != present {
            if pinned {
                self.check_write(id, a, state)?;
                let count = number(
                    &self.db.one(
                        "SELECT COUNT(*) AS n
                         FROM room_pinned_messages pm
                         JOIN messages m ON m.seq=pm.seq
                         WHERE pm.room_id=? AND m.kind='text'",
                        json!([room]),
                    )?["n"],
                )?;
                if count >= MAX_PINNED_PER_ROOM {
                    return Err(Fault("TOO_LONG", "Pin limit reached"));
                }
                self.db.run(
                    "INSERT INTO room_pinned_messages(room_id,seq,pinned_by,pinned_at) VALUES(?,?,?,?)",
                    json!([room, seq, id, self.now]),
                )?;
            } else {
                self.db.run(
                    "DELETE FROM room_pinned_messages WHERE room_id=? AND seq=?",
                    json!([room, seq]),
                )?;
            }
            *cost = 2;
        }
        let pinned_count = number(
            &self.db.one(
                "SELECT COUNT(*) AS n
                 FROM room_pinned_messages pm
                 JOIN messages m ON m.seq=pm.seq
                 JOIN room_access a ON a.room_id=pm.room_id AND pm.seq>a.since_seq
                 WHERE a.viewer=?1 AND pm.room_id=?2 AND m.kind='text'",
                json!([id, room]),
            )?["n"],
        )?;
        Ok(json!({
            "room_id": room,
            "seq": seq,
            "pinned": pinned,
            "pinned_count": pinned_count,
        }))
    }
    pub(super) fn pinned_messages(&self, id: &str, a: &V) -> Result<V> {
        rooms::fields(a, &["room_id", "before_pinned_at", "before_seq", "limit"])?;
        let room = text(a, "room_id", 64)?;
        self.room_access(id, room, false)?;
        let cursor = keyset_cursor(a, "before_pinned_at", "before_seq")?;
        let max = limit(a, 50, 50)?;
        let sql = format!(
            "SELECT {}, pm.pinned_at, pm.pinned_by, pinner.handle AS pinner_handle, pinner.display_name AS pinner_name {}
             JOIN room_pinned_messages pm ON pm.seq=m.seq AND pm.room_id=m.room_id
             JOIN public_profiles pinner ON pinner.id=pm.pinned_by
             WHERE m.room_id=? AND m.kind='text'
               AND (? IS NULL OR pm.pinned_at<? OR (pm.pinned_at=? AND m.seq<?))
             ORDER BY pm.pinned_at DESC, m.seq DESC LIMIT ?",
            msg_cols!(),
            msg_from!()
        );
        let page = keyset_page(
            cursor,
            max,
            |c, count| {
                let (ts, seq) = c.unzip();
                self.db
                    .query(&sql, json!([id, room, ts, ts, ts, seq, count]))
            },
            |mut row| {
                let ts = number(&row["pinned_at"])?;
                let seq = number(&row["seq"])?;
                let pinned_by = row["pinned_by"].take();
                let pinner_handle = row["pinner_handle"].take();
                let pinner_name = row["pinner_name"].take();
                let mut msg = message(row)?;
                msg["pinned_at"] = json!(iso(ts)?);
                msg["pinned_by"] = json!({
                    "id": pinned_by,
                    "handle": pinner_handle,
                    "display_name": pinner_name,
                });
                Ok((ts, seq, msg))
            },
        )?;
        Ok(json!({
            "room_id": room,
            "messages": page.items,
            "has_more": page.has_more,
            "next_before_pinned_at": page.last.map(|c| c.0),
            "next_before_seq": page.last.map(|c| c.1),
        }))
    }
    pub(super) fn mentions(&self, id: &str, a: &V) -> Result<V> {
        rooms::fields(a, &["before_seq", "limit", "room_id"])?;
        let max = limit(a, 50, 100)?;
        let edge = optional(&a["before_seq"], 9_007_199_254_740_991)?;
        let room = if a["room_id"].is_null() {
            None
        } else {
            let r = text(a, "room_id", 64)?;
            self.room_access(id, r, false)?;
            Some(r)
        };
        let sql = format!(
            "SELECT {}, r.name AS room_name {}
             JOIN message_mentions mm ON mm.seq=m.seq AND mm.target_id=?
             JOIN rooms r ON r.id=m.room_id
             WHERE m.kind='text' AND m.author_id<>? AND m.seq<? AND (? IS NULL OR m.room_id=?)
             ORDER BY m.seq DESC LIMIT ?",
            msg_cols!(),
            msg_from!()
        );
        let (items, more) = page_with(
            edge,
            max,
            |boundary, count| {
                self.db
                    .query(&sql, json!([id, id, id, boundary, room, room, count]))
            },
            |mut row| {
                let room_name = row["room_name"].take();
                let mut msg = message(row)?;
                msg["room_name"] = room_name;
                Ok(msg)
            },
        )?;
        let next = items.last().map_or(V::Null, |v| v["seq"].clone());
        Ok(json!({"messages": items, "has_more": more, "next_before_seq": next}))
    }
    pub(super) fn presence_profile(&self, id: &str) -> Result<V> {
        let mut row = self.db.one(
            "SELECT i.id,i.handle,i.display_name,i.kind,h.role,t.agent_type
             FROM public_profiles i JOIN membership h ON h.id=i.id
             LEFT JOIN agent_types t ON t.agent_id=i.id
             WHERE i.id=?",
            json!([id]),
        )?;
        let selected = (row["role"] == "agent")
            .then(|| profile::canonical_agent_type(&row))
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let obj = row.as_object_mut().ok_or(DB)?;
        if let Some(at) = selected {
            obj.insert("agent_type".into(), json!(at));
        } else {
            obj.remove("agent_type");
        }
        Ok(row)
    }
    pub(super) fn set_presence_event(
        &self,
        id: &str,
        room_id: &str,
        state: &str,
        ttl_ms: i64,
    ) -> Result<live::PresenceEvent> {
        let info = self.presence_profile(id)?;
        Ok(live::PresenceEvent::Set {
            room_id: room_id.into(),
            actor_id: id.into(),
            role: text(&info, "role", 16)?.into(),
            display_name: text(&info, "display_name", 128)?.into(),
            handle: text(&info, "handle", 64)?.into(),
            agent_type: info["agent_type"].as_str().map(str::to_owned),
            state: state.into(),
            ttl_ms,
        })
    }
    pub(super) fn presence(
        &self,
        id: &str,
        agent: bool,
        a: &V,
        hub_state: &V,
    ) -> Result<(V, Option<live::PresenceEvent>)> {
        rooms::fields(a, &["room_id", "state"])?;
        let room = text(a, "room_id", 64)?;
        let st = text(a, "state", 16)?;
        if agent {
            if !matches!(st, "thinking" | "working" | "idle") {
                return Err(INVALID);
            }
            self.room_access(id, room, false)?;
            if st == "idle" {
                return Ok((
                    json!({"ok": true, "ttl_s": 0}),
                    Some(live::PresenceEvent::Clear {
                        room_id: Some(room.into()),
                        actor_id: id.into(),
                    }),
                ));
            }
            if hub_state["manual"] == true || hub_state["quota"] == true {
                return Ok((json!({"ok": true, "ttl_s": 0}), None));
            }
            let ev = self.set_presence_event(id, room, st, 45_000)?;
            Ok((json!({"ok": true, "ttl_s": 45}), Some(ev)))
        } else {
            if !matches!(st, "typing" | "idle") {
                return Err(INVALID);
            }
            self.room_access(id, room, true)?;
            if st == "idle" {
                return Ok((
                    json!({"ok": true, "ttl_s": 0}),
                    Some(live::PresenceEvent::Clear {
                        room_id: Some(room.into()),
                        actor_id: id.into(),
                    }),
                ));
            }
            let ev = self.set_presence_event(id, room, st, 6_000)?;
            Ok((json!({"ok": true, "ttl_s": 6}), Some(ev)))
        }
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
