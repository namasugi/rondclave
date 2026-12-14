//! macOS / Linux binary. All privileged CLI operations require local file access.
#![cfg(not(target_arch = "wasm32"))]
use rondclave::{
    hash, mcp,
    native::{self, Hub},
    Auth, Reply, MAX_BODY,
};
use serde_json::{json, Value as V};
use std::{
    env,
    fs::{self, DirBuilder, OpenOptions},
    io::{self, BufRead, Read, Write},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Condvar, Mutex,
    },
    thread,
    time::{Duration, Instant},
};
use tiny_http::{Header, Method, Request, Response, Server};
type App<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;
const DEFAULT: &str = "http://127.0.0.1:4317";
const USAGE:&str="rclv init | rclv open [--port 4317] | rclv agent add ID [--name NAME] | rclv mcp --agent ID [--url BASE --credential-file PATH]";
const CSP:&str="default-src 'self'; connect-src 'self'; script-src 'self'; style-src 'self'; object-src 'none'; frame-ancestors 'none'; base-uri 'none'; form-action 'self'";

fn main() {
    if let Err(e) = run() {
        eprintln!("rclv: {e}");
        std::process::exit(1)
    }
}
fn root() -> App<PathBuf> {
    if let Some(path) = env::var_os("RONDCLAVE_HOME") {
        return Ok(path.into());
    }
    let h = PathBuf::from(env::var_os("HOME").ok_or("Set RONDCLAVE_HOME")?);
    Ok(h.join(if cfg!(target_os = "macos") {
        "Library/Application Support/rondclave"
    } else {
        ".local/share/rondclave"
    }))
}
fn secure(path: &Path, dir: bool) -> App<()> {
    let meta = fs::symlink_metadata(path)?;
    if (dir && !meta.is_dir())
        || (!dir && !meta.is_file())
        || meta.permissions().mode() & 0o077 != 0
    {
        return Err("Private directory (0700) / file (0600) required; symlinks forbidden".into());
    }
    Ok(())
}
fn read_token(path: &Path) -> App<String> {
    secure(path, false)?;
    let token = fs::read_to_string(path)?.trim().to_owned();
    if token.len() != 64 || !token.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("Expected 64 hex characters".into());
    }
    Ok(token)
}
fn write_token(path: &Path, token: &str) -> App<()> {
    let mut f = OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(path)?;
    writeln!(f, "{token}")?;
    f.sync_all()?;
    Ok(())
}
fn option<'a>(args: &'a [String], flag: &str) -> Option<&'a str> {
    args.windows(2)
        .find(|x| x[0] == flag)
        .map(|x| x[1].as_str())
}
fn run() -> App<()> {
    let args: Vec<_> = env::args().skip(1).collect();
    let dir = root()?;
    let owner = dir.join("owner.token");
    let db = dir.join("rondclave.sqlite3");
    let command = args.first().ok_or(USAGE)?.as_str();
    if command == "mcp" {
        let id = option(&args, "--agent").ok_or(USAGE)?;
        if id.is_empty()
            || !id
                .bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_' || c == b'-')
        {
            return Err(USAGE.into());
        }
        let url = option(&args, "--url").unwrap_or(DEFAULT);
        let path = match option(&args, "--credential-file") {
            Some(path) => PathBuf::from(path),
            None if url == DEFAULT => dir.join(format!("agent-{id}.token")),
            _ => return Err("A custom URL requires --credential-file".into()),
        };
        return bridge(url, id, &read_token(&path)?);
    }
    if command == "init" {
        DirBuilder::new().recursive(true).mode(0o700).create(&dir)?;
        secure(&dir, true)?;
        if !owner.exists() {
            write_token(
                &owner,
                &native::random().map_err(|_| "OS random unavailable")?,
            )?
        }
        let _ = read_token(&owner)?;
        native::open(&db).map_err(|_| "Cannot initialize database")?;
        println!("Owner login token: {} (keep private)", owner.display());
        return Ok(());
    }
    secure(&dir, true)?;
    let secret = read_token(&owner)?;
    let mut hub = Hub {
        conn: native::open(&db).map_err(|_| "Cannot open database")?,
        owner_hash: hash(&secret),
        guard: env::var("RONDCLAVE_GUARD")
            .unwrap_or_else(|_| "0".to_string())
            .parse::<u32>()? as i64,
    };
    match command {
        "agent" if args.get(1).map(String::as_str) == Some("add") => {
            let id = args.get(2).ok_or(USAGE)?;
            let name = option(&args, "--name").unwrap_or(id);
            let path = dir.join(format!("agent-{id}.token"));
            let reply = hub
                .call(
                    Auth::LocalAdmin,
                    "admin_add",
                    &json!({"id":id,"display_name":name}),
                )
                .map_err(|f| f.1)?;
            write_token(
                &path,
                reply.data["token"].as_str().ok_or("Rotate via owner UI")?,
            )
            .map_err(|_| "Agent created, credential not written. Rotate via owner UI.")?;
            println!(
                "Credential: {}\nMCP command: rclv mcp --agent {id}",
                path.display()
            );
        }
        "open" | "serve" => {
            let port = option(&args, "--port").unwrap_or("4317").parse::<u16>()?;
            if port == 0 {
                return Err("Choose a non-zero port".into());
            }
            serve(hub, port)?;
        }
        _ => return Err(USAGE.into()),
    }
    Ok(())
}
struct Shared {
    hub: Mutex<Hub>,
    wake: Condvar,
    waiting: AtomicUsize,
    host: String,
}
fn serve(hub: Hub, port: u16) -> App<()> {
    let host = format!("127.0.0.1:{port}");
    let server = Arc::new(Server::http(&host)?);
    eprintln!("Rondclave: http://{host}/");
    let shared = Arc::new(Shared {
        hub: Mutex::new(hub),
        host,
        wake: Condvar::new(),
        waiting: AtomicUsize::new(0),
    });
    for _ in 0..11 {
        let s = Arc::clone(&server);
        let state = Arc::clone(&shared);
        thread::spawn(move || {
            for req in s.incoming_requests() {
                handle(req, &state)
            }
        });
    }
    for req in server.incoming_requests() {
        handle(req, &shared)
    }
    Ok(())
}
fn header(req: &Request, key: &'static str) -> String {
    let mut iter = req.headers().iter().filter(|h| h.field.equiv(key));
    let val = iter.next().map(|v| v.value.as_str()).unwrap_or_default();
    if iter.next().is_some() {
        String::new()
    } else {
        val.to_string()
    }
}
fn respond(req: Request, status: u16, mime: &str, body: &str, cookie: Option<&str>) {
    let mut response = Response::from_string(body).with_status_code(status);
    for (k, v) in [
        ("Content-Type", mime),
        ("Content-Security-Policy", CSP),
        ("X-Content-Type-Options", "nosniff"),
        ("Referrer-Policy", "no-referrer"),
        ("Cache-Control", "no-store"),
    ] {
        response.add_header(Header::from_bytes(k, v).expect("fixed header"));
    }
    if let Some(v) = cookie {
        response.add_header(Header::from_bytes("Set-Cookie", v).expect("hex cookie"));
    }
    let _ = req.respond(response);
}
fn reject(req: Request, status: u16, code: &str) {
    respond(
        req,
        status,
        "application/json",
        &json!({"error":{"code":code,"message":code}}).to_string(),
        None,
    )
}
fn handle(mut req: Request, state: &Shared) {
    if header(&req, "Host") != state.host {
        return reject(req, 403, "FORBIDDEN");
    }
    let origin = header(&req, "Origin");
    let same = origin == format!("http://{}", state.host);
    if !origin.is_empty() && !same {
        return reject(req, 403, "FORBIDDEN");
    }
    if req.method() == &Method::Get {
        let (mime, body) = match req.url() {
            "/" | "/ui" => (
                "text/html; charset=utf-8",
                include_str!("../web/index.html"),
            ),
            "/app.js" => (
                "text/javascript; charset=utf-8",
                include_str!("../web/app.js"),
            ),
            "/style.css" => ("text/css; charset=utf-8", include_str!("../web/style.css")),
            _ => return reject(req, 404, "NOT_FOUND"),
        };
        return respond(req, 200, mime, body, None);
    }
    let path = req.url().to_string();
    let Some(op) = path.strip_prefix("/api/") else {
        return reject(req, 404, "NOT_FOUND");
    };
    let content = header(&req, "Content-Type");
    if req.method() != &Method::Post || content.split(';').next() != Some("application/json") {
        return reject(req, 400, "INVALID_INPUT");
    }
    let auth = header(&req, "Authorization");
    let cookies = header(&req, "Cookie");
    // An explicitly supplied credential must not silently fall back to the
    // browser session if it is malformed or duplicated.
    let auth = if req.headers().iter().any(|h| h.field.equiv("Authorization")) {
        let Some(token) = auth.strip_prefix("Bearer ") else {
            return reject(req, 401, "UNAUTHORIZED");
        };
        if token.len() != 64
            || !token
                .bytes()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
        {
            return reject(req, 401, "UNAUTHORIZED");
        }
        Auth::Agent(token)
    } else if !same {
        return reject(req, 403, "FORBIDDEN");
    } else if op == "login" {
        Auth::Login("loopback")
    } else if let Some(token) = cookies
        .split(';')
        .find_map(|p| p.trim().strip_prefix("rondclave="))
    {
        Auth::Session(token)
    } else {
        return reject(req, 401, "UNAUTHORIZED");
    };
    let mut bytes = vec![];
    if req
        .as_reader()
        .take(MAX_BODY as u64 + 1)
        .read_to_end(&mut bytes)
        .is_err()
        || bytes.len() > MAX_BODY
    {
        return reject(req, 413, "TOO_LONG");
    }
    let Ok(args) = serde_json::from_slice::<V>(&bytes) else {
        return reject(req, 400, "INVALID_INPUT");
    };
    let start = Instant::now();
    let mut hub = match state.hub.lock() {
        Ok(v) => v,
        Err(_) => return reject(req, 503, "UNAVAILABLE"),
    };
    let mut reply = hub.call(auth, op, &args).unwrap_or_else(Reply::error);
    let wait = args["timeout_s"].as_u64().unwrap_or(20).min(20);
    if op == "chat_wait" && reply.status == 200 && reply.data["messages"] == json!([]) && wait > 0 {
        if state.waiting.fetch_add(1, Ordering::Relaxed) >= 8 {
            state.waiting.fetch_sub(1, Ordering::Relaxed);
            drop(hub);
            return reject(req, 429, "RATE_LIMITED");
        }
        let timeout = Duration::from_secs(wait);
        loop {
            let left = timeout.saturating_sub(start.elapsed());
            if left.is_zero() {
                break;
            }
            let Ok((again, elapsed)) = state.wake.wait_timeout(hub, left) else {
                state.waiting.fetch_sub(1, Ordering::Relaxed);
                return reject(req, 503, "UNAVAILABLE");
            };
            hub = again;
            let next = hub.call(auth, op, &args).unwrap_or_else(Reply::error);
            let stop = elapsed.timed_out()
                || next.status != 200
                || next.data["epoch"] != reply.data["epoch"]
                || next.data["messages"] != json!([]);
            reply = next;
            if stop {
                break;
            }
        }
        state.waiting.fetch_sub(1, Ordering::Relaxed);
    }
    if reply.wake {
        state.wake.notify_all()
    }
    drop(hub);
    let cookie = match op {
        "login" if reply.status == 200 => {
            let token = reply.data["session"]
                .as_str()
                .unwrap_or_default()
                .to_owned();
            reply.data = json!({"ok":true});
            Some(format!(
                "rondclave={token}; Path=/; Max-Age=43200; HttpOnly; SameSite=Strict"
            ))
        }
        "logout" if reply.status == 200 => {
            Some("rondclave=; Path=/; Max-Age=0; HttpOnly; SameSite=Strict".to_owned())
        }
        _ => None,
    };
    respond(
        req,
        reply.status,
        "application/json",
        &reply.data.to_string(),
        cookie.as_deref(),
    )
}
fn bridge(base: &str, id: &str, token: &str) -> App<()> {
    let url = url::Url::parse(base)?;
    if !(url.scheme() == "https" || url.scheme() == "http" && url.host_str() == Some("127.0.0.1"))
        || !url.username().is_empty()
        || url.password().is_some()
        || url.path() != "/"
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err("Use an HTTPS origin or direct loopback".into());
    }
    let client = ureq::AgentBuilder::new()
        .redirects(0)
        .timeout(Duration::from_secs(35))
        .build();
    let request = |op: &str, args: &V| -> V {
        let result = client
            .post(&format!("{url}api/{op}"))
            .set("Authorization", &format!("Bearer {token}"))
            .send_json(args);
        match result {
            Ok(res) | Err(ureq::Error::Status(_, res)) if !(300..400).contains(&res.status()) => {
                if let Ok(v) = res.into_json::<V>() {
                    return v;
                }
            }
            _ => (),
        }
        json!({"error":{"code":"UNAVAILABLE","message":"Hub unavailable. Check URL or retry with the same key."}})
    };
    if request("chat_whoami", &json!({}))["id"] != id {
        return Err("Cannot verify agent identity at this endpoint".into());
    }
    let mut input = io::stdin().lock();
    let mut out = io::stdout().lock();
    loop {
        let mut line = vec![];
        if input
            .by_ref()
            .take((MAX_BODY + 1) as u64)
            .read_until(b'\n', &mut line)?
            == 0
        {
            break;
        }
        if line.len() > MAX_BODY {
            // Keep framing after an oversized call. Never buffer the remainder.
            if line.last() != Some(&b'\n') {
                input.skip_until(b'\n')?;
            }
            writeln!(
                out,
                "{}",
                mcp::failure(V::Null, -32600, "Request exceeds size limit")
            )?;
            out.flush()?;
            continue;
        }
        let reply = match serde_json::from_slice(&line) {
            Ok(v) => mcp::dispatch(&v, request),
            Err(_) => Some(mcp::failure(V::Null, -32700, "Parse error")),
        };
        if let Some(v) = reply {
            writeln!(out, "{v}")?;
            out.flush()?
        }
    }
    Ok(())
}
