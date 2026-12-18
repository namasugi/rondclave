//! One owner-approved synthetic wake, not a generic notification route.
use super::*;

fn hex_lower(value: &str, len: usize) -> bool {
    value.len() == len
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

struct Pilot<'a> {
    agent: &'a str,
    room: &'a str,
    marker: &'a str,
    side_chat_hash: &'a str,
    key_hash: &'a str,
    expires: i64,
}

impl<'a> Pilot<'a> {
    fn read(value: &'a V, now: i64) -> Result<Self> {
        let agent = text(value, "agent", 43).map_err(|_| UNAUTH)?;
        if !agent.strip_prefix("muse-pilot-").is_some_and(|s| {
            !s.is_empty()
                && s.len() <= 32
                && s.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        }) {
            return Err(UNAUTH);
        }
        let room = text(value, "room", 32).map_err(|_| UNAUTH)?;
        let marker = text(value, "marker_hash", 64).map_err(|_| UNAUTH)?;
        let side_chat_hash = text(value, "side_chat_hash", 64).map_err(|_| UNAUTH)?;
        let key_hash = text(value, "key_hash", 64).map_err(|_| UNAUTH)?;
        let issued = number(&value["issued"]).map_err(|_| UNAUTH)?;
        let expires = number(&value["expires"]).map_err(|_| UNAUTH)?;
        if !hex_lower(room, 32)
            || !hex_lower(marker, 64)
            || !hex_lower(key_hash, 64)
            || !hex_lower(side_chat_hash, 64)
            || issued == 0
            || issued > now
            || expires <= now
            || expires - issued > 600
        {
            return Err(UNAUTH);
        }
        Ok(Self {
            agent,
            room,
            marker,
            side_chat_hash,
            key_hash,
            expires,
        })
    }
}

fn fields(a: &V, keys: &[&str]) -> Result<()> {
    if a.as_object().ok_or(INVALID)?.len() != keys.len()
        || keys.iter().any(|key| a.get(key).is_none())
    {
        return Err(INVALID);
    }
    Ok(())
}

