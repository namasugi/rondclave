//! One cookie-authenticated, read-only browser reconciliation, never a batch
//! of caller-selected operations. Reusable projections are scoped to one live
//! principal and ACL generation; transport hints and revisions confer no access.
use super::*;
use std::collections::BTreeSet;

const MAX_TRACKED: usize = 512;
const MAX_VISIBLE: usize = 150;
const MAX_PEOPLE: usize = 300;
const MAX_ROOMS: usize = 512;
const MAX_ROOM_BYTES: usize = 256 * 1024;

fn sequences(value: &V, max: usize) -> Result<BTreeSet<i64>> {
    let xs = value.as_array().ok_or(INVALID)?;
    if xs.len() > max {
        return Err(INVALID);
    }
    let seqs = xs.iter().map(number).collect::<Result<BTreeSet<_>>>()?;
    if seqs.len() != xs.len() || seqs.contains(&0) {
        return Err(INVALID);
    }
    Ok(seqs)
}

fn revision(value: &V) -> Result<()> {
    if value.is_null()
        || value.as_str().is_some_and(|s| {
            s.len() == 64 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        })
    {
        Ok(())
    } else {
        Err(INVALID)
    }
}

impl Call<'_> {
    pub(super) fn browser_sync(&self, id: &str, session: &str, a: &V, state: &V) -> Result<V> {
        rooms::fields(a, &["scope", "rooms_revision", "watch"])?;
        revision(&a["rooms_revision"])?;
        let person = self.browser_account(id,state,Some(session))?;
        let expires = number(&self.db.one(
            "SELECT expires FROM browser_sessions WHERE hash=? AND expires>?", json!([session,self.now])
        )?["expires"])?;
        let generation_matches = if let Some(scope) = a.get("scope") {
            rooms::fields(scope, &["id", "role", "generation"])?;
            if scope["id"] != person["id"] || scope["role"] != person["role"] {
                return Err(UNAUTH);
            }
            number(&scope["generation"])? == number(&person["generation"])?
        } else {
            if a.get("watch").is_some() || a.get("rooms_revision").is_some() {
                return Err(INVALID);
            }
            false
        };

        let mut rooms = self.browser_rooms(id, number(&person["cursor"])?)?;
        let oversized = rooms.as_array().ok_or(DB)?.len() > MAX_ROOMS
            || rooms.to_string().len() > MAX_ROOM_BYTES;
        let room_revision = if oversized {
            rooms = V::Null;
            V::Null
        } else {
            let signed = json!(sign(
                self.owner_hash,
                json!(["browser-sync/rooms/v1", id, person["generation"], rooms])
            ));
            if generation_matches && a["rooms_revision"] == signed {
                rooms = V::Null;
            }
            signed
        };
        // The old watch (including caller-retained seqs) is not consulted across
        // a regrant or member-generation change, even when room IDs match.
        let watched = if generation_matches && a.get("watch").is_some() {
            self.browser_watch(id, &person["generation"], &a["watch"])?
        } else {
            V::Null
        };
        Ok(
            json!({"person":person,"session_ttl_s":expires-self.now,"rooms":rooms,"rooms_overflow":oversized,
            "rooms_revision":room_revision,"watch":watched,"live_admission":self.browser_admission(session),
            "presence_supported":true}),
        )
    }

    pub(super) fn browser_watch(&self, id: &str, generation: &V, a: &V) -> Result<V> {
        rooms::fields(
            a,
            &[
                "room_id",
                "archive_version",
                "tracked",
                "visible",
                "receipts",
                "people",
                "roster",
                "revision",
            ],
        )?;
        revision(&a["revision"])?;
        let tracked = sequences(&a["tracked"], MAX_TRACKED)?;
        let visible = sequences(&a["visible"], MAX_VISIBLE)?;
        let receipts = sequences(&a["receipts"], MAX_VISIBLE)?;
        let full = a["roster"].as_bool().ok_or(INVALID)?;
        let users = a["people"].as_array().ok_or(INVALID)?;
        if users.len() > MAX_PEOPLE
            || users.iter().any(|p| {
                p.as_str().is_none_or(|s| {
                    s.is_empty()
                        || s.len() > 48
                        || !s
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
                })
            })
            || !visible.is_subset(&tracked)
            || !receipts.is_subset(&visible)
        {
            return Err(INVALID);
        }
        let room = a
            .get("room_id")
            .map(|_| text(a, "room_id", 64))
            .transpose()?;
        let archive = a.get("archive_version").map(number).transpose()?;
        if room.is_none() && (archive.is_some() || !visible.is_empty() || full || !users.is_empty())
        {
            return Err(INVALID);
        }
        let mut output = json!({});
        if let Some(v) = archive {
            if id != OWNER || full || !users.is_empty() || !visible.is_empty() {
                return Err(FORBIDDEN);
            }
            // Validate the owner-only snapshot epoch without reopening history.
            output["archive_current"] = json!(!self
                .db
                .query(
                    "SELECT 1 AS yes FROM rooms r JOIN room_lifecycle l ON l.room_id=r.id
                 WHERE r.id=? AND r.archived=1 AND l.deleted=0 AND l.version=?",
                    json!([room, v]),
                )?
                .is_empty());
        }
        let available = if !tracked.is_empty() {
            self.db.query(
                "SELECT m.seq,m.kind,m.room_id,m.edited_at,m.author_id,
                        EXISTS(SELECT 1 FROM deleted_agents da WHERE da.agent_id=m.author_id) AS author_deleted,
                        CASE WHEN ref.seq IS NOT NULL AND ref.kind='text' AND ref.room_id=m.room_id AND ref.seq>a.since_seq
                             THEN ref.author_id END AS ref_author_id,
                        EXISTS(SELECT 1 FROM deleted_agents da WHERE da.agent_id=ref.author_id) AS ref_deleted
                 FROM json_each(?1) j CROSS JOIN messages m ON m.seq=j.value
                 JOIN room_access a ON a.room_id=m.room_id AND m.seq>a.since_seq
                 LEFT JOIN message_features x ON m.kind='text' AND x.seq=m.seq
                 LEFT JOIN messages ref ON m.kind='text' AND ref.seq=COALESCE(m.reply_to,x.quote_of)
                 WHERE a.viewer=?2",
                json!([json!(tracked).to_string(), id]),
            )?
        } else {
            vec![]
        };
        let present = available
            .iter()
            .filter(|r| r["kind"] != "deleted")
            .map(|r| number(&r["seq"]))
            .collect::<Result<BTreeSet<_>>>()?;
        // Exact authorized projection only. A deleted, unknown, out-of-scope,
        // or pre-grant seq is indistinguishable, and does not poison siblings.
        output["unavailable"] = json!(tracked.difference(&present).collect::<Vec<_>>());
        let mut edits = serde_json::Map::new();
        for row in &available {
            if row["kind"] == "text" {
                if let Some(ts) = row["edited_at"].as_i64() {
                    edits.insert(number(&row["seq"])?.to_string(), json!(iso(ts)?));
                }
            }
        }
        if !edits.is_empty() {
            output["edits"] = V::Object(edits);
        }
        let mut deleted_agents = BTreeSet::new();
        for row in &available {
            if row["kind"] != "deleted" {
                if row["author_deleted"] == 1 {
                    if let Some(author_id) = row["author_id"].as_str() {
                        deleted_agents.insert(author_id.to_owned());
                    }
                }
                if row["ref_deleted"] == 1 {
                    if let Some(ref_author_id) = row["ref_author_id"].as_str() {
                        deleted_agents.insert(ref_author_id.to_owned());
                    }
                }
            }
        }
        if !deleted_agents.is_empty() {
            output["deleted_agents"] = json!(deleted_agents);
        }
        let mut observed = BTreeSet::new();
        if let Some(room_id) = room.filter(|_| archive.is_none()) {
            if !self
                .db
                .query(
                    "SELECT 1 AS yes FROM room_access WHERE viewer=? AND room_id=?",
                    json!([id, room_id]),
                )?
                .is_empty()
            {
                for row in &available {
                    let seq = number(&row["seq"])?;
                    if row["room_id"] == room_id && present.contains(&seq) && visible.contains(&seq)
                    {
                        observed.insert(seq);
                    }
                }
                output["receipts"] = json!({});
                output["ai_receipts"] = json!({});
                let own = receipts.intersection(&observed).collect::<Vec<_>>();
                if !own.is_empty() {
                    let counts = self.db.query(
                        "SELECT m.seq,
                            (SELECT COUNT(*) FROM message_reads r
                                CROSS JOIN room_access g ON g.room_id=m.room_id AND g.viewer=r.viewer
                                WHERE r.seq=m.seq AND m.seq>g.since_seq AND r.viewer<>?1) AS n,
                            (SELECT COUNT(*) FROM message_reads r
                                CROSS JOIN room_access g ON g.room_id=m.room_id AND g.viewer=r.viewer
                                WHERE r.seq=m.seq AND m.seq>g.since_seq AND r.viewer<>?1 AND g.role='agent') AS ai_n
                         FROM json_each(?2) j CROSS JOIN messages m ON m.seq=j.value
                         WHERE m.author_id=?1 AND m.kind='text'",
                        json!([id, json!(own).to_string()]),
                    )?;
                    for row in counts {
                        let k = number(&row["seq"])?.to_string();
                        output["receipts"][&k] = row["n"].clone();
                        output["ai_receipts"][&k] = row["ai_n"].clone();
                    }
                }
                if full || !users.is_empty() {
                    let subset = (!full).then(|| a["people"].to_string());
                    let rows = self.room_participant_rows(&room_id, subset.as_deref(), Some(MAX_PEOPLE + 1))?;
                    if rows.len() > MAX_PEOPLE {
                        output["roster_overflow"] = json!(true);
                    } else {
                        output["people"] = json!(rows);
                    }
                }
            }
        }
        if !observed.is_empty() {
            let params = json!([json!(observed).to_string()]);
            let sum = self.db.one(
                "SELECT COALESCE(SUM(length(CAST(r.reactions_json AS BLOB))),0) AS n
                 FROM json_each(?) j CROSS JOIN message_reactions r ON r.seq=j.value",
                params.clone(),
            )?;
            // Never pull a huge payload into the Wasm adapter to discover its size.
            if number(&sum["n"])? as usize + observed.len() * 54 > chat::BYTE_LIMIT {
                output["reactions_overflow"] = json!(true);
            } else {
                let rows = self.db.query(
                    "SELECT j.value AS seq,r.reactions_json FROM json_each(?) j
                     LEFT JOIN message_reactions r ON r.seq=j.value ORDER BY seq",
                    params,
                )?;
                output["reactions"] = json!(rows.into_iter().map(|r|
                    Ok(json!({"seq":r["seq"], "reactions":features::list_json(&r["reactions_json"])?}))
                ).collect::<Result<Vec<_>>>()?);
            }
        }
        // Bind the revision to the entire requested slice, not only the shape
        // of a possibly empty response. Don't expose internal counters.
        let mut scope = a.clone();
        scope.as_object_mut().ok_or(INVALID)?.remove("revision");
        let signed = json!(sign(
            self.owner_hash,
            json!(["browser-sync/watch/v1", id, generation, scope, output])
        ));
        Ok(json!({"revision":signed,"data":if signed==a["revision"] { V::Null } else { output }}))
    }
}
