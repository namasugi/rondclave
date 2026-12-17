//! Selection, budget reservation and delivery acknowledgement are private Hub
//! operations. The caller performs I/O strictly after reservation commits.
use super::*;

// The Nth newest attempt releases the next slot, even if the owner reduced
// the rate. Throttling one agent must never block another agent's ready rooms.
const NEXT: &str = "
WITH slots AS (
    SELECT agent_id,sent_ms,
           row_number() OVER(PARTITION BY agent_id ORDER BY sent_ms DESC) AS position
    FROM inbox_slots WHERE sent_ms>?
)
SELECT b.batch_id,b.channel_id,c.agent_id,
       MAX(b.due_ms,b.claim_until,COALESCE(s.sent_ms+60000,0),
           CASE WHEN c.watch_epoch=b.epoch THEN MIN(c.live_until,c.idle_until) ELSE 0 END) AS ready_ms
FROM inbox_batches b JOIN inbox_channels c ON c.channel_id=b.channel_id
JOIN inbox_agents g ON g.agent_id=c.agent_id AND g.mode='notify'
JOIN room_access a ON a.viewer=c.agent_id AND a.room_id=c.room_id
LEFT JOIN slots s ON s.agent_id=c.agent_id AND s.position=g.max_per_minute
WHERE b.epoch=? AND b.completion IS NULL AND b.due_ms IS NOT NULL
  AND a.role='agent' AND b.first_seq>a.since_seq
  AND (?3 IS NULL OR c.agent_id IN (SELECT value FROM json_each(?3)))
  AND NOT EXISTS (SELECT 1 FROM inbox_batches prev WHERE prev.channel_id=b.channel_id
     AND prev.epoch=b.epoch AND prev.completion IS NULL AND prev.first_seq<b.first_seq)
ORDER BY ready_ms,b.first_seq,c.agent_id LIMIT 1";

impl Call<'_> {
    /// Private ABI for one alarm, never routed by public operation names.
    pub fn inbox_dispatch(&self, op: &str, a: &V) -> Result<Reply> {
        let host = self.db.inbox_host().ok_or(FORBIDDEN)?;
        if matches!(op, "webhook_schedule" | "webhook_take" | "webhook_settle" | "webhook_probe_confirm") {
            return self.generic_webhook_dispatch(op, a);
        }
        if op == "purge" {
            return self.purge_pending();
        }
        let state = self.state()?;
        if !host.dispatch_available || state["paused"] == true {
            return Ok(Reply::ok(V::Null));
        }
        let now = host.now_ms;
        let epoch = &state["epoch"];
        let mut cost = 0;
        let mut data = V::Null;
        match op {
            "schedule" | "take" => {
                let routes = a.get("wake_agents").map(V::to_string);
                let rows = self.db.query(NEXT, json!([now - 60_000, epoch, routes]))?;
                let Some(b) = rows.first() else {
                    return Ok(Reply::ok(V::Null));
                };
                let due = number(&b["ready_ms"])?;
                if op == "schedule" {
                    return Ok(Reply::ok(json!(due)));
                }
                if due > now {
                    return Ok(Reply::ok(V::Null));
                }
                self.db.run(
                    "DELETE FROM inbox_slots WHERE agent_id=? AND sent_ms<=?",
                    json!([b["agent_id"], now - 60_000]),
                )?;
                self.db.run(
                    "INSERT INTO inbox_slots(agent_id,sent_ms,attempt_id) VALUES(?,?,?)",
                    json!([b["agent_id"], now, self.random]),
                )?;
                // The slot and attempt are durable before any send. A process
                // loss here is ambiguous: leave work pullable, never blindly
                // send a duplicate just because the alarm was retried.
                self.db.run(
                    "UPDATE inbox_batches SET due_ms=NULL,attempt_id=?,attempts=attempts+1 WHERE batch_id=?",
                    json!([self.random,b["batch_id"]]),
                )?;
                cost += 4;
                data = json!({
                    "attempt_id": self.random,
                    "event":{"type":"inbox.ready", "agent_id":b["agent_id"],
                             "channel_id":b["channel_id"],"batch_id":b["batch_id"]}
                });
            }
            "settle" => {
                // Explicit backpressure means the binding did not accept this
                // hint. Ignore late callbacks after claim, newer work or pause.
                let rows = self.db.query(
                    "UPDATE inbox_batches SET attempt_id=NULL,
                       due_ms=CASE WHEN ?=1 AND attempts<3 THEN ?+5000*attempts ELSE NULL END
                     WHERE batch_id=? AND attempt_id=? AND completion IS NULL AND epoch=?
                     RETURNING batch_id",
                    json!([
                        optional_bool(a, "retry")? as i64,
                        now,
                        text(a, "batch_id", 64)?,
                        text(a, "attempt_id", 64)?,
                        epoch
                    ]),
                )?;
                cost += rows.len() as i64;
            }
            _ => return Err(NOT_FOUND),
        }
        if cost > 0 && self.guard > 0 && self.meter(cost + 1)? {
            let mut stopped = Reply::ok(V::Null);
            stopped.wake = true;
            stopped.change = Some(live::Change::Control);
            return Ok(stopped);
        }
        Ok(Reply::ok(data))
    }
}
