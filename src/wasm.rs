//! Minimal, private ABI for cloud/worker.js. Two-way UTF-8 JSON, one invocation at a
//! time. A returned i64 packs the pointer in the high word and length in the low.
//! Ownership of each boxed byte slice crosses the boundary exactly once.
use super::*;

#[link(wasm_import_module = "rondclave")]
extern "C" {
    fn query(ptr: *const u8, len: usize) -> u64;
    fn exec(ptr: *const u8, len: usize) -> u32;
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
    gadget_send_scope: V,
    bytes: i64,
    limit: i64,
    push: bool,
    read_only: bool,
}
fn is_read_only_sql(stmt: &str) -> bool {
    let mut words = stmt.split_whitespace();
    let Some(first) = words.next() else {
        return false;
    };
    if !first.eq_ignore_ascii_case("SELECT") && !first.eq_ignore_ascii_case("WITH") {
        return false;
    }
    !stmt.split(|c: char| !c.is_ascii_alphanumeric() && c != '_').any(|tok| {
        tok.eq_ignore_ascii_case("INSERT")
            || tok.eq_ignore_ascii_case("UPDATE")
            || tok.eq_ignore_ascii_case("DELETE")
            || tok.eq_ignore_ascii_case("REPLACE")
            || tok.eq_ignore_ascii_case("RETURNING")
            || tok.eq_ignore_ascii_case("DROP")
            || tok.eq_ignore_ascii_case("CREATE")
            || tok.eq_ignore_ascii_case("ALTER")
            || tok.eq_ignore_ascii_case("PRAGMA")
    })
}
impl Store for Sql {
    fn inbox_host(&self) -> Option<InboxHost> {
        Some(self.inbox)
    }

    fn gadget_send_scope(&self) -> Option<&V> {
        self.gadget_send_scope
            .is_object()
            .then_some(&self.gadget_send_scope)
    }

    fn push_available(&self) -> bool {
        self.push
    }

