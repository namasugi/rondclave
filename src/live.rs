//! Private transport metadata, never serialized to an API client. A room event
//! is observable even without its body, so the recipient check lives alongside
//! the normal read policy and runs *after* commit, not just at connection time.
use super::*;
use serde::{Deserialize, Serialize};

mod browser;
pub use browser::{BrowserDelivery, BrowserDelta, BrowserSubscriber};

#[derive(Clone, Serialize, Deserialize)]
pub enum Change {
    Room(String),
    RoomLifecycle(String, Vec<String>),
    Audience(Vec<String>),
    OwnRoom(String, String),
    Message(i64),
    Reads(Vec<i64>),
    Profile(String),
    Access(String),
    AgentDeleted(String),
    Owner,
    Control,
    Sessions,
    Group(Vec<Change>),
}

#[derive(Clone, Serialize, Deserialize, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum PresenceEvent {
    Set {
        room_id: String,
        actor_id: String,
        role: String,
        display_name: String,
        handle: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        agent_type: Option<String>,
        state: String,
        ttl_ms: i64,
    },
    Clear {
        room_id: Option<String>,
        actor_id: String,
    },
    ClearRoom { room_id: String },
    ClearAgents,
}

#[derive(Serialize, Deserialize)]
pub struct Subscriber {
    pub viewer: String,
    key: String,
    seal: String,
}

#[derive(Serialize, PartialEq, Debug)]
pub enum Signal {
    Refresh,
    Close,
    Skip,
}

impl Call<'_> {
    /// Hibernation attachments hold a signed session lookup key, never the
    /// raw cookie. Rotating the owner's signing secret invalidates the seal.
    pub fn subscribe(&self, token: &str, owner_only: bool) -> Result<Subscriber> {
        let (viewer, key) = self.hint_session(token)?;
        if owner_only && viewer != OWNER {
            return Err(FORBIDDEN);
        }
        let seal = sign(self.owner_hash, json!(["subscribe", viewer, key]));
        Ok(Subscriber { viewer, key, seal })
    }

    fn visible(&self, id: &str, change: &Change) -> bool {
        match change {
            Change::Audience(viewers) => viewers.iter().any(|v| v == id),
            Change::OwnRoom(who, _) => who == id,
            Change::Room(room) => self.room_access(id, room, false).is_ok(),
            Change::RoomLifecycle(room, viewers) => {
                id == OWNER
                    || viewers.iter().any(|v| v == id)
                    || self.room_access(id, room, false).is_ok()
            }
            // Reactions to posts before an invitation are not visible either.
            Change::Message(seq) => self.message_access(id, *seq, false).is_ok(),
            Change::Reads(seqs) => self.authored_visible(id, seqs),
            Change::Profile(who) => self.profile_access(id, who).is_ok(),
            Change::Access(who) => id == OWNER || who == id,
            Change::AgentDeleted(who) => {
                id == OWNER
                    || self
                        .db
                        .query(
                            "SELECT 1 FROM messages m
                             JOIN room_access a ON a.room_id=m.room_id AND m.seq>a.since_seq
                             WHERE a.viewer=?1 AND m.author_id=?2 AND m.kind<>'deleted' LIMIT 1",
                            json!([id, who]),
                        )
                        .is_ok_and(|rows| !rows.is_empty())
            }
            Change::Owner => id == OWNER,
            Change::Control => true,
            Change::Sessions | Change::Group(_) => false,
        }
    }

    pub fn signal(&self, sub: &Subscriber, change: &Change, owner_only: bool) -> Signal {
        self.signal_many(std::iter::once(sub), change, owner_only)
            .pop()
            .unwrap_or(Signal::Skip)
    }

    pub fn signal_many<'a>(
        &self,
        subs: impl IntoIterator<Item = &'a Subscriber>,
        change: &Change,
        owner_only: bool,
    ) -> Vec<Signal> {
        use std::collections::HashMap;
        let subs: Vec<&Subscriber> = subs.into_iter().collect();
        if subs.is_empty() {
            return Vec::new();
        }
        let mut sessions: HashMap<&str, Option<String>> = HashMap::new();
        let rank = |s: &Signal| match s {
            Signal::Skip => 0u8,
            Signal::Refresh => 1,
            Signal::Close => 2,
        };
        let mut evaluate = |part: &Change, out: &mut [Signal]| {
            let mut vis: HashMap<&str, bool> = HashMap::new();
            for (slot, sub) in out.iter_mut().zip(subs.iter()) {
                let id = sub.viewer.as_str();
                let valid = eq(
                    &sub.seal,
                    &sign(self.owner_hash, json!(["subscribe", id, sub.key])),
                ) && (!owner_only || id == OWNER)
                    && sessions
                        .entry(sub.key.as_str())
                        .or_insert_with(|| self.session_by_key(&sub.key, false).ok())
                        .as_deref()
                        == Some(id);
                let sig = if !valid {
                    // A close triggered by a private post would itself disclose activity
                    // to a stale browser. Retire dead sockets on session changes only.
                    match part {
                        Change::Sessions => Signal::Close,
                        Change::Access(who) if who == id => Signal::Close,
                        _ => Signal::Skip,
                    }
                } else if *vis.entry(id).or_insert_with(|| self.visible(id, part)) {
                    Signal::Refresh
                } else {
                    Signal::Skip
                };
                if rank(&sig) > rank(slot) {
                    *slot = sig;
                }
            }
        };
        fn walk(change: &Change, f: &mut impl FnMut(&Change)) {
            if let Change::Group(parts) = change {
                for part in parts {
                    walk(part, f);
                }
            } else {
                f(change);
            }
        }
        let mut out = Vec::with_capacity(subs.len());
        out.resize_with(subs.len(), || Signal::Skip);
        walk(change, &mut |part| evaluate(part, &mut out));
        out
    }
}
