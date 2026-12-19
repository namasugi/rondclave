//! Versioned private render stream. Each frame's data is a fresh projection
//! for one sealed browser session and at most its selected room. Legacy
//! invalidation subscribers never receive payloads.
use super::*;

const MAX_ROOMS: usize = 512;
const MAX_ROSTER: usize = 300;
const MAX_FRAME: usize = 256 * 1024;
const ADMIT_SECONDS: i64 = 30;
pub(crate) const BROWSER_OVERFLOW: Fault = Fault(
    "BROWSER_STREAM_OVERFLOW",
    "This authenticated view exceeds the live stream limit.",
);

#[derive(Clone, Serialize, Deserialize)]
pub struct BrowserSubscriber {
    pub viewer: String,
    key: String,
    pub room: Option<String>,
    pub generation: i64,
    seal: String,
}

#[derive(Serialize, Debug)]
#[serde(rename_all = "snake_case", tag = "kind", content = "value")]
pub enum BrowserDelta {
    Skip,
    Close,
    Reset,
    Overflow,
    Delta(V),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BrowserDelivery {
    Skip,
    Refresh,
    Close,
    Reset,
}

impl Call<'_> {
    fn browser_subscriber(
        &self,
        id: String,
        key: String,
        room: Option<&str>,
    ) -> Result<BrowserSubscriber> {
        if let Some(r) = room {
            if r.len() != 32 || !r.bytes().all(|b| matches!(b, b'0'..=b'9'|b'a'..=b'f')) {
                return Err(INVALID);
            }
            self.room_access(&id, r, false)?;
        }
        let gen = self.generation(&id)?;
        let seal = sign(
            self.owner_hash,
            json!(["browser-delta/v3", id, key, room, gen]),
        );
        Ok(BrowserSubscriber {
            viewer: id,
            key,
            room: room.map(str::to_owned),
            generation: gen,
            seal,
        })
    }

    fn generation(&self, id: &str) -> Result<i64> {
        number(
            &self
                .db
                .one("SELECT generation FROM membership WHERE id=?", json!([id]))?["generation"],
        )
    }

    pub(crate) fn browser_admission(&self, key: &str) -> String {
        // This runs only within full browser authentication (including the
        // in-memory screen proof when present). The cookie-only hint session
        // must never mint or authorize an application payload stream.
        let until = self.now + ADMIT_SECONDS;
        let nonce = &self.random[..32];
        let mac = sign(
            self.owner_hash,
            json!(["browser-admit/v3", key, until, nonce]),
        );
        format!("rcd3_{until:012x}{nonce}{mac}")
    }

    pub fn subscribe_browser(
        &self,
        token: &str,
        admission: &str,
        room: Option<&str>,
        owner_only: bool,
    ) -> Result<BrowserSubscriber> {
        let (id, key) = self.hint_session(token)?;
        if owner_only && id != OWNER {
            return Err(FORBIDDEN);
        }
        let envelope = admission.strip_prefix("rcd3_").ok_or(UNAUTH)?;
        if envelope.len() != 108
            || !envelope
                .bytes()
                .all(|b| matches!(b,b'0'..=b'9'|b'a'..=b'f'))
        {
            return Err(UNAUTH);
        }
        let until = i64::from_str_radix(&envelope[..12], 16).map_err(|_| UNAUTH)?;
        let nonce = &envelope[12..44];
        let mac = &envelope[44..];
        if until <= self.now
            || until - self.now > ADMIT_SECONDS
            || !eq(
                mac,
                &sign(
                    self.owner_hash,
                    json!(["browser-admit/v3", key, until, nonce]),
                ),
            )
        {
            return Err(UNAUTH);
        }
        self.browser_subscriber(id, key, room)
    }

