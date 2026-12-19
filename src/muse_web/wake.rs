//! Independent opaque wake seat on one existing, explicitly approved V2
//! route. This capability never claims, reads or completes an Inbox batch.
use super::*;

pub(crate) struct WakeScope<'a> {
    pub agent: &'a str,
    pub room: &'a str,
    pub origin: &'a str,
    pub digest: &'a str,
    pub sidechat: &'a str,
}

const ROUTE: &str = "
SELECT c.channel_id,r.approval,r.chat_hash,r.after_seq,h.generation,g.revision,
       a.since_seq,s.expires,g.max_per_minute,w.generation AS wake_generation,
       w.after_seq AS wake_floor,w.last_seq,w.last_batch,n.name AS room_name
FROM muse_service_routes r
JOIN muse_services s ON s.agent_id=r.agent_id
JOIN inbox_channels c ON c.channel_id=r.channel_id AND c.agent_id=s.agent_id
JOIN inbox_agents g ON g.agent_id=c.agent_id AND g.mode='poll'
JOIN identities i ON i.id=c.agent_id AND i.token_hash=s.identity_key AND i.disabled=0
JOIN membership h ON h.id=i.id AND h.role='agent'
JOIN room_access a ON a.viewer=c.agent_id AND a.room_id=c.room_id AND a.visibility='private'
JOIN rooms n ON n.id=c.room_id
JOIN room_grants p ON p.id=c.agent_id AND p.room_id=c.room_id AND p.permission IN ('read','write')
LEFT JOIN muse_wake_routes w ON w.channel_id=c.channel_id AND w.approval=r.approval
    AND w.grant_generation=h.generation AND w.inbox_revision=g.revision AND w.key_hash=?5
WHERE s.agent_id=?1 AND c.room_id=?2 AND s.room_cap IS ?2 AND s.origin=?3 AND s.expires>?4 AND r.chat_hash=?6
 AND NOT EXISTS(SELECT 1 FROM muse_web_bindings k JOIN inbox_channels l USING(channel_id)
    WHERE l.agent_id=s.agent_id AND k.key_hash IS NOT NULL AND k.expires>?4)";