    fn capacity(&self) -> Option<(i64, i64)> {
        Some((self.bytes, self.limit))
    }
    fn query(&self, stmt: &str, args: V) -> Result<Vec<V>> {
        if self.read_only && !is_read_only_sql(stmt) {
            return Err(DB);
        }
        let input = serde_json::to_vec(&(stmt, &args)).map_err(|_| DB)?;
        // The host only borrows the input, synchronously, and allocates the result via alloc.
        let raw = unsafe { query(input.as_ptr(), input.len()) };
        // High-word zero is reserved for host error codes, never an allocation.
        if raw >> 32 == 0 {
            return Err(if raw == 1 { STORAGE_FULL } else { DB });
        }
        let output = unsafe { take((raw >> 32) as *mut u8, raw as u32 as usize) };
        serde_json::from_slice(&output).map_err(|_| DB)
    }
    fn run(&self, stmt: &str, args: V) -> Result<()> {
        if self.read_only {
            return Err(DB);
        }
        let input = serde_json::to_vec(&(stmt, &args)).map_err(|_| DB)?;
        match unsafe { exec(input.as_ptr(), input.len()) } {
            0 => Ok(()),
            1 => Err(STORAGE_FULL),
            _ => Err(DB),
        }
    }
}
fn run(bytes: &[u8]) -> Result<Reply> {
    let mut req: V = serde_json::from_slice(bytes).map_err(|_| INVALID)?;
    let db = Sql {
        inbox: InboxHost {
            now_ms: number(&req["now_ms"])?,
            dispatch_available: req["dispatch_available"] == true,
            webhook_available: req["webhook_available"] == true,
            wait_deadline_ms: req["wait_deadline_ms"].as_i64(),
        },
        gadget_send_scope: req["gadget_send_scope"].take(),
        bytes: number(&req["storage_bytes"])?,
        limit: number(&req["storage_limit"])?,
        push: req["push_available"] == true,
        read_only: req["read_only"] == true,
    };
    let ctx = Call {
        db: &db,
        now: number(&req["now"])?,
        owner_hash: text(&req, "owner_hash", 64)?,
        random: text(&req, "random", 64)?,
        guard: number(&req["guard"])?,
    };
    if req["dispatch"] == "muse_product_plan"
        || matches!(
            req["auth"].as_str(),
            Some("muse_wake_v2" | "muse_wake_owner_v2" | "muse_wake_ticket_v2")
        )
    {
        if req["owner_only"] != false {
            return Err(FORBIDDEN);
        }
        let cfg = &req["muse_product_target"];
        let scope = muse_web::InstallScope {
            agent: text(cfg, "agent", 48)?,
            origin: text(&req, "origin", 300)?,
            digest: text(cfg, "digest", 64)?,
            provision_enabled: cfg["lazy"] == true,
        };
        if req["dispatch"] == "muse_product_plan" {
            return ctx.product_muse_plan(&scope, &req["pins"]);
        }
        let token = text(&req, "token", 256)?;
        let op = text(&req, "op", 16)?;
        let args = &req["args"];
        if req["auth"] == "muse_wake_owner_v2" {
            return match op {
                "settings" => ctx.product_muse_settings(&scope, token),
                "invite" => ctx.product_muse_invite(&scope, token, args),
                "cancel" => ctx.product_muse_cancel(&scope, token, args),
                "stop" => ctx.product_muse_stop(&scope, token),
                _ => Err(NOT_FOUND),
            };
        }
        if req["auth"] == "muse_wake_ticket_v2" {
            if !matches!(op, "authorize" | "receipt") {
                return Err(UNAUTH);
            }
            return ctx.product_provision_ticket(&scope, token, op, args);
        }
        let valid_token = token.strip_prefix("rmw2_").is_some_and(|raw| {
            raw.len() == 64
                && raw
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        });
        if !valid_token || !eq(&hash(token), scope.digest) {
            return Err(UNAUTH);
        }
        return match op {
            "routes" => ctx.product_muse_routes(&scope),
            "match" => ctx.product_muse_match(&scope, args),
            "authorize" => ctx.product_muse_authorize(&scope, args),
            "jobs" => ctx.product_provision_jobs(&scope),
            "claim" => ctx.product_provision_claim(&scope, args),
            _ => Err(NOT_FOUND),
        };
    }
    // Wake data is provided only by the trusted host. The raw launcher key
    // cannot authenticate in a different operation family.
    if req["dispatch"] == "muse_wake_plan"
        || matches!(
            req["auth"].as_str(),
            Some("muse_wake_v1" | "muse_wake_owner_v1")
        )
    {
        if req["owner_only"] != false {
            return Err(FORBIDDEN);
        }
        let config = &req["muse_wake_target"];
        let scope = muse_web::WakeScope {
            agent: text(config, "agent", 48)?,
            room: text(config, "room", 64)?,
            digest: text(config, "digest", 64)?,
            sidechat: text(config, "sidechat", 64)?,
            origin: text(&req, "origin", 300)?,
        };
        if req["dispatch"] == "muse_wake_plan" {
            return ctx.muse_wake_use(&scope, "plan", &json!({}));
        }
        let token = text(&req, "token", 256)?;
        let op = text(&req, "op", 16)?;
        if req["auth"] == "muse_wake_owner_v1" {
            return ctx.muse_wake_owner(&scope, token, op, &req["args"]);
        }
        let valid_token = token.strip_prefix("rmw1_").is_some_and(|raw| {
            raw.len() == 64
                && raw
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        });
        if !matches!(op, "authorize" | "match") || !valid_token || !eq(&hash(token), scope.digest) {
            return Err(UNAUTH);
        }
        return ctx.muse_wake_use(&scope, op, &req["args"]);
    }
    // Private ABI selected only by the Hub, never by a public operation or args.
    if let Some(op) = req.get("dispatch") {
        return match op.as_str().ok_or(INVALID)? {
            "schedule_all" => {
                let mut soonest: Option<i64> = None;
                let mut take_min = |v: &V| {
                    if let Some(ts) = v.as_i64() {
                        soonest = Some(soonest.map_or(ts, |cur| cur.min(ts)));
                    }
                };
                if db.inbox.dispatch_available {
                    take_min(&ctx.inbox_dispatch("schedule", &req["args"])?.data);
                }
                if db.inbox.webhook_available {
                    take_min(&ctx.inbox_dispatch("webhook_schedule", &req["args"])?.data);
                }
                if db.push {
                    take_min(&ctx.push_dispatch("push_schedule", &req["args"])?.data);
                }
                if req["gadget_pilot"].is_object() {
                    take_min(&ctx.gadget_schedule(&req["gadget_pilot"], false)?.data);
                }
                Ok(Reply::ok(json!(soonest)))
            }
            "gadget_schedule" => ctx.gadget_schedule(&req["gadget_pilot"], false),
            "gadget_take" => ctx.gadget_schedule(&req["gadget_pilot"], true),
            op @ ("push_schedule" | "push_take" | "push_guard" | "push_gone") => {
                ctx.push_dispatch(op, &req["args"])
            }
            op => ctx.inbox_dispatch(op, &req["args"]),
        };
    }
    if let Some(kind) = req.get("live") {
        let owner_only = req["owner_only"].as_bool().ok_or(INVALID)?;
        let data = match kind.as_str() {
            Some("subscribe") => json!(ctx.subscribe(text(&req, "token", 64)?, owner_only)?),
            Some("browser-subscribe") => json!(ctx.subscribe_browser(
                text(&req,"token",64)?,text(&req,"admission",113)?,None,owner_only)?),
            Some("browser-scope") => {
                let sub: live::BrowserSubscriber =
                    serde_json::from_value(req["subscriber"].clone()).map_err(|_| INVALID)?;
                let sub = ctx.switch_browser(&sub, req["room"].as_str(), owner_only)?;
                let snapshot = ctx.browser_stream_snapshot(&sub,req.get("watch"),owner_only)?;
                json!({"subscriber":sub,"snapshot":snapshot})
            }
            Some("browser-publish") => {
                let change: live::Change =
                    serde_json::from_value(req["change"].clone()).map_err(|_| INVALID)?;
                let subs: Vec<live::BrowserSubscriber> =
                    serde_json::from_value(req["subscribers"].clone()).map_err(|_| INVALID)?;
                if subs.len() > 32 {
                    return Err(INVALID);
                }
                json!(subs.iter().map(|sub| ctx.publish_browser(sub,&change,owner_only)).collect::<Vec<_>>())
            }
            Some("browser-presence-acl") => {
                let subs: Vec<live::BrowserSubscriber> =
                    serde_json::from_value(req["subscribers"].clone()).map_err(|_| INVALID)?;
                if subs.len() > 32 {
                    return Err(INVALID);
                }
                let room = text(&req, "room", 64)?;
                json!(ctx.authorize_presence(&subs, room, owner_only))
            }
            Some("publish") => {
                let change: live::Change =
                    serde::Deserialize::deserialize(&req["change"]).map_err(|_| INVALID)?;
                let subs: Vec<live::Subscriber> =
                    serde::Deserialize::deserialize(&req["subscribers"]).map_err(|_| INVALID)?;
                if subs.len() > 32 {
                    return Err(INVALID);
                }
                json!(ctx.signal_many(&subs, &change, owner_only))
            }
            _ => return Err(INVALID),
        };
        return Ok(Reply::ok(data));
    }
    let token = text(&req, "token", 256)?;
    if req["owner_only"] == false {
        if req["auth"] == "muse_gadget_owner_v1" {
            return match req["op"].as_str() {
                Some("prepare") => ctx.gadget_prepare(&req["gadget_pilot"], token, &req["args"]),
                Some("shell") => ctx.gadget_shell(&req["gadget_pilot"], token, &req["args"]),
                _ => Err(NOT_FOUND),
            };
        }
        if req["auth"] == "muse_gadget_pilot_v1" {
            return ctx.gadget_call(
                &req["gadget_pilot"],
                token,
                text(&req, "op", 16)?,
                &req["args"],
            );
        }
    }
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
        if req["muse_regular"] == true {
            // A mistaken regular deployment selector must never use a generic
            // polling identity as Muse. Legacy scoped V2 kept its original
            // rules; this is checked on every regular operation inside Hub.
            let checked = target.ok_or(UNAUTH)?;
            if checked.room.is_some() || !ctx.muse_regular_kind(checked.agent)? {
                return Err(UNAUTH);
            }
        }
        if req["auth"] == "muse_owner_v2" && req["op"] == "register_connection" {
            let target = target.ok_or(UNAUTH)?;
            let cfg = &req["muse_product_target"];
            let product = muse_web::InstallScope {
                agent: text(cfg, "agent", 48)?,
                origin: text(&req, "origin", 300)?,
                digest: text(cfg, "digest", 64)?,
                provision_enabled: cfg["lazy"] == true,
            };
            return ctx.muse_regular_register_connection(target, &product, token, &req["args"]);
        }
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
        if req["auth"] == "muse_web_v2" && req["op"] == "confirm_invitation" {
            let cfg = &req["muse_product_target"];
            let product = muse_web::InstallScope {
                agent: text(cfg, "agent", 48)?,
                origin: text(&req, "origin", 300)?,
                digest: text(cfg, "digest", 64)?,
                provision_enabled: cfg["lazy"] == true,
            };
            return ctx.muse_service_provision_confirm(
                target,
                &product,
                token,
                text(&req, "chat_id", 36)?,
                &req["args"],
            );
        }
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
    let op = text(&req, "op", 64)?;
    let args = &req["args"];
    let mut reply = ctx.execute(auth, op, args)?;
    let cfg = &req["muse_table_target"];
    let include =
        reply.status == 200 && req["auth"] == "session" && op == "admin_access" && cfg.is_object();
    if let (true, Some(room)) = (include, args["room_id"].as_str()) {
        let scope = muse_web::InstallScope {
            agent: text(cfg, "agent", 48)?,
            origin: text(&req, "origin", 300)?,
            digest: text(cfg, "digest", 64)?,
            provision_enabled: cfg["lazy"] == true,
        };
        if let Some(card) = ctx.product_muse_table(&scope, token, room)? {
            reply.data["muse_invite"] = card;
        }
    }
    Ok(reply)
}
#[derive(serde::Serialize)]
struct WireReply<'a> {
    status: u16,
    data: &'a V,
    commit: bool,
    wake: bool,
    human_push: bool,
    change: &'a Option<live::Change>,
    #[serde(skip_serializing_if = "Option::is_none")]
    session_refresh_ttl: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    presence: &'a Option<live::PresenceEvent>,
}
#[no_mangle]
pub unsafe extern "C" fn invoke(ptr: *mut u8, len: usize) -> u64 {
    let input = unsafe { take(ptr, len) };
    let (reply, commit) = match run(&input) {
        Ok(r) => (r, true),
        Err(f) => (Reply::error(f), false),
    };
    let wire = WireReply {
        status: reply.status,
        data: &reply.data,
        commit,
        wake: reply.wake,
        human_push: reply.human_push,
        change: &reply.change,
        session_refresh_ttl: reply.session_refresh_ttl,
        presence: &reply.presence,
    };
    pack(serde_json::to_vec(&wire).unwrap_or_else(|_| b"{\"status\":500,\"data\":{\"error\":{\"code\":\"DB_ERROR\",\"message\":\"Storage failure\"}},\"commit\":false,\"wake\":false,\"human_push\":false,\"change\":null}".to_vec()))
}
