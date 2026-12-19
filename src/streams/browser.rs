//! First-party native streaming response. Buffer only committed change
//! references. The writer checks the current session, selected room and
//! ACL just before formatting a frame, not when a ref enters the queue.
use super::{native, reject, Hub, Reply, Request, Shared};
use rondclave::{
    live::{BrowserDelivery, BrowserDelta, BrowserSubscriber, Change, PresenceEvent},
    DB,
};
use serde_json::{json, Value};
use std::{
    collections::{HashMap, VecDeque},
    io::{self, Read, Write},
    sync::{
        atomic::{AtomicU8, AtomicUsize, Ordering},
        Arc, Condvar, Mutex,
    },
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const MAX_PRESENCE_PER_ROOM: usize = 16;
const PRESENCE_DEDUP_MS: i64 = 1500;

#[derive(Clone)]
struct PresenceEntry {
    id: String,
    role: String,
    display_name: String,
    handle: String,
    agent_type: Option<String>,
    state: String,
    expires_ms: i64,
    updated_ms: i64,
}

#[derive(Default)]
struct PeerMailbox {
    changes: VecDeque<Change>,
    presence: Option<Value>,
}

fn next_mailbox_item(mailbox: &mut PeerMailbox) -> (Option<Change>, Option<Value>) {
    let change = mailbox.changes.pop_front();
    let presence = if change.is_none() {
        mailbox.presence.take()
    } else {
        None
    };
    (change, presence)
}

struct PeerNotify {
    mailbox: Mutex<PeerMailbox>,
    cvar: Condvar,
}

struct Peer {
    id: usize,
    subscriber: Arc<BrowserSubscriber>,
    fence: Arc<AtomicU8>,
    notify: Arc<PeerNotify>,
    presence: bool,
}

#[derive(Default)]
struct StreamState {
    peers: Vec<Peer>,
    presence: HashMap<String, Vec<PresenceEntry>>,
    last_broadcast: HashMap<(String, String), i64>,
}

#[derive(Clone, Default)]
pub struct BrowserStreams(Arc<Mutex<StreamState>>);

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

fn prune_presence(state: &mut StreamState, now: i64) {
    state.presence.retain(|_, entries| {
        entries.retain(|e| e.expires_ms > now);
        !entries.is_empty()
    });
    state
        .last_broadcast
        .retain(|_, ts| now - *ts < PRESENCE_DEDUP_MS * 4);
}

fn build_presence_frame(entries: &[PresenceEntry], room: &str, viewer: &str, now: i64) -> Value {
    let items: Vec<Value> = entries
        .iter()
        .filter(|e| e.expires_ms > now && e.id != viewer)
        .map(|e| {
            let mut obj = json!({
                "id": e.id,
                "role": e.role,
                "display_name": e.display_name,
                "handle": e.handle,
                "state": e.state,
                "ttl_ms": (e.expires_ms - now).max(1),
            });
            if let Some(ref at) = e.agent_type {
                obj["agent_type"] = json!(at);
            }
            obj
        })
        .collect();
    json!({"type": "presence", "room": room, "items": items})
}

fn apply_presence_event(state: &mut StreamState, ev: &PresenceEvent, now: i64) -> Vec<String> {
    prune_presence(state, now);
    match ev {
        PresenceEvent::Set {
            room_id,
            actor_id,
            role,
            display_name,
            handle,
            agent_type,
            state: pstate,
            ttl_ms,
        } => {
            let key = (room_id.clone(), actor_id.clone());
            let entries = state.presence.entry(room_id.clone()).or_default();
            let deduped = state
                .last_broadcast
                .get(&key)
                .is_some_and(|ts| now - *ts < PRESENCE_DEDUP_MS);
            if let Some(existing) = entries.iter_mut().find(|e| e.id == *actor_id) {
                existing.role.clone_from(role);
                existing.display_name.clone_from(display_name);
                existing.handle.clone_from(handle);
                existing.agent_type.clone_from(agent_type);
                existing.state.clone_from(pstate);
                existing.expires_ms = now + *ttl_ms;
                existing.updated_ms = now;
            } else {
                if entries.len() >= MAX_PRESENCE_PER_ROOM {
                    if let Some((idx, _)) = entries
                        .iter()
                        .enumerate()
                        .min_by_key(|(_, e)| e.updated_ms)
                    {
                        entries.remove(idx);
                    }
                }
                entries.push(PresenceEntry {
                    id: actor_id.clone(),
                    role: role.clone(),
                    display_name: display_name.clone(),
                    handle: handle.clone(),
                    agent_type: agent_type.clone(),
                    state: pstate.clone(),
                    expires_ms: now + *ttl_ms,
                    updated_ms: now,
                });
            }
            if deduped {
                Vec::new()
            } else {
                state.last_broadcast.insert(key, now);
                vec![room_id.clone()]
            }
        }
        PresenceEvent::Clear { room_id, actor_id } => {
            let mut affected = Vec::new();
            if let Some(room) = room_id {
                state
                    .last_broadcast
                    .remove(&(room.clone(), actor_id.clone()));
                if let Some(entries) = state.presence.get_mut(room) {
                    let before = entries.len();
                    entries.retain(|e| e.id != *actor_id);
                    if entries.len() != before {
                        affected.push(room.clone());
                    }
                    if entries.is_empty() {
                        state.presence.remove(room);
                    }
                }
            } else {
                state.last_broadcast.retain(|(_, a), _| a != actor_id);
                state.presence.retain(|room, entries| {
                    let before = entries.len();
                    entries.retain(|e| e.id != *actor_id);
                    if entries.len() != before {
                        affected.push(room.clone());
                    }
                    !entries.is_empty()
                });
            }
            affected
        }
        PresenceEvent::ClearRoom { room_id } => {
            state.last_broadcast.retain(|(r, _), _| r != room_id);
            if state.presence.remove(room_id).is_some() {
                vec![room_id.clone()]
            } else {
                Vec::new()
            }
        }
        PresenceEvent::ClearAgents => {
            let mut affected = Vec::new();
            state.presence.retain(|room, entries| {
                let before = entries.len();
                entries.retain(|e| e.role != "agent");
                if entries.len() != before {
                    affected.push(room.clone());
                }
                !entries.is_empty()
            });
            for room in &affected {
                state.last_broadcast.retain(|(r, _), _| r != room);
            }
            affected
        }
    }
}

struct Writer<W: Write> {
    wire: W,
    cursor: u64,
}
impl<W: Write> Writer<W> {
    fn chunk(&mut self, text: &str) -> io::Result<()> {
        write!(self.wire, "{:x}\r\n{}\r\n", text.len(), text)?;
        self.wire.flush()
    }
    fn frame(&mut self, kind: &str, sub: &BrowserSubscriber, value: Value) -> io::Result<()> {
        self.cursor += 1;
        let mut frame = json!({"type":kind,"cursor":self.cursor,"room":sub.room,"value":value});
        if matches!(kind, "snapshot" | "delta") {
            frame["release"] = serde_json::from_str(crate::web_release()).expect("build release");
        }
        self.chunk(&format!("data: {frame}\n\n"))
    }
}

const WRITING: u8 = 1;
const RESET: u8 = 2;
const SESSION: u8 = 4;
const OVERFLOW: u8 = 8;

struct WritePermit<'a>(&'a AtomicU8);
impl Drop for WritePermit<'_> {
    fn drop(&mut self) {
        self.0.fetch_and(!WRITING, Ordering::AcqRel);
    }
}
fn reserve(fence: &AtomicU8) -> Option<WritePermit<'_>> {
    fence
        .compare_exchange(0, WRITING, Ordering::AcqRel, Ordering::Acquire)
        .ok()?;
    Some(WritePermit(fence))
}

