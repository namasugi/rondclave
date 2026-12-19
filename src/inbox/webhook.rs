//! Receiver consent and metadata-only outbound ranges. All selection happens
//! inside the Hub's SQLite transaction; delivery is a separate private binding.
use super::*;
use aes_gcm::{
    aead::{Aead, Payload},
    Aes256Gcm, KeyInit, Nonce,
};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};

const EXPIRES_MS: i64 = 86_400_000;
const PREVIEW_BYTES: usize = 8192;
const PREVIEW_ROWS: usize = 12;
const TEXT_CHARS: i64 = 1200;
const NOT_READY: Fault = Fault("UNAVAILABLE", "Private webhook egress is not configured");

const NEXT: &str = "
WITH recent AS (
 SELECT agent_id,sent_ms,row_number() OVER(PARTITION BY agent_id ORDER BY sent_ms DESC) AS pos
 FROM inbox_slots WHERE sent_ms>?1
)
SELECT w.*, c.agent_id,c.room_id, a.since_seq,MAX(g.after_seq,approved.after_seq) AS after_seq,g.sealed_receiver,g.agent_kind,
 MAX(w.due_ms,COALESCE(s.sent_ms+60000,0)) AS due
FROM inbox_webhook_windows w
JOIN inbox_channels c ON c.channel_id=w.channel_id
JOIN inbox_agents i ON i.agent_id=c.agent_id AND i.mode='poll'
JOIN inbox_webhooks g ON g.agent_id=c.agent_id AND g.generation=w.generation AND g.verified=1
JOIN inbox_webhook_channels approved ON approved.channel_id=c.channel_id AND approved.generation=g.generation
JOIN room_access a ON a.viewer=c.agent_id AND a.room_id=c.room_id AND a.role='agent'
LEFT JOIN inbox_notification_state ns ON ns.agent_id=c.agent_id
LEFT JOIN recent s ON s.agent_id=c.agent_id AND s.pos=i.max_per_minute
WHERE w.epoch=?2 AND w.expires_ms>?3 AND w.due_ms IS NOT NULL
AND COALESCE(ns.enabled,1)=1
AND w.first_seq>MAX(a.since_seq,g.after_seq,approved.after_seq)
AND NOT EXISTS(SELECT 1 FROM inbox_webhook_windows p
 WHERE p.channel_id=w.channel_id AND p.generation=w.generation AND p.epoch=w.epoch
 AND p.first_seq<w.first_seq AND p.due_ms IS NOT NULL AND p.expires_ms>?3)
ORDER BY due,w.first_seq,w.event_id LIMIT 1";

// Only a restrictive, portable HTTPS URL is understood. The relay verifies
// public DNS and the original hostname again before connecting. This parser is
// not an egress security boundary; it also keeps secret-like path bytes out of UI.
fn receiver(a: &V) -> Result<(&str, String)> {
    let raw = text(a, "receiver_url", 512)?;
    let rest = raw.strip_prefix("https://").ok_or(INVALID)?;
    let (host, path) = rest.split_once('/').ok_or(INVALID)?;
    let mut labels = host.split('.');
    if !(host.len() <= 253
        && host.contains('.')
        && labels.clone().all(|l| {
            (1..=63).contains(&l.len())
                && l.as_bytes()[0].is_ascii_alphanumeric()
                && l.as_bytes()[l.len() - 1].is_ascii_alphanumeric()
                && l.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        })
        && labels
            .next_back()
            .is_some_and(|top| top.len() >= 2 && top.bytes().all(|b| b.is_ascii_lowercase())))
    {
        return Err(INVALID);
    }
    if [
        ".localhost",
        ".local",
        ".internal",
        ".invalid",
        ".test",
        ".example",
        ".onion",
        ".lan",
        ".arpa",
        ".localdomain",
    ]
    .iter()
    .any(|suffix| host.ends_with(suffix))
        || path.starts_with('/')
        || path.contains("//")
        || path.split('/').any(|part| matches!(part, "." | ".."))
        || path
            .bytes()
            .any(|b| !(b.is_ascii_alphanumeric() || matches!(b, b'/' | b'-' | b'_' | b'.' | b'~')))
    {
        return Err(INVALID);
    }
    Ok((raw, format!("https://{host}")))
}

