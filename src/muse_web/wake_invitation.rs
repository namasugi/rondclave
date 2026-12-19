//! Initial access model for general Muse wake. The only new authorization
//! edge is an explicit invitation from the signed-in owner. It is neither a
//! generic room grant nor a copy of an existing V2 permission.
use super::*;

pub(crate) struct InstallScope<'a> {
    pub agent: &'a str,
    pub origin: &'a str,
    pub digest: &'a str,
    pub provision_enabled: bool,
}

const SERVICE: &str = "
FROM muse_services s JOIN inbox_agents g ON g.agent_id=s.agent_id AND g.mode='poll'
JOIN identities i ON i.id=s.agent_id AND i.kind='muse' AND i.disabled=0 AND i.token_hash=s.identity_key
JOIN membership h ON h.id=s.agent_id AND h.role='agent'
WHERE s.agent_id=?1 AND s.origin=?2 AND s.room_cap IS NULL AND s.expires>?3
AND NOT EXISTS(SELECT 1 FROM muse_web_bindings old JOIN inbox_channels c USING(channel_id)
    WHERE c.agent_id=s.agent_id AND old.key_hash IS NOT NULL AND old.expires>?3)";

impl Call<'_> {
    fn product_muse_active(&self, p: &InstallScope<'_>) -> Result<Option<V>> {
        self.db.inbox_host().ok_or(NOT_FOUND)?;
        if p.digest.len() != 64 || !p.digest.bytes().all(lower_hex) {
            return Err(UNAUTH);
        }
        Ok(self
            .db
            .query(
                &format!("SELECT s.expires {SERVICE}"),
                json!([p.agent, p.origin, self.now]),
            )?
            .into_iter()
            .next())
    }

    pub(crate) fn product_muse_install(
        &self,
        p: &InstallScope<'_>,
        session: &str,
    ) -> Result<Reply> {
        self.muse_owner_session(session, true)?;
        self.product_muse_active(p)?.ok_or(CONFLICT)?;
        let state = self.state()?;
        self.check_write(OWNER, &json!({"epoch":state["epoch"]}), &state)?;
        if state["paused"] == true {
            return Err(CONFLICT);
        }
        let previous = self.db.query(
            "SELECT key_hash,origin FROM muse_wake_installs WHERE agent_id=?",
            json!([p.agent]),
        )?;
        if let Some(existing) = previous.first() {
            if existing["key_hash"] != p.digest || existing["origin"] != p.origin {
                return Err(CONFLICT); // A new relay key is not a silent re-registration.
            }
            return Ok(Reply::ok(json!({"registered":true})));
        }
        self.db.run(
            "INSERT INTO muse_wake_installs VALUES(?,?,?,?,?)",
            json!([p.agent, self.random, p.digest, p.origin, self.now]),
        )?;
        Ok(Reply::ok(json!({"registered":true})))
    }

    pub(super) fn product_muse_install_current(&self, p: &InstallScope<'_>) -> Result<V> {
        self.product_muse_active(p)?.ok_or(UNAUTH)?;
        self.db.query("SELECT generation,created_at FROM muse_wake_installs WHERE agent_id=? AND key_hash=? AND origin=?",
            json!([p.agent,p.digest,p.origin]))?.into_iter().next().ok_or(UNAUTH)
    }

    pub(crate) fn product_muse_invite(
        &self,
        p: &InstallScope<'_>,
        session: &str,
        a: &V,
    ) -> Result<Reply> {
        self.muse_owner_session(session, false)?;
        strict(a, &["room_id", "permission", "expected_permission"])?;
        self.product_muse_install_current(p)?;
        let room = text(a, "room_id", 64)?;
        let permission = text(a, "permission", 5)?;
        if !matches!(permission, "read" | "write")
            || self.room_access(OWNER, room, false)?["visibility"] != "private"
        {
            return Err(FORBIDDEN);
        }
        let state = self.state()?;
        self.check_write(OWNER, &json!({"epoch":state["epoch"]}), &state)?;
        if state["paused"] == true {
            return Err(CONFLICT);
        }

        let current = self.db.query(
            "SELECT permission FROM room_grants WHERE room_id=? AND id=?",
            json!([room, p.agent]),
        )?;
        let actual = current
            .first()
            .and_then(|r| r["permission"].as_str())
            .unwrap_or("none");
        if a["expected_permission"] != actual || (actual != "none" && actual != permission) {
            return Err(CONFLICT);
        }
        if let Some(old) = self
            .db
            .query(
                "SELECT channel_id,generation,permission FROM muse_wake_room_invites
            WHERE agent_id=? AND room_id=?",
                json!([p.agent, room]),
            )?
            .into_iter()
            .next()
        {
            if old["permission"] != permission {
                return Err(CONFLICT);
            }
            return Ok(Reply::ok(
                json!({"invited":true,"mapping_pending":old["channel_id"].is_null()}),
            ));
        }
        if self.db.one(
            "SELECT count(*) AS n FROM muse_wake_room_invites WHERE agent_id=?",
            json!([p.agent]),
        )?["n"]
            .as_i64()
            .is_none_or(|n| n >= 16)
        {
            return Err(CONFLICT);
        }
        let floor = self.head()?;
        let grant_owned = actual == "none";
        if grant_owned {
            // The existing grant API continues to enforce the same ACL and
            // public-room history boundary. It does not imply any subscription.
            self.access(
                "admin_grant",
                &json!({"id":p.agent,"room_id":room,
                "permission":permission,"expected_permission":actual}),
            )?;
        }
        let mapping = self
            .db
            .query(
                "SELECT r.channel_id,r.approval,r.chat_hash
            FROM muse_service_routes r JOIN inbox_channels c ON c.channel_id=r.channel_id
            WHERE c.agent_id=? AND c.room_id=? AND r.agent_id=c.agent_id",
                json!([p.agent, room]),
            )?
            .into_iter()
            .next();
        let bound = mapping.unwrap_or(V::Null);
        if !bound.is_null() {
            // Only the explicit invitation arms an existing V2 mapping. A
            // historical V2 route, generic room grant or old pilot never does.
            self.db.run(
                "UPDATE inbox_batches SET open=0 WHERE channel_id=? AND open=1",
                json!([bound["channel_id"]]),
            )?;
        }
        self.db.run("INSERT INTO muse_wake_room_invites
          (agent_id,room_id,generation,after_seq,permission,grant_owned,channel_id,approval,chat_hash)
          VALUES(?,?,?,?,?,?,?,?,?)",json!([p.agent,room,self.random,floor,permission,grant_owned as i64,
            bound["channel_id"],bound["approval"],bound["chat_hash"]]))?;
        if bound.is_null() && p.provision_enabled {
            self.product_muse_offer_candidate(p, room, &state)?;
        }
        let mut reply = Reply::ok(json!({"invited":true,"mapping_pending":bound.is_null()}));
        reply.wake = true;
        reply.change = Some(live::Change::Access(p.agent.into()));
        if self.guard > 0 && self.meter(20)? {
            reply.change = Some(live::Change::Control);
        }
        Ok(reply)
    }

    pub(crate) fn product_muse_cancel(
        &self,
        p: &InstallScope<'_>,
        session: &str,
        a: &V,
    ) -> Result<Reply> {
        self.muse_owner_session(session, false)?;
        strict(a, &["room_id", "invite_id"])?;
        // Revocation stays available if the active connection expired.
        let room = text(a, "room_id", 64)?;
        let invite = text(a, "invite_id", 64)?;
        let matches = self.db.query(
            "SELECT x.grant_owned,x.permission FROM muse_wake_room_invites x
            JOIN muse_wake_installs m ON m.agent_id=x.agent_id
            WHERE x.agent_id=? AND x.room_id=? AND m.origin=? AND x.generation=?",
            json!([p.agent, room, p.origin, invite]),
        )?;
        let row = matches.first().ok_or(NOT_FOUND)?;
        if row["grant_owned"] == 1 {
            self.access(
                "admin_grant",
                &json!({"id":p.agent,"room_id":room,"permission":"none",
                "expected_permission":row["permission"]}),
            )?;
        } else {
            self.db.run(
                "DELETE FROM muse_wake_room_invites WHERE agent_id=? AND room_id=?",
                json!([p.agent, room]),
            )?;
        }
        let mut reply = Reply::ok(json!({"invited":false}));
        reply.wake = true;
        reply.change = Some(live::Change::Access(p.agent.into()));
        if row["grant_owned"] == 1 {
            reply.presence = Some(live::PresenceEvent::Clear {
                room_id: Some(room.into()),
                actor_id: p.agent.into(),
            });
        }
        Ok(reply)
    }

    fn product_muse_pin_for(
        &self,
        p: &InstallScope<'_>,
        seat: &V,
        channel: &str,
        chat: &str,
    ) -> Result<V> {
        self.db
            .query(
                "SELECT x.after_seq AS wake_floor,x.room_id,x.generation,x.channel_id,x.last_seq,x.last_batch,
            r.after_seq,a.since_seq,r.chat_hash,q.max_per_minute,c.agent_id
          FROM muse_wake_room_invites x JOIN inbox_channels c ON c.channel_id=x.channel_id
          JOIN muse_service_routes r ON r.agent_id=c.agent_id AND r.channel_id=c.channel_id
          JOIN inbox_agents q ON q.agent_id=c.agent_id AND q.mode='poll'
          JOIN room_access a ON a.viewer=c.agent_id AND a.room_id=c.room_id
          JOIN room_grants g ON g.id=c.agent_id AND g.room_id=c.room_id
          WHERE x.agent_id=?1 AND x.channel_id=?2 AND x.chat_hash=?3 AND r.chat_hash=x.chat_hash
            AND r.approval=x.approval AND c.room_id=x.room_id AND c.agent_id=x.agent_id
            AND a.role='agent' AND a.visibility='private' AND g.permission=x.permission",
                json!([p.agent, channel, chat]),
            )?
            .into_iter()
            .next()
            .map(|mut current| {
                current["installation"] = seat["generation"].clone();
                current
            })
            .ok_or(UNAUTH)
    }

    pub(crate) fn product_muse_pin(
        &self,
        p: &InstallScope<'_>,
        channel: &str,
        chat: &str,
    ) -> Result<V> {
        let seat = self.product_muse_install_current(p)?;
        self.product_muse_pin_for(p, &seat, channel, chat)
    }
}