struct ServeArgs {
    state: Arc<Shared>,
    streams: BrowserStreams,
    notify: Arc<PeerNotify>,
    fence: Arc<AtomicU8>,
    sub: Arc<BrowserSubscriber>,
    watch: Option<Value>,
    presence_opted_in: bool,
}

fn serve(req: Request, args: ServeArgs) -> io::Result<()> {
    let ServeArgs {
        state,
        streams,
        notify,
        fence,
        sub,
        watch,
        presence_opted_in,
    } = args;
    let snapshot = (|| {
        let h = state.hub.lock().map_err(|_| DB)?;
        let snapshot =
            h.observer(native::now()?)
                .browser_stream_snapshot(&sub, watch.as_ref(), false)?;
        let permit = reserve(&fence).ok_or(rondclave::Fault(
            "ACCESS_CHANGED",
            "Refresh room permissions",
        ))?;
        Ok::<_, rondclave::Fault>((snapshot, permit))
    })();
    let (snapshot, permit) = match snapshot {
        Ok(data) => data,
        Err(e) => {
            reject(req, e.status(), e.0);
            return Ok(());
        }
    };
    let mut wire = Writer {
        wire: req.into_writer(),
        cursor: 0,
    };
    wire.wire.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n")?;
    wire.frame("snapshot", &sub, snapshot)?;
    drop(permit);
    if presence_opted_in {
        if let Some(ref room) = sub.room {
            if let Some(initial) = streams.initial_presence_frame(room, &sub.viewer) {
                wire.chunk(&format!("data: {initial}\n\n"))?;
            }
        }
    }
    loop {
        let (change, presence, timed_out) = {
            let Ok(mut guard) = notify.mailbox.lock() else {
                break;
            };
            let mut timed_out = false;
            if guard.changes.is_empty()
                && guard.presence.is_none()
                && fence.load(Ordering::Acquire) == 0
            {
                let (next, res) = match notify.cvar.wait_timeout(guard, Duration::from_secs(15)) {
                    Ok(pair) => pair,
                    Err(_) => break,
                };
                guard = next;
                timed_out = res.timed_out();
            }
            let (change, presence) = next_mailbox_item(&mut guard);
            (change, presence, timed_out)
        };
        let state_bits = fence.load(Ordering::Acquire);
        if state_bits != 0 {
            if state_bits & SESSION != 0 {
                wire.frame("session", &sub, Value::Null)?;
            } else if state_bits & RESET != 0 {
                wire.frame("reset", &sub, Value::Null)?;
            }
            break;
        }
        if let Some(change) = change {
            let frame = (|| {
                // A commit and its fence share this mutex with projection
                // and reservation. Never do network I/O under the mutex.
                // One frame already admitted before the commit may finish.
                let h = state.hub.lock().ok()?;
                let frame = h
                    .observer(native::now().ok()?)
                    .publish_browser(&sub, &change, false);
                let permit = if matches!(frame, BrowserDelta::Delta(_)) {
                    Some(reserve(&fence)?)
                } else {
                    None
                };
                Some((frame, permit))
            })();
            match frame {
                Some((BrowserDelta::Delta(payload), Some(_permit))) => {
                    wire.frame("delta", &sub, payload)?
                }
                Some((BrowserDelta::Skip, _)) => {}
                Some((BrowserDelta::Overflow, _)) => {
                    wire.frame("overflow", &sub, Value::Null)?;
                    break;
                }
                Some((BrowserDelta::Close, _)) => {
                    wire.frame("session", &sub, Value::Null)?;
                    break;
                }
                _ => {
                    let bits = fence.load(Ordering::Acquire);
                    if bits & SESSION != 0 {
                        wire.frame("session", &sub, Value::Null)?;
                    } else if bits & OVERFLOW == 0 {
                        wire.frame("reset", &sub, Value::Null)?;
                    }
                    break;
                }
            }
        } else if let Some(frame) = presence {
            wire.chunk(&format!("data: {frame}\n\n"))?;
        } else if timed_out {
            wire.chunk("data: rclv-delta-pong/v3\n\n")?;
        }
    }
    wire.chunk("")
}

