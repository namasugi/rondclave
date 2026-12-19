//! Additive chat extensions. The SQL schema separates attachment bodies from
//! every list/read path and keeps the reaction snapshot outside the append log.
use super::*;
use base64::{engine::general_purpose::STANDARD, Engine};

// Exact, fully-qualified sequences shared with the web picker. Do not accept
// arbitrary strings of emoji code points (e.g. two flags or a dangling ZWJ).
const EMOJI_JSON: &str = include_str!("../web/vendor/emoji-18.json");
fn is_supported_emoji(emoji: &str) -> bool {
    if emoji.is_empty()
        || emoji
            .bytes()
            .any(|b| matches!(b, b'"' | b'\\' | b'[' | b']' | b','))
    {
        return false;
    }
    let mut needle = String::with_capacity(emoji.len() + 2);
    needle.push('"');
    needle.push_str(emoji);
    needle.push('"');
    EMOJI_JSON.contains(&needle)
}
pub(crate) const MAX_EMOJI_LEN: usize = 10;
const MAX_FILES: usize = 4;
const MAX_BYTES: usize = 1024 * 1024;
const MAX_MENTIONS: usize = 16;
// A separate per-file allowance, in addition to the combined originals budget.
const THUMB_BYTES: usize = 32 * 1024;
pub(super) const THUMB_ENCODED: usize = THUMB_BYTES.div_ceil(3) * 4;
const THUMB_SIZE: Fault = Fault("TOO_LONG", "Use at most 32 KiB per thumbnail");
const BAD_THUMB: Fault = Fault(
    "INVALID_INPUT",
    "Use a still PNG, JPEG or WebP thumbnail up to 256 by 256 pixels on an image",
);
const MAX_REACTIONS: usize = 96;
const MAX_REACTION_BYTES: usize = 56 * 1024;
const TOO_BIG: Fault = Fault("TOO_LONG", "Use up to four attachments, 1 MiB combined");
const INVALID_FILE: Fault = Fault(
    "INVALID_INPUT",
    "Invalid attachment name, media type, or base64 content",
);

fn optional_list<'a>(a: &'a V, k: &str) -> Result<&'a [V]> {
    match a.get(k) {
        None => Ok(&[]),
        Some(V::Array(v)) => Ok(v),
        _ => Err(INVALID),
    }
}
pub(super) fn list_json(v: &V) -> Result<V> {
    if v.is_null() {
        return Ok(json!([]));
    }
    let list: V = serde_json::from_str(v.as_str().ok_or(DB)?).map_err(|_| DB)?;
    if list.is_array() {
        Ok(list)
    } else {
        Err(DB)
    }
}

fn mime(file: &V) -> Result<String> {
    let raw = match file.get("mime") {
        None => "",
        Some(v) => v.as_str().ok_or(INVALID_FILE)?,
    };
    let lower = raw.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return Ok("application/octet-stream".into());
    }
    if lower.len() > 127 || raw.chars().any(char::is_control) {
        return Err(INVALID_FILE);
    }
    let valid = |s: &str| {
        !s.is_empty()
            && s.bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"!#$&^_.+-".contains(&c))
    };
    if !lower
        .split_once('/')
        .is_some_and(|(t, sub)| valid(t) && valid(sub))
    {
        return Err(INVALID_FILE);
    }
    Ok(if lower == "image/jpg" {
        "image/jpeg".into()
    } else {
        lower
    })
}
struct FileBodies<'a> {
    original: &'a str,
    upload: Option<&'a str>,
    thumbnail: Option<&'a str>,
}

fn thumbnail<'a>(input: &'a V, previewable: bool, meta: &mut V) -> Result<Option<&'a str>> {
    let Some(thumb) = input.get("thumbnail") else {
        return Ok(None);
    };
    if !previewable || thumb.as_object().map(|v| v.len()) != Some(2) {
        return Err(BAD_THUMB);
    }
    let mime = thumb["mime"].as_str().ok_or(BAD_THUMB)?;
    let encoded = thumb["data_base64"].as_str().ok_or(BAD_THUMB)?;
    if encoded.len() > THUMB_ENCODED {
        return Err(THUMB_SIZE);
    }
    let bytes = STANDARD.decode(encoded).map_err(|_| BAD_THUMB)?;
    if bytes.len() > THUMB_BYTES {
        return Err(THUMB_SIZE);
    }
    let (width, height) = images::still(&bytes, mime, 256).ok_or(BAD_THUMB)?;
    meta["thumbnail"] = json!({
        "mime":mime,"size":bytes.len(),"sha256":hex(&Sha256::digest(&bytes)),
        "width":width,"height":height
    });
    Ok(Some(encoded))
}

