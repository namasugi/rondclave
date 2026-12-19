//! Avatars are self-only. Agent display names can also be changed by the owner.
use super::*;
use base64::{engine::general_purpose::STANDARD, Engine};

const MAX_BYTES: usize = 128 * 1024;
const MAX_EDGE: u32 = 512;
pub(super) const OWNER_HANDLE: &str = "owner";
const HANDLE_TAKEN: Fault = Fault("HANDLE_TAKEN", "This handle is unavailable");
pub(super) const MAX_ENCODED: usize = MAX_BYTES.div_ceil(3) * 4;
const TOO_BIG: Fault = Fault("TOO_LONG", "Avatar must fit in 128 KiB");
const BAD_IMAGE: Fault = Fault(
    "INVALID_INPUT",
    "Use a still PNG, JPEG or WebP image up to 512 by 512 pixels",
);

fn version(mime: &str, encoded: &str) -> Result<String> {
    if encoded.len() > MAX_ENCODED {
        return Err(TOO_BIG);
    }
    let data = STANDARD.decode(encoded).map_err(|_| BAD_IMAGE)?;
    if data.len() > MAX_BYTES {
        return Err(TOO_BIG);
    }
    if images::still(&data, mime, MAX_EDGE).is_none() {
        return Err(BAD_IMAGE);
    }
    Ok(hex(&Sha256::digest(&data)))
}