    // First scoped frame is the same transaction as registered stream
    // admission/scope switch. It covers any committed state between the
    // HTTP snapshot and the subscription boundary, never another room's body.
    pub fn browser_stream_snapshot(
        &self,
        sub: &BrowserSubscriber,
        watch: Option<&V>,
        owner_only: bool,
    ) -> Result<V> {
        if !self.valid_browser_scope(sub, owner_only) {
            return Err(UNAUTH);
        }
        if self.generation(&sub.viewer)? != sub.generation {
            return Err(Fault("ACCESS_CHANGED", "Refresh room permissions"));
        }
        let id = &sub.viewer;
        let rooms = self.browser_rooms(id, self.cursor(id)?)?;
        if rooms.as_array().ok_or(DB)?.len() > MAX_ROOMS {
            return Err(BROWSER_OVERFLOW);
        }
        let state = self.state()?;
        let person = self.browser_account(id, &state, None)?;
        let mut out = json!({"generation":sub.generation,"rooms":rooms,"person":person});
        if let Some(room) = &sub.room {
            if let Some(watch) = watch {
                if watch["room_id"] != room.as_str() || !watch["archive_version"].is_null() {
                    return Err(INVALID);
                }
                out["watch"] = self.browser_watch(id, &json!(sub.generation), watch)?;
            }
            out["page"] = self.read(id, &json!({"room_id":room,"limit":50}), false, &state)?;
        }
        if out.to_string().len() > MAX_FRAME {
            return Err(BROWSER_OVERFLOW);
        }
        Ok(out)
    }

    /// A same-origin Fetch stream supports the normal screen proof header.
    /// It does not need to mint or carry the short WebSocket admission.
    pub fn subscribe_browser_fetch(
        &self,
        token: &str,
        room: Option<&str>,
    ) -> Result<BrowserSubscriber> {
        let (id, key) = self.session(token, false, None)?;
        self.browser_subscriber(id, key, room)
    }

    fn valid_browser_scope(&self, sub: &BrowserSubscriber, owner_only: bool) -> bool {
        eq(
            &sub.seal,
            &sign(
                self.owner_hash,
                json!([
                    "browser-delta/v3",
                    sub.viewer,
                    sub.key,
                    sub.room,
                    sub.generation
                ]),
            ),
        ) && (!owner_only || sub.viewer == OWNER)
            && self.session_by_key(&sub.key, false).as_deref().ok() == Some(sub.viewer.as_str())
    }

    pub fn switch_browser(
        &self,
        sub: &BrowserSubscriber,
        room: Option<&str>,
        owner_only: bool,
    ) -> Result<BrowserSubscriber> {
        if !self.valid_browser_scope(sub, owner_only) {
            return Err(UNAUTH);
        }
        if self.generation(&sub.viewer)? != sub.generation {
            return Err(Fault("ACCESS_CHANGED", "Refresh room permissions"));
        }
        self.browser_subscriber(sub.viewer.clone(), sub.key.clone(), room)
    }

    /// Authorization before even enqueueing a native change reference: a
    /// surge of hidden-room commits must not overflow an unrelated stream.
    pub fn browser_signal(
        &self,
        sub: &BrowserSubscriber,
        change: &Change,
        owner_only: bool,
    ) -> Signal {
        let id = &sub.viewer;
        if !self.valid_browser_scope(sub, owner_only) {
            return match change {
                Change::Sessions => Signal::Close,
                Change::Access(who) if who == id => Signal::Close,
                _ => Signal::Skip,
            };
        }
        let legacy = Subscriber {
            viewer: id.clone(),
            key: sub.key.clone(),
            seal: sign(self.owner_hash, json!(["subscribe", id, sub.key])),
        };
        self.signal(&legacy, change, owner_only)
    }

    pub fn browser_delivery(
        &self,
        sub: &BrowserSubscriber,
        change: &Change,
        owner_only: bool,
    ) -> BrowserDelivery {
        // Do not reveal timing even via a reset for an event this principal
        // cannot observe. Explicit Access/Audience events carry their own ACL.
        match self.browser_signal(sub, change, owner_only) {
            Signal::Skip => return BrowserDelivery::Skip,
            Signal::Close => return BrowserDelivery::Close,
            Signal::Refresh => {}
        }
        if !self
            .generation(&sub.viewer)
            .is_ok_and(|g| g == sub.generation)
            || sub
                .room
                .as_ref()
                .is_some_and(|r| self.room_access(&sub.viewer, r, false).is_err())
        {
            return BrowserDelivery::Reset;
        }
        BrowserDelivery::Refresh
    }

