//! Authorize a resource before inspecting its contents or returning a replay.
//! The same room_access relation gates room lists, message scans and sidecars.
use super::*;

fn permission(a: &V, allow_none: bool) -> Result<&str> {
    match a["permission"].as_str() {
        Some(p @ ("read" | "write")) => Ok(p),
        Some("none") if allow_none => Ok("none"),
        _ => Err(INVALID),
    }
}

impl Call<'_> {
    pub(super) fn room_access(&self, id: &str, room: &str, write: bool) -> Result<V> {
        let row = self.db.one(
            "SELECT permission,since_seq,visibility FROM room_access WHERE viewer=? AND room_id=?",
            json!([id, room]),
        )?;
        if write && row["permission"] != "write" {
            return Err(FORBIDDEN);
        }
        Ok(row)
    }

    pub(super) fn message_access(&self, id: &str, seq: i64, write: bool) -> Result<()> {
        let row = self.db.one(
            "SELECT a.permission FROM messages m JOIN room_access a
             ON a.room_id=m.room_id AND m.seq>a.since_seq WHERE a.viewer=? AND m.seq=?",
            json!([id, seq]),
        )?;
        if write && row["permission"] != "write" {
            return Err(FORBIDDEN);
        }
        Ok(())
    }

    // Outside a room only expose oneself, the owner and people with shared access.
    pub(super) fn participants(&self, id: &str, a: &V) -> Result<V> {
        let cols = "i.id,i.handle,i.display_name,h.role,i.kind,av.avatar_version";
        let profiles = "FROM public_profiles i JOIN membership h ON h.id=i.id
                        LEFT JOIN avatars av ON av.identity_id=i.id";
        let rows = if a["room_id"].is_null() {
            let sql = format!(
                "SELECT {cols} {profiles} WHERE i.disabled=0 AND
                (?='boss' OR i.id IN ('boss',?) OR EXISTS (
                    SELECT 1 FROM room_access mine JOIN room_access theirs
                    ON theirs.room_id=mine.room_id WHERE mine.viewer=? AND theirs.viewer=i.id
                )) ORDER BY i.id"
            );
            self.db.query(&sql, json!([id, id, id]))?
        } else {
            let room = text(a, "room_id", 64)?;
            self.room_access(id, room, false)?;
            self.room_participant_rows(room, None, None)?
        };
        Ok(V::Array(rows))
    }

    // Both the regular participant API and the browser's bounded watch must
    // project the same ACL-filtered agent badge identity; neither decides auth.
    pub(super) fn room_participant_rows(
        &self,
        room: &str,
        subset: Option<&str>,
        limit: Option<usize>,
    ) -> Result<Vec<V>> {
        let mut rows = self.db.query(
            "SELECT i.id,i.handle,i.display_name,h.role,i.kind,av.avatar_version,t.agent_type
             FROM room_access r JOIN public_profiles i ON i.id=r.viewer
             JOIN membership h ON h.id=i.id LEFT JOIN avatars av ON av.identity_id=i.id
             LEFT JOIN agent_types t ON t.agent_id=i.id
             WHERE r.room_id=?1 AND (?2 IS NULL OR i.id IN (SELECT value FROM json_each(?2)))
             ORDER BY i.id LIMIT ?3",
            json!([room, subset, limit.map(|n| n as i64).unwrap_or(-1)]),
        )?;
        for row in &mut rows {
            let selected = (row["role"] == "agent")
                .then(|| profile::canonical_agent_type(row).to_string());
            let out = row.as_object_mut().ok_or(DB)?;
            if let Some(selected) = selected {
                out.insert("agent_type".into(), json!(selected));
            } else {
                out.remove("agent_type");
            }
        }
        Ok(rows)
    }

    pub(super) fn reset_access(&self, id: &str) -> Result<()> {
        self.db.run(
            "UPDATE membership SET since_seq=?,generation=generation+1 WHERE id=?",
            json!([self.head()?, id]),
        )?;
        self.db
            .run("UPDATE identities SET cursor=0 WHERE id=?", json!([id]))?;
        self.db
            .run("DELETE FROM room_grants WHERE id=?", json!([id]))?;
        self.db
            .run("DELETE FROM room_pins WHERE viewer=?", json!([id]))?;
        self.db
            .run("DELETE FROM message_bookmarks WHERE viewer=?", json!([id]))?;
        self.db
            .run("DELETE FROM member_read WHERE id=?", json!([id]))
    }

    // Only the owner can reach these mutations. Grant changes are serialized with posts.
    pub(super) fn access(&self, op: &str, a: &V) -> Result<V> {
        self.expire_enrollments()?;
        match op {
            // A room editor needs eligible people and their effective seat in
            // this room, not invitation links, other grants or Hub defaults.
            "admin_access" if a.get("room_id").is_some() => {
                let room = text(a, "room_id", 64)?;
                self.room_access(OWNER, room, false)?;
                let seats = self.db.query(
                    "SELECT i.id,i.handle,i.display_name,h.role,
                        COALESCE((SELECT permission FROM room_access WHERE viewer=i.id AND room_id=?),'none') AS permission
                     FROM public_profiles i JOIN membership h ON h.id=i.id
                     WHERE h.role IN ('member','agent') AND i.disabled=0 ORDER BY h.role DESC,i.id",
                    json!([room]),
                )?;
                return Ok(json!({"room_id":room,"seats":seats}));
            }
            "admin_access" if a["pending_only"] == true => {
                return Ok(json!({"invites":self.pending_requests()?}))
            }
            "admin_access" => {
                return Ok(json!({
                    "invites": self.db.query(
                        "SELECT id,permission,expires,display_name,
                     CASE WHEN credential_id IS NULL THEN 'issued' ELSE 'pending' END AS status
                     FROM invitations WHERE expires>? ORDER BY expires,id",json!([self.now]))?,
                    "members": self.db.query(
                        "SELECT i.id,i.handle,i.display_name,h.permission FROM membership h JOIN public_profiles i ON i.id=h.id
                         WHERE h.role='member' AND i.disabled=0 ORDER BY i.id",json!([]))?,
                    "grants": self.db.query(
                        "SELECT g.room_id,g.id,g.permission FROM room_grants g JOIN identities i ON i.id=g.id
                         JOIN room_access r ON r.room_id=g.room_id AND r.role='owner'
                         WHERE i.disabled=0 ORDER BY g.room_id,g.id",json!([]))?,
                }))
            }
            "admin_invite" => {
                let p = permission(a, false)?;
                let id = hash(&format!("invitation-id:{}", self.random));
                let expires = self.now + 86400;
                self.db.run(
                    "INSERT INTO invitations(id,token_hash,permission,expires) VALUES(?,?,?,?)",
                    json!([id, hash(self.random), p, expires]),
                )?;
                self.event("invite")?;
                return Ok(json!({"id":id,"token":self.random,"expires":expires}));
            }
            "admin_cancel_invite" => {
                let id = text(a, "id", 64)?;
                // A stale link on the participants screen must not reject a newly
                // submitted request. Check and remove in the same transaction.
                if let Some(status) = a.get("status") {
                    let claimed = match status.as_str() {
                        Some("issued") => 0,
                        Some("pending") => 1,
                        _ => return Err(INVALID),
                    };
                    self.db.one(
                        "SELECT id FROM invitations WHERE id=? AND expires>? AND (credential_id IS NOT NULL)=?",
                        json!([id, self.now, claimed]),
                    )?;
                }
                self.db
                    .run("DELETE FROM invitations WHERE id=?", json!([id]))?;
                self.event("cancel_invite")?;
            }
            "admin_member" => {
                let id = text(a, "id", 48)?;
                let p = permission(a, true)?;
                self.db.one("SELECT i.id FROM membership h JOIN identities i ON i.id=h.id WHERE i.id=? AND h.role='member' AND i.disabled=0",json!([id]))?;
                if p == "none" {
                    self.db
                        .run("DELETE FROM passkeys WHERE identity_id=?", json!([id]))?;
                    self.db
                        .run("UPDATE identities SET disabled=1 WHERE id=?", json!([id]))?;
                    self.reset_access(id)?;
                } else {
                    self.db.run(
                        "UPDATE membership SET permission=?,generation=generation+1 WHERE id=?",
                        json!([p, id]),
                    )?;
                }
                self.event(&format!("member:{id}:{p}"))?;
            }
            "admin_grant" => {
                let id = text(a, "id", 48)?;
                let room = text(a, "room_id", 64)?;
                let p = permission(a, true)?;
                self.db.one(
                    "SELECT i.id FROM membership h JOIN identities i ON i.id=h.id
                    WHERE h.role<>'owner' AND i.id=? AND i.disabled=0",
                    json!([id]),
                )?;
                self.room_access(OWNER, room, false)?;
                // read<->write keeps the visible period. A gap always starts a new one.
                let existing = self.db.query(
                    "SELECT permission,since_seq FROM room_access WHERE viewer=? AND room_id=?",
                    json!([id, room]),
                )?;
                // Do not silently re-invite a removed participant from a stale editor.
                if let Some(expected) = a.get("expected_permission") {
                    let current = existing
                        .first()
                        .map_or("none", |row| row["permission"].as_str().unwrap_or_default());
                    if expected != current {
                        return Err(CONFLICT);
                    }
                }
                // Never revive a room credential after a changed/downgraded
                // grant. Other rooms for this agent are unaffected.
                self.retire_room_keys(Some(id), Some(room))?;
                self.advance_unaffected_room_keys(Some(id), room)?;
                if self.db.inbox_host().is_some() { self.retire_webhook_room(id,room)?; }
                let since = match existing.first() {
                    Some(row) if p != "none" => number(&row["since_seq"])?,
                    _ => self.head()?,
                };
                self.db.run("INSERT INTO room_grants(room_id,id,permission,since_seq) VALUES(?,?,?,?)
                    ON CONFLICT(room_id,id) DO UPDATE SET permission=excluded.permission,since_seq=excluded.since_seq",
                    json!([room,id,p,since]))?;
                self.db.run(
                    "UPDATE membership SET generation=generation+1 WHERE id=?",
                    json!([id]),
                )?;
                if p == "none" {
                    self.db.run(
                        "DELETE FROM room_pins WHERE viewer=? AND room_id=?",
                        json!([id, room]),
                    )?;
                    self.db.run(
                        "DELETE FROM message_bookmarks WHERE viewer=? AND seq IN (SELECT seq FROM messages WHERE room_id=?)",
                        json!([id, room]),
                    )?;
                    self.db.run(
                        "DELETE FROM member_read WHERE id=? AND room_id=?",
                        json!([id, room]),
                    )?;
                }
                if p == "read" && self.db.inbox_host().is_some() {
                    // Restoring a room grant must not silently restore reply
                    // permission on a previously downgraded external key.
                    self.db.run(
                        "DELETE FROM muse_service_actions WHERE channel_id IN (
                           SELECT channel_id FROM inbox_channels WHERE agent_id=? AND room_id=?)",
                        json!([id, room]),
                    )?;
                    self.db.run(
                        "UPDATE muse_service_routes SET permission='read',approval=?
                         WHERE permission='write' AND channel_id IN (
                           SELECT channel_id FROM inbox_channels WHERE agent_id=? AND room_id=?)",
                        json!([self.random, id, room]),
                    )?;
                    self.db.run(
                        "UPDATE muse_web_bindings SET permission='read'
                         WHERE permission='write' AND channel_id IN (
                           SELECT channel_id FROM inbox_channels WHERE agent_id=? AND room_id=?)",
                        json!([id, room]),
                    )?;
                }
                if p == "none" && self.db.inbox_host().is_some() {
                    // The generation for this room ends, not the agent's other subscriptions.
                    self.db.run(
                        "DELETE FROM inbox_channels WHERE agent_id=? AND room_id=?",
                        json!([id, room]),
                    )?;
                }
                self.event(&format!("grant:{room}:{id}:{p}"))?;
            }
            _ => return Err(NOT_FOUND),
        }
        if matches!(op, "admin_member" | "admin_grant") {
            self.db.run(
                "DELETE FROM attachment_uploads WHERE file_id IS NULL AND actor=? AND
                generation<>(SELECT generation FROM membership WHERE id=?)",
                json!([a["id"], a["id"]]),
            )?;
        }
        Ok(json!({"ok":true}))
    }

    pub(super) fn approve(&self, a: &V) -> Result<Reply> {
        let invite = text(a, "id", 64)?;
        let pending=self.db.one(
            "SELECT i.permission,i.display_name,i.user_id,i.credential_id,i.credential,i.confirmation_hash,i.failures,
                    p.binding FROM invitations i LEFT JOIN sso_pending p
                    ON p.invite_id=i.id AND p.credential_id=i.credential_id
             WHERE i.id=? AND i.expires>? AND i.credential_id IS NOT NULL",
            json!([invite,self.now]))?;
        if pending["confirmation_hash"].is_null() {
            // A missing code alone is never enough. Only a completed, verified
            // OIDC + WebAuthn registration can supply this bound evidence.
            if !pending["binding"].is_string()
                || a["method"] != "sso"
                || a.get("confirmation").is_some()
            {
                return Err(INVALID);
            }
        } else {
            if !pending["binding"].is_null() || (!a["method"].is_null() && a["method"] != "code") {
                return Err(INVALID);
            }
            let confirmation = text(a, "confirmation", 6)?;
            let expected = sign(
                self.owner_hash,
                json!(["confirmation", invite, confirmation]),
            );
            if !eq(&expected, pending["confirmation_hash"].as_str().ok_or(DB)?) {
                if number(&pending["failures"])? >= 4 {
                    self.db
                        .run("DELETE FROM invitations WHERE id=?", json!([invite]))?;
                } else {
                    self.db.run(
                        "UPDATE invitations SET failures=failures+1 WHERE id=?",
                        json!([invite]),
                    )?;
                }
                // No other changes on a mismatch. Commit the attempt counter.
                return Ok(Reply::error(Fault(
                    "INVALID_INPUT",
                    "Check the confirmation number",
                )));
            }
        }
        let id = format!("m_{}", &self.random[..24]);
        // No bearer token is ever issued to this legacy author row.
        self.db.run("INSERT INTO identities(id,display_name,role,kind,created_at) VALUES(?,?,'agent','human',?)",
            json!([id,pending["display_name"],self.now]))?;
        self.db.run(
            "INSERT INTO membership(id,role,permission,since_seq) VALUES(?,'member',?,?)",
            json!([id, pending["permission"], self.head()?]),
        )?;
        self.db.run("INSERT INTO passkeys(id,identity_id,user_id,credential,stamp,created_at) VALUES(?,?,?,?,?,?)",
            json!([pending["credential_id"],id,pending["user_id"],pending["credential"],hash(self.random),self.now]))?;
        self.db
            .run("DELETE FROM invitations WHERE id=?", json!([invite]))?;
        self.event(&format!("approve:{id}"))?;
        let mut approved = Reply::ok(
            json!({"id":id,"display_name":pending["display_name"],"permission":pending["permission"]}),
        );
        approved.change = Some(live::Change::Owner);
        Ok(approved)
    }
}