impl Call<'_> {
    fn wake_route(&self, scope: &WakeScope<'_>) -> Result<Option<V>> {
        self.db.inbox_host().ok_or(NOT_FOUND)?;
        if [scope.digest, scope.sidechat]
            .iter()
            .any(|h| h.len() != 64 || !h.bytes().all(lower_hex))
        {
            return Err(UNAUTH);
        }
        Ok(self
            .db
            .query(
                ROUTE,
                json!([
                    scope.agent,
                    scope.room,
                    scope.origin,
                    self.now,
                    scope.digest,
                    scope.sidechat
                ]),
            )?
            .into_iter()
            .next())
    }

    pub(crate) fn muse_wake_owner(
        &self,
        scope: &WakeScope<'_>,
        session: &str,
        op: &str,
        a: &V,
    ) -> Result<Reply> {
        self.validate_input(a)?;
        strict(a, &[])?;
        self.muse_owner_session(session, op == "register")?;
        match op {
            "settings" => {
                let r = self.wake_route(scope)?;
                let active = r.as_ref().is_some_and(|r| !r["wake_generation"].is_null());
                Ok(Reply::ok(json!({"ready":r.is_some(),"active":active,
                    "room_name":r.as_ref().and_then(|r| r["room_name"].as_str()),
                     "channel_id":r.as_ref().and_then(|r| r["channel_id"].as_str())})))
            }
            "register" => {
                let r = self.wake_route(scope)?.ok_or(CONFLICT)?;
                if !r["wake_generation"].is_null() {
                    return Ok(Reply::ok(json!({"active":true,"room_name":r["room_name"]})));
                }
                let state = self.state()?;
                self.check_write(OWNER, &json!({"epoch":state["epoch"]}), &state)?;
                if state["paused"] == true {
                    return Err(CONFLICT);
                }
                let floor = self.head()?;
                // Fence the ordinary tail at consent, without dropping work,
                // changing the V2 route or consuming any V2 content.
                self.db.run(
                    "UPDATE inbox_batches SET open=0 WHERE channel_id=? AND open=1",
                    json!([r["channel_id"]]),
                )?;
                self.db.run("INSERT INTO muse_wake_routes(channel_id,approval,grant_generation,inbox_revision,
                    key_hash,generation,after_seq,last_seq) VALUES(?,?,?,?,?,?,?,?)
                    ON CONFLICT(channel_id) DO UPDATE SET approval=excluded.approval,
                      grant_generation=excluded.grant_generation,inbox_revision=excluded.inbox_revision,
                      key_hash=excluded.key_hash,generation=excluded.generation,after_seq=excluded.after_seq,
                      last_seq=excluded.last_seq,last_batch=NULL",
                    json!([r["channel_id"],r["approval"],r["generation"],r["revision"],scope.digest,self.random,floor,floor]))?;
                let mut reply = Reply::ok(json!({"active":true,"room_name":r["room_name"]}));
                reply.wake = true;
                if self.guard > 0 && self.meter(6)? {
                    reply.change = Some(live::Change::Control);
                }
                Ok(reply)
            }
            "revoke" => {
                self.db.run(
                    "DELETE FROM muse_wake_routes WHERE channel_id IN
                    (SELECT channel_id FROM inbox_channels WHERE agent_id=? AND room_id=?)",
                    json!([scope.agent, scope.room]),
                )?;
                let mut reply = Reply::ok(json!({"active":false}));
                reply.wake = true;
                Ok(reply)
            }
            _ => Err(NOT_FOUND),
        }
    }

    pub(super) fn wake_pending(&self, r: &V, epoch: &V, now: i64) -> Result<Option<V>> {
        let after =
            number(&r["after_seq"])?.max(number(&r["since_seq"])?.max(number(&r["wake_floor"])?));
        Ok(self
            .db
            .query(
                "
SELECT b.batch_id,b.through_seq,MAX(b.due_ms,b.claim_until,
 COALESCE((SELECT sent_ms+60000 FROM inbox_slots
  WHERE agent_id=?5 AND sent_ms>?6 ORDER BY sent_ms DESC LIMIT 1 OFFSET ?7),0)) AS ready
FROM inbox_batches b WHERE b.channel_id=?1 AND b.epoch=?2
 AND b.completion IS NULL AND b.due_ms IS NOT NULL AND b.first_seq>?3 AND b.through_seq>?4
 AND b.batch_id IS NOT ?8
ORDER BY b.through_seq DESC LIMIT 1",
                json!([
                    r["channel_id"],
                    epoch,
                    after,
                    r["last_seq"],
                    r["agent_id"],
                    now - 60_000,
                    number(&r["max_per_minute"])? - 1,
                    r["last_batch"]
                ]),
            )?
            .into_iter()
            .next())
    }

    pub(crate) fn muse_wake_use(&self, scope: &WakeScope<'_>, op: &str, a: &V) -> Result<Reply> {
        self.validate_input(a)?;
        strict(
            a,
            match op {
                "authorize" => &["batch_id", "channel_id"],
                "match" => &["channel_id", "side_chat_hash"],
                _ => &[],
            },
        )?;
        let mut route = self.wake_route(scope)?.ok_or(UNAUTH)?;
        let state = self.state()?;
        if state["paused"] == true {
            return Err(CONFLICT);
        }
        if op == "match" {
            if a["channel_id"] != route["channel_id"]
                || !a["side_chat_hash"]
                    .as_str()
                    .is_some_and(|pin| eq(pin, scope.sidechat))
            {
                return Err(UNAUTH);
            }
            return Ok(Reply::ok(json!({"matched":true})));
        }
        if route["wake_generation"].is_null() {
            return Err(UNAUTH);
        }
        route["agent_id"] = json!(scope.agent);
        let now = self.db.inbox_host().ok_or(NOT_FOUND)?.now_ms;
        let candidate = self.wake_pending(&route, &state["epoch"], now)?;
        let ready = candidate.as_ref().and_then(|p| p["ready"].as_i64());
        if op == "plan" {
            let event = candidate.filter(|_| ready.is_some_and(|n| n<=now)).map(|p| json!({
                "type":"inbox.ready","agent_id":scope.agent,"channel_id":route["channel_id"],"batch_id":p["batch_id"]
            }));
            return Ok(Reply::ok(
                json!({"generation":route["wake_generation"],"expires":expiry_json(&route["expires"]),
                "ready_ms":ready,"event":event}),
            ));
        }
        if op != "authorize"
            || ready.is_none_or(|n| n > now)
            || a["channel_id"] != route["channel_id"]
        {
            return Err(CONFLICT);
        }
        let batch = candidate.ok_or(CONFLICT)?;
        if batch["batch_id"] != a["batch_id"] {
            return Err(CONFLICT);
        }
        self.db.run(
            "UPDATE muse_wake_routes SET last_seq=?,last_batch=? WHERE channel_id=?",
            json!([batch["through_seq"], batch["batch_id"], route["channel_id"]]),
        )?;
        self.db.run(
            "DELETE FROM inbox_slots WHERE agent_id=? AND sent_ms<=?",
            json!([scope.agent, now - 60_000]),
        )?;
        self.db.run(
            "INSERT INTO inbox_slots(agent_id,sent_ms,attempt_id) VALUES(?,?,?)",
            json!([scope.agent, now, self.random]),
        )?;
        let mut reply = Reply::ok(json!({"authorized":true,"side_chat_hash":route["chat_hash"]}));
        reply.wake = true;
        if self.guard > 0 && self.meter(5)? {
            reply.data = json!({"error":{"code":"UNAVAILABLE"}});
            reply.status = 503;
            reply.change = Some(live::Change::Control);
        }
        Ok(reply)
    }
}
