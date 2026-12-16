//! Browser uploads use short transactions and a bounded, private staging area.
//! Never concatenate an original in the Hub or accept a client-computed digest.
use super::*;
use base64::{engine::general_purpose::STANDARD, Engine};
use sha2_stream::{
    digest::common::hazmat::{SerializableState, SerializedState},
    Digest as StreamDigest, Sha256 as StreamHash,
};

pub(super) const TOTAL: i64 = 20 * 1024 * 1024;
pub(super) const PART: i64 = 768 * 1024;
pub(super) const TOO_BIG: Fault = Fault("TOO_LONG", "Use up to four files, 20 MiB combined");
const UNFINISHED: Fault = Fault("UPLOAD_EXPIRED", "Upload incomplete or expired");
const STAGING_FULL: Fault = Fault("RATE_LIMITED", "Finish pending uploads or try again later");
const TTL: i64 = 15 * 60;

fn batch(actor: &str, a: &V) -> Result<String> {
    Ok(hash(
        &json!([actor, text(a, "client_msg_id", 128)?]).to_string(),
    ))
}

fn ack(id: &str, row: &V) -> V {
    json!({"upload_id":id,"received":row["received"],"expires":row["expires"],
        "raster":if row["sha256"].is_null() {&V::Null} else {&row["raster"]}, "sha256":row["sha256"]})
}

