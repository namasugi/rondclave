//! First-party native streaming response. Buffer only committed change
//! references. The writer checks the current session, selected room and
//! ACL just before formatting a frame, not when a ref enters the queue.
use super::{native, reject, Hub, Reply, Request, Shared};
use rondclave::{
    live::{BrowserDelivery, BrowserDelta, BrowserSubscriber, Change},
    DB,
};
use serde_json::{json, Value};
use std::{
    io::{self, Read, Write},
    sync::{
        atomic::{AtomicU8, AtomicUsize, Ordering},
        mpsc::{sync_channel, Receiver, RecvTimeoutError, SyncSender, TrySendError},
        Arc, Mutex,
    },
    thread,
    time::Duration,
};

struct Peer {
    id: usize,
    subscriber: Arc<BrowserSubscriber>,
    fence: Arc<AtomicU8>,
    events: SyncSender<Change>,
}

#[derive(Clone, Default)]
pub struct BrowserStreams(Arc<Mutex<Vec<Peer>>>);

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
        let mut frame=json!({"type":kind,"cursor":self.cursor,"room":sub.room,"value":value});
        if matches!(kind,"snapshot"|"delta") {
            frame["release"]=serde_json::from_str(crate::web_release()).expect("build release");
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

fn serve(
    req: Request,
    state: Arc<Shared>,
    rx: Receiver<Change>,
    fence: Arc<AtomicU8>,
    sub: Arc<BrowserSubscriber>,
    watch: Option<Value>,
) -> io::Result<()> {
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
    loop {
        let input = rx.recv_timeout(Duration::from_secs(15));
        let state_bits = fence.load(Ordering::Acquire);
        if state_bits != 0 {
            if state_bits & SESSION != 0 {
                wire.frame("session", &sub, Value::Null)?;
            } else if state_bits & RESET != 0 {
                wire.frame("reset", &sub, Value::Null)?;
            }
            break;
        }
        match input {
            Ok(change) => {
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
            }
            Err(RecvTimeoutError::Timeout) => wire.chunk("data: rclv-delta-pong/v3\n\n")?,
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
    wire.chunk("")
}

impl BrowserStreams {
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
                .any(|k| !matches!(k.as_str(), "room" | "watch"))
            || (!input["room"].is_null() && !input["room"].is_string())
            || input.get("watch").is_some_and(|w| !w.is_object())
        {
            return reject(req, 400, "INVALID_INPUT");
        }
        let (tx, rx) = sync_channel(32);
        let fence = Arc::new(AtomicU8::new(0));
        let register = || {
            let hub = state.hub.lock().map_err(|_| DB)?;
            let sub = hub
                .observer(native::now()?)
                .subscribe_browser_fetch(token, input["room"].as_str())?;
            let mut peers = self.0.lock().map_err(|_| DB)?;
            if peers.len() >= 32
                || peers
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
            peers.push(Peer {
                id,
                subscriber: sub.clone(),
                fence: fence.clone(),
                events: tx,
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
                let _ = serve(req, state, rx, fence, sub, watch);
                streams.remove(id);
            })
            .is_err()
        {
            self.remove(id);
        }
    }

    fn remove(&self, id: usize) {
        if let Ok(mut peers) = self.0.lock() {
            peers.retain(|p| p.id != id);
        }
    }

    pub fn publish(&self, hub: &Hub, reply: &Reply) {
        let Some(change) = reply.change.as_ref() else {
            return;
        };
        let (Ok(now), Ok(mut peers)) = (native::now(), self.0.lock()) else {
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
        peers.retain(|p| {
            parts.iter().all(|change| {
                match observer.browser_delivery(&p.subscriber, change, false) {
                    BrowserDelivery::Skip => return true,
                    BrowserDelivery::Close => {
                        p.fence.fetch_or(SESSION, Ordering::Release);
                        false
                    }
                    BrowserDelivery::Reset => {
                        p.fence.fetch_or(RESET, Ordering::Release);
                        false
                    }
                    BrowserDelivery::Refresh => match p.events.try_send(change.clone()) {
                        Ok(()) => true,
                        Err(TrySendError::Full(_) | TrySendError::Disconnected(_)) => {
                            p.fence.fetch_or(OVERFLOW, Ordering::Release);
                            false
                        }
                    },
                }
            })
        });
        // Removing wakes the reader (sender is dropped) even if its queue
        // is empty. A terminal marker wins over an already queued change.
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
}
