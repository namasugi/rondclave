//! Minimal, private ABI for cloud/worker.js. Two-way UTF-8 JSON, one invocation at a
//! time. A returned i64 packs the pointer in the high word and length in the low.
//! Ownership of each boxed byte slice crosses the boundary exactly once.
use super::*;

#[link(wasm_import_module = "rondclave")]
extern "C" {
    fn query(ptr: *const u8, len: usize) -> u64;
}

#[no_mangle]
pub extern "C" fn alloc(len: usize) -> *mut u8 {
    Box::into_raw(vec![0u8; len].into_boxed_slice()) as *mut u8
}
fn pack(bytes: Vec<u8>) -> u64 {
    let len = bytes.len() as u64;
    let ptr = Box::into_raw(bytes.into_boxed_slice()) as *mut u8;
    ((ptr as u64) << 32) | len
}
/// SAFETY: ptr/len identify the unique unconsumed allocation made by alloc or pack.
unsafe fn take(ptr: *mut u8, len: usize) -> Box<[u8]> {
    unsafe { Box::from_raw(std::ptr::slice_from_raw_parts_mut(ptr, len)) }
}
#[no_mangle]
pub unsafe extern "C" fn release(ptr: *mut u8, len: usize) {
    drop(unsafe { take(ptr, len) })
}
struct Sql {
    inbox: InboxHost,
    bytes: i64,
    limit: i64,
}
impl Store for Sql {
    fn inbox_host(&self) -> Option<InboxHost> {
        Some(self.inbox)
    }