impl Call<'_> {
    pub(super) fn upload(
        &self,
        actor: &str,
        session: &str,
        a: &V,
        state: &V,
        cost: &mut i64,
    ) -> Result<V> {
        let room = text(a, "room_id", 64)?;
        self.room_access(actor, room, true)?;
        let batch = batch(actor, a)?;
        let slot = number(&a["slot"])?;
        let size = number(&a["size"])?;
        let part = number(&a["part"])?;
        if slot >= 4 || size > TOTAL {
            return Err(TOO_BIG);
        }
        if size == 0 || part > (size - 1) / PART {
            return Err(INVALID);
        }
        let offset = part * PART;
        let len = (size - offset).min(PART) as usize;
        let data = a["data_base64"].as_str().ok_or(INVALID)?;
        if data.len() != len.div_ceil(3) * 4 {
            return Err(INVALID);
        }
        let generation = number(&a["viewer"]["generation"])?;

        // A hosted alarm cleans up even if the client disappears. Native
        // SQLite also reclaims expired slots on the next upload.
        if part == 0 {
            self.expire_uploads(cost)?;
        }
        let existing = self.db.query("SELECT id,room_id,generation,session_hash,size,received,expires,digest,suffix,raster,sha256
            FROM attachment_uploads WHERE batch=? AND slot=?",json!([batch,slot]))?;
        let mut row = existing.into_iter().next().unwrap_or(V::Null);
        // A retry addresses the same slot, but a cancelled or expired upload
        // must never accept outstanding requests from an earlier incarnation.
        let id = row["id"]
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| hash(&format!("upload:{}", self.random)));
        if part > 0 && a["upload_id"] != id {
            return Err(UNFINISHED);
        }
        if !row.is_null() {
            if row["room_id"] != room
                || row["session_hash"] != session
                || row["generation"] != generation
                || row["size"] != size
            {
                return Err(CONFLICT);
            }
            if number(&row["expires"])? <= self.now {
                return Err(UNFINISHED);
            }
            let end = number(&row["received"])?;
            if offset < end {
                // A lost response can be retried without charge. It must
                // never replace bytes or feed a digest a second time.
                let same = self.db.one("SELECT data_base64=? AS same FROM attachment_parts WHERE upload_id=? AND part=?",
                    json!([data,id,part]))?;
                return if same["same"] == 1 {
                    Ok(ack(&id, &row))
                } else {
                    Err(CONFLICT)
                };
            }
            if offset != end {
                return Err(INVALID);
            }
        } else if offset != 0 {
            return Err(UNFINISHED);
        }
        self.check_write(actor, a, state)?;
        let bytes = STANDARD.decode(data).map_err(|_| INVALID)?;
        if bytes.len() != len {
            return Err(INVALID);
        }
        if row.is_null() {
            // Scope reservations to the declared original sizes, not just
            // the first chunk. Limit both large uploads and tiny open slots.
            let usage = self.db.one("SELECT COUNT(*) AS n, COALESCE(SUM(size),0) AS total,
                COALESCE(SUM(size-received),0) AS remaining,
                COUNT(*) FILTER (WHERE actor=?) AS mine, COALESCE(SUM(size) FILTER (WHERE actor=?),0) AS owned,
                COALESCE(SUM(size) FILTER (WHERE batch=?),0) AS grouped
                FROM attachment_uploads WHERE file_id IS NULL",json!([actor,actor,batch]))?;
            if number(&usage["grouped"])? + size > TOTAL {
                return Err(TOO_BIG);
            }
            if number(&usage["n"])? >= 32
                || number(&usage["mine"])? >= 8
                || number(&usage["owned"])? + size > 2 * TOTAL
                || number(&usage["total"])? + size > 4 * TOTAL
            {
                return Err(STAGING_FULL);
            }
            if let Some((used, max)) = self.db.capacity() {
                let reserve = (size + number(&usage["remaining"])?) * 4 / 3 + 512 * 1024;
                if used.saturating_add(reserve) >= max {
                    return Err(STORAGE_FULL);
                }
            }
            if !self
                .db
                .query(
                    "SELECT 1 FROM messages WHERE author_id=? AND client_msg_id=?",
                    json!([actor, a["client_msg_id"]]),
                )?
                .is_empty()
            {
                return Err(CONFLICT);
            }
            self.db.run("INSERT INTO attachment_uploads
                (id,actor,room_id,batch,slot,generation,session_hash,size,received,expires) VALUES(?,?,?,?,?,?,?,?,0,?)",
                json!([id,actor,room,batch,slot,generation,session,size,self.now+TTL]))?;
            *cost += 6;
            row = json!({"raster":images::raster_head(&bytes,size as usize)});
        }
        if let Some((used, max)) = self.db.capacity() {
            if used.saturating_add(data.len() as i64 + 256 * 1024) >= max {
                return Err(STORAGE_FULL);
            }
        }

        let mut hasher = if offset == 0 {
            StreamHash::new()
        } else {
            let state = STANDARD
                .decode(row["digest"].as_str().ok_or(DB)?)
                .map_err(|_| DB)?;
            let serialized =
                SerializedState::<StreamHash>::try_from(state.as_slice()).map_err(|_| DB)?;
            StreamHash::deserialize(&serialized).map_err(|_| DB)?
        };
        hasher.update(&bytes);
        let end = offset + len as i64;
        row["received"] = json!(end);
        row["expires"] = json!(self.now + TTL);
        // A PNG end marker can straddle the final two parts.
        let mut suffix = STANDARD
            .decode(row["suffix"].as_str().unwrap_or(""))
            .map_err(|_| DB)?;
        suffix.extend_from_slice(&bytes[bytes.len().saturating_sub(12)..]);
        if end == size {
            row["sha256"] = json!(hex(&hasher.finalize()));
            row["digest"] = V::Null;
            row["suffix"] = V::Null;
            if !row["raster"]
                .as_str()
                .is_some_and(|mime| images::raster_end(mime, &suffix))
            {
                row["raster"] = V::Null;
            }
        } else {
            row["digest"] = json!(STANDARD.encode(hasher.serialize()));
            row["suffix"] = json!(STANDARD.encode(&suffix[suffix.len() - 12..]));
        }
        self.db.run(
            "INSERT INTO attachment_parts(upload_id,part,data_base64) VALUES(?,?,?)",
            json!([id, part, data]),
        )?;
        self.db.run("UPDATE attachment_uploads SET received=?,expires=?,digest=?,suffix=?,raster=?,sha256=? WHERE id=?",
            json!([end,row["expires"],row["digest"],row["suffix"],row["raster"],row["sha256"],id]))?;
        *cost += 4;
        Ok(ack(&id, &row))
    }

    pub(super) fn staged(
        &self,
        actor: &str,
        session: &str,
        a: &V,
        slot: usize,
        id: &str,
    ) -> Result<V> {
        let generation = number(&a["viewer"]["generation"])?;
        // A linked row can only resolve a replay of this actor's exact
        // message key and slot. Normal permission checks still apply.
        self.db
            .query(
                "SELECT size,sha256,raster FROM attachment_uploads
             WHERE id=? AND actor=? AND room_id=? AND batch=? AND slot=? AND received=size AND sha256 IS NOT NULL
               AND (file_id IS NOT NULL OR (session_hash=? AND generation=? AND expires>?))",
                json!([id, actor, a["room_id"], batch(actor, a)?, slot, session, generation, self.now]),
            )?
            .into_iter()
            .next()
            .ok_or(UNFINISHED)
    }

    pub(super) fn segment_removal_cost(&self, seq: i64) -> Result<i64> {
        let rows = self.db.query(
            "SELECT u.received FROM attachment_data d JOIN attachment_uploads u ON u.file_id=d.id
              WHERE d.message_seq=?",
            json!([seq]),
        )?;
        removal_cost(&rows)
    }

    pub(super) fn cancel_upload(
        &self,
        actor: &str,
        session: &str,
        a: &V,
        cost: &mut i64,
    ) -> Result<V> {
        let rows = self.db.query(
            "DELETE FROM attachment_uploads
            WHERE file_id IS NULL AND session_hash=? AND batch=? RETURNING received",
            json!([session, batch(actor, a)?]),
        )?;
        *cost += removal_cost(&rows)?;
        Ok(json!({"cancelled":rows.len()}))
    }
    pub(super) fn expire_uploads(&self, cost: &mut i64) -> Result<()> {
        let rows=self.db.query("DELETE FROM attachment_uploads WHERE file_id IS NULL AND expires<=? RETURNING received",json!([self.now]))?;
        *cost += removal_cost(&rows)?;
        Ok(())
    }
}

pub(super) fn removal_cost(rows: &[V]) -> Result<i64> {
    rows.iter().try_fold(0, |total, row| {
        Ok(total + 6 + (number(&row["received"])? + PART - 1) / PART)
    })
}
