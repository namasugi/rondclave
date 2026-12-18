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
    Owner,
    Control,
    Sessions,
    Group(Vec<Change>),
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

    pub fn signal(&self, sub: &Subscriber, change: &Change, owner_only: bool) -> Signal {
        if let Change::Group(changes)=change {
            return changes.iter().map(|part| self.signal(sub,part,owner_only))
                .max_by_key(|s| match s { Signal::Skip=>0,Signal::Refresh=>1,Signal::Close=>2 })
                .unwrap_or(Signal::Skip);
        }
        let id = sub.viewer.as_str();
        if !eq(
            &sub.seal,
            &sign(self.owner_hash, json!(["subscribe", id, sub.key])),
        ) || (owner_only && id != OWNER)
            || self.session_by_key(&sub.key, false).as_deref().ok() != Some(id)
        {
            // A close triggered by a private post would itself disclose activity
            // to a stale browser. Retire dead sockets on session changes only.
            return match change {
                Change::Sessions => Signal::Close,
                Change::Access(who) if who == id => Signal::Close,
                _ => Signal::Skip,
            };
        }
        let visible = match change {
            Change::Audience(viewers) => viewers.iter().any(|v| v == id),
            Change::OwnRoom(who, _) => who == id,
            Change::Room(room) => self.room_access(id, room, false).is_ok(),
            Change::RoomLifecycle(room, viewers) => id==OWNER || viewers.iter().any(|v|v==id) || self.room_access(id,room,false).is_ok(),
            // Reactions to posts before an invitation are not visible either.
            Change::Message(seq) => self.message_access(id, *seq, false).is_ok(),
            Change::Reads(seqs) => self.authored_visible(id, seqs),
            Change::Profile(who) => self.profile_access(id, who).is_ok(),
            Change::Access(who) => id == OWNER || who == id,
            Change::Owner => id == OWNER,
            Change::Control => true,
            Change::Sessions | Change::Group(_) => false,
        };
        if visible {
            Signal::Refresh
        } else {
            Signal::Skip
        }
    }
}
