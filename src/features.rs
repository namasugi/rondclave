//! Additive chat extensions. The SQL schema separates attachment bodies from
//! every list/read path and keeps the reaction snapshot outside the append log.
use super::*;
use base64::{engine::general_purpose::STANDARD, Engine};

// Exact, fully-qualified sequences shared with the web picker. Do not accept
// arbitrary strings of emoji code points (e.g. two flags or a dangling ZWJ).
const EMOJI: &[&str] = &include!("../web/vendor/emoji-18.json");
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
    pub fn parse(a: &'a V) -> Result<Self> {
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
            return Err(TOO_BIG);
        }
        let mut metadata = vec![];
        let mut contents = vec![];
        let mut remaining = MAX_BYTES;
        for file in files {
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
            if !previewable && mime.starts_with("image/") {
                mime = "application/octet-stream".into()
            }
            let sha = hex(&Sha256::digest(&bytes));
            let mut meta = json!({"name":name,"mime":mime,"size":bytes.len(),"sha256":sha,"previewable":previewable});
            let thumb = thumbnail(file, previewable, &mut meta)?;
            metadata.push(meta);
            contents.push(FileBodies {
                original: encoded,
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
        for id in &self.mentions {
            db.one(
                "SELECT viewer FROM room_access WHERE viewer=? AND room_id=?",
                json!([id, room]),
            )?;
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
        Ok(())
    }
}

impl Call<'_> {
    pub(super) fn attachment(&self, viewer: &str, a: &V) -> Result<V> {
        let id = text(a, "id", 64)?;
        // Never fetch the large original to fulfill a thumbnail request.
        let thumbnail = match a.get("variant").map(V::as_str) {
            None | Some(Some("original")) => false,
            Some(Some("thumbnail")) => true,
            _ => return Err(INVALID),
        };
        let sql = if thumbnail {
            "SELECT d.data_base64,x.files_json FROM attachment_thumbnails d
             JOIN message_features x ON x.seq=d.message_seq JOIN messages m ON m.seq=d.message_seq
             JOIN room_access a ON a.room_id=m.room_id AND m.seq>a.since_seq WHERE d.id=? AND a.viewer=? AND m.kind='text'"
        } else {
            "SELECT d.data_base64,x.files_json FROM attachment_data d
             JOIN message_features x ON x.seq=d.message_seq JOIN messages m ON m.seq=d.message_seq
             JOIN room_access a ON a.room_id=m.room_id AND m.seq>a.since_seq WHERE d.id=? AND a.viewer=? AND m.kind='text'"
        };
        let mut row = self.db.one(sql, json!([id, viewer]))?;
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
        result["data_base64"] = row["data_base64"].take();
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
        for chunk in ids.chunks(16) {
            let marks = vec!["?"; chunk.len()].join(",");
            // Off-screen entries and quoted targets need only the marker.
            // Still authorize every requested seq, including live messages.
            let source = if deleted_only {
                "SELECT m.seq,m.kind FROM messages m"
            } else {
                "SELECT m.seq,m.kind,r.reactions_json FROM messages m LEFT JOIN message_reactions r ON r.seq=m.seq"
            };
            let sql=format!("{source}
                JOIN room_access a ON a.room_id=m.room_id AND m.seq>a.since_seq WHERE a.viewer=? AND m.seq IN ({marks})");
            let mut args = vec![json!(viewer)];
            args.extend(chunk.iter().map(|seq| json!(seq)));
            let found = self.db.query(&sql, V::Array(args))?;
            for &seq in chunk {
                let row = found.iter().find(|r| r["seq"] == seq).ok_or(NOT_FOUND)?;
                let obj = if row["kind"] == "deleted" {
                    json!({"seq":seq,"deleted":true,"reactions":[]})
                } else if deleted_only {
                    continue;
                } else {
                    json!({"seq":seq,"reactions":list_json(&row["reactions_json"])?})
                };
                size += obj.to_string().len() + usize::from(!rows.is_empty());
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
        if EMOJI.binary_search(&emoji).is_err() {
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
            let actor = self.db.one(
                "SELECT id,display_name FROM identities WHERE id=?",
                json!([id]),
            )?;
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