    pub fn authorize_presence(
        &self,
        subs: &[BrowserSubscriber],
        room: &str,
        owner_only: bool,
    ) -> Vec<bool> {
        use std::collections::HashMap;
        let mut checked: HashMap<(&str, i64), bool> = HashMap::new();
        subs.iter()
            .map(|sub| {
                if sub.room.as_deref() != Some(room) || !self.valid_browser_scope(sub, owner_only)
                {
                    return false;
                }
                *checked
                    .entry((sub.viewer.as_str(), sub.generation))
                    .or_insert_with(|| {
                        self.generation(&sub.viewer)
                            .is_ok_and(|g| g == sub.generation)
                            && self.room_access(&sub.viewer, room, false).is_ok()
                    })
            })
            .collect()
    }

    pub fn publish_browser(
        &self,
        sub: &BrowserSubscriber,
        change: &Change,
        owner_only: bool,
    ) -> BrowserDelta {
        match self.browser_delivery(sub, change, owner_only) {
            BrowserDelivery::Skip => return BrowserDelta::Skip,
            BrowserDelivery::Close => return BrowserDelta::Close,
            BrowserDelivery::Reset => return BrowserDelta::Reset,
            BrowserDelivery::Refresh => {}
        }
        match self.project_browser_change(sub, change) {
            Ok(Some(v)) if v.to_string().len() <= MAX_FRAME => BrowserDelta::Delta(v),
            Ok(Some(_)) | Err(Fault("BROWSER_STREAM_OVERFLOW", _)) => BrowserDelta::Overflow,
            Ok(None) => BrowserDelta::Skip,
            _ => BrowserDelta::Reset,
        }
    }