impl BrowserStreams {
    fn initial_presence_frame(&self, room: &str, viewer: &str) -> Option<Value> {
        let now = now_ms();
        let mut st = self.0.lock().ok()?;
        prune_presence(&mut st, now);
        let entries = st.presence.get(room)?;
        let frame = build_presence_frame(entries, room, viewer, now);
        (!frame["items"].as_array()?.is_empty()).then_some(frame)
    }

    pub fn open(&self, mut req: Request, state: &Arc<Shared>, token: &str) {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let mut body = Vec::new();
        if req.as_reader().take(49153).read_to_end(&mut body).is_err() || body.len() > 49152 {
            return reject(req, 413, "TOO_LONG");
        }
        let Ok(input) = serde_json::from_slice::<Value>(&body) else {
            return reject(req, 400, "INVALID_INPUT");
        };
        let Some(fields) = input.as_object() else {
            return reject(req, 400, "INVALID_INPUT");
        };
        if !fields.contains_key("room")
            || fields
                .keys()
                .any(|k| !matches!(k.as_str(), "room" | "watch" | "presence"))
            || (!input["room"].is_null() && !input["room"].is_string())
            || input.get("watch").is_some_and(|w| !w.is_object())
            || input.get("presence").is_some_and(|p| !p.is_boolean())
        {
            return reject(req, 400, "INVALID_INPUT");
        }
        let presence_opted_in = input["presence"] == true;
        let notify = Arc::new(PeerNotify {
            mailbox: Mutex::new(PeerMailbox::default()),
            cvar: Condvar::new(),
        });
        let fence = Arc::new(AtomicU8::new(0));
        let register = || {
            let hub = state.hub.lock().map_err(|_| DB)?;
            let sub = hub
                .observer(native::now()?)
                .subscribe_browser_fetch(token, input["room"].as_str())?;
            let mut st = self.0.lock().map_err(|_| DB)?;
            if st.peers.len() >= 32
                || st
                    .peers
                    .iter()
                    .filter(|s| s.subscriber.viewer == sub.viewer)
                    .count()
                    >= 4
            {
                return Err(rondclave::Fault("RATE_LIMITED", "Too many streams"));
            }
            if sub.room.is_none() && input.get("watch").is_some() {
                return Err(rondclave::Fault(
                    "INVALID_INPUT",
                    "Check fields and lengths",
                ));
            }
            let sub = Arc::new(sub);
            st.peers.push(Peer {
                id,
                subscriber: sub.clone(),
                fence: fence.clone(),
                notify: notify.clone(),
                presence: presence_opted_in,
            });
            Ok(sub)
        };
        let sub = match register() {
            Ok(sub) => sub,
            Err(e) => return reject(req, e.status(), e.0),
        };
        let streams = self.clone();
        let state = state.clone();
        let watch = input.get("watch").cloned();
        if thread::Builder::new()
            .spawn(move || {
                let _ = serve(
                    req,
                    ServeArgs {
                        state,
                        streams: streams.clone(),
                        notify,
                        fence,
                        sub,
                        watch,
                        presence_opted_in,
                    },
                );
                streams.remove(id);
            })
            .is_err()
        {
            self.remove(id);
        }
    }