    fn capacity(&self) -> Option<(i64, i64)> {
        Some((self.bytes, self.limit))
    }
    fn query(&self, stmt: &str, args: V) -> Result<Vec<V>> {
        let input = json!([stmt, args]).to_string();
        // The host only borrows the input, synchronously, and allocates the result via alloc.
        let raw = unsafe { query(input.as_ptr(), input.len()) };
        // High-word zero is reserved for host error codes, never an allocation.
        if raw >> 32 == 0 {
            return Err(if raw == 1 { STORAGE_FULL } else { DB });
        }
        let output = unsafe { take((raw >> 32) as *mut u8, raw as u32 as usize) };
        serde_json::from_slice(&output).map_err(|_| DB)
    }
}
fn run(bytes: &[u8]) -> Result<Reply> {
    let req: V = serde_json::from_slice(bytes).map_err(|_| INVALID)?;
    let db = Sql {
        inbox: InboxHost {
            now_ms: number(&req["now_ms"])?,
            dispatch_available: req["dispatch_available"] == true,
            webhook_available: req["webhook_available"] == true,
            wait_deadline_ms: req["wait_deadline_ms"].as_i64(),
        },
        bytes: number(&req["storage_bytes"])?,
        limit: number(&req["storage_limit"])?,
    };
    let ctx = Call {
        db: &db,
        now: number(&req["now"])?,
        owner_hash: text(&req, "owner_hash", 64)?,
        random: text(&req, "random", 64)?,
        guard: number(&req["guard"])?,
    };
    // Private ABI selected only by the Hub, never by a public operation or args.
    if let Some(op) = req.get("dispatch") {
        return ctx.inbox_dispatch(op.as_str().ok_or(INVALID)?, &req["args"]);
    }
    if let Some(kind) = req.get("live") {
        let owner_only = req["owner_only"].as_bool().ok_or(INVALID)?;
        let data = match kind.as_str() {
            Some("subscribe") => json!(ctx.subscribe(text(&req, "token", 64)?, owner_only)?),
            Some("publish") => {
                let change: live::Change =
                    serde_json::from_value(req["change"].clone()).map_err(|_| INVALID)?;
                let subs: Vec<live::Subscriber> =
                    serde_json::from_value(req["subscribers"].clone()).map_err(|_| INVALID)?;
                if subs.len() > 32 {
                    return Err(INVALID);
                }
                json!(subs
                    .iter()
                    .map(|sub| ctx.signal(sub, &change, owner_only))
                    .collect::<Vec<_>>())
            }
            _ => return Err(INVALID),
        };
        return Ok(Reply::ok(data));
    }
    let token = text(&req, "token", 256)?;
    if matches!(
        req["auth"].as_str(),
        Some(
            "muse_owner_v1"
                | "muse_web_v1"
                | "muse_web_probe_v1"
                | "muse_owner_v2"
                | "muse_web_v2"
                | "muse_web_probe_v2"
        )
    ) {
        let scope = &req["muse_target"];
        let target = if scope.is_object() && req["owner_only"] == false {
            Some(muse_web::Target {
                agent: text(scope, "agent", 48)?,
                room: if scope["room"].is_null() {
                    None
                } else {
                    Some(text(scope, "room", 64)?)
                },
            })
        } else {
            None
        };
        if req["auth"] == "muse_owner_v2" {
            return ctx.muse_service_admin(
                target,
                text(&req, "origin", 300)?,
                token,
                text(&req, "op", 32)?,
                &req["args"],
            );
        }
        if req["auth"] == "muse_owner_v1" {
            return ctx.muse_admin(
                target,
                text(&req, "origin", 300)?,
                token,
                text(&req, "op", 32)?,
                &req["args"],
            );
        }
        let target = target.ok_or(muse_web::UNAVAILABLE)?;
        if req["auth"] == "muse_web_probe_v2" || req["auth"] == "muse_web_v2" {
            let chat = if req["auth"] == "muse_web_v2" {
                Some(text(&req, "chat_id", 36)?)
            } else {
                None
            };
            return ctx.muse_service_client(
                target,
                text(&req, "origin", 300)?,
                token,
                chat,
                text(&req, "op", 32)?,
                &req["args"],
            );
        }
        if req["auth"] == "muse_web_probe_v1" {
            return ctx.muse_probe(target, text(&req, "origin", 300)?, token, &req["args"]);
        }
        return ctx.muse_inbox(
            target,
            text(&req, "origin", 300)?,
            token,
            text(&req, "chat_id", 36)?,
            text(&req, "op", 32)?,
            &req["args"],
        );
    }
    if req["auth"] == "inbox_mcp" && req["owner_only"] == false {
        return ctx.poll_mcp(
            &req["args"],
            text(&req, "connector_binding", 160)?,
            token,
            text(&req, "origin", 300)?,
        );
    }
    let auth = match req["auth"].as_str() {
        Some("session") => Auth::Session(token),
        Some("agent") => Auth::Agent(token),
        Some("room_agent") => Auth::RoomAgent(token),
        Some("remote_mcp") if req["owner_only"] == false => Auth::RemoteMcp(token),
        Some("owner_session") => Auth::OwnerSession(token),
        Some("sso") if req["owner_only"] == false => Auth::Sso {
            bucket: token,
            origin: text(&req, "origin", 300)?,
            session: req["session"].as_str(),
            browser: req["browser"].as_str().ok_or(UNAUTH)?,
        },
        Some("ceremony") => Auth::Ceremony {
            bucket: token,
            origin: text(&req, "origin", 300)?,
            setup_hash: req["setup_hash"].as_str(),
            setup_expires: number(&req["setup_expires"])?,
            session: req["session"].as_str(),
            browser: req["browser"].as_str(),
            owner_only: req["owner_only"].as_bool().ok_or(INVALID)?,
        },
        _ => return Err(UNAUTH),
    };
    ctx.execute(auth, text(&req, "op", 64)?, &req["args"])
}
#[no_mangle]
pub unsafe extern "C" fn invoke(ptr: *mut u8, len: usize) -> u64 {
    let input = unsafe { take(ptr, len) };
    let (reply, commit) = match run(&input) {
        Ok(r) => (r, true),
        Err(f) => (Reply::error(f), false),
    };
    pack(
        json!({"status":reply.status,"data":reply.data,"commit":commit,"wake":reply.wake,"change":reply.change})
            .to_string()
            .into_bytes(),
    )
}