pub(super) struct Extra<'a> {
    pub quote: Option<i64>,
    pub mentions: Vec<&'a str>,
    pub metadata: Vec<V>,
    contents: Vec<FileBodies<'a>>,
}
impl<'a> Extra<'a> {
    pub fn parse(ctx: &Call, actor: &str, session: Option<&str>, a: &'a V) -> Result<Self> {
        let quote = if a["quote_of"].is_null() {
            None
        } else {
            Some(number(&a["quote_of"])?)
        };
        if quote.is_some() && !a["reply_to"].is_null() {
            return Err(Fault("INVALID_INPUT", "Choose a reply or a quote"));
        }
        let mut mentions = vec![];
        let list = optional_list(a, "mentions")?;
        if list.len() > MAX_MENTIONS {
            return Err(Fault("TOO_LONG", "At most 16 mentions"));
        }
        for item in list {
            let id = item.as_str().ok_or(INVALID)?;
            if id.is_empty() || id.len() > 48 || mentions.contains(&id) {
                return Err(INVALID);
            }
            mentions.push(id);
        }
        let files = optional_list(a, "attachments")?;
        if files.len() > MAX_FILES {
            return Err(Fault("TOO_LONG", "Use up to four attachments"));
        }
        let mut metadata = vec![];
        let mut contents = vec![];
        let mut remaining = MAX_BYTES;
        let mut total = 0;
        for (slot, file) in files.iter().enumerate() {
            let name = text(file, "name", 180)?;
            if name.trim() == "."
                || name.trim() == ".."
                || name.chars().any(|c| {
                    c.is_control()
                        || matches!(c,'/'|'\\'|'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
                })
            {
                return Err(INVALID_FILE);
            }
            let mut mime = mime(file)?;
            let upload = file
                .get("upload_id")
                .map(|_| text(file, "upload_id", 64))
                .transpose()?;
            let (encoded, size, sha, previewable) = if let Some(id) = upload {
                if file.get("data_base64").is_some() {
                    return Err(INVALID_FILE);
                }
                let staged = ctx.staged(actor, session.ok_or(FORBIDDEN)?, a, slot, id)?;
                if file["sha256"] != staged["sha256"] {
                    return Err(CONFLICT);
                }
                (
                    "",
                    number(&staged["size"])?,
                    staged["sha256"].clone(),
                    staged["raster"] == mime,
                )
            } else {
                let encoded = file["data_base64"].as_str().ok_or(INVALID_FILE)?;
                if encoded.is_empty() {
                    return Err(INVALID_FILE);
                }
                if encoded.len() > remaining.div_ceil(3) * 4 {
                    return Err(TOO_BIG);
                }
                let bytes = STANDARD.decode(encoded).map_err(|_| INVALID_FILE)?;
                remaining = remaining.checked_sub(bytes.len()).ok_or(TOO_BIG)?;
                let previewable = images::raster(&bytes, 8192) == Some(mime.as_str());
                (
                    encoded,
                    bytes.len() as i64,
                    json!(hex(&Sha256::digest(&bytes))),
                    previewable,
                )
            };
            total += size;
            if total > uploads::TOTAL {
                return Err(uploads::TOO_BIG);
            }
            if !previewable && mime.starts_with("image/") {
                mime = "application/octet-stream".into()
            }
            let mut meta =
                json!({"name":name,"mime":mime,"size":size,"sha256":sha,"previewable":previewable});
            if upload.is_some() {
                meta["part_bytes"] = json!(uploads::PART);
            }
            let thumb = thumbnail(file, previewable, &mut meta)?;
            metadata.push(meta);
            contents.push(FileBodies {
                original: encoded,
                upload,
                thumbnail: thumb,
            });
        }
        Ok(Self {
            quote,
            mentions,
            metadata,
            contents,
        })
    }
    pub fn matches(&self, old: &V) -> Result<bool> {
        let mentions = list_json(&old["mentions_json"])?;
        let files = list_json(&old["files_json"])?;
        let files = files.as_array().ok_or(DB)?;
        Ok(old["quote_of"] == json!(self.quote)
            && mentions == json!(self.mentions)
            && files.len() == self.metadata.len()
            && files.iter().zip(&self.metadata).all(|(old, new)| {
                ["name", "mime", "size", "sha256", "thumbnail"]
                    .iter()
                    .all(|k| old[*k] == new[*k])
            }))
    }
    pub fn check_mentions(&self, db: &dyn Store, room: &str) -> Result<()> {
        if self.mentions.is_empty() {
            return Ok(());
        }
        let encoded = serde_json::to_string(&self.mentions).map_err(|_| DB)?;
        let n = number(
            &db.one(
                "SELECT COUNT(*) AS n FROM json_each(?) j
                 JOIN room_access a ON a.viewer=j.value AND a.room_id=?",
                json!([encoded, room]),
            )?["n"],
        )?;
        if n != self.mentions.len() as i64 {
            return Err(NOT_FOUND);
        }
        Ok(())
    }
    pub fn save(mut self, ctx: &Call, seq: i64, cost: &mut i64) -> Result<()> {
        if self.quote.is_none() && self.mentions.is_empty() && self.metadata.is_empty() {
            return Ok(());
        }
        for (i, (file, data)) in self.metadata.iter_mut().zip(self.contents).enumerate() {
            let id = hash(&format!("{}:{seq}:{i}", ctx.random));
            file["id"] = json!(id);
            ctx.db.run(
                "INSERT INTO attachment_data(id,message_seq,data_base64) VALUES(?,?,?)",
                json!([id, seq, data.original]),
            )?;
            *cost += 3;
            if let Some(upload) = data.upload {
                ctx.db.one(
                    "UPDATE attachment_uploads SET file_id=?,session_hash=NULL,expires=NULL
                    WHERE id=? AND file_id IS NULL AND expires>? RETURNING id",
                    json!([id, upload, ctx.now]),
                )?;
                *cost += 4;
            }
            if let Some(thumb) = data.thumbnail {
                ctx.db.run(
                    "INSERT INTO attachment_thumbnails(id,message_seq,data_base64) VALUES(?,?,?)",
                    json!([id, seq, thumb]),
                )?;
                *cost += 2;
            }
        }
        ctx.db.run(
            "INSERT INTO message_features(seq,quote_of,mentions_json,files_json) VALUES(?,?,?,?)",
            json!([
                seq,
                self.quote,
                json!(self.mentions).to_string(),
                V::Array(self.metadata).to_string()
            ]),
        )?;
        *cost += 1;
        if !self.mentions.is_empty() {
            for target in &self.mentions {
                ctx.db.run(
                    "INSERT OR IGNORE INTO message_mentions(target_id,seq) VALUES(?,?)",
                    json!([target, seq]),
                )?;
            }
            *cost += self.mentions.len() as i64;
            let snapshots = ctx.db.query(
                "INSERT INTO message_handles(seq,handles_json)
                 SELECT ?,json_group_object(identity_id,handle) FROM user_handles
                 WHERE active=1 AND identity_id IN (SELECT value FROM json_each(?))
                 HAVING count(*)>0 RETURNING seq",
                json!([seq, json!(self.mentions).to_string()]),
            )?;
            *cost += snapshots.len() as i64;
        }
        Ok(())
    }
}

impl Call<'_> {
    pub(super) fn attachment(&self, viewer: &str, a: &V, browser: bool) -> Result<V> {
        let id = text(a, "id", 64)?;
        // Never fetch the large original to fulfill a thumbnail request.
        let thumbnail = match a.get("variant").map(V::as_str) {
            None | Some(Some("original")) => false,
            Some(Some("thumbnail")) => true,
            _ => return Err(INVALID),
        };
        // For a verified cache entry re-check the exact authorized row but
        // keep its large immutable payload entirely on the SQL side.
        let check = browser && a["cache"]["revision"].is_string();
        let sql = if thumbnail {
            "SELECT CASE WHEN ?=0 THEN d.data_base64 END AS data_base64,x.files_json FROM attachment_thumbnails d
             JOIN message_features x ON x.seq=d.message_seq JOIN messages m ON m.seq=d.message_seq
             JOIN room_access a ON a.room_id=m.room_id AND m.seq>a.since_seq WHERE d.id=? AND a.viewer=? AND m.kind='text'"
        } else {
            "SELECT CASE WHEN ?=0 THEN d.data_base64 END AS data_base64,x.files_json FROM attachment_data d
             JOIN message_features x ON x.seq=d.message_seq JOIN messages m ON m.seq=d.message_seq
             JOIN room_access a ON a.room_id=m.room_id AND m.seq>a.since_seq WHERE d.id=? AND a.viewer=? AND m.kind='text'"
        };
        let mut row = self.db.one(sql, json!([i64::from(check), id, viewer]))?;
        let files = list_json(&row["files_json"])?;
        let source = files
            .as_array()
            .ok_or(DB)?
            .iter()
            .find(|f| f["id"] == id)
            .ok_or(DB)?;
        let mut result = if thumbnail {
            let mut meta = source
                .get("thumbnail")
                .filter(|t| t.is_object())
                .ok_or(DB)?
                .clone();
            meta["id"] = json!(id);
            meta["name"] = source["name"].clone();
            meta["previewable"] = json!(true);
            meta
        } else {
            source.clone()
        };
        if check {
            if a["cache"]["revision"] != result["sha256"] {
                return Err(CONFLICT);
            }
            return Ok(json!({"not_modified":true,"id":id,"revision":result["sha256"]}));
        }
        // Never return a truncated original to a client expecting the
        // single-part response. A new request authorizes every part.
        if !thumbnail && result["part_bytes"] == uploads::PART {
            let part = number(&a["part"])
                .map_err(|_| Fault("INVALID_INPUT", "Send a zero-based part index"))?;
            if part > (number(&result["size"])? - 1) / uploads::PART {
                return Err(INVALID);
            }
            let mut chunk = self.db.one(
                "SELECT p.data_base64 FROM attachment_uploads u JOIN attachment_parts p
                ON u.id=p.upload_id WHERE u.file_id=? AND p.part=?",
                json!([id, part]),
            )?;
            result["part"] = json!(part);
            result["data_base64"] = chunk["data_base64"].take();
        } else {
            if a.get("part").is_some() {
                return Err(INVALID);
            }
            result["data_base64"] = row["data_base64"].take();
        }
        Ok(result)
    }
    fn reaction_row(&self, seq: i64) -> Result<V> {
        let row=self.db.one("SELECT m.seq,r.reactions_json FROM messages m LEFT JOIN message_reactions r ON r.seq=m.seq WHERE m.seq=? AND m.kind='text'",json!([seq]))?;
        Ok(json!({"seq":seq,"reactions":list_json(&row["reactions_json"])?}))
    }
    pub(super) fn reactions(&self, viewer: &str, a: &V) -> Result<V> {
        let seqs = a["seqs"].as_array().ok_or(INVALID)?;
        let deleted_only = a
            .get("deleted_only")
            .map_or(Ok(false), |v| v.as_bool().ok_or(INVALID))?;
        if seqs.len() > 100 {
            return Err(Fault("TOO_LONG", "At most 100 message ids"));
        }
        let mut ids = vec![];
        for n in seqs {
            let seq = number(n)?;
            if seq == 0 || ids.contains(&seq) {
                return Err(INVALID);
            }
            ids.push(seq);
        }
        let mut rows = vec![];
        let mut size = 2;
        // One bounded snapshot per message. No GROUP BY over participant rows on poll.
        let step = if deleted_only { 100 } else { 16 };
        let sql = if deleted_only {
            "SELECT m.seq,m.kind FROM messages m
             JOIN room_access a ON a.room_id=m.room_id AND m.seq>a.since_seq
             WHERE a.viewer=? AND m.seq IN (SELECT value FROM json_each(?))"
        } else {
            "SELECT m.seq,m.kind,r.reactions_json FROM messages m
             LEFT JOIN message_reactions r ON r.seq=m.seq
             JOIN room_access a ON a.room_id=m.room_id AND m.seq>a.since_seq
             WHERE a.viewer=? AND m.seq IN (SELECT value FROM json_each(?))"
        };
        for chunk in ids.chunks(step) {
            // Off-screen entries and quoted targets need only the marker.
            // Still authorize every requested seq, including live messages.
            let encoded = serde_json::to_string(chunk).map_err(|_| DB)?;
            let found = self.db.query(sql, json!([viewer, encoded]))?;
            for &seq in chunk {
                let row = found.iter().find(|r| r["seq"] == seq).ok_or(NOT_FOUND)?;
                let obj = if row["kind"] == "deleted" {
                    json!({"seq":seq,"deleted":true,"reactions":[]})
                } else if deleted_only {
                    continue;
                } else {
                    json!({"seq":seq,"reactions":list_json(&row["reactions_json"])?})
                };
                size += json_byte_len(&obj) + usize::from(!rows.is_empty());
                if size > super::chat::BYTE_LIMIT {
                    return Err(Fault("TOO_LONG", "Request fewer message ids"));
                }
                rows.push(obj);
            }
        }
        Ok(V::Array(rows))
    }
    pub(super) fn react(&self, id: &str, a: &V, state: &V, cost: &mut i64) -> Result<V> {
        let seq = number(&a["seq"])?;
        let emoji = text(a, "emoji", MAX_EMOJI_LEN)?;
        if !is_supported_emoji(emoji) {
            return Err(Fault("INVALID_INPUT", "Unsupported reaction"));
        }
        let active = a["active"].as_bool().ok_or(INVALID)?;
        self.message_access(id, seq, true)?;
        let mut result = self.reaction_row(seq)?;
        let groups = result["reactions"].as_array_mut().ok_or(DB)?;
        let group = groups.iter().position(|g| g["emoji"] == emoji);
        let pos = group.and_then(|index| {
            groups[index]["users"]
                .as_array()?
                .iter()
                .position(|user| user["id"] == id)
        });
        if active == pos.is_some() {
            return Ok(result);
        }
        self.check_write(id, a, state)?;
        if active {
            let total = groups
                .iter()
                .map(|g| g["users"].as_array().map_or(0, Vec::len))
                .sum::<usize>();
            if total >= MAX_REACTIONS {
                return Err(Fault("TOO_LONG", "Reaction capacity reached"));
            }
            let mut actor = self.db.one(
                "SELECT id,display_name,handle FROM public_profiles WHERE id=?",
                json!([id]),
            )?;
            // Preserve the address at the time of a reaction for former participants.
            if actor["handle"] == id {
                actor.as_object_mut().ok_or(DB)?.remove("handle");
            }
            if let Some(i) = group {
                let users = groups[i]["users"].as_array_mut().ok_or(DB)?;
                users.push(actor);
                let count = users.len();
                groups[i]["count"] = json!(count);
            } else {
                groups.push(json!({"emoji":emoji,"count":1,"users":[actor]}));
            }
        } else {
            let i = group.ok_or(DB)?;
            let users = groups[i]["users"].as_array_mut().ok_or(DB)?;
            users.remove(pos.ok_or(DB)?);
            let count = users.len();
            if count == 0 {
                groups.remove(i);
            } else {
                groups[i]["count"] = json!(count);
            }
        }
        let encoded = result["reactions"].to_string();
        if encoded.len() > MAX_REACTION_BYTES
            || (active && !self.reaction_fits(seq, encoded.len())?)
        {
            return Err(Fault("TOO_LONG", "Reaction snapshot too large"));
        }
        self.db.run("INSERT INTO message_reactions(seq,reactions_json) VALUES(?,?) ON CONFLICT(seq) DO UPDATE SET reactions_json=excluded.reactions_json",json!([seq,encoded]))?;
        *cost = 1;
        Ok(result)
    }
}

#[cfg(test)]
mod emoji_tests {
    use super::*;

    #[test]
    fn emoji_allowlist_matches_json_exactly() {
        let items: Vec<String> = serde_json::from_str(EMOJI_JSON).unwrap();
        assert_eq!(items.len(), 3963);
        for item in &items {
            assert!(is_supported_emoji(item), "missing emoji {item:?}");
        }
        for bad in ["", "\"", "\\", "👍\",\"👎", "[", "]", ",", "not-an-emoji"] {
            assert!(!is_supported_emoji(bad), "unexpected accept {bad:?}");
        }
    }
}
