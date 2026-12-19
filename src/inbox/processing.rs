use super::*;

// The range, its current room grant and the actor are checked together on each
// operation. The after-invite cutoff also applies to quoted content in MESSAGE.
const RANGE: &str = "SELECT b.*,c.agent_id,c.room_id,c.watch_id,c.watch_run,
    c.idle_until,c.live_until,c.watch_epoch,g.ai_mentions
    FROM inbox_batches b JOIN inbox_channels c ON c.channel_id=b.channel_id
    JOIN inbox_agents g ON g.agent_id=c.agent_id
    JOIN room_access a ON a.viewer=c.agent_id AND a.room_id=c.room_id
    WHERE c.agent_id=? AND b.epoch=? AND a.role='agent' AND b.first_seq>a.since_seq";

// Match enqueue at the time of the post, not the current policy. A room can
// also contain self posts and ineligible AI chatter *inside* a claimed range.
pub(super) const ELIGIBLE: &str = "m.kind='text' AND m.author_id<>c.agent_id
    AND (h.role<>'agent' OR (
        (SELECT enabled FROM inbox_ai_policy WHERE channel_id=c.channel_id AND after_seq<m.seq
         ORDER BY after_seq DESC LIMIT 1)=1
        AND EXISTS(SELECT 1 FROM json_each(x.mentions_json) WHERE value=c.agent_id)))";

enum ClaimMode {
    Direct,
    Wait,
    #[cfg(any(test, target_arch = "wasm32"))]
    BoundAfter(i64),
}