#[cfg(target_arch = "wasm32")]
impl Call<'_> {
    // Only the authenticated owner and exactly this private table; do not
    // turn the general participant endpoint into a room/route inventory.
    pub(crate) fn product_muse_table(
        &self,
        p: &InstallScope<'_>,
        session: &str,
        room: &str,
    ) -> Result<Option<V>> {
        self.muse_owner_session(session, false)?;
        if self.room_access(OWNER, room, false)?["visibility"] != "private" {
            return Ok(None);
        }
        let row = self
            .db
            .query(
                "SELECT i.generation AS invite_id,i.channel_id,
               COALESCE(g.permission,'none') AS permission
             FROM muse_wake_installs a LEFT JOIN muse_wake_room_invites i
               ON i.agent_id=a.agent_id AND i.room_id=?4
             LEFT JOIN room_grants g ON g.id=a.agent_id AND g.room_id=?4
             WHERE a.agent_id=?1 AND a.origin=?2 AND a.key_hash=?3",
                json!([p.agent, p.origin, p.digest, room]),
            )?
            .into_iter()
            .next();
        let Some(row) = row else { return Ok(None) };
        let active = self.product_muse_active(p)?.is_some() && self.state()?["paused"] != true;
        let status = if !active {
            "paused"
        } else if row["invite_id"].is_null() {
            "available"
        } else if row["channel_id"].is_null() {
            "pending"
        } else {
            "active"
        };
        Ok(Some(json!({"agent_id":p.agent,"status":status,
            "permission":row["permission"],"invite_id":row["invite_id"]})))
    }

    pub(crate) fn product_muse_settings(
        &self,
        p: &InstallScope<'_>,
        session: &str,
    ) -> Result<Reply> {
        self.muse_owner_session(session, false)?;
        let ready = self.product_muse_active(p)?.is_some();
        let installed = self
            .db
            .query(
                "SELECT generation,key_hash,origin FROM muse_wake_installs WHERE agent_id=?",
                json!([p.agent]),
            )?
            .into_iter()
            .next();
        let registered = installed.as_ref().is_some_and(|r| r["origin"] == p.origin);
        let paused = self.state()?["paused"] == true;
        let active = ready
            && !paused
            && installed
                .as_ref()
                .is_some_and(|r| r["key_hash"] == p.digest && r["origin"] == p.origin);
        let mut rows = vec![];
        if active {
            rows = self.db.query(
                "SELECT a.room_id,r.name,COALESCE(g.permission,'none') AS permission,
                 i.generation AS invite_id,i.channel_id,i.chat_hash
                 FROM room_access a JOIN rooms r ON r.id=a.room_id
                 LEFT JOIN room_grants g ON g.room_id=a.room_id AND g.id=?1
                 LEFT JOIN muse_wake_room_invites i ON i.room_id=a.room_id AND i.agent_id=?1
                 WHERE a.viewer='boss' AND a.visibility='private'
                 ORDER BY i.generation IS NULL,r.name,a.room_id LIMIT 129",
                json!([p.agent]),
            )?;
        }
        Ok(Reply::ok(
            json!({"ready":ready,"registered":registered,"active":active,"paused":paused,"has_more":rows.len()>128,
            "rows":rows.iter().take(128).collect::<Vec<_>>()}),
        ))
    }

    pub(crate) fn product_muse_stop(&self, p: &InstallScope<'_>, session: &str) -> Result<Reply> {
        self.muse_owner_session(session, false)?;
        self.db.run(
            "DELETE FROM muse_wake_installs WHERE agent_id=? AND origin=?",
            json!([p.agent, p.origin]),
        )?;
        let mut reply = Reply::ok(json!({"registered":false}));
        reply.wake = true;
        Ok(reply)
    }

    pub(crate) fn product_muse_routes(&self, p: &InstallScope<'_>) -> Result<Reply> {
        let seat = self.product_muse_install_current(p)?;
        let rows = self.db.query(
            "SELECT x.channel_id,x.chat_hash,x.generation
            FROM muse_wake_room_invites x WHERE x.agent_id=? AND x.channel_id IS NOT NULL
            ORDER BY x.channel_id LIMIT 16",
            json!([p.agent]),
        )?;
        let routes = rows
            .into_iter()
            .filter_map(|v| {
                let channel = v["channel_id"].as_str()?;
                let chat = v["chat_hash"].as_str()?;
                self.product_muse_pin_for(p, &seat, channel, chat).ok()?;
                Some(
                    json!({"channel_id":channel,"side_chat_hash":chat,"invite_id":v["generation"]}),
                )
            })
            .collect::<Vec<_>>();
        Ok(Reply::ok(json!({"routes":routes})))
    }

    pub(crate) fn product_muse_match(&self, p: &InstallScope<'_>, a: &V) -> Result<Reply> {
        strict(a, &["channel_id", "side_chat_hash"])?;
        self.product_muse_pin(
            p,
            text(a, "channel_id", 64)?,
            text(a, "side_chat_hash", 64)?,
        )?;
        Ok(Reply::ok(json!({"matched":true})))
    }

    pub(crate) fn product_muse_plan(&self, p: &InstallScope<'_>, pins: &V) -> Result<Reply> {
        use std::collections::HashSet;
        let active = self.product_muse_active(p)?.ok_or(UNAUTH)?;
        let install = self.product_muse_install_current(p)?;
        let state = self.state()?;
        if state["paused"] == true {
            return Err(CONFLICT);
        }
        let pins = pins
            .as_array()
            .filter(|v| !v.is_empty() && v.len() <= 16)
            .ok_or(INVALID)?;
        let mut ids = HashSet::new();
        let mut chats = HashSet::new();
        let mut routes = Vec::with_capacity(pins.len());
        let now = self.db.inbox_host().ok_or(NOT_FOUND)?.now_ms;
        for pin in pins {
            strict(pin, &["channel_id", "side_chat_hash", "invite_id"])?;
            let channel = text(pin, "channel_id", 64)?;
            let chat = text(pin, "side_chat_hash", 64)?;
            let invitation = text(pin, "invite_id", 64)?;
            if [channel, chat, invitation]
                .iter()
                .any(|x| x.len() != 64 || !x.bytes().all(lower_hex))
                || !ids.insert(channel)
                || !chats.insert(chat)
            {
                return Err(INVALID);
            }
            let Ok(scope) = self.product_muse_pin_for(p, &install, channel, chat) else {
                continue;
            };
            if scope["generation"] != invitation {
                continue;
            }
            let candidate = self.wake_pending(&scope, &state["epoch"], now)?;
            let ready = candidate.as_ref().and_then(|x| x["ready"].as_i64());
            let event=candidate.filter(|_|ready.is_some_and(|stamp|stamp<=now)).map(|x| json!({
                "type":"inbox.ready","agent_id":p.agent,"channel_id":channel,"invite_id":invitation,
                "batch_id":x["batch_id"]
            }));
            routes.push(json!({"channel_id":channel,"ready_ms":ready,"event":event}));
        }
        if routes.is_empty() {
            return Err(UNAUTH);
        }
        Ok(Reply::ok(
            json!({"generation":install["generation"],"expires":expiry_json(&active["expires"]),"routes":routes}),
        ))
    }

    pub(crate) fn product_muse_authorize(&self, p: &InstallScope<'_>, a: &V) -> Result<Reply> {
        strict(a, &["channel_id", "batch_id", "invite_id"])?;
        let channel = text(a, "channel_id", 64)?;
        let invite = text(a, "invite_id", 64)?;
        let batch = text(a, "batch_id", 64)?;
        if [channel, invite, batch]
            .iter()
            .any(|x| x.len() != 64 || !x.bytes().all(lower_hex))
        {
            return Err(INVALID);
        }
        self.product_muse_install_current(p)?;
        let route = self
            .db
            .query(
                "SELECT chat_hash FROM muse_wake_room_invites
            WHERE agent_id=? AND channel_id=? AND generation=?",
                json!([p.agent, channel, invite]),
            )?
            .into_iter()
            .next()
            .ok_or(UNAUTH)?;
        let chat = text(&route, "chat_hash", 64)?;
        let scope = self.product_muse_pin(p, channel, chat)?;
        let state = self.state()?;
        if state["paused"] == true {
            return Err(CONFLICT);
        }
        let now = self.db.inbox_host().ok_or(NOT_FOUND)?.now_ms;
        let ready = self
            .wake_pending(&scope, &state["epoch"], now)?
            .ok_or(CONFLICT)?;
        if ready["batch_id"] != batch || number(&ready["ready"])? > now {
            return Err(CONFLICT);
        }
        self.db.run(
            "UPDATE muse_wake_room_invites SET last_seq=?,last_batch=?
            WHERE agent_id=? AND channel_id=? AND generation=?",
            json!([ready["through_seq"], batch, p.agent, channel, invite]),
        )?;
        self.db.run(
            "DELETE FROM inbox_slots WHERE agent_id=? AND sent_ms<=?",
            json!([p.agent, now - 60_000]),
        )?;
        self.db.run(
            "INSERT INTO inbox_slots(agent_id,sent_ms,attempt_id) VALUES(?,?,?)",
            json!([p.agent, now, self.random]),
        )?;
        let mut reply = Reply::ok(json!({"authorized":true,"side_chat_hash":chat}));
        reply.wake = true;
        if self.guard > 0 && self.meter(5)? {
            reply.data = json!({"error":{"code":"UNAVAILABLE"}});
            reply.status = 503;
            reply.change = Some(live::Change::Control);
        }
        Ok(reply)
    }
}

#[cfg(test)]
mod tests;