impl Call<'_> {
    pub(super) fn has_webhook(&self, id: &str) -> Result<bool> {
        Ok(!self
            .db
            .query("SELECT 1 FROM inbox_webhooks WHERE agent_id=?", json!([id]))?
            .is_empty())
    }

    fn webhook_key(&self, domain: &str, id: &V, generation: &V) -> [u8; 32] {
        // Independent derivation domains: the HMAC given to the receiver
        // cannot open sealed Hub URLs or derive a different signing key.
        let mut mac = HmacSha256::new(self.owner_hash.as_bytes());
        let _ = serde_json::to_writer(&mut mac, &("rondclave.webhook.v1", domain, id, generation));
        mac.finalize()
    }

    fn seal_url(&self, url: &str, id: &V, generation: &V) -> Result<String> {
        let c =
            Aes256Gcm::new_from_slice(&self.webhook_key("seal", id, generation)).map_err(|_| DB)?;
        let seed = Sha256::digest(format!("rondclave.webhook.nonce.v1:{}", self.random).as_bytes());
        let nonce = Nonce::from(<[u8; 12]>::try_from(&seed[..12]).map_err(|_| DB)?);
        let secret = c
            .encrypt(
                &nonce,
                Payload {
                    msg: url.as_bytes(),
                    aad: generation.as_str().ok_or(DB)?.as_bytes(),
                },
            )
            .map_err(|_| DB)?;
        let mut packed = nonce.to_vec();
        packed.extend(secret);
        Ok(URL_SAFE_NO_PAD.encode(packed))
    }

    fn unseal_url(&self, row: &V) -> Result<String> {
        let c = Aes256Gcm::new_from_slice(&self.webhook_key(
            "seal",
            &row["agent_id"],
            &row["generation"],
        ))
        .map_err(|_| DB)?;
        let data = URL_SAFE_NO_PAD
            .decode(row["sealed_receiver"].as_str().ok_or(DB)?)
            .map_err(|_| DB)?;
        let nonce = Nonce::from(<[u8; 12]>::try_from(data.get(..12).ok_or(DB)?).map_err(|_| DB)?);
        let bytes = c
            .decrypt(
                &nonce,
                Payload {
                    msg: data.get(12..).ok_or(DB)?,
                    aad: row["generation"].as_str().ok_or(DB)?.as_bytes(),
                },
            )
            .map_err(|_| NOT_READY)?;
        let url = String::from_utf8(bytes).map_err(|_| DB)?;
        receiver(&json!({"receiver_url":&url})).map_err(|_| DB)?;
        Ok(url)
    }

    fn signed_envelope(&self, row: &V, event: V) -> Result<V> {
        let body = event.to_string();
        if body.len() > PREVIEW_BYTES {
            return Err(DB);
        }
        let time = self.now.to_string();
        let mut mac = HmacSha256::new(&self.webhook_key(
            "sign",
            &row["agent_id"],
            &row["generation"],
        ));
        mac.update(time.as_bytes());
        mac.update(b".");
        mac.update(body.as_bytes());
        Ok(
            json!({"url":self.unseal_url(row)?,"body":body,"timestamp":time,
            "signature":format!("v1={}",hex(&mac.finalize()))}),
        )
    }

    pub(crate) fn reset_webhook_windows(
        &self,
        id: Option<&str>,
        room: Option<&str>,
    ) -> Result<i64> {
        let rows=self.db.query(
            "DELETE FROM inbox_webhook_windows WHERE channel_id IN(
                SELECT channel_id FROM inbox_channels WHERE (?1 IS NULL OR agent_id=?1) AND (?2 IS NULL OR room_id=?2)
             ) RETURNING 1",json!([id,room]),
        )?;
        Ok(2 * rows.len() as i64)
    }

    // Authorization changes retire the opted-in capability, rather than
    // implicitly forwarding to the old receiver after a downgrade/rejoin.
    pub(crate) fn retire_webhook_room(&self, id: &str, room: &str) -> Result<()> {
        self.reset_webhook_windows(Some(id), Some(room))?;
        self.db.run(
            "DELETE FROM inbox_webhook_channels WHERE channel_id IN
             (SELECT channel_id FROM inbox_channels WHERE agent_id=? AND room_id=?)",
            json!([id, room]),
        )
    }
    fn clear_webhook_scope(&self, id: &str) -> Result<i64> {
        let rows = self.db.query(
            "DELETE FROM inbox_webhook_channels WHERE channel_id IN
            (SELECT channel_id FROM inbox_channels WHERE agent_id=?) RETURNING 1",
            json!([id]),
        )?;
        Ok(rows.len() as i64 * 2)
    }
    fn webhook_rooms(&self, id: &str, generation: &V) -> Result<Vec<V>> {
        self.db.query(
            "SELECT c.channel_id,c.room_id,r.name,approved.channel_id IS NOT NULL AS approved
             FROM inbox_channels c
             JOIN room_access a ON c.room_id=a.room_id AND c.agent_id=a.viewer AND a.role='agent'
             JOIN rooms r ON r.id=c.room_id
             LEFT JOIN inbox_webhook_channels approved ON approved.channel_id=c.channel_id AND approved.generation=?2
             WHERE c.agent_id=?1 ORDER BY r.name,c.room_id",
            json!([id,generation]),
        )
    }
    fn set_webhook_rooms(
        &self,
        id: &str,
        a: &V,
        existing: &V,
        options: &[V],
        cost: &mut i64,
    ) -> Result<V> {
        if existing["verified"] != 1 {
            return Err(CONFLICT);
        }
        if a["expected_scope"] != self.scope_revision(existing, options) {
            return Err(CONFLICT);
        }
        let asked = a["rooms"].as_array().ok_or(INVALID)?;
        if asked.len() > options.len() {
            return Err(INVALID);
        }
        let mut selected = Vec::new();
        for r in asked {
            let item = options
                .iter()
                .find(|row| row["room_id"] == *r)
                .ok_or(CONFLICT)?;
            if selected.contains(&item) {
                return Err(INVALID);
            }
            selected.push(item);
        }
        let head = self.head()?;
        for item in options {
            if selected.contains(&item) && item["approved"] != 1 {
                self.db.run("INSERT INTO inbox_webhook_channels(channel_id,generation,after_seq) VALUES(?,?,?)",
                    json!([item["channel_id"],existing["generation"],head]))?;
                *cost += 2;
            } else if !selected.contains(&item) && item["approved"] == 1 {
                *cost += self.reset_webhook_windows(Some(id), Some(text(item, "room_id", 64)?))?;
                self.db.run(
                    "DELETE FROM inbox_webhook_channels WHERE channel_id=?",
                    json!([item["channel_id"]]),
                )?;
                *cost += 2;
            }
        }
        self.db.run(
            "UPDATE inbox_webhooks SET scope_revision=? WHERE agent_id=?",
            json!([self.random, id]),
        )?;
        *cost += 1;
        Ok(json!({"ok":true}))
    }
    fn scope_revision(&self, existing: &V, options: &[V]) -> V {
        // Include the live channel generation/availability and approval set so
        // an Inbox edit or a grant change invalidates any stale confirmation.
        json!(sign(
            self.owner_hash,
            json!([
                "webhook.scope.v1",
                existing["scope_revision"],
                options
                    .iter()
                    .map(|r| json!([r["channel_id"], r["room_id"], r["name"], r["approved"]]))
                    .collect::<Vec<_>>()
            ])
        ))
    }
    fn confirm_webhook_probe(&self, a: &V, now: i64) -> Result<V> {
        let id = text(a, "id", 48)?;
        let generation = text(a, "generation", 64)?;
        let proof = text(a, "proof", 64)?;
        let existing=self.db.query(
            "SELECT * FROM inbox_webhooks WHERE agent_id=? AND generation=? AND last_probe_id IS NOT NULL",
            json!([id,generation]),
        )?.into_iter().next();
        let Some(existing) = existing else {
            return Ok(json!(false));
        };
        let ts = number(&existing["last_probe_ms"])?;
        let event = text(&existing, "last_probe_id", 64)?;
        if a["event_id"] != event || ts + 30_000 < now || now < ts {
            return Ok(json!(false));
        }
        let mut mac = HmacSha256::new(&self.webhook_key(
            "sign",
            &existing["agent_id"],
            &existing["generation"],
        ));
        mac.update(format!("rclv.webhook.probe.v1.{}.{event}", ts / 1000).as_bytes());
        if !eq(proof, &hex(&mac.finalize())) {
            return Ok(json!(false));
        }
        self.db.run("UPDATE inbox_webhooks SET verified=1,last_probe_id=NULL WHERE agent_id=? AND generation=?",json!([id,generation]))?;
        Ok(json!(true))
    }

    pub(crate) fn admin_webhook(
        &self,
        session: Option<&str>,
        a: &V,
        state: &V,
        cost: &mut i64,
    ) -> Result<V> {
        if self.session_by_key(session.ok_or(FORBIDDEN)?, false)? != OWNER {
            return Err(FORBIDDEN);
        }
        let host = self.db.inbox_host().ok_or(NOT_READY)?;
        let id = text(a, "id", 48)?;
        let action = text(a, "action", 16)?;
        crate::rooms::fields(
            a,
            match action {
                "get" => &["id", "action"],
                "set" => &["id", "action", "receiver_url", "expected", "agent_kind"],
                "enable" => &["id", "action", "expected", "expected_scope", "rooms"],
                "remove" | "test" => &["id", "action", "expected"],
                _ => return Err(INVALID),
            },
        )?;
        let agent=self.db.one(
            "SELECT g.mode,ns.enabled AS notify_enabled,
                    EXISTS(SELECT 1 FROM inbox_channels c WHERE c.agent_id=h.id) AS subscribed
             FROM membership h JOIN identities i ON i.id=h.id
             LEFT JOIN inbox_agents g ON g.agent_id=h.id
             LEFT JOIN inbox_notification_state ns ON ns.agent_id=h.id
             WHERE h.id=? AND h.role='agent' AND i.disabled=0",json!([id]),
        )?;
        let existing = self
            .db
            .query("SELECT * FROM inbox_webhooks WHERE agent_id=?", json!([id]))?
            .into_iter()
            .next()
            .unwrap_or(V::Null);
        let options = self.webhook_rooms(id, &existing["generation"])?;
        if action == "get" {
            let notifications_on = agent["subscribed"] == 1
                && (agent["mode"] == "notify"
                    || agent["notify_enabled"].as_i64() == Some(1)
                    || (agent["notify_enabled"].is_null() && existing.is_object()));
            return Ok(
                json!({"available":host.webhook_available,"origin":existing["receiver_origin"],
                    "generation":existing["generation"],"compatible":agent["mode"]=="poll" && agent["subscribed"]==1,
                    "verified":existing["verified"]==1,"scope":self.scope_revision(&existing,&options),
                    "agent_kind":existing["agent_kind"],
                    "paused":existing.is_object() && !notifications_on,
                    "rooms":options.iter().map(|r|json!({"id":r["room_id"],"name":r["name"],"approved":r["approved"]==1})).collect::<Vec<_>>()
                }),
            );
        }
        if !a.as_object().ok_or(INVALID)?.contains_key("expected")
            || a["expected"] != existing["generation"]
        {
            return Err(CONFLICT);
        }
        if action == "remove" {
            if existing.is_object() {
                *cost += self.reset_webhook_windows(Some(id), None)?;
                *cost += self.clear_webhook_scope(id)?;
                self.db
                    .run("DELETE FROM inbox_webhooks WHERE agent_id=?", json!([id]))?;
                *cost += 2;
                if agent["mode"] == "poll" {
                    let cleared = self.db.query(
                        "DELETE FROM inbox_notification_state WHERE agent_id=? AND enabled=1 RETURNING 1",
                        json!([id]),
                    )?;
                    *cost += cleared.len() as i64;
                }
            }
            return Ok(json!({"ok":true}));
        }
        if !host.webhook_available {
            return Err(NOT_READY);
        }
        if agent["mode"] != "poll" || agent["subscribed"] != 1 {
            return Err(CONFLICT);
        }
        if action == "enable" {
            return self.set_webhook_rooms(id, a, &existing, &options, cost);
        }
        if action == "test" {
            if !existing.is_object() {
                return Err(NOT_FOUND);
            }
            if number(&existing["last_probe_ms"])? + 30_000 > host.now_ms {
                return Err(Fault("RATE_LIMITED", "Try again in 30 seconds"));
            }
            let event = json!({"type":"webhook.test","event_id":sign(self.random,json!(["webhook.test",existing["generation"]])),
                "agent_id":id,"agent_kind":existing["agent_kind"]});
            let staged = self.signed_envelope(&existing, event.clone())?;
            self.db.run(
                "UPDATE inbox_webhooks SET last_probe_ms=?,last_probe_id=? WHERE agent_id=?",
                json!([host.now_ms, event["event_id"], id]),
            )?;
            *cost += 1;
            // The Cloudflare Hub consumes this result via the private binding.
            // Its public HTTP response never includes an envelope.
            return Ok(
                json!({"private_webhook_envelope":staged,"private_event_id":event["event_id"],
                "private_generation":existing["generation"]}),
            );
        }
        // A destination is a new third-party disclosure. Require recently
        // verified ownership for creation or replacement, but never for revoking.
        if self.session_by_key(session.ok_or(FORBIDDEN)?, true)? != OWNER {
            return Err(FORBIDDEN);
        }
        self.check_write(OWNER, a, state)?;
        let (url, origin) = receiver(a)?;
        let kind = match a.get("agent_kind") {
            None => "other",
            Some(v) if v == "claude_code" => "claude_code",
            Some(v) if v == "codex" => "codex",
            Some(v) if v == "other" => "other",
            _ => return Err(INVALID),
        };
        let generation = json!(sign(self.random, json!(["webhook.receiver", id])));
        let sealed = self.seal_url(url, &json!(id), &generation)?;
        *cost += self.reset_webhook_windows(Some(id), None)?;
        *cost += self.clear_webhook_scope(id)?;
        self.db.run(
            "INSERT INTO inbox_webhooks(agent_id,generation,sealed_receiver,receiver_origin,after_seq,scope_revision,agent_kind) VALUES(?,?,?,?,?,?,?)
             ON CONFLICT(agent_id) DO UPDATE SET generation=excluded.generation,
             sealed_receiver=excluded.sealed_receiver,receiver_origin=excluded.receiver_origin,
             after_seq=excluded.after_seq,last_probe_ms=0,last_probe_id=NULL,verified=0,scope_revision=excluded.scope_revision,agent_kind=excluded.agent_kind",
            json!([id,generation,sealed,origin,self.head()?,self.random,kind]),
        )?;
        *cost += 3;
        Ok(
            json!({"available":true,"origin":origin,"generation":generation,"compatible":true,"agent_kind":kind,
            "signing_secret":hex(&self.webhook_key("sign",&json!(id),&generation))}),
        )
    }

    pub(super) fn webhook_enqueue(
        &self,
        msg: &V,
        channel: &V,
        state: &V,
        timing: (i64, bool),
        cost: &mut i64,
    ) -> Result<()> {
        let (due, urgent) = timing;
        let host = self.db.inbox_host().ok_or(DB)?;
        let generation = &channel["webhook_generation"];
        if generation.is_null() {
            return Ok(());
        }
        let removed=self.db.query(
            "DELETE FROM inbox_webhook_windows WHERE channel_id=? AND (expires_ms<=? OR epoch<>? OR generation<>?)
             RETURNING 1",json!([channel["channel_id"],host.now_ms,state["epoch"],generation]),
        )?;
        *cost += 2 * removed.len() as i64;
        let event_id = sign(
            self.owner_hash,
            json!([
                "generic-event.v1",
                generation,
                channel["channel_id"],
                msg["seq"]
            ]),
        );
        self.db.run(
            "INSERT INTO inbox_webhook_windows(event_id,generation,channel_id,epoch,first_seq,through_seq,expires_ms,due_ms)
             VALUES(?,?,?,?,?,?,?,?)
             ON CONFLICT(channel_id,generation,epoch) WHERE open=1 DO UPDATE SET
             through_seq=excluded.through_seq,due_ms=CASE WHEN ?9=1 THEN MIN(due_ms,excluded.due_ms) ELSE due_ms END",
            json!([event_id,generation,channel["channel_id"],state["epoch"],msg["seq"],msg["seq"],host.now_ms+EXPIRES_MS,due,urgent as i64]),
        )?;
        *cost += 4;
        Ok(())
    }

    fn webhook_preview(&self, row: &V) -> Result<Option<V>> {
        let q=format!(
            "SELECT m.seq,substr(m.body,1,?5) AS preview,length(m.body)>?5 AS partial,
               CASE WHEN x.files_json IS NULL THEN 0 ELSE json_array_length(x.files_json) END AS attachment_count
             FROM messages m JOIN membership h ON h.id=m.author_id
             JOIN inbox_channels c ON c.channel_id=?1 AND c.room_id=m.room_id
             LEFT JOIN message_features x ON x.seq=m.seq
             WHERE m.seq BETWEEN ?2 AND ?3 AND m.seq>?4 AND {} ORDER BY m.seq LIMIT ?6",
            super::processing::ELIGIBLE,
        );
        let floor = number(&row["since_seq"])?.max(number(&row["after_seq"])?);
        let rows = self.db.query(
            &q,
            json!([
                row["channel_id"],
                row["first_seq"],
                row["through_seq"],
                floor,
                TEXT_CHARS,
                PREVIEW_ROWS + 1
            ]),
        )?;
        if rows.is_empty() {
            return Ok(None);
        }
        let range_id = sign(
            self.owner_hash,
            json!([
                "webhook.range.v1",
                row["event_id"],
                row["first_seq"],
                row["through_seq"]
            ]),
        );
        let mut event = json!({"type":"inbox.preview","event_id":row["event_id"],"range_id":range_id,
            "room_id":row["room_id"],"truncated":true,"posts":[],
            "agent_id":row["agent_id"],"agent_kind":row["agent_kind"],
            "follow_up":{"operation":"chat_read","room_id":row["room_id"],
                "after_seq":number(&row["first_seq"])?-1,"through_seq":row["through_seq"]}});
        let mut interrupted = rows.len() > PREVIEW_ROWS;
        let mut bytes_before = json_byte_len(&event);
        for m in rows.iter().take(PREVIEW_ROWS) {
            let partial = m["partial"] == 1;
            interrupted |= partial;
            let posts = event["posts"].as_array_mut().ok_or(DB)?;
            let comma = usize::from(!posts.is_empty());
            let mut post = json!({"seq":m["seq"],"text":m["preview"],"attachment_count":m["attachment_count"],"truncated":partial});
            let post_len = json_byte_len(&post);
            // Account for exact JSON escaping, including newlines and emoji.
            if bytes_before + post_len + 2 > PREVIEW_BYTES {
                interrupted = true;
                let text = m["preview"].as_str().ok_or(DB)?;
                post["truncated"] = json!(true);
                post["text"] = json!("");
                let empty_len = json_byte_len(&post);
                if bytes_before + empty_len + 2 > PREVIEW_BYTES {
                    break;
                }
                let budget = PREVIEW_BYTES - bytes_before - 2 - (empty_len - 2);
                let mut bounds: Vec<usize> = text.char_indices().map(|(i, _)| i).collect();
                bounds.push(text.len());
                let (mut lo, mut hi) = (0, bounds.len() - 1);
                while lo < hi {
                    let mid = (lo + hi).div_ceil(2);
                    if json_byte_len(&&text[..bounds[mid]]) <= budget {
                        lo = mid;
                    } else {
                        hi = mid - 1;
                    }
                }
                post["text"] = json!(&text[..bounds[lo]]);
                posts.push(post);
                break;
            }
            bytes_before += comma + post_len;
            posts.push(post);
        }
        event["truncated"] = json!(interrupted);
        Ok(Some(event))
    }

    pub(super) fn generic_webhook_dispatch(&self, op: &str, a: &V) -> Result<Reply> {
        let host = self.db.inbox_host().ok_or(FORBIDDEN)?;
        if op == "webhook_probe_confirm" && host.webhook_available {
            return Ok(Reply::ok(self.confirm_webhook_probe(a, host.now_ms)?));
        }
        let state = self.state()?;
        if !host.webhook_available || state["paused"] == true {
            return Ok(Reply::ok(V::Null));
        }
        let now = host.now_ms;
        let epoch = &state["epoch"];
        let mut cost = 0;
        let data = match op {
            "webhook_schedule" | "webhook_take" => {
                let b = self
                    .db
                    .query(NEXT, json!([now - 60_000, epoch, now]))?
                    .into_iter()
                    .next();
                let Some(b) = b else {
                    return Ok(Reply::ok(V::Null));
                };
                let due = number(&b["due"])?;
                if op == "webhook_schedule" {
                    return Ok(Reply::ok(json!(due)));
                }
                if due > now {
                    return Ok(Reply::ok(V::Null));
                }
                let event = self.webhook_preview(&b)?;
                // A lost/invalid registration never falls back to the legacy
                // relay, and deleted-only windows never send a payload.
                let envelope = match event {
                    Some(event) => match self.signed_envelope(&b, event) {
                        Ok(v) => Some(v),
                        Err(Fault("UNAVAILABLE", _)) => None,
                        Err(e) => return Err(e),
                    },
                    None => None,
                };
                let Some(envelope) = envelope else {
                    self.db.run(
                        "DELETE FROM inbox_webhook_windows WHERE event_id=?",
                        json!([b["event_id"]]),
                    )?;
                    let mut skipped = Reply::ok(json!({"skipped":true}));
                    if self.guard > 0 && self.meter(3)? {
                        skipped.wake = true;
                        skipped.change = Some(live::Change::Control);
                    }
                    return Ok(skipped);
                };
                self.db.run(
                    "DELETE FROM inbox_slots WHERE agent_id=? AND sent_ms<=?",
                    json!([b["agent_id"], now - 60_000]),
                )?;
                self.db.run(
                    "INSERT INTO inbox_slots(agent_id,sent_ms,attempt_id) VALUES(?,?,?)",
                    json!([b["agent_id"], now, self.random]),
                )?;
                self.db.run("UPDATE inbox_webhook_windows SET open=0,due_ms=NULL,attempt_id=?,attempts=attempts+1 WHERE event_id=?",
                    json!([self.random,b["event_id"]]))?;
                cost += 4;
                json!({"event_id":b["event_id"],"attempt_id":self.random,"envelope":envelope})
            }
            "webhook_settle" => {
                let event = text(a, "event_id", 64)?;
                let attempt = text(a, "attempt_id", 64)?;
                let retry = optional_bool(a, "retry")?;
                let delivered_ok = optional_bool(a, "delivered_ok")?;
                let agent_status = match a.get("agent_status") {
                    None | Some(V::Null) => None,
                    Some(v) => match v.as_str() {
                        Some(s @ ("thinking" | "working" | "idle")) => Some(s),
                        _ => return Err(INVALID),
                    },
                };
                let settled_window = if delivered_ok && !retry {
                    self.db
                        .query(
                            "SELECT w.through_seq, c.agent_id, c.room_id
                             FROM inbox_webhook_windows w
                             JOIN inbox_channels c ON c.channel_id=w.channel_id
                             WHERE w.event_id=?1 AND w.attempt_id=?2 AND w.epoch=?3",
                            json!([event, attempt, epoch]),
                        )?
                        .into_iter()
                        .next()
                } else {
                    None
                };
                let rows=self.db.query(
                    "UPDATE inbox_webhook_windows SET attempt_id=NULL,due_ms=?1+5000*attempts
                     WHERE event_id=?2 AND attempt_id=?3 AND epoch=?4 AND ?5=1 AND attempts<3 AND expires_ms>?1
                     RETURNING event_id",json!([now,event,attempt,epoch,retry as i64]),
                )?;
                let mut settled = false;
                if rows.is_empty() {
                    let removed=self.db.query(
                        "DELETE FROM inbox_webhook_windows WHERE event_id=? AND attempt_id=? AND epoch=? RETURNING 1",
                        json!([event,attempt,epoch]),
                    )?;
                    settled = !removed.is_empty();
                    cost += 2 * removed.len() as i64;
                } else {
                    cost += 1;
                }
                let mut presence = None;
                if delivered_ok && settled {
                    if let Some(win) = settled_window {
                        let agent_id = text(&win, "agent_id", 48)?;
                        let room_id = text(&win, "room_id", 64)?;
                        let through_seq = number(&win["through_seq"])?;
                        let st = agent_status.unwrap_or("thinking");
                        let unarchived = !self
                            .db
                            .query("SELECT 1 FROM rooms WHERE id=? AND archived=0", json!([room_id]))?
                            .is_empty();
                        let active_ops = state["manual"] != true && state["quota"] != true;
                        let posted = !self
                            .db
                            .query(
                                "SELECT 1 FROM messages
                                 WHERE room_id=?1 AND author_id=?2 AND seq>?3 AND kind='text'
                                 LIMIT 1",
                                json!([room_id, agent_id, through_seq]),
                            )?
                            .is_empty();
                        if self.room_access(agent_id, room_id, false).is_ok()
                            && unarchived
                            && active_ops
                            && !posted
                        {
                            presence = Some(if st == "idle" {
                                live::PresenceEvent::Clear {
                                    room_id: Some(room_id.into()),
                                    actor_id: agent_id.into(),
                                }
                            } else {
                                self.set_presence_event(agent_id, room_id, st, 45_000)?
                            });
                        }
                    }
                }
                if cost > 0 && self.guard > 0 && self.meter(cost + 1)? {
                    let mut stopped = Reply::ok(V::Null);
                    stopped.wake = true;
                    stopped.change = Some(live::Change::Control);
                    stopped.presence = Some(live::PresenceEvent::ClearAgents);
                    return Ok(stopped);
                }
                let mut reply = Reply::ok(V::Null);
                reply.presence = presence;
                return Ok(reply);
            }
            _ => return Err(NOT_FOUND),
        };
        if cost > 0 && self.guard > 0 && self.meter(cost + 1)? {
            let mut stopped = Reply::ok(V::Null);
            stopped.wake = true;
            stopped.change = Some(live::Change::Control);
            return Ok(stopped);
        }
        Ok(Reply::ok(data))
    }
}
