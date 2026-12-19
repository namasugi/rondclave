//! Personal pins and owner-scoped room lifecycle transitions.
//! A room is removed from the single authorization view before the transaction
//! commits. Body disposal may span batches, but visibility never does.
use super::*;

const PAGE: usize = 16;

pub(super) fn fields(a: &V, allowed: &[&str]) -> Result<()> {
    if a.as_object()
        .ok_or(INVALID)?
        .keys()
        .all(|k| allowed.contains(&k.as_str()))
    {
        Ok(())
    } else {
        Err(INVALID)
    }
}

impl Call<'_> {
    pub(super) fn rooms(&self, id: &str, a: &V, agent: bool) -> Result<V> {
        self.room_list(id, a, agent, None, None)
    }

    pub(super) fn browser_rooms(&self, id: &str, cursor: i64) -> Result<V> {
        self.room_list(id, &json!({}), false, Some(cursor), None)
    }

    pub(super) fn browser_room(&self, id: &str, room: &str) -> Result<V> {
        self.room_list(id, &json!({}), false, Some(self.cursor(id)?), Some(room))
    }

    fn room_list(&self, id: &str, a: &V, agent: bool, browser_cursor: Option<i64>, selected: Option<&str>) -> Result<V> {
        fields(a, &["query", "viewer"])?;
        if agent && a.get("viewer").is_some() { return Err(INVALID); }
        let query = a.get("query").map(|_| text(a, "query", 100)).transpose()?;
        if agent && query.is_some() {
            return Err(FORBIDDEN);
        }
        // A single indexed, backwards seek per visible room. Never search
        // hidden history and then filter a global first page on the client.
        let (extra, join, filter) = if query.is_some() {
            (
                ",hit.seq AS match_seq,
                  substr(hit.body,max(1,instr(lower(hit.body),lower(?3))-28),160) AS match_body",
                "LEFT JOIN messages hit ON hit.seq=(
                   SELECT m.seq FROM messages m
                   WHERE m.room_id=r.id AND m.seq>a.since_seq AND m.kind='text'
                     AND instr(lower(m.body),lower(?3))>0
                   ORDER BY m.seq DESC LIMIT 1
                 )",
                "AND (hit.seq IS NOT NULL OR instr(lower(r.name),lower(?3))>0)",
            )
        } else {
            ("", "", "")
        };
        // One bounded response; extreme sidebars can use the existing full read.
        let limit = if browser_cursor.is_some() { "LIMIT 513" } else { "" };
        // The optional exact-room filter is internal renderer context, never
        // interpolated from a public request or used in place of the ACL.
        let exact = if selected.is_some() { "AND r.id=?3" } else { "" };
        let sql = format!(
            "SELECT r.id,r.name,r.topic,r.created_by,r.archived,r.created_at,a.visibility,
            a.permission='write' AS can_write, p.viewer IS NOT NULL AS pinned,
            COALESCE(v.version,0) AS room_version,
            COALESCE((SELECT MAX(seq) FROM messages WHERE room_id=r.id AND seq>a.since_seq),0) AS last_seq,
            CASE a.role WHEN 'owner' THEN COALESCE(o.last_seq,0)
            WHEN 'member' THEN COALESCE(u.last_seq,0) ELSE ?1 END AS read_seq,
            (SELECT COUNT(*) FROM messages WHERE room_id=r.id AND author_id<>a.viewer AND kind<>'deleted' AND seq>a.since_seq
             AND seq>CASE a.role WHEN 'owner' THEN COALESCE(o.last_seq,0)
             WHEN 'member' THEN COALESCE(u.last_seq,0) ELSE ?1 END) AS unread,
            (SELECT COUNT(*) FROM room_pinned_messages pm JOIN messages m ON m.seq=pm.seq
             WHERE pm.room_id=r.id AND pm.seq>a.since_seq AND m.kind='text') AS pinned_count
            {extra}
            FROM rooms r JOIN room_access a ON a.room_id=r.id
            LEFT JOIN owner_read o ON o.room_id=r.id
            LEFT JOIN member_read u ON u.room_id=r.id AND u.id=a.viewer
            LEFT JOIN room_pins p ON p.room_id=r.id AND p.viewer=a.viewer
            LEFT JOIN room_lifecycle v ON v.room_id=r.id
            {join}
            WHERE a.viewer=?2 {filter} {exact} ORDER BY pinned DESC,last_seq DESC,r.id {limit}"
        );
        let mut args = vec![json!(if let Some(cursor) = browser_cursor { cursor } else { self.cursor(id)? }), json!(id)];
        if let Some(q) = query {
            args.push(json!(q.trim()));
        } else if let Some(room) = selected {
            args.push(json!(room));
        }
        let mut rows = self.db.query(&sql, V::Array(args))?;
        for r in &mut rows {
            r["archived"] = json!(false);
            r["can_write"] = json!(r["can_write"] == 1);
            r["pinned"] = json!(r["pinned"] == 1);
            r["can_manage"] = json!(id == OWNER);
            r["can_pin"] = json!(!agent);
            if agent {
                let obj = r.as_object_mut().ok_or(DB)?;
                obj.remove("read_seq");
                obj.remove("pinned_count");
            }
        }
        Ok(V::Array(rows))
    }

    pub(super) fn archived_rooms(&self, a: &V) -> Result<V> {
        fields(a, &[])?;
        let mut rows = self.db.query(
            "SELECT r.id,r.name,r.topic,r.created_by,r.created_at,
               COALESCE(p.visibility,'private') AS visibility, COALESCE(v.version,0) AS room_version
             FROM rooms r LEFT JOIN room_policy p ON p.room_id=r.id
             LEFT JOIN room_lifecycle v ON v.room_id=r.id
             WHERE r.archived=1 AND COALESCE(v.deleted,0)=0 ORDER BY r.name,r.id",
            json!([]),
        )?;
        for r in &mut rows {
            r["archived"] = json!(true);
            r["can_manage"] = json!(true);
            r["pinned"] = json!(false);
            r["can_pin"] = json!(false);
            r["can_write"] = json!(false);
        }
        Ok(V::Array(rows))
    }

    /// Owner-only history. Do not reopen the regular access view, grant a
    /// capability to fetch files, acknowledge messages, or restart an Inbox.
    pub(super) fn read_archived_room(&self, a: &V) -> Result<V> {
        fields(
            a,
            &[
                "room_id",
                "expected_version",
                "before_seq",
                "after_seq",
                "limit",
            ],
        )?;
        let room = text(a, "room_id", 64)?;
        let expected = number(&a["expected_version"])?;
        let n = chat::limit(a, 50, 100)?;
        let forward = !a["after_seq"].is_null();
        if forward && !a["before_seq"].is_null() {
            return Err(INVALID);
        }
        let edge = if forward {
            number(&a["after_seq"])?
        } else if a["before_seq"].is_null() {
            9_007_199_254_740_991
        } else {
            number(&a["before_seq"])?
        };
        // Check every page inside the same transaction as its history read.
        // Closing and re-archiving a room invalidates the entire prior view.
        let row = self.db.one(
            "SELECT COALESCE(v.version,0) AS version,
                COALESCE((SELECT MAX(m.seq) FROM messages m WHERE m.room_id=r.id),0) AS head
             FROM rooms r LEFT JOIN room_lifecycle v ON v.room_id=r.id
             WHERE r.id=? AND r.archived=1 AND COALESCE(v.deleted,0)=0",
            json!([room]),
        )?;
        if row["version"] != expected {
            return Err(CONFLICT);
        }
        let (op, order) = if forward { (">", "ASC") } else { ("<", "DESC") };
        let query = format!(
            "SELECT m.seq,m.room_id,m.kind,m.created_at,m.reply_to,
                CASE WHEN m.kind='deleted' THEN NULL ELSE m.edited_at END AS edited_at,
                CASE WHEN m.kind='deleted' THEN '' ELSE m.body END AS body,
                i.id AS author_id,i.handle AS author_handle,i.display_name,i.kind AS author_kind,h.role AS author_role,
                EXISTS(SELECT 1 FROM deleted_agents da WHERE da.agent_id=m.author_id) AS author_deleted,
                x.quote_of,x.mentions_json,x.files_json,r.reactions_json,
                (SELECT handles_json FROM message_handles WHERE seq=x.seq) AS handles_json,
                ref.seq AS ref_seq,ref.kind AS ref_kind,
                CASE WHEN ref.kind='deleted' THEN '' ELSE substr(ref.body,1,241) END AS ref_body,
                ref.author_id AS ref_id,writer.display_name AS ref_name,writer.handle AS ref_handle,
                quoted.role AS ref_role,
                EXISTS(SELECT 1 FROM deleted_agents da WHERE da.agent_id=ref.author_id) AS ref_deleted
             FROM messages m JOIN public_profiles i ON i.id=m.author_id
             JOIN membership h ON h.id=m.author_id
             LEFT JOIN message_features x ON m.kind='text' AND x.seq=m.seq
             LEFT JOIN message_reactions r ON m.kind='text' AND r.seq=m.seq
             LEFT JOIN messages ref ON m.kind='text' AND ref.room_id=m.room_id
                AND ref.seq=COALESCE(m.reply_to,x.quote_of)
             LEFT JOIN public_profiles writer ON writer.id=ref.author_id
             LEFT JOIN membership quoted ON quoted.id=ref.author_id
             WHERE m.room_id=? AND m.seq{op}? ORDER BY m.seq {order} LIMIT ?"
        );
        let (mut items, more) = chat::page(edge, n, |boundary, count| {
            self.db.query(&query, json!([room, boundary, count]))
        })?;
        for item in &mut items {
            for file in item["attachments"].as_array_mut().ok_or(DB)? {
                file.as_object_mut()
                    .ok_or(DB)?
                    .retain(|k, _| matches!(k.as_str(), "name" | "mime" | "size"));
            }
        }
        if !forward {
            items.reverse();
        }
        let oldest = items.first().map(|v| &v["seq"]);
        let newest = items.last().map(|v| &v["seq"]);
        Ok(
            json!({"messages":items,"has_more":more,"next_before_seq":oldest,"next_after_seq":newest,"last_seq":row["head"]}),
        )
    }

    pub(super) fn pin_room(&self, id: &str, a: &V, state: &V, cost: &mut i64) -> Result<V> {
        fields(a, &["room_id", "pinned"])?;
        let room = text(a, "room_id", 64)?;
        let pin = a["pinned"].as_bool().ok_or(INVALID)?;
        self.room_access(id, room, false)?;
        let present = !self
            .db
            .query(
                "SELECT 1 FROM room_pins WHERE viewer=? AND room_id=?",
                json!([id, room]),
            )?
            .is_empty();
        if pin != present {
            if pin {
                self.check_write(id, a, state)?;
                self.db.run(
                    "INSERT INTO room_pins(viewer,room_id) VALUES(?,?)",
                    json!([id, room]),
                )?;
            } else {
                self.db.run(
                    "DELETE FROM room_pins WHERE viewer=? AND room_id=?",
                    json!([id, room]),
                )?;
            }
            *cost += 3;
        }
        Ok(json!({"ok":true}))
    }

    // Revoke signed read receipts at both edges of an archive gap. A receipt
    // issued while the room was hidden must not acknowledge restored history.
    fn change_access(&self, room: &str, cost: &mut i64) -> Result<()> {
        *cost += self.advance_unaffected_room_keys(None, room)?;
        let rows = self.db.query(
            "UPDATE membership SET generation=generation+1
             WHERE role<>'owner' AND id IN (SELECT viewer FROM room_access WHERE room_id=?)
             RETURNING 1 AS updated",
            json!([room]),
        )?;
        *cost += rows.len() as i64;
        Ok(())
    }

    /// Owner and narrowly authorized management caller share lifecycle guards.
    /// Return a private post-commit
    /// invalidation scope separately from the public {ok:true} response.
    pub(super) fn manage_room(
        &self,
        op: &str,
        a: &V,
        state: &V,
        cost: &mut i64,
    ) -> Result<Option<live::Change>> {
        let room = text(a, "room_id", 64)?;
        let expected = number(&a["expected_version"])?;
        let row = self.db.one(
            "SELECT r.name,r.archived,COALESCE(v.version,0) AS version FROM rooms r
             LEFT JOIN room_lifecycle v ON v.room_id=r.id
             WHERE r.id=? AND COALESCE(v.deleted,0)=0",
            json!([room]),
        )?;
        if row["version"] != expected {
            return Err(CONFLICT);
        }
        let archived = row["archived"] == 1;
        let deleted = op == "admin_delete_room";
        let mut change = live::Change::Room(room.into());
        if op == "admin_rename_room" {
            fields(a, &["room_id", "expected_version", "name"])?;
            if archived {
                return Err(CONFLICT);
            }
            let name = profile::label(text(a, "name", 80)?)?;
            if row["name"] == name {
                return Ok(None);
            }
            self.check_write(OWNER, a, state)?;
            self.db
                .run("UPDATE rooms SET name=? WHERE id=?", json!([name, room]))?;
        } else {
            if deleted {
                fields(a, &["room_id", "expected_version", "confirm_room_id"])?;
                if text(a, "confirm_room_id", 64)? != room {
                    return Err(INVALID);
                }
            } else {
                fields(a, &["room_id", "expected_version", "archived"])?;
                let target = a["archived"].as_bool().ok_or(INVALID)?;
                if target == archived {
                    return Ok(None);
                }
            }
            if deleted || !archived {
                *cost += self.retire_room_keys(None, Some(room))?;
                // Once the room is hidden, a normal Room event cannot reach
                // the old viewers. Snapshot only their IDs, never the content.
                let mut viewers = vec![OWNER.to_string()];
                if !archived {
                    for v in self.db.query(
                        "SELECT viewer FROM room_access WHERE room_id=? AND role='member'",
                        json!([room]),
                    )? {
                        viewers.push(text(&v, "viewer", 48)?.into());
                    }
                    self.change_access(room, cost)?;
                    if !deleted {
                        self.snapshot_managed_archive(room, cost)?;
                    }
                }
                let uploads = self.db.query("DELETE FROM attachment_uploads WHERE file_id IS NULL AND room_id=? RETURNING received",json!([room]))?;
                *cost += uploads::removal_cost(&uploads)?;
                change = live::Change::RoomLifecycle(room.into(), viewers);
                // Cascades fence inflight claims, attempts and watchers. A
                // restore never reactivates a notification destination.
                if self.db.inbox_host().is_some() {
                    let removed = self.db.query(
                        "DELETE FROM inbox_channels WHERE room_id=? RETURNING 1 AS removed",
                        json!([room]),
                    )?;
                    *cost += 4 * removed.len() as i64;
                    // Owner access does not bump generation on archive. Never
                    // revive queued/reserved old table tickets after restoring.
                    *cost += self.push_retire_table(room)?;
                }
                if deleted {
                    self.clear_managed_archive(room, cost)?;
                    self.db.run(
                        "UPDATE rooms SET archived=1,name='',topic='' WHERE id=?",
                        json!([room]),
                    )?;
                    for table in [
                        "room_grants",
                        "room_policy",
                        "owner_read",
                        "member_read",
                        "room_pins",
                        "room_pinned_messages",
                    ] {
                        let removed = self.db.query(
                            &format!("DELETE FROM {table} WHERE room_id=? RETURNING 1 AS removed"),
                            json!([room]),
                        )?;
                        *cost += 3 * removed.len() as i64;
                    }
                } else {
                    self.db
                        .run("UPDATE rooms SET archived=1 WHERE id=?", json!([room]))?;
                }
            } else {
                self.check_write(OWNER, a, state)?;
                self.db
                    .run("UPDATE rooms SET archived=0 WHERE id=?", json!([room]))?;
                self.change_access(room, cost)?;
                self.clear_managed_archive(room, cost)?;
                change=live::Change::RoomLifecycle(room.into(),vec![]);
            }
        }
        self.db.run(
            "INSERT INTO room_lifecycle(room_id,version,deleted) VALUES(?,?,?)
             ON CONFLICT(room_id) DO UPDATE SET version=excluded.version,deleted=excluded.deleted",
            json!([room, expected + 1, deleted as i64]),
        )?;
        *cost += 3;
        if deleted {
            self.db.run(
                "INSERT INTO room_purge(room_id,after_seq) VALUES(?,0)",
                json!([room]),
            )?;
            *cost += 2;
            // A small room has no deferred work. A hosted room can contain
            // hundreds of MiB: keep each cleanup transaction bounded.
            let mut cursor = 0;
            while let Some(next) = self.purge_page(room, cursor, cost)? {
                if self.db.inbox_host().is_some() {
                    break;
                }
                cursor = next;
            }
        }
        Ok(Some(change))
    }

    fn purge_page(&self, room: &str, after: i64, cost: &mut i64) -> Result<Option<i64>> {
        let seqs = self.db.query(
            "SELECT m.seq,EXISTS(SELECT 1 FROM attachment_data d WHERE d.message_seq=m.seq AND d.data_base64='') AS segmented
             FROM messages m WHERE m.room_id=? AND m.seq>? ORDER BY m.seq LIMIT ?",
            json!([room, after, PAGE + 1]),
        )?;
        if !seqs.is_empty() {
            // Delete at most one segmented post per hosted transaction.
            // Never let a page of full-size attachments monopolize the Hub.
            let count = seqs
                .iter()
                .take(PAGE)
                .position(|row| row["segmented"] == 1)
                .map_or(PAGE.min(seqs.len()), |i| i + 1);
            let through = number(&seqs[count - 1]["seq"])?;
            if seqs[count - 1]["segmented"] == 1 {
                *cost += self.segment_removal_cost(through)?;
            }
            let scope = "SELECT seq FROM messages WHERE room_id=? AND seq>? AND seq<=?";
            for (table, col, weight) in [
                ("attachment_data", "message_seq", 5),
                ("message_features", "seq", 1),
                ("message_reactions", "seq", 1),
                ("message_reads", "seq", 1),
                ("message_bookmarks", "seq", 1),
                ("room_pinned_messages", "seq", 1),
                ("message_mentions", "seq", 1),
            ] {
                let removed = self.db.query(
                    &format!("DELETE FROM {table} WHERE {col} IN ({scope}) RETURNING 1 AS removed"),
                    json!([room, after, through]),
                )?;
                *cost += weight * removed.len() as i64;
            }
            // Keep opaque sequence and retry keys. In particular, deleting the
            // high-water mark must never wind back join boundaries or cursors.
            self.db.run(
                "UPDATE messages SET body='',kind='deleted',reply_to=NULL,edited_at=NULL
                WHERE room_id=? AND seq>? AND seq<=?",
                json!([room, after, through]),
            )?;
            *cost += count as i64;
            if seqs.len() > count {
                self.db.run(
                    "UPDATE room_purge SET after_seq=? WHERE room_id=?",
                    json!([through, room]),
                )?;
                *cost += 1;
                return Ok(Some(through));
            }
        }
        self.db
            .run("DELETE FROM room_purge WHERE room_id=?", json!([room]))?;
        *cost += 2;
        Ok(None)
    }

    pub(crate) fn purge_pending(&self) -> Result<Reply> {
        let mut cost = 0;
        self.expire_uploads(&mut cost)?;
        let next = self
            .db
            .query(
                "SELECT q.room_id,q.after_seq FROM room_purge q
             JOIN room_lifecycle v ON v.room_id=q.room_id AND v.deleted=1
             ORDER BY q.rowid LIMIT 1",
                json!([]),
            )?
            .into_iter()
            .next();
        let mut due = self.db.one(
            "SELECT MIN(expires)*1000 AS due FROM attachment_uploads WHERE file_id IS NULL",
            json!([]),
        )?["due"]
            .as_i64();
        if let Some(next) = next {
            let next_page = if self.state()?["quota"] == true {
                (self.now / 86400 + 1) * 86_400_000
            } else {
                self.purge_page(
                    text(&next, "room_id", 64)?,
                    number(&next["after_seq"])?,
                    &mut cost,
                )?;
                self.db.inbox_host().ok_or(DB)?.now_ms + 1500
            };
            due = Some(due.map_or(next_page, |t| t.min(next_page)));
        }
        let mut reply = Reply::ok(json!(due));
        if cost > 0 && self.guard > 0 && self.meter(cost + 1)? {
            reply.wake = true;
            reply.change = Some(live::Change::Control);
        }
        Ok(reply)
    }
}