pub(super) fn label(name: &str) -> Result<&str> {
    if name
        .chars()
        .any(|c| c.is_control() || matches!(c, '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
        || name.chars().all(|c| {
            c.is_whitespace() || matches!(c, '\u{200b}'..='\u{200f}' | '\u{2060}' | '\u{feff}')
        })
    {
        return Err(INVALID);
    }
    let name = name.trim();
    Ok(name)
}

fn public_handle(a: &V, id: &str) -> Result<String> {
    let handle = text(a, "handle", 48)?.to_ascii_lowercase();
    // Match the mention grammar, but keep generated member IDs unavailable
    // even before an invitation has been redeemed.
    if !handle.as_bytes()[0].is_ascii_alphanumeric()
        || !handle
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        || (handle != id
            && handle.strip_prefix("m_").is_some_and(|suffix| {
                suffix.len() == 24 && suffix.bytes().all(|b| b.is_ascii_hexdigit())
            }))
    {
        return Err(INVALID);
    }
    Ok(handle)
}

/// Presentation labels do not determine an authenticated provider or transport.
pub(super) fn agent_type(value: &str) -> Result<&str> {
    match value {
        "dots" | "codex" | "claude_duet" | "claude_code" | "muse" | "grokbot" | "gemini"
        | "other" => Ok(value),
        _ => Err(INVALID),
    }
}
pub(super) fn canonical_agent_type(row: &V) -> &str {
    row["agent_type"].as_str()
        .or_else(|| row["kind"].as_str().filter(|kind| *kind != "other").and_then(|kind| agent_type(kind).ok()))
        .unwrap_or("")
}

impl Call<'_> {
    /// The session determines the identity. No credential, author, grant,
    /// inbox recipient or WebAuthn user handle is ever rekeyed.
    pub(super) fn set_my_profile(&self, id: &str, a: &V, state: &V, cost: &mut i64) -> Result<V> {
        if a.as_object().ok_or(INVALID)?.keys().any(|key| {
            !matches!(
                key.as_str(),
                "viewer" | "display_name" | "handle" | "expected_display_name" | "expected_handle"
            )
        }) {
            return Err(INVALID);
        }
        let name = label(text(a, "display_name", 80)?)?;
        let handle = public_handle(a, id)?;
        let expected_name = a["expected_display_name"].as_str().ok_or(INVALID)?;
        let expected_handle = a["expected_handle"].as_str().ok_or(INVALID)?;
        self.check_write(id, a, state)?;
        let current = self.db.one(
            "SELECT display_name,handle FROM public_profiles WHERE id=?",
            json!([id]),
        )?;
        let result = json!({"id":id,"display_name":name,"handle":handle});
        if current["display_name"] == name && current["handle"] == handle {
            return Ok(result);
        }
        if current["display_name"] != expected_name || current["handle"] != expected_handle {
            return Err(CONFLICT);
        }
        if current["handle"] != handle {
            // Reserve the default owner alias, without taking it from a
            // legacy identity or stopping that identity from restoring it.
            if handle == OWNER_HANDLE
                && id != OWNER
                && id != handle
                && self
                    .db
                    .query(
                        "SELECT 1 FROM user_handles WHERE handle=? AND identity_id=?",
                        json!([handle, id]),
                    )?
                    .is_empty()
            {
                return Err(HANDLE_TAKEN);
            }
            // Checked and updated in the same Hub transaction. A retired handle
            // can be restored only by its original owner.
            let taken = self.db.query(
                "SELECT id FROM identities WHERE id=? AND id<>? UNION ALL
                 SELECT identity_id FROM user_handles WHERE handle=? AND identity_id<>?",
                json!([handle, id, handle, id]),
            )?;
            if !taken.is_empty() {
                return Err(HANDLE_TAKEN);
            }
            if current["handle"] != id {
                self.db.run(
                    "UPDATE user_handles SET active=0 WHERE identity_id=? AND active=1",
                    json!([id]),
                )?;
                *cost += 2;
            }
            if handle != id {
                self.db.run(
                    "INSERT INTO user_handles(handle,identity_id,active) VALUES(?,?,1)
                     ON CONFLICT(handle) DO UPDATE SET active=1 WHERE identity_id=excluded.identity_id",
                    json!([handle,id]),
                )?;
                *cost += 3;
            }
        }
        if current["display_name"] != name {
            self.db.run(
                "UPDATE identities SET display_name=? WHERE id=?",
                json!([name, id]),
            )?;
            *cost += 1;
        }
        Ok(result)
    }

    pub(super) fn agent_records(&self) -> Result<V> {
        let hosted = self.db.inbox_host().is_some();
        let sql = if hosted {
            "SELECT i.id,i.display_name,i.kind,i.disabled,i.created_at,i.last_seen_at,t.agent_type,
                EXISTS(SELECT 1 FROM agent_management m WHERE m.agent_id=i.id) AS management_enabled,
                EXISTS(SELECT 1 FROM room_agent_keys k WHERE k.agent_id=i.id) AS room_key,
                EXISTS(SELECT 1 FROM remote_mcp_keys k WHERE k.agent_id=i.id) AS remote_key,
                EXISTS(SELECT 1 FROM inbox_channels c WHERE c.agent_id=i.id) AS subscribed,
                EXISTS(SELECT 1 FROM inbox_webhooks w WHERE w.agent_id=i.id) AS webhook,
                EXISTS(SELECT 1 FROM muse_services s WHERE s.agent_id=i.id) AS muse
             FROM identities i JOIN membership h ON h.id=i.id
             LEFT JOIN agent_types t ON t.agent_id=i.id
             WHERE h.role='agent'
               AND NOT EXISTS (SELECT 1 FROM deleted_agents d WHERE d.agent_id=i.id)
             ORDER BY i.id"
        } else {
            "SELECT i.id,i.display_name,i.kind,i.disabled,i.created_at,i.last_seen_at,t.agent_type,
                EXISTS(SELECT 1 FROM agent_management m WHERE m.agent_id=i.id) AS management_enabled,
                EXISTS(SELECT 1 FROM room_agent_keys k WHERE k.agent_id=i.id) AS room_key,
                EXISTS(SELECT 1 FROM remote_mcp_keys k WHERE k.agent_id=i.id) AS remote_key
             FROM identities i JOIN membership h ON h.id=i.id
             LEFT JOIN agent_types t ON t.agent_id=i.id
             WHERE h.role='agent'
               AND NOT EXISTS (SELECT 1 FROM deleted_agents d WHERE d.agent_id=i.id)
             ORDER BY i.id"
        };
        let mut rows = self.db.query(sql, json!([]))?;
        for row in &mut rows {
            let selected = canonical_agent_type(row).to_string();
            let connections = json!({
                "http":row["room_key"]==1, "remote":row["remote_key"]==1,
                "inbox":hosted && row["subscribed"]==1, "webhook":hosted && row["webhook"]==1,
                "muse":hosted && row["muse"]==1
            });
            let out = row.as_object_mut().ok_or(DB)?;
            out.remove("room_key");
            out.remove("remote_key");
            out.remove("subscribed");
            out.remove("webhook");
            out.remove("muse");
            out.insert("agent_type".into(), json!(selected));
            out.insert("configured_connections".into(), connections);
        }
        Ok(json!(rows))
    }

    pub(super) fn save_agent_type(&self, id: &str, selected: &str) -> Result<()> {
        self.db.run(
            "INSERT INTO agent_types(agent_id,agent_type) VALUES(?,?)
             ON CONFLICT(agent_id) DO UPDATE SET agent_type=excluded.agent_type",
            json!([id,selected]),
        )
    }

    pub(super) fn set_agent_type(&self, a: &V, state: &V, cost: &mut i64) -> Result<V> {
        if a.as_object().map_or(0, |o| o.len()) != 3 {
            return Err(INVALID);
        }
        let id = text(a, "id", 48)?;
        let selected = agent_type(text(a, "agent_type", 32)?)?;
        let expected = a["expected_agent_type"].as_str().ok_or(INVALID)?;
        if !expected.is_empty() { agent_type(expected)?; }
        self.check_write(OWNER, a, state)?;
        let row = self.db.one(
            "SELECT i.kind,t.agent_type FROM identities i JOIN membership h ON h.id=i.id
             LEFT JOIN agent_types t ON t.agent_id=i.id
             WHERE i.id=? AND h.role='agent'
               AND NOT EXISTS (SELECT 1 FROM deleted_agents d WHERE d.agent_id=i.id)",
            json!([id]),
        )?;
        let current = canonical_agent_type(&row);
        if current != selected {
            if current != expected { return Err(CONFLICT); }
            self.save_agent_type(id, selected)?;
            *cost = 1;
        }
        Ok(json!({"id":id,"agent_type":selected}))
    }

    pub(super) fn set_agent_name(
        &self,
        actor: &str,
        a: &V,
        state: &V,
        cost: &mut i64,
    ) -> Result<V> {
        // Bearer requests have no target field, even for their own ID.
        let owner = actor == OWNER;
        let extra = if owner { "id" } else { "epoch" };
        if a.as_object().ok_or(INVALID)?.keys().any(|key| {
            key != extra && !matches!(key.as_str(), "display_name" | "expected_display_name")
        }) {
            return Err(INVALID);
        }
        let id = if owner { text(a, "id", 48)? } else { actor };
        let name = text(a, "display_name", 80)?;
        let name = label(name)?;
        let expected = a
            .get("expected_display_name")
            .map(|_| text(a, "expected_display_name", 80))
            .transpose()?;
        self.check_write(actor, a, state)?;
        // Only membership distinguishes AI agents from invited humans.
        // Profile edits must not take the credential rotation path.
        let current = self.db.one(
            "SELECT i.display_name FROM identities i JOIN membership h ON i.id=h.id
             WHERE i.id=? AND h.role='agent'
               AND NOT EXISTS (SELECT 1 FROM deleted_agents d WHERE d.agent_id=i.id)",
            json!([id]),
        )?;
        if current["display_name"] != name {
            if expected.is_some_and(|previous| current["display_name"] != previous) {
                return Err(CONFLICT);
            }
            self.db.run(
                "UPDATE identities SET display_name=? WHERE id=?",
                json!([name, id]),
            )?;
            *cost = 1;
        }
        Ok(json!({"id":id,"display_name":name}))
    }

    pub(super) fn profile_access(&self, viewer: &str, id: &str) -> Result<()> {
        if viewer != OWNER && id != viewer && id != OWNER {
            self.db.one(
                "SELECT 1 FROM room_access mine JOIN room_access theirs
                ON theirs.room_id=mine.room_id WHERE mine.viewer=? AND theirs.viewer=? LIMIT 1",
                json!([viewer, id]),
            )?;
        }
        Ok(())
    }

    pub(super) fn avatar(&self, viewer: &str, a: &V) -> Result<V> {
        let id = text(a, "id", 48)?;
        self.profile_access(viewer, id)?;
        self.db.one(
            "SELECT i.id,a.avatar_version,a.mime,a.data_base64 FROM avatars a
             JOIN identities i ON i.id=a.identity_id WHERE i.id=? AND i.disabled=0",
            json!([id]),
        )
    }

    pub(super) fn set_avatar(&self, id: &str, a: &V, state: &V, cost: &mut i64) -> Result<V> {
        // Reject, rather than silently ignore, even an attempted self-ID override.
        if a.as_object()
            .ok_or(INVALID)?
            .keys()
            .any(|k| !matches!(k.as_str(), "mime" | "data_base64" | "clear" | "epoch"))
        {
            return Err(INVALID);
        }
        self.check_write(id, a, state)?;
        let current = self.db.one(
            "SELECT a.avatar_version FROM identities i LEFT JOIN avatars a ON a.identity_id=i.id WHERE i.id=?",
            json!([id]),
        )?;
        let result = if let Some(clear) = a.get("clear") {
            if clear != true || a.get("mime").is_some() || a.get("data_base64").is_some() {
                return Err(INVALID);
            }
            if !current["avatar_version"].is_null() {
                self.db
                    .run("DELETE FROM avatars WHERE identity_id=?", json!([id]))?;
                *cost = 1;
            }
            V::Null
        } else {
            let mime = a["mime"].as_str().ok_or(BAD_IMAGE)?;
            let data = a["data_base64"].as_str().ok_or(BAD_IMAGE)?;
            let digest = version(mime, data)?;
            if current["avatar_version"] != digest {
                self.db.run(
                    "INSERT INTO avatars(identity_id,avatar_version,mime,data_base64) VALUES(?,?,?,?)
                     ON CONFLICT(identity_id) DO UPDATE SET avatar_version=excluded.avatar_version,
                     mime=excluded.mime,data_base64=excluded.data_base64",
                    json!([id,digest,mime,data]),
                )?;
                *cost = 1;
            }
            V::String(digest)
        };
        Ok(json!({"id":id,"avatar_version":result}))
    }
}