    fn remove(&self, id: usize) {
        if let Ok(mut st) = self.0.lock() {
            st.peers.retain(|p| p.id != id);
        }
    }

    pub fn publish(&self, hub: &Hub, reply: &Reply) {
        let Some(change) = reply.change.as_ref() else {
            return;
        };
        let (Ok(now), Ok(mut st)) = (native::now(), self.0.lock()) else {
            return;
        };
        let parts = if let Change::Group(parts) = change {
            parts.as_slice()
        } else {
            std::slice::from_ref(change)
        };
        let observer = hub.observer(now);
        // Only already authorized metadata crosses this queue; the writer
        // rechecks before each delivery and discards everything on overflow.
        st.peers.retain(|p| {
            parts.iter().all(|change| {
                match observer.browser_delivery(&p.subscriber, change, false) {
                    BrowserDelivery::Skip => true,
                    BrowserDelivery::Close => {
                        p.fence.fetch_or(SESSION, Ordering::Release);
                        let _g = p.notify.mailbox.lock();
                        p.notify.cvar.notify_one();
                        false
                    }
                    BrowserDelivery::Reset => {
                        p.fence.fetch_or(RESET, Ordering::Release);
                        let _g = p.notify.mailbox.lock();
                        p.notify.cvar.notify_one();
                        false
                    }
                    BrowserDelivery::Refresh => {
                        let Ok(mut box_) = p.notify.mailbox.lock() else {
                            return false;
                        };
                        if box_.changes.len() >= 32 {
                            p.fence.fetch_or(OVERFLOW, Ordering::Release);
                            p.notify.cvar.notify_one();
                            false
                        } else {
                            box_.changes.push_back(change.clone());
                            p.notify.cvar.notify_one();
                            true
                        }
                    }
                }
            })
        });
    }

