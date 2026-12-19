//! Hosted agent Inbox. Every transition runs inside the enclosing Hub's
//! synchronous SQLite transaction. A delivery hint never acknowledges a range.
use super::*;

mod dispatch;
mod processing;
mod webhook;

pub const INBOX_SCHEMA: &str = concat!(include_str!("inbox.sql"),include_str!("push.sql"));

#[derive(Clone, Copy)]
pub struct InboxHost {
    pub now_ms: i64,
    pub dispatch_available: bool,
    pub webhook_available: bool,
    /// Set once by the trusted host, not extended by spurious long-poll wakes.
    pub wait_deadline_ms: Option<i64>,
}

const DEFAULT_BATCH_DELAY_S: i64 = 20;
const IDLE_MS: i64 = 60_000;
const LEASE_MS: i64 = 120_000;
const WAIT_RECEIPT_MS: i64 = 10_000;
const HANDOFF_MS: i64 = 3_000;

fn optional_bool(a: &V, key: &str) -> Result<bool> {
    a.get(key).map_or(Ok(false), |v| v.as_bool().ok_or(INVALID))
}

fn bounded(a: &V, key: &str, default: i64, max: i64) -> Result<i64> {
    let value = a.get(key).map_or(Ok(default), number)?;
    if !(1..=max).contains(&value) {
        return Err(INVALID);
    }
    Ok(value)
}