impl Call<'_> {
    /// Run inside chat_delete, before erasing the source's mention list.
    /// A claim that already observed the removed post (even via a quote)
    /// may no longer finish. Keep unrelated work and original deadlines.
    pub(crate) fn retract_inbox(
        &self,
        source: &V,
        seq: i64,
        epoch: &V,
        cost: &mut i64,
    ) -> Result<()> {
        if self.db.inbox_host().is_none() {
            return Ok(());
        }
        // A deleted reply no longer needs a replay digest. Its original
        // completion cannot be submitted again or resurrect the reply.
        let completed = self.db.query(
            "DELETE FROM inbox_batches WHERE reply_seq=? AND completion IS NOT NULL RETURNING batch_id",
            json!([seq]),
        )?;
        *cost += 4 * completed.len() as i64;
        // Probe by seq and seek the two surviving edges, not a GROUP BY over
        // the entire history of a busy room or a long-abandoned inbox. Only
        // an already claimed batch can have cached an older reference.
        let room = &source["room_id"];
        let range = format!(
            "FROM messages m JOIN membership h ON h.id=m.author_id
             LEFT JOIN message_features x ON x.seq=m.seq
             WHERE m.room_id=c.room_id AND m.seq BETWEEN b.first_seq AND b.through_seq AND {ELIGIBLE}"
        );
        let q = format!(
            "SELECT b.batch_id,b.channel_id,g.ai_mentions,
                (SELECT m.seq {range} AND m.seq<>?2 ORDER BY m.seq LIMIT 1) AS first_live,
                (SELECT m.seq {range} AND m.seq<>?2 ORDER BY m.seq DESC LIMIT 1) AS last_live,
                b.first_seq<=?2 AS contains_source
             FROM inbox_channels c JOIN inbox_agents g ON g.agent_id=c.agent_id
             JOIN room_access a ON a.viewer=c.agent_id AND a.room_id=c.room_id
             JOIN inbox_batches b ON b.channel_id=c.channel_id
             WHERE c.room_id=?1 AND a.since_seq<?2 AND b.epoch=?3 AND b.completion IS NULL AND b.through_seq>=?2
               AND ((b.first_seq<=?2 AND EXISTS(SELECT 1 {range} AND m.seq=?2))
                    OR (b.claim_id IS NOT NULL AND EXISTS(SELECT 1 {range} AND COALESCE(m.reply_to,x.quote_of)=?2)))"
        );
        for batch in self.db.query(&q, json!([room, seq, epoch]))? {
            if batch["last_live"].is_null() {
                self.db.run(
                    "DELETE FROM inbox_batches WHERE batch_id=?",
                    json!([batch["batch_id"]]),
                )?;
                *cost += 5;
            } else {
                // Keep frozen heads separate from the open tail. Do not
                // change the original wake deadline or refund an attempt.
                self.db.run(
                    "UPDATE inbox_batches SET first_seq=?1,through_seq=?2,
                       last_ms=CASE WHEN through_seq<>?2 THEN MIN(last_ms,
                          (SELECT created_at*1000 FROM messages WHERE seq=?2)) ELSE last_ms END,
                       claim_id=NULL,run_id=NULL,claim_until=0,provisional=0
                     WHERE batch_id=?3",
                    json!([batch["first_live"], batch["last_live"], batch["batch_id"]]),
                )?;
                *cost += 2;
            }
            if source["role"] != "agent" && batch["contains_source"] == 1 {
                // A human post also promotes earlier, frozen AI-only work.
                // Undo that promotion only when no human trigger remains in
                // the batch *or its tail*. The earlier claim stays valid.
                let changed = self.db.query(
                    "UPDATE inbox_batches AS b SET human_due_ms=NULL,
                       due_ms=CASE WHEN ?1 THEN due_ms ELSE NULL END,
                       attempt_id=CASE WHEN ?1 THEN attempt_id ELSE NULL END
                     WHERE channel_id=?2 AND epoch=?3 AND completion IS NULL AND human_due_ms IS NOT NULL
                       AND NOT EXISTS (
                         SELECT 1 FROM inbox_batches p
                         CROSS JOIN messages m ON m.room_id=?4 AND m.seq BETWEEN p.first_seq AND p.through_seq
                         JOIN membership h ON h.id=m.author_id
                         WHERE p.channel_id=b.channel_id AND p.epoch=b.epoch AND p.completion IS NULL
                           AND p.first_seq>=b.first_seq AND m.kind='text' AND m.seq<>?5 AND h.role<>'agent'
                       ) RETURNING batch_id",
                    json!([batch["ai_mentions"], batch["channel_id"], epoch, room, seq]),
                )?;
                *cost += changed.len() as i64;
            }
        }
        Ok(())
    }

    pub(crate) fn inbox(
        &self,
        id: &str,
        op: &str,
        a: &V,
        state: &V,
        cost: &mut i64,
        presence: &mut Option<live::PresenceEvent>,
    ) -> Result<V> {
        let epoch = &state["epoch"];
        let host = self.db.inbox_host().ok_or(DB)?;
        let now = host.now_ms;
        if state["paused"] == true && op != "inbox_close" {
            self.check_write(id, &json!({"epoch":epoch}), state)?;
        }
        match op {
            "inbox_claim" => {
                let res = self.claim(id, a, epoch, now, ClaimMode::Direct, cost)?;
                if res["status"] == "claimed" {
                    *presence = Some(self.set_presence_event(
                        id,
                        text(&res, "room_id", 64)?,
                        "thinking",
                        45_000,
                    )?);
                }
                Ok(res)
            }
            "inbox_wait" | "inbox_close" => {
                let run = text(a, "run_id", 128)?;
                let watch = text(a, "watch_id", 64)?;
                let room = text(a, "room_id", 64)?;
                let channel = self.db.query(
                    "SELECT c.channel_id,c.idle_until,c.live_until FROM inbox_channels c
                     JOIN room_access a ON a.viewer=c.agent_id AND a.room_id=c.room_id
                     WHERE c.agent_id=? AND c.room_id=? AND c.watch_id=? AND c.watch_run=? AND c.watch_epoch=?",
                    json!([id,room,watch,run,epoch]),
                )?;
                if op == "inbox_close" {
                    if let Some(c) = channel.first() {
                        self.db.run(
                            "UPDATE inbox_channels SET watch_id=NULL,watch_run=NULL,idle_until=0,live_until=0
                             WHERE channel_id=?",json!([c["channel_id"]]))?;
                        // Ending a turn does not consume work or restart its first-post deadline.
                        self.db.run(
                            "UPDATE inbox_batches SET claim_id=NULL,run_id=NULL,claim_until=0,provisional=0
                             WHERE channel_id=? AND epoch=? AND completion IS NULL AND run_id=?",
                            json!([c["channel_id"], epoch, run]),
                        )?;
                        *cost += 2;
                    }
                    *presence = Some(live::PresenceEvent::Clear {
                        room_id: Some(room.into()),
                        actor_id: id.into(),
                    });
                    return Ok(json!({"status":"closed"}));
                }
                let timeout = bounded(a, "timeout_s", 20, 20)? * 1000;
                let Some(c) = channel.first() else {
                    return Ok(json!({"status":"idle"}));
                };
                let until = number(&c["idle_until"])?;
                if now >= until {
                    return Ok(json!({"status":"idle"}));
                }
                let result = self.claim(
                    id,
                    &json!({"run_id":run,"room_id":room,"watch":true}),
                    epoch,
                    now,
                    ClaimMode::Wait,
                    cost,
                )?;
                if result["status"] == "claimed" {
                    *presence = Some(self.set_presence_event(
                        id,
                        text(&result, "room_id", 64)?,
                        "thinking",
                        45_000,
                    )?);
                    return Ok(result);
                }
                // Proof of waiting expires independently of the sliding conversation
                // deadline. Re-checks after unrelated wakes cannot prolong either.
                let deadline = host
                    .wait_deadline_ms
                    .unwrap_or(now + timeout)
                    .min(now + timeout);
                let proof = until.min(deadline + HANDOFF_MS);
                if proof > number(&c["live_until"])? {
                    self.db.run(
                        "UPDATE inbox_channels SET live_until=? WHERE channel_id=?",
                        json!([proof, c["channel_id"]]),
                    )?;
                    *cost += 1;
                }
                Ok(json!({"status":"waiting","idle_until_ms":until}))
            }
            "inbox_page" | "inbox_finish" => {
                let batch = text(a, "batch_id", 64)?;
                let claim = text(a, "claim_id", 64)?;
                let q = format!("{RANGE} AND b.batch_id=? AND b.claim_id=?");
                let row = self
                    .db
                    .query(&q, json!([id, epoch, batch, claim]))?
                    .into_iter()
                    .next()
                    .ok_or(CONFLICT)?;
                if row["completion"].is_null() && number(&row["claim_until"])? <= now {
                    return Err(CONFLICT);
                }
                if op == "inbox_page" {
                    if !row["completion"].is_null() {
                        return Err(CONFLICT);
                    }
                    let page = self.inbox_page(&row, a)?;
                    if row["provisional"] == 1 {
                        // A long-poll response can disappear with its connection.
                        // The first valid page proves receipt. Replays and later
                        // pages must never slide the original processing deadline.
                        self.db.run(
                            "UPDATE inbox_batches SET provisional=0,claim_until=claim_until+?
                              WHERE batch_id=? AND claim_id=? AND provisional=1",
                            json!([LEASE_MS - WAIT_RECEIPT_MS, batch, claim]),
                        )?;
                        *cost += 1;
                    }
                    *presence = Some(self.set_presence_event(
                        id,
                        text(&row, "room_id", 64)?,
                        "thinking",
                        45_000,
                    )?);
                    return Ok(page);
                }
                let finished = self.inbox_finish(&row, a, state, now, cost)?;
                *presence = Some(live::PresenceEvent::Clear {
                    room_id: Some(text(&row, "room_id", 64)?.into()),
                    actor_id: id.into(),
                });
                Ok(finished)
            }
            _ => Err(NOT_FOUND),
        }
    }

    // Only the trusted service adapter may skip pre-consent batches. The
    // generic claim API has no way to choose an arbitrary lower bound.
    #[cfg(any(test, target_arch = "wasm32"))]
    pub(crate) fn claim_bound(&self, id: &str, run: &str, room: &V, after: i64) -> Result<Reply> {
        self.claim_pinned(id, run, room, after, None)
    }

    #[cfg(any(test, target_arch = "wasm32"))]
    pub(crate) fn claim_pinned(&self, id: &str, run: &str, room: &V, after: i64,
        batch: Option<&str>) -> Result<Reply> {
        let state = self.state()?;
        let epoch = &state["epoch"];
        self.check_write(id, &json!({"epoch":epoch}), &state)?;
        let now = self.db.inbox_host().ok_or(DB)?.now_ms;
        let mut cost = 0;
        let mut args = json!({"run_id":run,"room_id":room});
        if let Some(batch) = batch { args["batch_id"] = json!(batch); }
        let data = self.claim(
            id,
            &args,
            epoch,
            now,
            ClaimMode::BoundAfter(after),
            &mut cost,
        )?;
        let mut reply = Reply::ok(data);
        if cost > 0 && self.guard > 0 && self.meter(cost + 1)? {
            reply.wake = true;
            reply.change = Some(live::Change::Control);
        }
        Ok(reply)
    }

    fn claim(
        &self,
        id: &str,
        a: &V,
        epoch: &V,
        now: i64,
        mode: ClaimMode,
        cost: &mut i64,
    ) -> Result<V> {
        let via_wait = matches!(mode, ClaimMode::Wait);
        let after = match mode {
            #[cfg(any(test, target_arch = "wasm32"))]
            ClaimMode::BoundAfter(after) => after,
            _ => 0_i64,
        };
        let run = text(a, "run_id", 128)?;
        let watch = optional_bool(a, "watch")?;
        let room = a
            .get("room_id")
            .map(|_| text(a, "room_id", 64))
            .transpose()?;
        let batch = a
            .get("batch_id")
            .map(|_| text(a, "batch_id", 64))
            .transpose()?;
        // One frozen head at a time, even when a later mention has already arrived.
        // A retry of a lost claim response by the same run returns the same fence.
        let q = format!(
            "{RANGE}
            AND b.completion IS NULL AND (? IS NULL OR c.room_id=?) AND (? IS NULL OR b.batch_id=?)
            AND b.first_seq>? AND (b.claim_until<=? OR b.run_id=?)
            AND (c.watch_epoch IS NOT b.epoch OR MIN(c.live_until,c.idle_until)<=? OR c.watch_run=?)
            AND NOT EXISTS (SELECT 1 FROM inbox_batches prev WHERE prev.channel_id=b.channel_id
                AND prev.epoch=b.epoch AND prev.completion IS NULL AND prev.first_seq>? AND prev.first_seq<b.first_seq)
            ORDER BY (b.claim_until>?) DESC,b.first_seq LIMIT 1"
        );
        let rows = self.db.query(
            &q,
            json!([id, epoch, room, room, batch, batch, after, now, run, now, run, after, now]),
        )?;
        let Some(b) = rows.first() else {
            return Ok(json!({"status":"empty"}));
        };
        let same_watch =
            b["watch_epoch"] == *epoch && b["watch_run"] == run && number(&b["idle_until"])? > now;
        let mut watch_id = if same_watch {
            b["watch_id"].clone()
        } else {
            V::Null
        };
        let mut idle = if same_watch {
            number(&b["idle_until"])?
        } else {
            0
        };
        let mut claim = b["claim_id"].clone();
        if number(&b["claim_until"])? <= now {
            claim = json!(self.random);
            let rearm = (b["ai_mentions"] == 1 || !b["human_due_ms"].is_null()).then_some(now);
            let lease = if via_wait { WAIT_RECEIPT_MS } else { LEASE_MS };
            self.db.run(
                "UPDATE inbox_batches SET open=0,claim_id=?,run_id=?,claim_until=?,provisional=?,
                 due_ms=COALESCE(due_ms,?),attempt_id=NULL,attempts=0 WHERE batch_id=?",
                json!([
                    claim,
                    run,
                    now + lease,
                    via_wait as i64,
                    rearm,
                    b["batch_id"]
                ]),
            )?;
            // Work pulled much later (e.g. an hourly pass) cannot start a new
            // watch by pretending that claim time was the last utterance.
            idle = idle.max(number(&b["last_ms"])? + IDLE_MS);
            if !watch || idle <= now {
                watch_id = V::Null;
                idle = 0;
            } else if !same_watch {
                watch_id = json!(sign(
                    self.random,
                    json!(["inbox-watch", id, b["channel_id"], run])
                ));
            }
            self.db.run(
                "UPDATE inbox_channels SET watch_id=?,watch_run=?,watch_epoch=?,idle_until=?,live_until=? WHERE channel_id=?",
                json!([watch_id,if watch_id.is_null() {None} else {Some(run)},epoch,idle,
                       if via_wait { idle.min(now + HANDOFF_MS) } else { 0 },b["channel_id"]]),
            )?;
            *cost += 4;
        }
        Ok(json!({
            "status":"claimed", "batch_id":b["batch_id"], "room_id":b["room_id"],
            "claim_id":claim, "watch_id":watch_id, "idle_until_ms":(idle>0).then_some(idle),
            "through_seq":b["through_seq"], "epoch":epoch,
        }))
    }

    fn inbox_proof(&self, b: &V, to: i64) -> V {
        let mac = sign(
            self.owner_hash,
            json!([
                "inbox-page",
                b["agent_id"],
                b["channel_id"],
                b["epoch"],
                b["batch_id"],
                b["claim_id"],
                b["through_seq"],
                to
            ]),
        );
        json!({"to":to,"mac":mac})
    }

    fn check_receipt(&self, b: &V, receipt: &V) -> Result<i64> {
        let to = number(&receipt["to"])?;
        let proof = self.inbox_proof(b, to);
        if !eq(text(receipt, "mac", 64)?, text(&proof, "mac", 64)?) {
            return Err(CONFLICT);
        }
        Ok(to)
    }

    fn inbox_page(&self, b: &V, a: &V) -> Result<V> {
        let limit = bounded(a, "limit", 50, 100)?;
        let edge = if a["receipt"].is_null() {
            number(&b["first_seq"])? - 1
        } else {
            self.check_receipt(b, &a["receipt"])?
        };
        let through = number(&b["through_seq"])?;
        if edge >= through {
            return Err(CONFLICT);
        }
        let id = &b["agent_id"];
        let q = format!(
            "{} JOIN inbox_channels c ON c.channel_id=? AND c.room_id=m.room_id AND c.agent_id=acl.viewer
            WHERE m.room_id=? AND m.seq>? AND m.seq<=? AND {ELIGIBLE}
            ORDER BY m.seq LIMIT ?",
            chat::MESSAGE
        );
        let (mut messages, mut more) = chat::page(edge, limit, |after, count| {
            self.db.query(
                &q,
                json!([id, b["channel_id"], b["room_id"], after, through, count]),
            )
        })?;
        let mut chars = 0;
        for (i, msg) in messages.iter().enumerate() {
            chars += msg["body"].as_str().ok_or(DB)?.chars().count();
            if chars > 8000 {
                messages.truncate(i);
                more = true;
                break;
            }
        }
        let to = number(&messages.last().ok_or(CONFLICT)?["seq"])?;
        if !more && to != through {
            return Err(CONFLICT);
        }
        Ok(json!({"messages":messages, "has_more":more, "receipt":self.inbox_proof(b,to)}))
    }

    fn inbox_finish(&self, b: &V, a: &V, state: &V, now: i64, cost: &mut i64) -> Result<V> {
        if self.check_receipt(b, &a["receipt"])? != number(&b["through_seq"])? {
            return Err(CONFLICT);
        }
        let intent = hash(&a["reply"].to_string());
        let mut reply_seq = b["reply_seq"].clone();
        if !b["completion"].is_null() {
            if b["completion"] != intent {
                return Err(CONFLICT);
            }
        } else {
            if !a["reply"].is_null() {
                let mut reply = a["reply"].clone();
                if reply
                    .as_object()
                    .ok_or(INVALID)?
                    .keys()
                    .any(|k| !matches!(k.as_str(), "body" | "mentions" | "reply_to" | "quote_of"))
                {
                    return Err(INVALID);
                }
                // These three fields must come from the fenced, authorized range.
                reply["room_id"] = b["room_id"].clone();
                reply["epoch"] = b["epoch"].clone();
                reply["client_msg_id"] =
                    json!(sign(self.owner_hash, json!(["inbox-post", b["batch_id"]])));
                let sent = self.send(text(b, "agent_id", 48)?, None, &reply, state, cost)?;
                reply_seq = sent["seq"].clone();
            }
            self.db.run(
                "UPDATE inbox_batches SET completion=?,reply_seq=?,claim_until=0,due_ms=NULL WHERE batch_id=?",
                json!([intent,reply_seq,b["batch_id"]]),
            )?;
            *cost += 2 + i64::from(!reply_seq.is_null());
            // Only a run that actually waited receives a short handoff to its
            // next wait. Merely requesting a watch is not evidence of liveness.
            if !b["watch_id"].is_null() && b["watch_run"] == b["run_id"] && b["live_until"] != 0 {
                self.db.run(
                    "UPDATE inbox_channels SET live_until=MIN(idle_until,?) WHERE channel_id=?",
                    json!([now + HANDOFF_MS, b["channel_id"]]),
                )?;
                *cost += 1;
            }
        }
        Ok(json!({"status":"finished","reply_seq":reply_seq}))
    }
}
