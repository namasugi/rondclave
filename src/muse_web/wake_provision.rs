//! A future-free exact candidate for a genuinely new, explicitly invited
//! room. This module never calls Muse, and neither proof alone adds a route.
use super::wake_invitation::InstallScope;
use super::*;

const LEASE: i64 = 180;
const PURPOSE: &str = "rondclave/muse-provision/ticket/v1";

fn exact_id(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(lower_hex)
}

fn candidate(owner_hash: &str, installation: &V, room: &V, invitation: &V) -> String {
    let hex = sign(
        owner_hash,
        json!([
            "rondclave/muse-provision/chat/v1",
            installation,
            room,
            invitation
        ]),
    );
    // RFC UUID v4 bits from a high-entropy, separately labelled HMAC.
    let v = match hex.as_bytes()[16] & 3 {
        0 => "8",
        1 => "9",
        2 => "a",
        _ => "b",
    };
    format!(
        "{}-{}-4{}-{v}{}-{}",
        &hex[..8],
        &hex[8..12],
        &hex[13..16],
        &hex[17..20],
        &hex[20..32]
    )
}

impl Call<'_> {
    pub(super) fn product_muse_offer_candidate(
        &self,
        p: &InstallScope<'_>,
        room: &str,
        state: &V,
    ) -> Result<()> {
        let i = self.product_muse_install_current(p)?;
        let fresh=self.db.query("SELECT r.id,x.generation FROM rooms r
            JOIN muse_wake_room_invites x ON x.room_id=r.id AND x.agent_id=?1
            WHERE r.id=?2 AND r.created_at>?3 AND x.channel_id IS NULL
              AND NOT EXISTS(SELECT 1 FROM muse_wake_room_history h WHERE h.agent_id=?1 AND h.room_id=r.id)",
            json!([p.agent,room,i["created_at"]]))?.into_iter().next();
        let Some(fresh) = fresh else { return Ok(()) };
        let session_id = candidate(
            self.owner_hash,
            &i["generation"],
            &fresh["id"],
            &fresh["generation"],
        );
        // The single-room Poll subscription comes directly from the explicit
        // owner invitation. V2 cannot access it until the route is proven.
        let mut cost = 0;
        let mut inbox = self.admin_inbox(&json!({"id":p.agent}), &state["epoch"], &mut cost)?;
        if inbox["mode"] != "poll" {
            return Err(CONFLICT);
        }
        let rooms = inbox["rooms"].as_array_mut().ok_or(DB)?;
        if !rooms.iter().any(|r| r == room) {
            rooms.push(json!(room));
            self.admin_inbox(
                &json!({"id":p.agent,"enabled":true,"version":inbox["version"],
                "rooms":inbox["rooms"],"ai_mentions":inbox["ai_mentions"],"mode":"poll",
                "max_per_minute":inbox["max_per_minute"],"batch_delay_s":inbox["batch_delay_s"]}),
                &state["epoch"],
                &mut cost,
            )?;
        }
        let linked = self.db.one(
            "SELECT channel_id FROM inbox_channels WHERE agent_id=? AND room_id=?",
            json!([p.agent, room]),
        )?;
        self.db.run(
            "INSERT INTO muse_wake_room_history VALUES(?,?)",
            json!([p.agent, room]),
        )?;
        self.db.run("INSERT INTO muse_wake_provision_jobs(invite_id,agent_id,room_id,install_id,channel_id,candidate_hash)
            VALUES(?,?,?,?,?,?)",json!([fresh["generation"],p.agent,room,i["generation"],linked["channel_id"],hash(&session_id)]))?;
        Ok(())
    }

    fn auto_job_for(&self, p: &InstallScope<'_>, install_gen: &V, invite: &str) -> Result<V> {
        self.db.query("SELECT j.*,x.permission,x.after_seq FROM muse_wake_provision_jobs j
            JOIN muse_wake_room_invites x ON x.generation=j.invite_id AND x.agent_id=j.agent_id AND x.room_id=j.room_id
            JOIN inbox_channels c ON c.channel_id=j.channel_id AND c.agent_id=j.agent_id AND c.room_id=j.room_id
            JOIN room_access a ON a.room_id=j.room_id AND a.viewer=j.agent_id AND a.visibility='private'
            JOIN room_grants r ON r.room_id=j.room_id AND r.id=j.agent_id AND r.permission=x.permission
            WHERE j.invite_id=?1 AND j.agent_id=?2 AND j.install_id=?3
              AND ((j.done=0 AND x.channel_id IS NULL) OR (j.done=1 AND x.channel_id=j.channel_id
                AND EXISTS(SELECT 1 FROM muse_service_routes s WHERE s.channel_id=j.channel_id
                  AND s.chat_hash=j.candidate_hash AND s.approval=x.approval)))",
            json!([invite,p.agent,install_gen]))?.into_iter().next().ok_or(UNAUTH)
    }

    fn auto_job(&self, p: &InstallScope<'_>, invite: &str) -> Result<V> {
        if !p.provision_enabled || !exact_id(invite) {
            return Err(UNAUTH);
        }
        let i = self.product_muse_install_current(p)?;
        if self.state()?["paused"] == true {
            return Err(CONFLICT);
        }
        self.auto_job_for(p, &i["generation"], invite)
    }

    fn product_first_work_at(&self, job: &V, epoch: &V, now: i64) -> Result<Option<V>> {
        if !job["claim_epoch"].is_null() && &job["claim_epoch"] != epoch {
            return Ok(None);
        }
        Ok(self
            .db
            .query(
                "SELECT b.batch_id,b.first_seq,b.epoch FROM inbox_batches b
             JOIN messages m ON m.seq=b.first_seq AND m.room_id=?5 AND m.kind='text'
             WHERE b.channel_id=?1 AND b.epoch=?2 AND b.completion IS NULL AND b.first_seq>?3
               AND b.due_ms IS NOT NULL AND b.due_ms<=?4
               AND (?6 IS NULL OR (b.batch_id=?6 AND b.first_seq=?7))
             ORDER BY b.first_seq LIMIT 1",
                json!([
                    job["channel_id"],
                    epoch,
                    job["after_seq"],
                    now,
                    job["room_id"],
                    job["first_batch"],
                    job["trigger_seq"]
                ]),
            )?
            .into_iter()
            .next())
    }

    fn product_first_work(&self, job: &V) -> Result<Option<V>> {
        let epoch = self.state()?["epoch"].clone();
        let now = self.db.inbox_host().ok_or(NOT_FOUND)?.now_ms;
        self.product_first_work_at(job, &epoch, now)
    }

    fn product_validate_claim(&self, job: &V) -> Result<()> {
        let state = self.state()?;
        if state["epoch"] != job["claim_epoch"]
            || job["first_batch"].is_null()
            || (job["done"] != 1 && self.product_first_work(job)?.is_none())
        {
            return Err(CONFLICT);
        }
        Ok(())
    }

    fn product_ticket(&self, p: &InstallScope<'_>, attempt: &str, until: i64) -> String {
        let signature = sign(self.owner_hash, json!([PURPOSE, p.digest, attempt, until]));
        format!("rmp2_{attempt}{until:012x}{signature}")
    }

    pub(crate) fn product_provision_jobs(&self, p: &InstallScope<'_>) -> Result<Reply> {
        let install = self.product_muse_install_current(p)?;
        if !p.provision_enabled {
            return Err(NOT_FOUND);
        }
        let state = self.state()?;
        if state["paused"] == true {
            return Ok(Reply::ok(json!({"jobs":[]})));
        }
        let now = self.db.inbox_host().ok_or(NOT_FOUND)?.now_ms;
        let rows = self.db.query(
            "SELECT invite_id FROM muse_wake_provision_jobs
            WHERE agent_id=? AND attempt_id IS NULL ORDER BY invite_id LIMIT 16",
            json!([p.agent]),
        )?;
        let jobs = rows
            .into_iter()
            .filter(|j| {
                j["invite_id"].as_str().is_some_and(|id| {
                    exact_id(id)
                        && self
                            .auto_job_for(p, &install["generation"], id)
                            .is_ok_and(|job| {
                                self.product_first_work_at(&job, &state["epoch"], now)
                                    .is_ok_and(|w| w.is_some())
                            })
                })
            })
            .collect::<Vec<_>>();
        Ok(Reply::ok(json!({"jobs":jobs})))
    }

    pub(crate) fn product_provision_claim(&self, p: &InstallScope<'_>, a: &V) -> Result<Reply> {
        strict(a, &["invite_id"])?;
        let id = text(a, "invite_id", 64)?;
        let job = self.auto_job(p, id)?;
        if !job["attempt_id"].is_null() || job["done"] != 0 {
            return Err(CONFLICT);
        }
        let original = self.product_first_work(&job)?.ok_or(CONFLICT)?;
        let session_id = candidate(
            self.owner_hash,
            &job["install_id"],
            &job["room_id"],
            &job["invite_id"],
        );
        if !job["candidate_hash"]
            .as_str()
            .is_some_and(|x| eq(x, &hash(&session_id)))
        {
            return Err(CONFLICT);
        }
        let challenge = sign(
            self.random,
            json!(["rondclave/muse-provision/confirm/v1", id]),
        );
        let until = self.now + LEASE;
        let attempt = self.random;
        self.db.run(
            "UPDATE muse_wake_provision_jobs SET attempt_id=?,challenge_hash=?,expires_at=?,
              claim_epoch=?,first_batch=?,trigger_seq=? WHERE invite_id=? AND attempt_id IS NULL",
            json!([
                attempt,
                hash(&challenge),
                until,
                original["epoch"],
                original["batch_id"],
                original["first_seq"],
                id
            ]),
        )?;
        Ok(Reply::ok(
            json!({"invite_id":id,"attempt_id":attempt,"session_id":session_id,"challenge":challenge,
            "ticket":self.product_ticket(p,attempt,until)}),
        ))
    }

    pub(crate) fn product_provision_ticket(
        &self,
        p: &InstallScope<'_>,
        ticket: &str,
        op: &str,
        a: &V,
    ) -> Result<Reply> {
        strict(a, &["invite_id", "attempt_id", "session_id"])?;
        let id = text(a, "invite_id", 64)?;
        let attempt = text(a, "attempt_id", 64)?;
        let session = text(a, "session_id", 36)?;
        let job = self.auto_job(p, id)?;
        let until = number(&job["expires_at"]).map_err(|_| UNAUTH)?;
        if !exact_id(attempt)
            || !valid_chat(session)
            || job["attempt_id"] != attempt
            || until <= self.now
            || until - self.now > LEASE
            || !eq(ticket, &self.product_ticket(p, attempt, until))
            || !job["candidate_hash"]
                .as_str()
                .is_some_and(|x| eq(x, &hash(session)))
        {
            return Err(UNAUTH);
        }
        self.product_validate_claim(&job)?;
        match op {
            "authorize" if job["permitted_at"].is_null() && job["done"] == 0 => {
                self.db.run(
                    "UPDATE muse_wake_provision_jobs SET permitted_at=? WHERE invite_id=?",
                    json!([self.now, id]),
                )?;
                Ok(Reply::ok(json!({"authorized":true})))
            }
            "receipt"
                if job["permitted_at"]
                    .as_i64()
                    .is_some_and(|t| t <= self.now && self.now - t <= 45) =>
            {
                self.db.run(
                    "UPDATE muse_wake_provision_jobs SET provider_ack=1 WHERE invite_id=?",
                    json!([id]),
                )?;
                self.finish_product_provision(p, id, session)
            }
            _ => Err(CONFLICT),
        }
    }

    // Called only after the normal protected V2 service credential has
    // authenticated. The connector returns a one-use challenge from the
    // exact initial Muse side chat, not an assertion that a UUID alone proves it.
    pub(super) fn product_provision_confirm(
        &self,
        p: &InstallScope<'_>,
        session: &str,
        a: &V,
    ) -> Result<Reply> {
        strict(a, &["invite_id", "challenge"])?;
        let id = text(a, "invite_id", 64)?;
        let challenge = text(a, "challenge", 64)?;
        let job = self.auto_job(p, id)?;
        if !valid_chat(session)
            || !exact_id(challenge)
            || !job["expires_at"].as_i64().is_some_and(|n| n > self.now)
            || job["permitted_at"].is_null()
            || !job["candidate_hash"]
                .as_str()
                .is_some_and(|x| eq(x, &hash(session)))
            || !job["challenge_hash"]
                .as_str()
                .is_some_and(|x| eq(x, &hash(challenge)))
        {
            return Err(UNAUTH);
        }
        self.product_validate_claim(&job)?;
        self.db.run(
            "UPDATE muse_wake_provision_jobs SET connector_confirm=1 WHERE invite_id=?",
            json!([id]),
        )?;
        self.finish_product_provision(p, id, session)
    }

    fn finish_product_provision(
        &self,
        p: &InstallScope<'_>,
        id: &str,
        session: &str,
    ) -> Result<Reply> {
        let job = self.auto_job(p, id)?;
        self.product_validate_claim(&job)?;
        if job["done"] == 1 {
            return Ok(Reply::ok(json!({"linked":true})));
        }
        if job["provider_ack"] != 1 || job["connector_confirm"] != 1 {
            return Ok(Reply::ok(json!({"linked":false})));
        }
        let digest = hash(session);
        if !self
            .db
            .query(
                "SELECT 1 FROM muse_web_used_chats WHERE chat_hash=?",
                json!([digest]),
            )?
            .is_empty()
        {
            return Err(CONFLICT);
        }
        let approval = sign(self.random, json!(["rondclave/muse-provision/bind/v1", id]));
        self.db.run(
            "INSERT INTO muse_web_used_chats VALUES(?,?)",
            json!([digest, format!("service:{approval}")]),
        )?;
        self.db.run("INSERT INTO muse_service_routes(channel_id,agent_id,chat_hash,approval,permission,after_seq)
            VALUES(?,?,?,?,?,?)", json!([job["channel_id"],p.agent,digest,approval,job["permission"],job["after_seq"]]))?;
        self.db.run(
            "UPDATE muse_wake_room_invites SET channel_id=?,approval=?,chat_hash=?
            WHERE agent_id=? AND room_id=? AND generation=?",
            json!([
                job["channel_id"],
                approval,
                digest,
                p.agent,
                job["room_id"],
                id
            ]),
        )?;
        self.db.run(
            "UPDATE muse_wake_provision_jobs SET done=1 WHERE invite_id=?",
            json!([id]),
        )?;
        let mut reply = Reply::ok(json!({"linked":true}));
        reply.wake = true;
        reply.change = Some(live::Change::Owner);
        if self.guard > 0 && self.meter(8)? {
            reply.change = Some(live::Change::Control);
        }
        Ok(reply)
    }
}
