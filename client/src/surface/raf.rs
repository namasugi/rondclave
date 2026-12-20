use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use wasm_bindgen::closure::Closure;
use wasm_bindgen::JsCast;

type TaskFn = Box<dyn FnMut(f64) -> bool>;

struct Scheduler {
    next_id: u64,
    raf_id: Option<i32>,
    running: Option<u64>,
    queue: Vec<u64>,
    tasks: HashMap<u64, TaskFn>,
    cancelled: HashSet<u64>,
    callback: Option<Closure<dyn FnMut(f64)>>,
}

impl Scheduler {
    fn new() -> Self {
        Self {
            next_id: 1,
            raf_id: None,
            running: None,
            queue: Vec::new(),
            tasks: HashMap::new(),
            cancelled: HashSet::new(),
            callback: None,
        }
    }

    fn ensure_callback(&mut self) {
        if self.callback.is_some() {
            return;
        }
        let cb = Closure::wrap(Box::new(|now: f64| tick(now)) as Box<dyn FnMut(f64)>);
        self.callback = Some(cb);
    }

    fn ensure_frame(&mut self) {
        if self.raf_id.is_some() || self.queue.is_empty() {
            return;
        }
        self.ensure_callback();
        if let (Some(win), Some(cb)) = (web_sys::window(), self.callback.as_ref()) {
            if let Ok(id) = win.request_animation_frame(cb.as_ref().unchecked_ref()) {
                self.raf_id = Some(id);
            }
        }
    }

    fn cancel_frame_if_idle(&mut self) {
        if !self.queue.is_empty() {
            return;
        }
        if let Some(raf_id) = self.raf_id.take() {
            if let Some(win) = web_sys::window() {
                let _ = win.cancel_animation_frame(raf_id);
            }
        }
    }
}

thread_local! {
    static SCHED: RefCell<Scheduler> = RefCell::new(Scheduler::new());
}

fn tick(now: f64) {
    let batch = SCHED.with(|s| {
        let mut s = s.borrow_mut();
        s.raf_id = None;
        std::mem::take(&mut s.queue)
    });

    for id in batch {
        let task = SCHED.with(|s| {
            let mut s = s.borrow_mut();
            let t = s.tasks.remove(&id);
            if t.is_some() {
                s.running = Some(id);
            }
            t
        });
        let Some(mut f) = task else { continue };
        let keep = f(now);
        SCHED.with(|s| {
            let mut s = s.borrow_mut();
            s.running = None;
            let was_cancelled = s.cancelled.remove(&id);
            if keep && !was_cancelled {
                s.tasks.insert(id, f);
                s.queue.push(id);
            }
        });
    }

    SCHED.with(|s| {
        let mut s = s.borrow_mut();
        s.ensure_frame();
    });
}

/// Schedule a repeating animation callback on the single shared rAF loop.
/// Returning `true` keeps the callback scheduled for the next frame;
/// returning `false` removes and drops it immediately.
pub fn schedule(task: TaskFn) -> u64 {
    SCHED.with(|s| {
        let mut s = s.borrow_mut();
        let id = s.next_id;
        s.next_id += 1;
        s.tasks.insert(id, task);
        s.queue.push(id);
        s.ensure_frame();
        id
    })
}

/// Cancel a previously scheduled animation callback immediately.
pub fn cancel(id: u64) {
    if id == 0 {
        return;
    }
    SCHED.with(|s| {
        let mut s = s.borrow_mut();
        s.tasks.remove(&id);
        s.queue.retain(|&q| q != id);
        if s.running == Some(id) {
            s.cancelled.insert(id);
        }
        s.cancel_frame_if_idle();
    });
}
