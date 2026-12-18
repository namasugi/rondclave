//! Ordinary agent credentials can opt into a short management allowlist.
//! No delegated call uses the owner's identity or owner-only dispatcher.
use super::*;
use crate::rooms::fields;

const REQUEST_TTL: i64 = 86_400;
const REQUEST_LIMIT: i64 = 40;
const PER_AGENT_LIMIT: i64 = 8;
const AUDIT_LIMIT: i64 = 120;
const APPROVAL_NEEDED: Fault = Fault("REAUTH_REQUIRED", "Sign in with your passkey again");

pub(super) const OPS: &[&str] = &[
    "manage_overview",
    "manage_archived_rooms",
    "manage_room_agents",
    "manage_rename_room",
    "manage_archive_room",
    "manage_invite_agent",
    "manage_agent_room_access",
];

struct Grant<'a> {
    room: &'a str,
    target: &'a str,
    expected: &'a str,
    permission: &'a str,
    generation: V,
}

impl Call<'_> {
    pub(super) fn management_enabled(&self, id: &str) -> Result<bool> {
        Ok(!self
            .db
            .query(
                "SELECT 1 FROM agent_management WHERE agent_id=?",
                json!([id]),
            )?
            .is_empty())
    }

    pub(super) fn management_count(&self) -> Result<V> {
        Ok(self.db.one(
            "SELECT COUNT(*) AS n FROM management_requests WHERE expires>?",
            json!([self.now]),
        )?["n"]
            .clone())
    }

    // Audit only stable IDs and action names, never link, credential, or room contents.
    fn log_management(
        &self,
        actor: &str,
        action: &str,
        target: &str,
        cost: &mut i64,
    ) -> Result<()> {
        self.db.run(
            "INSERT INTO management_audit(actor_id,action,target,created_at) VALUES(?,?,?,?)",
            json!([actor, action, target, self.now]),
        )?;
        let pruned = self.db.query(
            "DELETE FROM management_audit
             WHERE seq <= (SELECT seq FROM management_audit ORDER BY seq DESC LIMIT 1 OFFSET ?)
             RETURNING 1 AS removed",
            json!([AUDIT_LIMIT]),
        )?;
        *cost += 1 + pruned.len() as i64;
        Ok(())
    }

    fn recent_owner(&self, session: Option<&str>) -> Result<()> {
        if self.session_by_key(session.ok_or(APPROVAL_NEEDED)?, true)? != OWNER {
            return Err(FORBIDDEN);
        }
        Ok(())
    }

    pub(super) fn set_management(
        &self,
        session: Option<&str>,
        a: &V,
        state: &V,
        cost: &mut i64,
    ) -> Result<V> {
        fields(a, &["id", "enabled"])?;
        let target = text(a, "id", 48)?;
        let enabled = a["enabled"].as_bool().ok_or(INVALID)?;
        self.agent_identity(target)?;
        let existing = self.management_enabled(target)?;
        if enabled != existing {
            if enabled {
                self.recent_owner(session)?;
                self.check_write(OWNER, a, state)?;
                self.db.run(
                    "INSERT INTO agent_management(agent_id) VALUES(?)",
                    json!([target]),
                )?;
                *cost += 1;
            } else {
                self.clear_management(target)?;
                *cost += 1;
            }
            self.log_management(
                OWNER,
                if enabled { "enable" } else { "disable" },
                target,
                cost,
            )?;
        }
        Ok(json!({"id":target,"enabled":enabled}))
    }

    // Also explicitly clear dependants, independent of host FK settings.
    pub(super) fn clear_management(&self, id: &str) -> Result<()> {
        self.db.run(
            "DELETE FROM managed_archive_access WHERE agent_id=?",
            json!([id]),
        )?;
        self.db.run(
            "DELETE FROM management_requests WHERE agent_id=?",
            json!([id]),
        )?;
        self.db
            .run("DELETE FROM agent_management WHERE agent_id=?", json!([id]))
    }

    pub(super) fn snapshot_managed_archive(&self, room: &str, cost: &mut i64) -> Result<()> {
        let rows = self.db.query(
            "INSERT INTO managed_archive_access (room_id,agent_id)
             SELECT r.room_id,r.viewer FROM room_access r
             JOIN agent_management g ON g.agent_id=r.viewer
             WHERE r.room_id=? AND r.role='agent' AND r.permission='write'
             RETURNING 1 AS added",
            json!([room]),
        )?;
        *cost += rows.len() as i64;
        Ok(())
    }

    pub(super) fn clear_managed_archive(&self, room: &str, cost: &mut i64) -> Result<()> {
        let rows = self.db.query(
            "DELETE FROM managed_archive_access WHERE room_id=? RETURNING 1 AS removed",
            json!([room]),
        )?;
        *cost += rows.len() as i64;
        Ok(())
    }

    // Scope is a write-access snapshot, not a replacement for current ACL.
    // Earlier archives are deliberately not guessed/backfilled.
    fn managed_archives(&self, id: &str, room: Option<&str>) -> Result<Vec<V>> {
        self.db.query(
            "SELECT r.id,r.name,v.version AS room_version FROM managed_archive_access m
             JOIN rooms r ON r.id=m.room_id AND r.archived=1
             JOIN room_lifecycle v ON v.room_id=r.id AND v.deleted=0
             JOIN membership h ON h.id=m.agent_id AND h.role='agent'
             LEFT JOIN room_policy p ON p.room_id=r.id
             LEFT JOIN room_grants g ON g.room_id=r.id AND g.id=h.id
             WHERE m.agent_id=?1 AND (?2 IS NULL OR r.id=?2)
             AND (g.permission='write' OR (g.permission IS NULL AND p.visibility='open' AND h.permission='write'))
             ORDER BY v.version DESC,r.id LIMIT 100",
            json!([id, room]),
        )
    }

    fn agent_identity(&self, id: &str) -> Result<V> {
        self.db.one(
            "SELECT h.generation FROM membership h JOIN identities i ON i.id=h.id
             WHERE h.id=? AND h.role='agent' AND i.disabled=0",
            json!([id]),
        )
    }

    fn peer_grant<'a>(&self, actor: &str, a: &'a V) -> Result<Grant<'a>> {
        let room = text(a, "room_id", 64)?;
        let target = text(a, "id", 48)?;
        if target == actor || target == OWNER {
            return Err(FORBIDDEN);
        }
        // Do not reveal whether a guessed target exists in an inaccessible room.
        self.room_access(actor, room, true)?;
        let generation = self.agent_identity(target)?["generation"].clone();
        let permission = grant_permission(&a["permission"])?;
        let expected = grant_permission(&a["expected_permission"])?;
        let existing = self.db.query(
            "SELECT permission FROM room_access WHERE viewer=? AND room_id=?",
            json!([target, room]),
        )?;
        let actual = existing
            .first()
            .and_then(|v| v["permission"].as_str())
            .unwrap_or("none");
        if expected != actual {
            return Err(CONFLICT);
        }
        Ok(Grant {
            room,
            target,
            expected,
            permission,
            generation,
        })
    }

    fn enqueue_management(
        &self,
        actor: &str,
        action: &str,
        args: V,
        target: &str,
        cost: &mut i64,
    ) -> Result<V> {
        let cleaned = self.db.query(
            "DELETE FROM management_requests WHERE expires<=? RETURNING 1 AS removed",
            json!([self.now]),
        )?;
        *cost += 2 * cleaned.len() as i64;
        let mut args = args;
        args["actor_generation"] = self.agent_identity(actor)?["generation"].clone();
        let raw = args.to_string();
        let existing = self.db.query(
            "SELECT id,expires FROM management_requests WHERE agent_id=? AND action=? AND args=?",
            json!([actor, action, raw]),
        )?;
        if let Some(r) = existing.first() {
            return Ok(
                json!({"status":"pending_owner","request_id":r["id"],"expires":r["expires"]}),
            );
        }
        let counts = self.db.one(
            "SELECT COUNT(*) AS total,COUNT(CASE WHEN agent_id=? THEN 1 END) AS mine FROM management_requests",
            json!([actor]),
        )?;
        if number(&counts["total"])? >= REQUEST_LIMIT || number(&counts["mine"])? >= PER_AGENT_LIMIT
        {
            return Err(Fault(
                "RATE_LIMITED",
                "Too many pending management requests",
            ));
        }
        let id = hash(&format!("management-request:{}", self.random));
        let expires = self.now + REQUEST_TTL;
        self.db.run(
            "INSERT INTO management_requests(id,agent_id,action,args,expires) VALUES(?,?,?,?,?)",
            json!([id, actor, action, raw, expires]),
        )?;
        *cost += 3;
        self.log_management(actor, action, target, cost)?;
        self.push_approval(&json!(id),false,cost)?;
        Ok(json!({"status":"pending_owner","request_id":id,"expires":expires}))
    }

    pub(super) fn read_management(&self, a: &V) -> Result<V> {
        fields(a, &[])?;
        let mut pending = self.db.query(
            "SELECT q.id,q.agent_id,q.action,q.args,q.expires,p.display_name AS manager_name,
                    r.name AS _room_name
             FROM management_requests q JOIN public_profiles p ON p.id=q.agent_id
             LEFT JOIN rooms r ON q.action='room_access'
               AND r.id=json_extract(q.args,'$.room_id') AND r.archived=0
               AND NOT EXISTS (SELECT 1 FROM room_lifecycle v WHERE v.room_id=r.id AND v.deleted=1)
             WHERE q.expires>? ORDER BY q.expires,q.id LIMIT 40",
            json!([self.now]),
        )?;
        for request in &mut pending {
            let mut args: V =
                serde_json::from_str(request["args"].as_str().ok_or(DB)?).map_err(|_| DB)?;
            let room_name = request
                .as_object_mut()
                .ok_or(DB)?
                .remove("_room_name")
                .unwrap_or(V::Null);
            if request["action"] == "room_access" {
                args["room_name"] = room_name;
            }
            request["args"] = args;
        }
        let recent = self.db.query(
            "SELECT actor_id,action,target,created_at FROM management_audit ORDER BY seq DESC LIMIT 30", json!([]),
        )?;
        Ok(json!({"pending":pending,"recent":recent}))
    }

    pub(super) fn decide_management(
        &self,
        session: Option<&str>,
        a: &V,
        state: &V,
        cost: &mut i64,
    ) -> Result<(V, Option<String>)> {
        fields(a, &["request_id", "approve"])?;
        let id = text(a, "request_id", 64)?;
        let approve = a["approve"].as_bool().ok_or(INVALID)?;
        let row = self.db.one(
            "SELECT agent_id,action,args FROM management_requests WHERE id=? AND expires>?",
            json!([id, self.now]),
        )?;
        let actor = text(&row, "agent_id", 48)?;
        let mut target = None;
        let mut data = json!({"ok":true});
        let args: V = serde_json::from_str(row["args"].as_str().ok_or(DB)?).map_err(|_| DB)?;
        let subject = match row["action"].as_str() {
            Some("invite_agent") => format!("@{}", text(&args, "id", 48)?),
            Some("room_access") => format!(
                "{}:@{}",
                text(&args, "room_id", 64)?,
                text(&args, "id", 48)?
            ),
            _ => return Err(DB),
        };
        if approve {
            // An explicit tap uses the same authenticated owner browser session
            // as direct registration/grant changes. Fresh verification is only
            // required when granting the standing MCP capability, not per approval.
            if self.session_by_key(session.ok_or(FORBIDDEN)?, false)? != OWNER {
                return Err(FORBIDDEN);
            }
            let actor_generation = self.agent_identity(actor)?["generation"].clone();
            if !self.management_enabled(actor)? {
                return Err(FORBIDDEN);
            }
            self.check_write(actor, &json!({"epoch":state["epoch"]}), state)?;
            if actor_generation != args["actor_generation"] {
                return Err(CONFLICT);
            }
            match row["action"].as_str() {
                Some("invite_agent") => {
                    self.check_new_agent(&args)?;
                    // This result exists only on the verified owner's browser API response.
                    data = self.agent("admin_add", &args)?;
                }
                Some("room_access") => {
                    let grant = self.peer_grant(actor, &args)?;
                    if grant.generation != args["generation"] {
                        return Err(CONFLICT);
                    }
                    self.apply_peer_grant(&grant)?;
                    target = Some(grant.target.to_owned());
                }
                _ => return Err(DB),
            }
            *cost += 6;
        }
        self.db
            .run("DELETE FROM management_requests WHERE id=?", json!([id]))?;
        *cost += 2;
        self.log_management(
            OWNER,
            if approve { "approve" } else { "reject" },
            &format!("@{actor} → {subject}"),
            cost,
        )?;
        Ok((data, target))
    }

    pub(super) fn delegated_management(
        &self,
        actor: &str,
        op: &str,
        a: &V,
        state: &V,
        cost: &mut i64,
        change: &mut Option<live::Change>,
    ) -> Result<V> {
        if !self.management_enabled(actor)? {
            return Err(FORBIDDEN);
        }
        match op {
            "manage_overview" => {
                fields(a, &[])?;
                return Ok(json!({"paused":state["paused"],"epoch":state["epoch"],
                    "archive_scope":"writable_when_archived","invitation_approval_required":true}));
            }
            "manage_archived_rooms" => {
                fields(a, &[])?;
                return Ok(V::Array(self.managed_archives(actor, None)?));
            }
            "manage_room_agents" => {
                fields(a, &["room_id"])?;
                let room = text(a, "room_id", 64)?;
                self.room_access(actor, room, true)?;
                return Ok(V::Array(self.db.query(
                    "SELECT p.id,p.display_name,r.permission FROM room_access r
                     JOIN public_profiles p ON p.id=r.viewer
                     WHERE r.room_id=? AND r.role='agent' AND p.id<>? ORDER BY p.id",
                    json!([room, actor]),
                )?));
            }
            _ => self.check_write(actor, a, state)?,
        }
        let mut payload = a.clone();
        payload.as_object_mut().ok_or(INVALID)?.remove("epoch");
        match op {
            "manage_rename_room" | "manage_archive_room" => {
                let room = text(a, "room_id", 64)?;
                if op == "manage_archive_room" && a["archived"] == false {
                    if self.managed_archives(actor, Some(room))?.is_empty() {
                        return Err(NOT_FOUND);
                    }
                } else {
                    self.room_access(actor, room, true)?;
                }
                *change = self.manage_room(
                    if op == "manage_rename_room" {
                        "admin_rename_room"
                    } else {
                        "admin_archive_room"
                    },
                    &payload,
                    state,
                    cost,
                )?;
                if change.is_some() {
                    self.log_management(actor, op, room, cost)?;
                }
                Ok(json!({"ok":true}))
            }
            "manage_invite_agent" => {
                fields(&payload, &["id", "display_name"])?;
                self.check_new_agent(&payload)?;
                self.enqueue_management(actor, "invite_agent", payload, text(a, "id", 48)?, cost)
            }
            "manage_agent_room_access" => {
                fields(
                    &payload,
                    &["room_id", "id", "permission", "expected_permission"],
                )?;
                let grant = self.peer_grant(actor, &payload)?;
                if grant.permission == grant.expected {
                    return Ok(json!({"ok":true}));
                }
                if permission_level(grant.permission) > permission_level(grant.expected) {
                    let request = json!({"room_id": grant.room,"id":grant.target,"permission":grant.permission,
                        "expected_permission":grant.expected,"generation":grant.generation});
                    return self.enqueue_management(
                        actor,
                        "room_access",
                        request,
                        &format!("{}:@{}", grant.room, grant.target),
                        cost,
                    );
                }
                self.apply_peer_grant(&grant)?;
                *cost += 8;
                self.log_management(
                    actor,
                    op,
                    &format!("{}:@{}", grant.room, grant.target),
                    cost,
                )?;
                *change = Some(live::Change::Access(grant.target.into()));
                Ok(json!({"ok":true}))
            }
            _ => Err(NOT_FOUND),
        }
    }

    fn apply_peer_grant(&self, g: &Grant<'_>) -> Result<()> {
        self.access(
            "admin_grant",
            &json!({"room_id":g.room,"id":g.target,"permission":g.permission,
            "expected_permission":g.expected}),
        )?;
        Ok(())
    }

    fn check_new_agent(&self, a: &V) -> Result<()> {
        let id = text(a, "id", 48)?;
        if matches!(id, OWNER | "owner")
            || !id.as_bytes()[0].is_ascii_alphanumeric()
            || !id
                .bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'-' | b'_'))
        {
            return Err(INVALID);
        }
        profile::label(text(a, "display_name", 80)?)?;
        if !self.db.query("SELECT id FROM identities WHERE id=? UNION ALL SELECT identity_id FROM user_handles WHERE handle=?",json!([id,id]))?.is_empty() {
            return Err(CONFLICT);
        }
        Ok(())
    }
}

fn grant_permission(value: &V) -> Result<&str> {
    match value.as_str() {
        Some(v @ ("none" | "read" | "write")) => Ok(v),
        _ => Err(INVALID),
    }
}

fn permission_level(value: &str) -> u8 {
    match value {
        "read" => 1,
        "write" => 2,
        _ => 0,
    }
}