impl Call<'_> {
    // The owner operations accept no principal, room, marker or
    // credentials in the request body. They come from the pinned deployment.
    pub(super) fn gadget_shell(&self, cfg: &V, session: &str, a: &V) -> Result<Reply> {
        self.validate_input(a)?;
        fields(a, &[])?;
        self.db.inbox_host().ok_or(NOT_FOUND)?;
        let pilot = Pilot::read(cfg, self.now)?;
        if self.session(session, false, None)?.0 != OWNER {
            return Err(FORBIDDEN);
        }
        if self.room_access(OWNER, pilot.room, false)?["visibility"] != "private" {
            return Err(FORBIDDEN);
        }
        Ok(Reply::ok(json!({"ready":true})))
    }

    pub(super) fn gadget_prepare(&self, cfg: &V, session: &str, a: &V) -> Result<Reply> {
        self.validate_input(a)?;
        fields(a, &[])?;
        self.db.inbox_host().ok_or(NOT_FOUND)?;
        let pilot = Pilot::read(cfg, self.now)?;
        if self.session(session, true, None)?.0 != OWNER {
            return Err(FORBIDDEN);
        }
        let state = self.state()?;
        self.check_write(OWNER, &json!({}), &state)?;
        if state["paused"] == true
            || self.room_access(OWNER, pilot.room, false)?["visibility"] != "private"
        {
            return Err(CONFLICT);
        }
        if let Some(seat) = self.pilot_seat(&pilot)? {
            return Ok(Reply::ok(self.prepared(&seat["channel_id"])));
        }
        if !self
            .db
            .query(
                "SELECT id FROM identities WHERE id=? UNION ALL
            SELECT identity_id FROM user_handles WHERE handle=?",
                json!([pilot.agent, pilot.agent]),
            )?
            .is_empty()
        {
            return Err(CONFLICT); // Never alter or borrow an existing principal.
        }
        let floor = self.head()?;
        self.db.run(
            "INSERT INTO identities(id,display_name,role,kind,created_at)
             VALUES(?,'Muse Gadget test','agent','muse',?)",
            json!([pilot.agent, self.now]),
        )?;
        self.db.run(
            "INSERT INTO membership(id,role,permission,since_seq) VALUES(?,'agent','read',?)",
            json!([pilot.agent, floor]),
        )?;
        self.db.run(
            "INSERT INTO room_grants(room_id,id,permission,since_seq) VALUES(?,?,'read',?)",
            json!([pilot.room, pilot.agent, floor]),
        )?;
        let mut cost = 0;
        self.admin_inbox(
            &json!({"id":pilot.agent,"enabled":true,"mode":"poll","rooms":[pilot.room]}),
            &state["epoch"],
            &mut cost,
        )?;
        let row = self.db.one(
            "SELECT c.channel_id,h.generation,g.revision FROM inbox_channels c
             JOIN membership h ON h.id=c.agent_id JOIN inbox_agents g ON g.agent_id=c.agent_id
             WHERE c.agent_id=? AND c.room_id=?",
            json!([pilot.agent, pilot.room]),
        )?;
        self.db.run(
            "INSERT INTO gadget_pilot_seats(agent_id,room_id,channel_id,grant_generation,inbox_revision,
                 after_seq,marker_hash,side_chat_hash,key_hash,expires)
             VALUES(?,?,?,?,?,?,?,?,?,?)", json!([pilot.agent,pilot.room,row["channel_id"],row["generation"],
                 row["revision"],floor,pilot.marker,pilot.side_chat_hash,pilot.key_hash,pilot.expires]))?;
        let mut result = Reply::ok(self.prepared(&row["channel_id"]));
        result.change = Some(live::Change::Access(pilot.agent.into()));
        result.wake = true;
        if self.guard > 0 && self.meter(cost + 14)? {
            result.change = Some(live::Change::Control);
        }
        Ok(result)
    }

    fn pilot_route(&self, channel: &V) -> String {
        sign(self.owner_hash, json!(["muse-gadget-thread/v1", channel]))
    }

    fn prepared(&self, channel: &V) -> V {
        json!({"prepared":true,"channel_id":channel,"route_id":self.pilot_route(channel)})
    }

    fn pilot_seat(&self, p: &Pilot<'_>) -> Result<Option<V>> {
        // The exact original channel and read-only tokenless seat must still
        // exist. No new authority is inferred from a room name or other grant.
        let rows = self.db.query(
            "SELECT s.channel_id,MAX(s.after_seq,a.since_seq) AS floor,s.attempted_batch
             FROM gadget_pilot_seats s JOIN inbox_channels c ON c.channel_id=s.channel_id
             JOIN inbox_agents g ON g.agent_id=c.agent_id AND g.mode='poll' AND g.revision=s.inbox_revision
             JOIN membership h ON h.id=c.agent_id AND h.generation=s.grant_generation
             JOIN room_access a ON a.viewer=c.agent_id AND a.room_id=c.room_id
             JOIN identities i ON i.id=c.agent_id AND i.kind='muse' AND i.token_hash IS NULL
             JOIN room_grants r ON r.room_id=c.room_id AND r.id=c.agent_id AND r.permission='read'
             WHERE s.agent_id=? AND c.agent_id=s.agent_id AND s.room_id=? AND c.room_id=s.room_id
               AND a.role='agent' AND a.visibility='private' AND a.permission='read'
               AND s.marker_hash=? AND s.side_chat_hash=? AND s.key_hash=? AND s.expires=?",
            json!([
                p.agent,
                p.room,
                p.marker,
                p.side_chat_hash,
                p.key_hash,
                p.expires
            ]),
        )?;
        Ok(rows.into_iter().next())
    }

    pub(super) fn pilot_only_recipient<'a>(
        &self,
        cfg: &'a V,
        msg: &V,
        mentions: &[V],
    ) -> Result<Option<&'a str>> {
        let Ok(p) = Pilot::read(cfg, self.now) else {
            return Ok(None);
        };
        if msg["author"]["id"] != OWNER
            || msg["room_id"] != p.room
            || mentions.len() != 1
            || mentions[0] != p.agent
            || !msg["reply_to"].is_null()
            || !msg["quote_of"].is_null()
            || !msg["attachments"].as_array().is_some_and(Vec::is_empty)
            || !msg["body"]
                .as_str()
                .is_some_and(|s| s.len() <= 512 && eq(&hash(s), p.marker))
        {
            return Ok(None);
        }
        Ok(self.pilot_seat(&p)?.map(|_| p.agent))
    }

    fn pilot_batch(
        &self,
        p: &Pilot<'_>,
        seat: &V,
        epoch: &V,
        selected: Option<&str>,
    ) -> Result<Option<V>> {
        let rows = self.db.query(
            "SELECT b.batch_id,b.through_seq,b.run_id,b.claim_id,b.claim_until,b.completion,b.due_ms,m.body
             FROM inbox_batches b
             JOIN messages m ON m.room_id=?1 AND m.seq=b.through_seq
             JOIN message_features x ON x.seq=m.seq
             WHERE b.channel_id=?2 AND b.epoch=?3 AND b.first_seq>?4 AND b.first_seq=b.through_seq
               AND m.kind='text' AND length(CAST(m.body AS BLOB))<=512 AND m.author_id=?5
               AND m.reply_to IS NULL AND x.quote_of IS NULL AND json_array_length(x.files_json)=0
               AND json_array_length(x.mentions_json)=1 AND json_extract(x.mentions_json,'$[0]')=?6
               AND (?7 IS NULL OR b.batch_id=?7) AND (?7 IS NOT NULL OR b.completion IS NULL)
             ORDER BY b.first_seq LIMIT 1",
            json!([p.room,seat["channel_id"],epoch,seat["floor"],OWNER,p.agent,selected]))?;
        Ok(rows.into_iter().next().filter(|r| {
            r["body"]
                .as_str()
                .is_some_and(|s| s.len() <= 512 && eq(&hash(s), p.marker))
        }))
    }

    // Only the separate Hub alarm invokes this. Reserve exactly once (also
    // across retries/restarts), before a network call; never advance a cursor.
    pub(super) fn gadget_schedule(&self, cfg: &V, take: bool) -> Result<Reply> {
        let Some(host) = self.db.inbox_host() else {
            return Ok(Reply::ok(V::Null));
        };
        let Ok(p) = Pilot::read(cfg, self.now) else {
            return Ok(Reply::ok(V::Null));
        };
        let state = self.state()?;
        let Some(seat) = self.pilot_seat(&p)? else {
            return Ok(Reply::ok(V::Null));
        };
        if state["paused"] == true || !seat["attempted_batch"].is_null() {
            return Ok(Reply::ok(V::Null));
        }
        let Some(batch) = self.pilot_batch(&p, &seat, &state["epoch"], None)? else {
            return Ok(Reply::ok(V::Null));
        };
        let Some(due) = batch["due_ms"].as_i64() else {
            return Ok(Reply::ok(V::Null));
        };
        if !take {
            return Ok(Reply::ok(json!(due)));
        }
        if due > host.now_ms {
            return Ok(Reply::ok(V::Null));
        }
        self.db.run("UPDATE gadget_pilot_seats SET attempted_batch=? WHERE agent_id=? AND attempted_batch IS NULL",
            json!([batch["batch_id"],p.agent]))?;
        if self.guard > 0 && self.meter(3)? {
            let mut stopped = Reply::ok(V::Null);
            stopped.change = Some(live::Change::Control);
            stopped.wake = true;
            return Ok(stopped);
        }
        Ok(Reply::ok(json!({"type":"inbox.ready","agent_id":p.agent,
            "batch_id":batch["batch_id"],"channel_id":seat["channel_id"]})))
    }

    pub(super) fn gadget_call(&self, cfg: &V, token: &str, op: &str, a: &V) -> Result<Reply> {
        self.validate_input(a)?;
        let p = Pilot::read(cfg, self.now)?;
        if !token.strip_prefix("mg1_").is_some_and(|s| hex_lower(s, 64))
            || !eq(&hash(token), p.key_hash)
        {
            return Err(UNAUTH);
        }
        fields(
            a,
            match op {
                "claim" => &["run_id", "batch_id"],
                "authorize" | "page" => &["run_id", "batch_id", "claim_id"],
                "finish" => &["run_id", "batch_id", "claim_id", "receipt"],
                _ => return Err(NOT_FOUND),
            },
        )?;
        let b = text(a, "batch_id", 64)?;
        if !hex_lower(b, 64) {
            return Err(INVALID);
        }
        let seat = self.pilot_seat(&p)?.ok_or(UNAUTH)?;
        if seat["attempted_batch"] != b {
            return Err(CONFLICT);
        }
        let state = self.state()?;
        self.check_write(p.agent, &json!({"epoch":state["epoch"]}), &state)?;
        let row = self
            .pilot_batch(&p, &seat, &state["epoch"], Some(b))?
            .ok_or(CONFLICT)?;
        let run = sign(
            self.owner_hash,
            json!([
                "muse-gadget-pilot/v1",
                seat["channel_id"],
                p.key_hash,
                text(a, "run_id", 96)?
            ]),
        );
        if op == "claim" {
            let mut reply = self.claim_pinned(
                p.agent,
                &run,
                &json!(p.room),
                number(&seat["floor"])?,
                Some(b),
            )?;
            if reply.data["status"] == "empty" {
                return Ok(reply);
            }
            if reply.data["batch_id"] != b {
                return Err(CONFLICT);
            }
            let route = self.pilot_route(&seat["channel_id"]);
            reply.data = json!({"status":"claimed","batch_id":b,"claim_id":reply.data["claim_id"],"route_id":route,"side_chat_hash":p.side_chat_hash});
            return Ok(reply);
        }
        let lease = text(a, "claim_id", 64)?;
        if row["run_id"] != run || row["claim_id"] != lease {
            return Err(CONFLICT);
        }
        if op == "authorize" {
            let now = self.db.inbox_host().ok_or(NOT_FOUND)?.now_ms;
            if !row["completion"].is_null() || number(&row["claim_until"])? <= now {
                return Err(CONFLICT); // Read-only: never re-lease, read or acknowledge.
            }
            return Ok(Reply::ok(
                json!({"status":"authorized","batch_id":b,"claim_id":lease,
                "route_id":self.pilot_route(&seat["channel_id"]),"side_chat_hash":p.side_chat_hash}),
            ));
        }
        let mut args = json!({"batch_id":b,"claim_id":lease});
        let internal = if op == "page" {
            args["limit"] = json!(1);
            "inbox_page"
        } else {
            let mac = text(a, "receipt", 64)?;
            if !hex_lower(mac, 64) {
                return Err(INVALID);
            }
            args["receipt"] = json!({"to":row["through_seq"],"mac":mac});
            "inbox_finish"
        };
        let mut reply = self.execute_as(
            Actor {
                id: p.agent.into(),
                session: None,
                agent: true,
                management_allowed: false,
                send_floor: number(&seat["floor"])?,
                presence_due: false,
            },
            internal,
            &args,
        )?;
        reply.data = if op == "finish" {
            json!({"status":"finished"})
        } else {
            if reply.data["has_more"] != false
                || reply.data["receipt"]["to"] != row["through_seq"]
                || reply.data["messages"].as_array().map(Vec::len) != Some(1)
                || reply.data["messages"][0]["body"] != row["body"]
            {
                return Err(CONFLICT);
            }
            json!({"status":"page","body":row["body"],"receipt":reply.data["receipt"]["mac"]})
        };
        Ok(reply)
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;