    fn project_browser_change(
        &self,
        sub: &BrowserSubscriber,
        change: &Change,
    ) -> Result<Option<V>> {
        let id = sub.viewer.as_str();
        let selected = sub.room.as_deref();
        let mut out = json!({"generation":sub.generation});
        match change {
            Change::Message(seq) => {
                let room = self.db.one(
                    "SELECT m.room_id,m.kind FROM messages m JOIN room_access r ON r.room_id=m.room_id
                     AND r.viewer=?1 AND m.seq>r.since_seq WHERE m.seq=?2", json!([id,seq])
                )?;
                if room["kind"] == "deleted" {
                    out["deleted_seq"] = json!(seq);
                }
                let room = room["room_id"].as_str().ok_or(DB)?;
                out["room_updates"] = self.browser_room(id, room)?;
                if selected == Some(room) {
                    let sql = format!("{} WHERE m.room_id=?2 AND m.seq=?3", chat::MESSAGE);
                    out["message"] = chat::message(self.db.one(&sql, json!([id, room, seq]))?)?;
                }
            }
            Change::Room(room) | Change::OwnRoom(_, room) => {
                out["room_updates"] = self.browser_room(id, room)?;
                // Metadata and unread only. Unknown/inaccessible IDs are never sent.
            }
            Change::Reads(seqs) => {
                let Some(room) = selected else {
                    return Ok(None);
                };
                let rows = self.db.query(
                    "SELECT m.seq,
                        (SELECT COUNT(*) FROM message_reads rd
                            JOIN room_access acc ON acc.room_id=m.room_id AND acc.viewer=rd.viewer
                            WHERE rd.seq=m.seq AND m.seq>acc.since_seq AND rd.viewer<>?1) AS n,
                        (SELECT COUNT(*) FROM message_reads rd
                            JOIN room_access acc ON acc.room_id=m.room_id AND acc.viewer=rd.viewer
                            WHERE rd.seq=m.seq AND m.seq>acc.since_seq AND rd.viewer<>?1 AND acc.role='agent') AS ai_n
                     FROM json_each(?2) j CROSS JOIN messages m ON m.seq=j.value
                     JOIN room_access mine ON mine.viewer=?1 AND mine.room_id=m.room_id AND m.seq>mine.since_seq
                     WHERE m.author_id=?1 AND m.kind='text' AND m.room_id=?3",
                    json!([id,json!(seqs).to_string(),room]),
                )?;
                if rows.is_empty() {
                    return Ok(None);
                }
                let mut counts = serde_json::Map::new();
                let mut ai_counts = serde_json::Map::new();
                for row in rows {
                    let k = number(&row["seq"])?.to_string();
                    counts.insert(k.clone(), row["n"].clone());
                    ai_counts.insert(k, row["ai_n"].clone());
                }
                out["receipts"] = V::Object(counts);
                out["ai_receipts"] = V::Object(ai_counts);
            }
            Change::Access(_) | Change::Audience(_) | Change::RoomLifecycle(_, _) => {
                let rooms = self.browser_rooms(id, self.cursor(id)?)?;
                if rooms.as_array().ok_or(DB)?.len() > MAX_ROOMS {
                    return Err(BROWSER_OVERFLOW);
                }
                out["rooms"] = rooms;
                if let Change::RoomLifecycle(room, _) = change {
                    // An archived history view is owner-only and deliberately
                    // cannot subscribe to message bodies. Send only its
                    // lifecycle witness so deleted/restored history can close.
                    if id == OWNER {
                        let found = self.db.query(
                            "SELECT v.version FROM room_lifecycle v JOIN rooms r ON r.id=v.room_id
                             WHERE v.room_id=? AND v.deleted=0 AND r.archived=1",
                            json!([room]),
                        )?;
                        out["archive_state"] = json!({"room_id":room,"version":found.first()
                            .map(|row|row["version"].clone()).unwrap_or(V::Null)});
                    }
                }
                if let Some(room) = selected {
                    let rows = self.room_participant_rows(room, None, Some(MAX_ROSTER + 1))?;
                    if rows.len() > MAX_ROSTER {
                        return Err(BROWSER_OVERFLOW);
                    }
                    out["people"] = json!(rows);
                }
            }
            Change::Profile(who) => {
                if id == who {
                    out["person"] = self.browser_account(id, &self.state()?, None)?;
                }
                if let Some(room) = selected {
                    let users = json!([who]).to_string();
                    let rows = self.room_participant_rows(room, Some(&users), Some(1))?;
                    if !rows.is_empty() {
                        out["profiles"] = json!(rows);
                    }
                }
                if out.as_object().ok_or(DB)?.len() == 1 {
                    return Ok(None);
                }
            }
            Change::AgentDeleted(who) => {
                if id == OWNER {
                    out["person"] = self.browser_account(id, &self.state()?, None)?;
                    out["deleted_agent"] = json!(who);
                } else {
                    let Some(room) = selected else {
                        return Ok(None);
                    };
                    let has_visible = !self
                        .db
                        .query(
                            "SELECT 1 FROM messages m
                             JOIN room_access a ON a.room_id=m.room_id AND m.seq>a.since_seq
                             WHERE a.viewer=?1 AND m.room_id=?2 AND m.author_id=?3 AND m.kind<>'deleted' LIMIT 1",
                            json!([id, room, who]),
                        )?
                        .is_empty();
                    if !has_visible {
                        return Ok(None);
                    }
                    out["deleted_agent"] = json!(who);
                }
            }
            Change::Owner | Change::Control => {
                out["person"] = self.browser_account(id, &self.state()?, None)?;
                if let Some(room) = selected {
                    if matches!(change, Change::Owner) {
                        let rows = self.room_participant_rows(room, None, Some(MAX_ROSTER + 1))?;
                        if rows.len() > MAX_ROSTER {
                            return Err(BROWSER_OVERFLOW);
                        }
                        out["people"] = json!(rows);
                    }
                }
            }
            Change::Sessions | Change::Group(_) => return Ok(None),
        }
        Ok(Some(out))
    }
}
