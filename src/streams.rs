//! Loopback event streams. Network I/O stays off the Hub mutex and the
//! request pool. A single pending invalidation is enough for a slow tab.
mod browser;
pub use browser::BrowserStreams;

use super::{native, reject, Hub, Reply, Request, Shared};
use rondclave::live::{Signal, Subscriber};
use std::{
    io::{self, Write},
    sync::{
        atomic::{AtomicUsize, Ordering},
        mpsc::{sync_channel, Receiver, RecvTimeoutError, SyncSender, TrySendError},
        Arc, Mutex,
    },
    thread,
    time::Duration,
};

struct Stream {
    id: usize,
    subscriber: Subscriber,
    tx: SyncSender<()>,
}

#[derive(Clone, Default)]
pub struct Streams(Arc<Mutex<Vec<Stream>>>);

fn serve(req: Request, rx: Receiver<()>) -> io::Result<()> {
    let mut out = req.into_writer();
    out.write_all(
        b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\
        Cache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\n\
        Transfer-Encoding: chunked\r\nConnection: close\r\n\r\n",
    )?;
    let mut chunk = |data: &str| {
        write!(out, "{:x}\r\n{}\r\n", data.len(), data)?;
        out.flush()
    };
    chunk(": connected\n\n")?;
    loop {
        match rx.recv_timeout(Duration::from_secs(15)) {
            Ok(()) => chunk("data: update\n\n")?,
            Err(RecvTimeoutError::Timeout) => chunk(": keepalive\n\n")?,
            // tiny_http can retain a reader on the TCP socket. Explicitly
            // terminate the HTTP response so EventSource notices revocation.
            Err(RecvTimeoutError::Disconnected) => return chunk(""),
        }
    }
}

impl Streams {
    pub fn open(&self, req: Request, state: &Shared, token: &str) {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = sync_channel(1);
        let register = || {
            // Use the same lock order as publish. A concurrent commit cannot
            // fall between authenticating the stream and adding its subscriber.
            let hub = state.hub.lock().map_err(|_| rondclave::DB)?;
            let subscriber = hub.observer(native::now()?).subscribe(token, false)?;
            let mut streams = self.0.lock().map_err(|_| rondclave::DB)?;
            // Leave HTTP/1.1 connections available for normal API requests.
            if streams.len() >= 32
                || streams
                    .iter()
                    .filter(|s| s.subscriber.viewer == subscriber.viewer)
                    .count()
                    >= 4
            {
                return Err(rondclave::Fault("RATE_LIMITED", "Too many streams"));
            }
            streams.push(Stream { id, subscriber, tx });
            Ok(())
        };
        if let Err(e) = register() {
            return reject(req, e.status(), e.0);
        }

        let streams = self.clone();
        if thread::Builder::new()
            .spawn(move || {
                let _ = serve(req, rx);
                streams.remove(id);
            })
            .is_err()
        {
            self.remove(id);
        }
    }

    fn remove(&self, id: usize) {
        if let Ok(mut streams) = self.0.lock() {
            streams.retain(|s| s.id != id);
        }
    }

    pub fn publish(&self, hub: &Hub, reply: &Reply) {
        let Some(change) = &reply.change else {
            return;
        };
        let (Ok(now), Ok(mut streams)) = (native::now(), self.0.lock()) else {
            return;
        };
        let policy = hub.observer(now);
        let signals = policy.signal_many(streams.iter().map(|s| &s.subscriber), change, false);
        let mut sig_iter = signals.into_iter();
        streams.retain(|stream| match sig_iter.next().unwrap_or(Signal::Skip) {
            Signal::Refresh => {
                !matches!(stream.tx.try_send(()), Err(TrySendError::Disconnected(_)))
            }
            Signal::Skip => true,
            Signal::Close => false,
        });
    }
}