    pub fn publish_presence(&self, hub: &Hub, reply: &Reply) {
        if std::env::var("RCLV_BROWSER_DELTA").as_deref() != Ok("1") {
            return;
        }
        let Some(ev) = reply.presence.as_ref() else {
            return;
        };
        let now = now_ms();
        let (Ok(unix_now), Ok(mut st)) = (native::now(), self.0.lock()) else {
            return;
        };
        let rooms = apply_presence_event(&mut st, ev, now);
        if rooms.is_empty() {
            return;
        }
        let observer = hub.observer(unix_now);
        for room in rooms {
            let matching: Vec<&Peer> = st
                .peers
                .iter()
                .filter(|p| p.presence && p.subscriber.room.as_deref() == Some(room.as_str()))
                .collect();
            if matching.is_empty() {
                continue;
            }
            let subs: Vec<BrowserSubscriber> =
                matching.iter().map(|p| (*p.subscriber).clone()).collect();
            let allowed = observer.authorize_presence(&subs, &room, false);
            let entries = st.presence.get(&room).map(Vec::as_slice).unwrap_or(&[]);
            for (p, ok) in matching.into_iter().zip(allowed) {
                if !ok {
                    continue;
                }
                let frame = build_presence_frame(entries, &room, &p.subscriber.viewer, now);
                if let Ok(mut box_) = p.notify.mailbox.lock() {
                    box_.presence = Some(frame);
                    p.notify.cvar.notify_one();
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_write_admission_fences_one_in_flight_frame_not_the_next() {
        let fence = AtomicU8::new(0);
        let first = reserve(&fence).unwrap();
        assert!(reserve(&fence).is_none());
        fence.fetch_or(RESET, Ordering::Release);
        // The first was admitted under ACL lock before commit. Releasing
        // it cannot erase the revocation or admit a queued frame.
        drop(first);
        assert_eq!(fence.load(Ordering::Acquire), RESET);
        assert!(reserve(&fence).is_none());
        let fence = AtomicU8::new(SESSION);
        assert!(reserve(&fence).is_none());
    }

    #[test]
    fn mailbox_preserves_presence_when_change_and_presence_arrive_together() {
        let mut mailbox = PeerMailbox::default();
        mailbox.changes.push_back(Change::Control);
        mailbox.presence = Some(json!({"type": "presence", "room": "r", "items": []}));

        let (change1, pres1) = next_mailbox_item(&mut mailbox);
        assert!(matches!(change1, Some(Change::Control)));
        assert!(pres1.is_none());

        let (change2, pres2) = next_mailbox_item(&mut mailbox);
        assert!(change2.is_none());
        assert_eq!(
            pres2,
            Some(json!({"type": "presence", "room": "r", "items": []}))
        );
    }

    #[test]
    fn presence_dedup_enforces_1500ms_interval_across_state_changes_but_clears_immediately() {
        let mut state = StreamState::default();
        let ev = |pstate: &str| PresenceEvent::Set {
            room_id: "r1".into(),
            actor_id: "bot".into(),
            role: "agent".into(),
            display_name: "Bot".into(),
            handle: "bot".into(),
            agent_type: Some("codex".into()),
            state: pstate.into(),
            ttl_ms: 45_000,
        };
        assert_eq!(apply_presence_event(&mut state, &ev("thinking"), 10_000), vec!["r1"]);
        // Alternating thinking -> working within 1500ms must be deduped.
        assert!(apply_presence_event(&mut state, &ev("working"), 10_500).is_empty());
        assert_eq!(state.presence["r1"][0].state, "working");
        // After >= 1500ms interval expires, Set broadcasts again.
        assert_eq!(apply_presence_event(&mut state, &ev("working"), 11_500), vec!["r1"]);
        // Clear within < 1500ms broadcasts immediately and resets the interval.
        assert_eq!(
            apply_presence_event(
                &mut state,
                &PresenceEvent::Clear {
                    room_id: Some("r1".into()),
                    actor_id: "bot".into(),
                },
                11_600
            ),
            vec!["r1"]
        );
        assert_eq!(apply_presence_event(&mut state, &ev("thinking"), 11_700), vec!["r1"]);
    }
}