impl Call<'_> {
    fn inbox_config(&self, id: &str) -> Result<V> {
        let row = self.db.one(
            "SELECT h.generation,i.token_hash,c.revision,c.ai_mentions,c.max_per_minute,c.mode,t.batch_delay_s,
                    ns.enabled AS notify_enabled,
                    EXISTS(SELECT 1 FROM inbox_webhooks w WHERE w.agent_id=h.id) AS has_webhook
             FROM membership h JOIN identities i ON h.id=i.id
             LEFT JOIN inbox_agents c ON c.agent_id=h.id
             LEFT JOIN inbox_timing t ON t.agent_id=h.id
             LEFT JOIN inbox_notification_state ns ON ns.agent_id=h.id
             WHERE h.id=? AND h.role='agent' AND i.disabled=0",
            json!([id]),
        )?;
        let mut available = vec![];
        let mut rooms = vec![];
        for room in self.db.query(
            "SELECT a.room_id,c.channel_id FROM room_access a
             JOIN rooms r ON r.id=a.room_id AND r.archived=0
             LEFT JOIN inbox_channels c ON c.room_id=a.room_id AND c.agent_id=a.viewer
             WHERE a.viewer=? ORDER BY a.room_id",
            json!([id]),
        )? {
            available.push(room["room_id"].clone());
            if !room["channel_id"].is_null() {
                rooms.push(room["room_id"].clone());
            }
        }
        let has_webhook = row["has_webhook"] == 1;
        let mode = row["mode"].as_str().unwrap_or("poll");
        let notifications_on = !rooms.is_empty()
            && (mode == "notify"
                || row["notify_enabled"].as_i64() == Some(1)
                || (row["notify_enabled"].is_null() && has_webhook));
        let webhook_paused = has_webhook && !notifications_on;
        // Compare-and-save guards a stale editor, including a grant revoked while open.
        let version = sign(
            self.owner_hash,
            json!([
                "inbox-config",
                id,
                row["generation"],
                row["revision"],
                row["token_hash"]
            ]),
        );
        Ok(json!({
            "id":id, "enabled":!rooms.is_empty(), "rooms":rooms,
            "available_rooms":available, "version":version,
            "ai_mentions":row["ai_mentions"]==1,
            "mode":mode,
            "notifications_on":notifications_on,
            "webhook_paused":webhook_paused,
            "max_per_minute":row["max_per_minute"].as_i64().unwrap_or(3),
            "batch_delay_s":row["batch_delay_s"].as_i64().unwrap_or(DEFAULT_BATCH_DELAY_S),
            "dispatch_available":self.db.inbox_host().ok_or(DB)?.dispatch_available,
        }))
    }

    pub(super) fn admin_inbox(&self, a: &V, epoch: &V, cost: &mut i64) -> Result<V> {
        if a.as_object().ok_or(INVALID)?.keys().any(|key| {
            !matches!(
                key.as_str(),
                "id" | "enabled"
                    | "notify"
                    | "version"
                    | "rooms"
                    | "mode"
                    | "ai_mentions"
                    | "max_per_minute"
                    | "batch_delay_s"
            )
        }) {
            return Err(INVALID);
        }
        let id = text(a, "id", 48)?;
        let current = self.inbox_config(id)?;
        let has_enabled = a.get("enabled").is_some();
        let has_notify = a.get("notify").is_some();
        if has_enabled && has_notify {
            return Err(INVALID);
        }
        if !has_enabled && !has_notify {
            return if a.as_object().ok_or(INVALID)?.len() == 1 {
                Ok(current)
            } else {
                Err(INVALID)
            };
        }
        if a.get("version").is_some() && a["version"] != current["version"] {
            return Err(CONFLICT);
        }
        let old = current["rooms"].as_array().ok_or(DB)?;
        let existing_delay = number(&current["batch_delay_s"])?;
        let rate = bounded(a, "max_per_minute", number(&current["max_per_minute"])?, 60)?;
        let delay = a.get("batch_delay_s").map_or(Ok(existing_delay), number)?;
        if !(0..=60).contains(&delay) {
            return Err(INVALID);
        }
        let existing_stored: Option<i64> = self
            .db
            .query(
                "SELECT enabled FROM inbox_notification_state WHERE agent_id=?",
                json!([id]),
            )?
            .into_iter()
            .next()
            .and_then(|r| r["enabled"].as_i64());
        let has_webhook = self.has_webhook(id)?;
        let (enabled, target_stored, ai, mode, rooms, resuming_webhook) = if has_notify {
            if a.get("mode").is_some() {
                return Err(INVALID);
            }
            let notify_on = a["notify"].as_bool().ok_or(INVALID)?;
            let old_notify = current["notifications_on"] == true;
            let ai = a.get("ai_mentions").map_or_else(
                || Ok(current["ai_mentions"] == true),
                |v| v.as_bool().ok_or(INVALID),
            )?;
            let validate_rooms = |requested: &[V]| -> Result<Vec<V>> {
                if !(1..=128).contains(&requested.len()) {
                    return Err(INVALID);
                }
                let avail = current["available_rooms"].as_array().ok_or(DB)?;
                let mut out = vec![];
                for r in requested {
                    if r.as_str().is_none() || out.contains(r) {
                        return Err(INVALID);
                    }
                    if !avail.contains(r) {
                        return Err(FORBIDDEN);
                    }
                    out.push(r.clone());
                }
                out.sort_by(|x, y| x.as_str().cmp(&y.as_str()));
                Ok(out)
            };
            let rooms = if notify_on {
                let requested = a["rooms"].as_array().ok_or(INVALID)?;
                validate_rooms(requested)?
            } else {
                match a.get("rooms") {
                    None | Some(V::Null) => old.clone(),
                    Some(v) => {
                        let requested = v.as_array().ok_or(INVALID)?;
                        if requested.is_empty() {
                            vec![]
                        } else {
                            validate_rooms(requested)?
                        }
                    }
                }
            };
            let has_agent_row = !self
                .db
                .query("SELECT 1 FROM inbox_agents WHERE agent_id=?", json!([id]))?
                .is_empty();
            if !notify_on && !has_agent_row && rooms.is_empty() {
                return Ok(current);
            }
            let mode = if !notify_on || has_webhook || current["dispatch_available"] != true {
                "poll"
            } else {
                "notify"
            };
            (
                !rooms.is_empty(),
                Some(notify_on as i64),
                ai,
                mode,
                rooms,
                notify_on && has_webhook && !old_notify,
            )
        } else {
            let enabled = a["enabled"].as_bool().ok_or(INVALID)?;
            let ai = enabled && optional_bool(a, "ai_mentions")?;
            let mode = match (enabled, a.get("mode")) {
                (false, _) | (true, None) => "poll",
                (true, Some(v)) if v == "poll" => "poll",
                (true, Some(v)) if v == "notify" && current["dispatch_available"] == true => {
                    if has_webhook {
                        return Err(CONFLICT);
                    }
                    "notify"
                }
                _ => return Err(INVALID),
            };
            let mut rooms = vec![];
            if enabled {
                let requested = a["rooms"].as_array().ok_or(INVALID)?;
                if !(1..=128).contains(&requested.len()) {
                    return Err(INVALID);
                }
                for r in requested {
                    if r.as_str().is_none() || rooms.contains(r) {
                        return Err(INVALID);
                    }
                    if !current["available_rooms"].as_array().ok_or(DB)?.contains(r) {
                        return Err(FORBIDDEN);
                    }
                    rooms.push(r.clone());
                }
                rooms.sort_by(|a, b| a.as_str().cmp(&b.as_str()));
            }
            let target_stored = if !enabled {
                existing_stored
            } else if mode == "notify" {
                Some(1)
            } else if current["mode"] == "notify" && !has_webhook {
                None
            } else {
                existing_stored.or(if has_webhook { Some(1) } else { None })
            };
            (enabled, target_stored, ai, mode, rooms, false)
        };
        let filter_changed = current["ai_mentions"] != ai;
        if !filter_changed
            && old == &rooms
            && current["mode"] == mode
            && target_stored == existing_stored
            && current["max_per_minute"] == rate
            && existing_delay == delay
            && !resuming_webhook
        {
            return Ok(current);
        }
        self.db.run(
            "INSERT INTO inbox_agents(agent_id,revision,ai_mentions,mode,max_per_minute) VALUES(?,?,?,?,?)
             ON CONFLICT(agent_id) DO UPDATE SET revision=excluded.revision,ai_mentions=excluded.ai_mentions,
             mode=excluded.mode,max_per_minute=excluded.max_per_minute",
            json!([id,self.random,ai as i64,mode,rate]),
        )?;
        if target_stored != existing_stored {
            if let Some(val) = target_stored {
                self.db.run(
                    "INSERT INTO inbox_notification_state(agent_id,enabled) VALUES(?,?)
                     ON CONFLICT(agent_id) DO UPDATE SET enabled=excluded.enabled",
                    json!([id, val]),
                )?;
            } else {
                self.db.run(
                    "DELETE FROM inbox_notification_state WHERE agent_id=?",
                    json!([id]),
                )?;
            }
        }
        *cost = 3;
        if has_notify && target_stored == Some(0) {
            *cost += self.reset_webhook_windows(Some(id), None)?;
        }
        if resuming_webhook {
            let head = self.head()?;
            self.db.run(
                "UPDATE inbox_webhooks SET after_seq=MAX(after_seq,?) WHERE agent_id=?",
                json!([head, id]),
            )?;
            *cost += 1;
        }
        if existing_delay != delay {
            if delay == DEFAULT_BATCH_DELAY_S {
                self.db
                    .run("DELETE FROM inbox_timing WHERE agent_id=?", json!([id]))?;
                *cost += 1;
            } else {
                self.db.run(
                    "INSERT INTO inbox_timing(agent_id,batch_delay_s) VALUES(?,?)
                     ON CONFLICT(agent_id) DO UPDATE SET batch_delay_s=excluded.batch_delay_s",
                    json!([id, delay]),
                )?;
                *cost += 2;
            }
        }
        if current["mode"] == "poll" && mode != "poll" {
            // Switching away from a manual connector retires its credentials
            // without losing any queued work or changing another agent.
            self.db
                .run("DELETE FROM muse_services WHERE agent_id=?", json!([id]))?;
            let revoked = self.db.query(
                "UPDATE muse_web_bindings SET key_hash=NULL,expires=0
                 WHERE key_hash IS NOT NULL AND channel_id IN (
                    SELECT channel_id FROM inbox_channels WHERE agent_id=?) RETURNING 1 AS revoked",
                json!([id]),
            )?;
            *cost += 2 * revoked.len() as i64;
        }
        // Only an actual unsubscription destroys the room's work and route.
        for r in old {
            if !rooms.contains(r) {
                self.db.run(
                    "DELETE FROM inbox_channels WHERE agent_id=? AND room_id=?",
                    json!([id, r]),
                )?;
                *cost += 4;
            }
        }
        let edge = self.head()?;
        for r in rooms {
            let added = !old.contains(&r);
            if added {
                let channel = sign(self.random, json!(["inbox-channel", id, r]));
                self.db.run(
                    "INSERT INTO inbox_channels(channel_id,agent_id,room_id) VALUES(?,?,?)",
                    json!([channel, id, r]),
                )?;
                *cost += 4;
            }
            if (added && ai) || (!added && filter_changed) {
                self.db.run(
                    "INSERT INTO inbox_ai_policy(channel_id,after_seq,enabled)
                     SELECT channel_id,?,? FROM inbox_channels WHERE agent_id=? AND room_id=?
                     ON CONFLICT(channel_id,after_seq) DO UPDATE SET enabled=excluded.enabled",
                    json!([edge, ai as i64, id, r]),
                )?;
                *cost += 1;
            }
        }
        if filter_changed && !ai && enabled {
            // Keep the original Inbox ranges, but generic previews already
            // scheduled under the old agent-mention policy are not rerouted.
            *cost += self.reset_webhook_windows(Some(id), None)?;
            // Keep queued work pullable, but cancel unsent AI-only notifications
            // and restore a human's original deadline (or any later retry).
            let changed = self.db.query(
                "UPDATE inbox_batches SET due_ms=MAX(due_ms,human_due_ms),
                   attempt_id=CASE WHEN human_due_ms IS NULL THEN NULL ELSE attempt_id END
                 WHERE channel_id IN (SELECT channel_id FROM inbox_channels WHERE agent_id=?)
                   AND epoch=? AND completion IS NULL
                   AND (due_ms IS NOT NULL OR attempt_id IS NOT NULL) RETURNING batch_id",
                json!([id, epoch]),
            )?;
            *cost += changed.len() as i64;
        }
        self.inbox_config(id)
    }

    pub(super) fn enqueue(&self, msg: &V, state: &V, cost: &mut i64) -> Result<()> {
        let Some(host) = self.db.inbox_host() else {
            return Ok(());
        };
        if state["paused"] == true || msg["kind"] != "text" {
            return Ok(());
        }
        let now = host.now_ms;
        let sender = &msg["author"]["id"];
        let mentions = msg["mentions"].as_array().ok_or(DB)?;
        // The operator-approved synthetic marker belongs only to its
        // ephemeral pilot. Other chat messages keep the normal fanout.
        #[cfg(any(test, target_arch = "wasm32"))]
        let target = match self.db.gadget_send_scope() {
            Some(scope) => self.pilot_only_recipient(scope, msg, mentions)?,
            None => None,
        };
        #[cfg(not(any(test, target_arch = "wasm32")))]
        let target: Option<&str> = None;
        let channels = self.db.query(
            "SELECT c.channel_id,c.agent_id,c.watch_epoch,c.idle_until,g.ai_mentions,t.batch_delay_s,h.role AS sender_role,
                    CASE WHEN ?5=1 AND g.mode='poll' AND COALESCE(ns.enabled,1)=1 AND w.verified=1 AND MAX(w.after_seq,wc.after_seq)<?3
                         THEN w.generation ELSE NULL END AS webhook_generation
             FROM inbox_channels c JOIN inbox_agents g ON g.agent_id=c.agent_id
             JOIN room_access a ON a.viewer=c.agent_id AND a.room_id=c.room_id
             JOIN membership h ON h.id=?1
             LEFT JOIN inbox_timing t ON t.agent_id=c.agent_id
             LEFT JOIN inbox_notification_state ns ON ns.agent_id=c.agent_id
             LEFT JOIN inbox_webhooks w ON ?5=1 AND w.agent_id=c.agent_id AND g.mode='poll' AND w.verified=1
             LEFT JOIN inbox_webhook_channels wc ON wc.channel_id=c.channel_id AND wc.generation=w.generation
             WHERE c.room_id=?2 AND a.role='agent' AND a.since_seq<?3 AND (?4 IS NULL OR c.agent_id=?4)",
            json!([sender,msg["room_id"],msg["seq"],target,i64::from(host.webhook_available)]),
        )?;
        for c in channels {
            let own = sender == &c["agent_id"];
            let mention = mentions.contains(&c["agent_id"]);
            if !own && c["sender_role"] == "agent" && !(c["ai_mentions"] == 1 && mention) {
                continue;
            }
            // Strict boundary: an arrival at +60s cannot resurrect an old run.
            // Idle eligibility is not evidence of a live waiter (see dispatch).
            if c["watch_epoch"] == state["epoch"] && number(&c["idle_until"])? > now {
                self.db.run(
                    "UPDATE inbox_channels SET idle_until=? WHERE channel_id=?",
                    json!([now + IDLE_MS, c["channel_id"]]),
                )?;
                *cost += 1;
            }
            if own {
                continue;
            }
            let batch = sign(
                self.random,
                json!(["inbox-batch", c["channel_id"], msg["seq"]]),
            );
            let delay = c["batch_delay_s"].as_i64().unwrap_or(DEFAULT_BATCH_DELAY_S);
            let due = if mention { now } else { now + delay * 1000 };
            let human_due = (c["sender_role"] != "agent").then_some(due);
            if host.webhook_available && !c["webhook_generation"].is_null() {
                self.webhook_enqueue(msg, &c, state, (due, mention), cost)?;
            }
            // One wake covers the mutable tail. Keep its armed deadline even
            // when a later ordinary post has a new configured delay. A mention
            // can promote it. A consumed hint starts a new timing window.
            let tail = self.db.one(
                "INSERT INTO inbox_batches(batch_id,channel_id,epoch,first_seq,through_seq,last_ms,due_ms,human_due_ms)
                 VALUES(?,?,?,?,?,?,?,?)
                 ON CONFLICT(channel_id,epoch) WHERE open=1 DO UPDATE SET
                   through_seq=excluded.through_seq,last_ms=excluded.last_ms,
                   due_ms=CASE
                     WHEN due_ms IS NULL THEN excluded.due_ms
                     WHEN ?9=1 THEN MIN(due_ms,excluded.due_ms)
                     ELSE due_ms END,
                   human_due_ms=CASE
                     WHEN due_ms IS NULL OR human_due_ms IS NULL THEN excluded.human_due_ms
                     WHEN excluded.human_due_ms IS NULL OR ?9=0 THEN human_due_ms
                     ELSE MIN(human_due_ms,excluded.human_due_ms) END,
                   attempts=CASE WHEN due_ms IS NULL THEN 0 ELSE attempts END,
                   attempt_id=CASE WHEN due_ms IS NULL THEN NULL ELSE attempt_id END
                 RETURNING due_ms,human_due_ms",
                json!([batch,c["channel_id"],state["epoch"],msg["seq"],msg["seq"],now,due,human_due,mention as i64]),
            )?;
            *cost += 5;
            // A previously claimed head stays immutable. Carry a newer trigger
            // to that head so a failed or abandoned run cannot hide its tail.
            let promoted = self.db.query(
                "UPDATE inbox_batches SET
                   due_ms=MIN(COALESCE(due_ms,?1),?1),
                   human_due_ms=CASE
                     WHEN due_ms IS NULL OR human_due_ms IS NULL THEN ?2
                     WHEN ?2 IS NULL THEN human_due_ms ELSE MIN(human_due_ms,?2) END,
                   attempts=CASE WHEN due_ms IS NULL THEN 0 ELSE attempts END,
                   attempt_id=CASE WHEN due_ms IS NULL THEN NULL ELSE attempt_id END
                 WHERE channel_id=?3 AND epoch=?4 AND completion IS NULL AND open=0
                   AND (due_ms IS NULL OR due_ms>?1 OR (?2 IS NOT NULL AND (human_due_ms IS NULL OR human_due_ms>?2)))
                 RETURNING batch_id",
                json!([tail["due_ms"],tail["human_due_ms"],c["channel_id"],state["epoch"]]),
            )?;
            *cost += promoted.len() as i64;
        }
        Ok(())
    }
}
