//! The target of an avatar change is always the authenticated principal.
use super::*;
use base64::{engine::general_purpose::STANDARD, Engine};

const MAX_BYTES: usize = 128 * 1024;
const MAX_EDGE: u32 = 512;
pub(super) const MAX_ENCODED: usize = MAX_BYTES.div_ceil(3) * 4;
const TOO_BIG: Fault = Fault("TOO_LONG", "Avatar must fit in 128 KiB");
const BAD_IMAGE: Fault = Fault(
    "INVALID_INPUT",
    "Use a still PNG, JPEG or WebP image up to 512 by 512 pixels",
);

fn version(mime: &str, encoded: &str) -> Result<String> {
    if encoded.len() > MAX_ENCODED {
        return Err(TOO_BIG);
    }
    let data = STANDARD.decode(encoded).map_err(|_| BAD_IMAGE)?;
    if data.len() > MAX_BYTES {
        return Err(TOO_BIG);
    }
    if images::still(&data, mime, MAX_EDGE).is_none() {
        return Err(BAD_IMAGE);
    }
    Ok(hex(&Sha256::digest(&data)))
}

impl Call<'_> {
    pub(super) fn avatar(&self, viewer: &str, a: &V) -> Result<V> {
        let id = text(a, "id", 48)?;
        if viewer != OWNER && id != viewer && id != OWNER {
            self.db.one(
                "SELECT 1 FROM room_access mine JOIN room_access theirs
                ON theirs.room_id=mine.room_id WHERE mine.viewer=? AND theirs.viewer=? LIMIT 1",
                json!([viewer, id]),
            )?;
        }
        self.db.one(
            "SELECT i.id,a.avatar_version,a.mime,a.data_base64 FROM avatars a
             JOIN identities i ON i.id=a.identity_id WHERE i.id=? AND i.disabled=0",
            json!([id]),
        )
    }

    pub(super) fn set_avatar(&self, id: &str, a: &V, state: &V, cost: &mut i64) -> Result<V> {
        // Reject, rather than silently ignore, even an attempted self-ID override.
        if a.as_object()
            .ok_or(INVALID)?
            .keys()
            .any(|k| !matches!(k.as_str(), "mime" | "data_base64" | "clear" | "epoch"))
        {
            return Err(INVALID);
        }
        self.check_write(id, a, state)?;
        let current = self.db.one(
            "SELECT a.avatar_version FROM identities i LEFT JOIN avatars a ON a.identity_id=i.id WHERE i.id=?",
            json!([id]),
        )?;
        let result = if let Some(clear) = a.get("clear") {
            if clear != true || a.get("mime").is_some() || a.get("data_base64").is_some() {
                return Err(INVALID);
            }
            if !current["avatar_version"].is_null() {
                self.db
                    .run("DELETE FROM avatars WHERE identity_id=?", json!([id]))?;
                *cost = 1;
            }
            V::Null
        } else {
            let mime = a["mime"].as_str().ok_or(BAD_IMAGE)?;
            let data = a["data_base64"].as_str().ok_or(BAD_IMAGE)?;
            let digest = version(mime, data)?;
            if current["avatar_version"] != digest {
                self.db.run(
                    "INSERT INTO avatars(identity_id,avatar_version,mime,data_base64) VALUES(?,?,?,?)
                     ON CONFLICT(identity_id) DO UPDATE SET avatar_version=excluded.avatar_version,
                     mime=excluded.mime,data_base64=excluded.data_base64",
                    json!([id,digest,mime,data]),
                )?;
                *cost = 1;
            }
            V::String(digest)
        };
        Ok(json!({"id":id,"avatar_version":result}))
    }
}
