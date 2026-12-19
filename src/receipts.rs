//! Per-message reader counts are separate from unread cursors and Inbox leases.
use super::*;
use std::collections::BTreeSet;

impl Call<'_> {
    /// Both callers pass only authorized, non-self, top-level posts selected
    /// inside this transaction. Never expand a sequence into a range.
    fn record_reads(
        &self,
        id: &str,
        seqs: &[i64],
        state: &V,
        cost: &mut i64,
    ) -> Result<Option<live::Change>> {
        if seqs.is_empty() || state["storage_full"] == true || state["quota"] == true {
            return Ok(None);
        }
        let inserted = self.db.query(
            "INSERT INTO message_reads(seq,viewer)
             SELECT value,? FROM json_each(?) WHERE true
             ON CONFLICT(seq,viewer) DO NOTHING RETURNING seq",
            json!([id, json!(seqs).to_string()]),
        )?;
        *cost += inserted.len() as i64;
        if inserted.is_empty() {
            return Ok(None);
        }
        let changed = inserted
            .iter()
            .map(|r| number(&r["seq"]))
            .collect::<Result<_>>()?;
        Ok(Some(live::Change::Reads(changed)))
    }

    /// inbox_page has verified the current claim, epoch, channel, permission
    /// and history boundary, then applied eligibility and the final byte/char
    /// cuts. The wake, claim and receipt's high-water mark prove none of that.
    pub(super) fn page_reads(
        &self,
        id: &str,
        page: &V,
        state: &V,
        cost: &mut i64,
    ) -> Result<Option<live::Change>> {
        let seqs = page["messages"]
            .as_array()
            .ok_or(DB)?
            .iter()
            .filter(|m| m["kind"] == "text" && m["author"]["id"] != id)
            .map(|m| number(&m["seq"]))
            .collect::<Result<Vec<_>>>()?;
        self.record_reads(id, &seqs, state, cost)
    }

    /// Browser only. Bind the viewport to its original viewer generation,
    /// even on a shared device with a replaced cookie. Counts never enter
    /// cached history, quotes, exports, or another participant's projection.
    pub(super) fn seen(
        &self,
        id: &str,
        a: &V,
        state: &V,
        cost: &mut i64,
    ) -> Result<(V, Option<live::Change>)> {
        rooms::fields(a, &["room_id", "seqs", "cache", "include_ai"])?;
        if !a.as_object().is_some_and(|o| o.contains_key("cache")) {
            return Err(INVALID);
        }
        let include_ai = match a.get("include_ai") {
            None | Some(V::Null) => false,
            Some(v) => v.as_bool().ok_or(INVALID)?,
        };
        let room = text(a, "room_id", 64)?;
        let input = a["seqs"].as_array().ok_or(INVALID)?;
        if input.is_empty() || input.len() > 150 {
            return Err(INVALID);
        }
        let seqs = input.iter().map(number).collect::<Result<BTreeSet<_>>>()?;
        if seqs.contains(&0) {
            return Err(INVALID);
        }
        let grant = self.room_access(id, room, false)?;
        // Seek by sequence, then by (seq, viewer), never scan an entire room.
        // Recheck *readers'* grants too, so a re-invite cannot revive receipts
        // from before the new history cutoff.
        let rows = self.db.query(
            "SELECT m.seq,m.kind,
                CASE WHEN m.author_id=?1 AND m.kind='text' THEN (
                    SELECT COUNT(*) FROM message_reads r
                    CROSS JOIN room_access g ON g.room_id=m.room_id AND g.viewer=r.viewer
                    WHERE r.seq=m.seq AND m.seq>g.since_seq AND r.viewer<>?1
                ) END AS n,
                CASE WHEN m.author_id=?1 AND m.kind='text' THEN (
                    SELECT COUNT(*) FROM message_reads r
                    CROSS JOIN room_access g ON g.room_id=m.room_id AND g.viewer=r.viewer
                    WHERE r.seq=m.seq AND m.seq>g.since_seq AND r.viewer<>?1 AND g.role='agent'
                ) END AS ai_n
             FROM json_each(?2) j CROSS JOIN messages m ON m.seq=j.value
             WHERE m.room_id=?3 AND m.seq>?4",
            json!([id, json!(seqs).to_string(), room, grant["since_seq"]]),
        )?;
        if rows.len() != seqs.len() {
            return Err(NOT_FOUND);
        }
        let mut counts = json!({});
        let mut ai_counts = json!({});
        let mut peers = vec![];
        for row in rows {
            if row["kind"] != "text" {
                continue;
            }
            let seq = number(&row["seq"])?;
            if row["n"].is_null() {
                peers.push(seq);
            } else {
                let k = seq.to_string();
                counts[&k] = row["n"].clone();
                if include_ai {
                    ai_counts[&k] = row["ai_n"].clone();
                }
            }
        }
        let change = self.record_reads(id, &peers, state, cost)?;
        if include_ai {
            Ok((json!({"counts":counts,"ai_counts":ai_counts}), change))
        } else {
            Ok((json!({"counts":counts}), change))
        }
    }

    pub(super) fn authored_visible(&self, id: &str, seqs: &[i64]) -> bool {
        self.db
            .one(
                "SELECT 1 AS yes FROM json_each(?) j CROSS JOIN messages m ON m.seq=j.value
             JOIN room_access a ON a.viewer=m.author_id AND a.room_id=m.room_id
             WHERE m.author_id=? AND m.seq>a.since_seq AND m.kind='text' LIMIT 1",
                json!([json!(seqs).to_string(), id]),
            )
            .is_ok()
    }
}
