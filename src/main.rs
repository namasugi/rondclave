//! macOS / Linux binary. All privileged CLI operations require local file access.
#![cfg(not(target_arch = "wasm32"))]
mod oidc_host;
mod passkey_host;
mod setup;
mod streams;
mod web_assets;
use rondclave::{
    hash, mcp,
    native::{self, Hub},
    Auth, Reply, MAX_BODY, MAX_SEND,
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
        Arc, Condvar, Mutex, OnceLock,
    },
    thread,
    time::{Duration, Instant},
};
use tiny_http::{Header, Method, Request, Response, Server};
type App<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;
const DEFAULT: &str = "http://127.0.0.1:4317";
const USAGE:&str="rclv init | rclv setup [--port 4317 | --origin HTTPS_ORIGIN --out FILE] | rclv open [--port 4317] | rclv agent add ID [--name NAME] | rclv mcp --agent ID [--url BASE --credential-file PATH] | rclv inbox-key --origin HTTPS_ORIGIN --agent ID --credential-file PATH --out NEW_DIRECTORY";
const CSP:&str="default-src 'self'; img-src 'self' blob:; connect-src 'self'; script-src 'self'; style-src 'self'; object-src 'none'; frame-ancestors 'none'; base-uri 'none'; form-action 'self'";
const WEB_CSP:&str="default-src 'self'; img-src 'self' blob:; connect-src 'self'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self'; object-src 'none'; frame-ancestors 'none'; base-uri 'none'; form-action 'self'";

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
    let command = args.first().ok_or(USAGE)?.as_str();
    if command == "inbox-key" {
        if args.len() != 9 {
            return Err(USAGE.into());
        }
        let field = |flag: &str| {
            args[1..]
                .as_chunks::<2>()
                .0
                .iter()
                .find(|pair| pair[0] == flag)
                .map(|pair| pair[1].as_str())
                .ok_or(USAGE)
        };
        return setup::inbox_key(
            field("--origin")?,
            field("--agent")?,
            Path::new(field("--credential-file")?),
            Path::new(field("--out")?),
        );
    }
    if command == "setup" {
        match args.len() {
            1 => (),
            3 if args[1] == "--port" => (),
            5 if (args[1] == "--origin" && args[3] == "--out")
                || (args[3] == "--origin" && args[1] == "--out") =>
            {
                return setup::worker(
                    option(&args, "--origin").ok_or(USAGE)?,
                    option(&args, "--out").ok_or(USAGE)?,
                )
            }
            _ => return Err(USAGE.into()),
        }
    }
    let dir = root()?;
    let owner = dir.join("owner.token");
    let db = dir.join("rondclave.sqlite3");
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
        secure(&path, false)?;
        let token = fs::read_to_string(&path)?.trim().to_owned();
        if !(rondclave::is_room_key(&token)
            || token.len() == 64 && token.bytes().all(|b| b.is_ascii_hexdigit()))
        {
            return Err("Expected an agent token or a room API key".into());
        }
        return bridge(url, id, &token);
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
        println!("Initialized. Run rclv open, then rclv setup in another terminal.");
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
        "setup" => setup::local(
            &mut hub,
            option(&args, "--port").unwrap_or("4317").parse::<u16>()?,
        )?,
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
    streams: streams::Streams,
    browser_streams: streams::BrowserStreams,
    origin: String,
    bridge_host: String,
}
fn serve(hub: Hub, port: u16) -> App<()> {
    let host = format!("127.0.0.1:{port}");
    let server = Arc::new(Server::http(&host)?);
    let origin = setup::local_origin(port);
    eprintln!("Rondclave: {origin}/");
    let shared = Arc::new(Shared {
        hub: Mutex::new(hub),
        origin,
        bridge_host: if port == 80 {
            "127.0.0.1".to_owned()
        } else {
            host
        },
        wake: Condvar::new(),
        waiting: AtomicUsize::new(0),
        streams: streams::Streams::default(),
        browser_streams: streams::BrowserStreams::default(),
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
fn join_header(req: &Request, key: &'static str) -> String {
    let mut out = String::new();
    for h in req.headers().iter().filter(|h| h.field.equiv(key)) {
        if !out.is_empty() {
            out.push(',');
        }
        out.push_str(h.value.as_str());
    }
    out
}
const CLIENT_BINDINGS: &str = include_str!("../web/client-bindings.js");
const CLIENT_WASM: &[u8] = include_bytes!("../web/client.wasm");
const LOCALE_EN: &[u8] = include_bytes!("../web/locales/en.json");
const LOCALE_JA: &[u8] = include_bytes!("../web/locales/ja.json");
const LOCALE_ZH_HANS: &[u8] = include_bytes!("../web/locales/zh-Hans.json");
const LOCALE_ZH_HANT: &[u8] = include_bytes!("../web/locales/zh-Hant.json");
const LOCALE_ES: &[u8] = include_bytes!("../web/locales/es.json");
const LOCALE_PT_BR: &[u8] = include_bytes!("../web/locales/pt-BR.json");
const WEB_APP: &str = include_str!("../web/app.js");

fn web_release() -> &'static str {
    use sha2::{Digest, Sha256};
    static RELEASE: OnceLock<String> = OnceLock::new();
    RELEASE.get_or_init(|| {
        let mut hash = Sha256::new();
        for asset in [
            CLIENT_BINDINGS.as_bytes(),
            CLIENT_WASM,
            LOCALE_EN,
            LOCALE_JA,
            LOCALE_ZH_HANS,
            LOCALE_ZH_HANT,
            LOCALE_ES,
            LOCALE_PT_BR,
            WEB_APP.as_bytes(),
            include_bytes!("../web/index.html"),
            include_bytes!("../web/locale-boot.js"),
            include_bytes!("../web/access.js"),
            include_bytes!("../web/style.css"),
            include_bytes!("../web/select.css"),
            include_bytes!("../web/select.js"),
            include_bytes!("../web/surface-motion.js"),
            include_bytes!("../web/theme.js"),
            include_bytes!("../web/markdown.js"),
            include_bytes!("../web/vendor/marked-18.4.1.umd.js"),
            include_bytes!("../web/media.js"),
            include_bytes!("../web/media.css"),
            include_bytes!("../web/emoji.js"),
            include_bytes!("../web/vendor/emoji-18.json"),
            include_bytes!("../web/vendor/emoji-search-18.json"),
            include_bytes!("../web/manifest.webmanifest"),
        ] {
            hash.update((asset.len() as u64).to_be_bytes());
            hash.update(asset);
        }
        json!({"version":env!("CARGO_PKG_VERSION"),"build":rondclave::hex(&hash.finalize())})
            .to_string()
    })
}

#[derive(Default)]
struct ResponseOpts<'a> {
    cookie: Option<&'a str>,
    location: Option<&'a str>,
    refresh_ttl: Option<i64>,
    asset: Option<web_assets::Meta>,
}
fn respond(req: Request, status: u16, mime: &str, body: impl AsRef<[u8]>, cookie: Option<&str>) {
    send_response(
        req,
        status,
        mime,
        body,
        ResponseOpts {
            cookie,
            ..Default::default()
        },
    )
}
fn write_http11_close<R: Read>(
    response: Response<R>,
    mut writer: impl Write,
    status: u16,
    head: bool,
    body: &[u8],
) -> io::Result<()> {
    let mut headers = Vec::new();
    response.with_chunked_threshold(usize::MAX).raw_print(
        &mut headers,
        tiny_http::HTTPVersion(1, 1),
        &[],
        true,
        None,
    )?;
    let Some(head_bytes) = headers.strip_suffix(b"\r\n") else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "missing header terminator",
        ));
    };
    writer.write_all(head_bytes)?;
    writer.write_all(b"Connection: close\r\n\r\n")?;
    if status == 200 && !head {
        writer.write_all(body)?;
    }
    writer.flush()
}
fn send_response(
    req: Request,
    status: u16,
    mime: &str,
    body: impl AsRef<[u8]>,
    opts: ResponseOpts<'_>,
) {
    let ResponseOpts {
        cookie,
        location,
        refresh_ttl,
        asset,
    } = opts;
    let body = body.as_ref();
    let mut response = Response::new(
        tiny_http::StatusCode(status),
        Vec::new(),
        std::io::Cursor::new(body),
        Some(body.len()),
        None,
    );
    if let Some(to) = location {
        response.add_header(Header::from_bytes("Location", to).expect("fixed invite redirect"));
    }
    let csp = if status == 200
        && mime == "text/html; charset=utf-8"
        && matches!(req.url(), "/" | "/ui" | "/setup" | "/invite")
    {
        WEB_CSP
    } else {
        CSP
    };
    let cache_control = asset.map_or("no-store", |m| m.cache_control);
    for (k, v) in [
        ("Content-Type", mime),
        ("Content-Security-Policy", csp),
        (
            "Permissions-Policy",
            "publickey-credentials-create=(self), publickey-credentials-get=(self)",
        ),
        ("X-Content-Type-Options", "nosniff"),
        ("Referrer-Policy", "no-referrer"),
        ("Cache-Control", cache_control),
    ] {
        response.add_header(Header::from_bytes(k, v).expect("fixed header"));
    }
    if let Some(m) = asset {
        if let Some(etag) = m.etag {
            response.add_header(Header::from_bytes("ETag", etag).expect("fixed etag header"));
        }
        response
            .add_header(Header::from_bytes("Vary", "Accept-Encoding").expect("fixed vary header"));
        if status == 200 && m.br {
            response.add_header(
                Header::from_bytes("Content-Encoding", "br").expect("fixed encoding header"),
            );
        }
        if status == 304 {
            response.add_header(
                Header::from_bytes("Content-Length", m.representation_length.to_string())
                    .expect("fixed content-length header"),
            );
        }
    }
    if status == 200
        && matches!(req.url(), "/api/chat_whoami" | "/api/browser_sync")
        && !req.headers().iter().any(|h| h.field.equiv("Authorization"))
    {
        response.add_header(
            Header::from_bytes("X-Rondclave-Release", web_release()).expect("fixed release header"),
        );
        let live = if req.url()=="/api/browser_sync" && std::env::var("RCLV_BROWSER_DELTA").as_deref()==Ok("1") {
            "3-sse"
        } else {
            "hints-sse"
        };
        response.add_header(Header::from_bytes("X-Rondclave-Live",live).expect("fixed live header"));
    }
    if status == 200 && req.url() == "/api/chat_attachment" {
        response.add_header(
            Header::from_bytes(
                "Content-Disposition",
                "attachment; filename=\"attachment.json\"",
            )
            .expect("fixed header"),
        );
    }
    if let Some(v) = cookie {
        response.add_header(Header::from_bytes("Set-Cookie", v).expect("hex cookie"));
    }
    if let Some(ttl) = refresh_ttl {
        response.add_header(
            Header::from_bytes("X-Rondclave-Session-TTL", ttl.to_string())
                .expect("integer ttl header"),
        );
    }
    // tiny_http has a small pool of connection readers. A browser can open
    // more simultaneous connections than there are free readers and keep the
    // first batch idle while waiting for the rest. The library discards the
    // Connection header, so non-cacheable routes use its nonpersistent HTTP/1.0
    // Content-Length framing on loopback. Cacheable WASM/locale GETs reply
    // over HTTP/1.1 with an explicit Connection: close when the client speaks
    // HTTP/1.1 so browsers honor ETags and send conditional requests.
    let cacheable_http11 = asset.is_some_and(|m| m.etag.is_some())
        && matches!(status, 200 | 304)
        && *req.http_version() == (1, 1);
    let head = req.method() == &Method::Head;
    let mut writer = req.into_writer();
    if cacheable_http11 {
        let _ = write_http11_close(response, writer, status, head, body);
    } else if response
        .raw_print(&mut writer, tiny_http::HTTPVersion(1, 0), &[], head, None)
        .is_ok()
    {
        let _ = writer.flush();
    }
}
fn reject(req: Request, status: u16, code: &str) {
    respond(
        req,
        status,
        "application/json",
        json!({"error":{"code":code,"message":code}}).to_string(),
        None,
    )
}
fn handle(mut req: Request, state: &Arc<Shared>) {
    // A fixed DNS RP for browsers; the existing bearer bridge still uses loopback IP.
    let host = header(&req, "Host");
    let browser = host == state.origin.trim_start_matches("http://");
    if !browser && (host != state.bridge_host || req.method() != &Method::Post) {
        return reject(req, 403, "FORBIDDEN");
    }
    let cookies = header(&req, "Cookie");
    let cookie = |name: &str| {
        cookies
            .split(';')
            .find_map(|p| p.trim().strip_prefix(name))
            .filter(|v| v.len() == 64 && v.bytes().all(|b| b.is_ascii_hexdigit()))
    };
    let session = cookie("rondclave=");
    let flow = cookie("rondclave_sso=");
    if req.method() == &Method::Get && req.url().split('?').next() == Some(oidc_host::CALLBACK) {
        let next = req
            .url()
            .split_once('?')
            .and_then(|(_, q)| oidc_host::callback(state, flow, session, q));
        return send_response(
            req,
            303,
            "text/plain",
            Vec::new(),
            ResponseOpts {
                location: Some(next.as_deref().unwrap_or("/invite#error=sso")),
                ..Default::default()
            },
        );
    }
    let origin = header(&req, "Origin");
    let same = browser && origin == state.origin;
    if !origin.is_empty() && !same {
        return reject(req, 403, "FORBIDDEN");
    }
    if req.url() == "/events/live" {
        if std::env::var("RCLV_BROWSER_DELTA").as_deref()!=Ok("1") {
            return reject(req,404,"NOT_FOUND");
        }
        if req.method()!=&Method::Post || !same ||
            req.headers().iter().any(|h| h.field.equiv("Authorization")) ||
            header(&req,"Content-Type").split(';').next()!=Some("application/json") {
            return reject(req,403,"FORBIDDEN");
        }
        let Some(cookie)=session else { return reject(req,401,"UNAUTHORIZED") };
        let screen=header(&req,"X-Rondclave-Screen");
        if !screen.is_empty() && (screen.len()!=64 || !screen.bytes().all(|b| b.is_ascii_hexdigit())) {
            return reject(req,401,"UNAUTHORIZED");
        }
        let token=format!("{cookie}{screen}");
        return state.browser_streams.open(req,state,&token);
    }
    if req.method() == &Method::Get && req.url() == "/events" {
        // EventSource may omit Origin on same-origin GET requests.
        let own_fetch = !req.headers().iter().any(|h| h.field.equiv("Origin"))
            && header(&req, "Sec-Fetch-Site") == "same-origin";
        if !(same || own_fetch) {
            return reject(req, 403, "FORBIDDEN");
        }
        if req.headers().iter().any(|h| h.field.equiv("Authorization")) || session.is_none() {
            return reject(req, 401, "UNAUTHORIZED");
        }
        return state.streams.open(req, state, session.unwrap_or_default());
    }
    if req.method() == &Method::Get {
        let (mime, body): (&str, &[u8]) = match req.url() {
            "/" | "/ui" | "/setup" | "/invite" => (
                "text/html; charset=utf-8",
                include_bytes!("../web/index.html"),
            ),
            "/access.js" => (
                "text/javascript; charset=utf-8",
                concat!(
                    "'use strict';\n",
                    include_str!("../web/locale-boot.js"),
                    "\n",
                    include_str!("../web/access.js"),
                )
                .as_bytes(),
            ),
            "/app.js" => {
                static APP_JS: OnceLock<Vec<u8>> = OnceLock::new();
                let script = APP_JS.get_or_init(|| {
                    format!(
                        "'use strict';\nconst runningAppRelease = {};\n{CLIENT_BINDINGS}\n{WEB_APP}",
                        web_release(),
                    )
                    .into_bytes()
                });
                ("text/javascript; charset=utf-8", script.as_slice())
            }
            "/client.wasm" => ("application/wasm", CLIENT_WASM),
            "/locales/en.json" => ("application/json; charset=utf-8", LOCALE_EN),
            "/locales/ja.json" => ("application/json; charset=utf-8", LOCALE_JA),
            "/locales/zh-Hans.json" => ("application/json; charset=utf-8", LOCALE_ZH_HANS),
            "/locales/zh-Hant.json" => ("application/json; charset=utf-8", LOCALE_ZH_HANT),
            "/locales/es.json" => ("application/json; charset=utf-8", LOCALE_ES),
            "/locales/pt-BR.json" => ("application/json; charset=utf-8", LOCALE_PT_BR),
            "/emoji.js" => (
                "text/javascript; charset=utf-8",
                concat!(
                    "/*\n",
                    include_str!("../web/vendor/unicode-LICENSE.txt"),
                    "\n*/\n\"use strict\";\nconst emojiPalette = ",
                    include_str!("../web/vendor/emoji-18.json"),
                    ";\n",
                    include_str!("../web/emoji.js")
                )
                .as_bytes(),
            ),
            "/emoji-search-18.v2.json" => (
                "application/json; charset=utf-8",
                include_bytes!("../web/vendor/emoji-search-18.json"),
            ),
            "/theme.js" => (
                "text/javascript; charset=utf-8",
                include_bytes!("../web/theme.js"),
            ),
            "/media.js" => (
                "text/javascript; charset=utf-8",
                include_bytes!("../web/media.js"),
            ),
            "/media.css" => (
                "text/css; charset=utf-8",
                include_bytes!("../web/media.css"),
            ),
            "/markdown.js" => (
                "text/javascript; charset=utf-8",
                concat!(
                    "/*\n",
                    include_str!("../web/vendor/marked-LICENSE.txt"),
                    "\n*/\n",
                    include_str!("../web/vendor/marked-18.4.1.umd.js"),
                    "\n;\n",
                    include_str!("../web/markdown.js")
                )
                .as_bytes(),
            ),
            "/select.css" => (
                "text/css; charset=utf-8",
                include_bytes!("../web/select.css"),
            ),
            "/surface-motion.js" => (
                "text/javascript; charset=utf-8",
                include_bytes!("../web/surface-motion.js"),
            ),
            "/select.js" => (
                "text/javascript; charset=utf-8",
                include_bytes!("../web/select.js"),
            ),
            "/style.css" => (
                "text/css; charset=utf-8",
                include_bytes!("../web/style.css"),
            ),
            "/manifest.webmanifest" => (
                "application/manifest+json",
                include_bytes!("../web/manifest.webmanifest"),
            ),
            "/logo.svg" => ("image/svg+xml", include_bytes!("../web/logo.svg")),
            "/ink-icons.svg" => ("image/svg+xml", include_bytes!("../web/ink-icons.svg")),
            "/favicon.svg" => ("image/svg+xml", include_bytes!("../web/favicon.svg")),
            "/favicon-32.png" => ("image/png", include_bytes!("../web/favicon-32.png")),
            "/apple-touch-icon.png" => ("image/png", include_bytes!("../web/apple-touch-icon.png")),
            "/icon-192.png" => ("image/png", include_bytes!("../web/icon-192.png")),
            "/icon-512.png" => ("image/png", include_bytes!("../web/icon-512.png")),
            "/icon-maskable.png" => ("image/png", include_bytes!("../web/icon-maskable.png")),
            _ => return reject(req, 404, "NOT_FOUND"),
        };
        let accept = join_header(&req, "Accept-Encoding");
        let inm = join_header(&req, "If-None-Match");
        if let Some(prepared) = web_assets::prepare(req.url(), body, &accept, &inm) {
            return send_response(
                req,
                prepared.status,
                mime,
                prepared.body,
                ResponseOpts {
                    asset: Some(prepared.meta),
                    ..Default::default()
                },
            );
        }
        return respond(req, 200, mime, body, None);
    }
    let path = req.url().to_string();
    let (op, ceremony) = match path.as_str() {
        "/auth/begin" => ("begin", true),
        "/auth/finish" => ("finish", true),
        "/auth/sso/start" => ("start", true),
        "/auth/sso/providers" => ("providers", true),
        other => match other.strip_prefix("/api/") {
            Some(op)
                if !op.starts_with("auth_")
                    && !op.starts_with("sso_")
                    && op != "admin_setup"
                    && op != "login" =>
            {
                (op, false)
            }
            _ => return reject(req, 404, "NOT_FOUND"),
        },
    };
    let content = header(&req, "Content-Type");
    if req.method() != &Method::Post || content.split(';').next() != Some("application/json") {
        return reject(req, 400, "INVALID_INPUT");
    }
    let bearer = req.headers().iter().any(|h| h.field.equiv("Authorization"));
    let raw_cookie = session;
    let guarded;
    let session = if !bearer
        && !matches!(op, "providers" | "start")
        && req
            .headers()
            .iter()
            .any(|h| h.field.equiv("X-Rondclave-Screen"))
    {
        let key = header(&req, "X-Rondclave-Screen");
        if !same
            || session.is_none()
            || key.len() != 64
            || !key.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return reject(req, 401, "UNAUTHORIZED");
        }
        guarded = format!("{}{key}", session.unwrap_or_default());
        Some(guarded.as_str())
    } else {
        session
    };
    let auth = header(&req, "Authorization");
    // An explicitly supplied credential must not silently fall back to the
    // browser session if it is malformed or duplicated.
    let auth = if bearer {
        if ceremony || op == "browser_sync" {
            return reject(req, 401, "UNAUTHORIZED");
        }
        let Some(token) = auth.strip_prefix("Bearer ") else {
            return reject(req, 401, "UNAUTHORIZED");
        };
        if rondclave::is_room_key(token) {
            Some(Auth::RoomAgent(token))
        } else if token.len() == 64
            && token
                .bytes()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
        {
            Some(Auth::Agent(token))
        } else {
            return reject(req, 401, "UNAUTHORIZED");
        }
    } else if !same {
        return reject(req, 403, "FORBIDDEN");
    } else if ceremony {
        None
    } else if let Some(token) = session {
        Some(Auth::Session(token))
    } else {
        return reject(req, 401, "UNAUTHORIZED");
    };
    let max = match op {
        "chat_presence" => 4 * 1024,
        "browser_sync" => 48 * 1024,
        "chat_send" => MAX_SEND,
        "chat_upload" => 1040 * 1024,
        "chat_set_avatar" => 192 * 1024,
        _ => MAX_BODY,
    };
    let mut bytes = vec![];
    if req
        .as_reader()
        .take(max as u64 + 1)
        .read_to_end(&mut bytes)
        .is_err()
        || bytes.len() > max
    {
        return reject(req, 413, "TOO_LONG");
    }
    let Ok(args) = serde_json::from_slice::<V>(&bytes) else {
        return reject(req, 400, "INVALID_INPUT");
    };
    let Some(auth) = auth else {
        if matches!(op, "providers" | "start") {
            let (reply, cookie) = oidc_host::start(state, session, op, &args)
                .unwrap_or_else(|e| (Reply::error(e), None));
            return respond(
                req,
                reply.status,
                "application/json",
                reply.data.to_string(),
                cookie.as_deref(),
            );
        }
        let mut reply =
            passkey_host::handle(state, session, flow, op, &args).unwrap_or_else(Reply::error);
        if reply.wake {
            state.wake.notify_all();
        }
        let mut cookie = reply
            .data
            .as_object_mut()
            .and_then(|data| data.remove("session"))
            .and_then(|value| {
                value.as_str().map(|token| {
                    format!(
                        "rondclave={token}; Path=/; Max-Age={}; HttpOnly; SameSite=Strict",
                        rondclave::SESSION_TTL
                    )
                })
            });
        if op == "finish"
            && reply.status == 200
            && reply.data["status"] == "pending"
            && reply.data["method"] == "sso"
        {
            cookie = Some("rondclave_sso=; Path=/auth; Max-Age=0; HttpOnly; SameSite=Lax".into());
        }
        return respond(
            req,
            reply.status,
            "application/json",
            reply.data.to_string(),
            cookie.as_deref(),
        );
    };
    let start = Instant::now();
    let mut hub = match state.hub.lock() {
        Ok(v) => v,
        Err(_) => return reject(req, 503, "UNAVAILABLE"),
    };
    let mut reply = hub.call(auth, op, &args).unwrap_or_else(Reply::error);
    let mut refresh_ttl = reply.session_refresh_ttl;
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
            if next.status == 200 && next.session_refresh_ttl.is_some() {
                refresh_ttl = next.session_refresh_ttl;
            }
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
    state.streams.publish(&hub, &reply);
    state.browser_streams.publish(&hub, &reply);
    state.browser_streams.publish_presence(&hub, &reply);
    drop(hub);
    if op == "admin_access" && args["pending_only"] == true && reply.status == 200 {
        oidc_host::label_requests(&mut reply.data);
    }
    let mut emit_ttl = None;
    let cookie: Option<String> = if op == "logout" && reply.status == 200 {
        Some("rondclave=; Path=/; Max-Age=0; HttpOnly; SameSite=Strict".into())
    } else if reply.status == 200 {
        if let (Some(ttl), Some(c)) = (refresh_ttl, raw_cookie) {
            assert_eq!(c.len(), 64);
            emit_ttl = Some(ttl);
            Some(format!(
                "rondclave={c}; Path=/; Max-Age={ttl}; HttpOnly; SameSite=Strict"
            ))
        } else {
            None
        }
    } else {
        None
    };
    send_response(
        req,
        reply.status,
        "application/json",
        reply.data.to_string(),
        ResponseOpts {
            cookie: cookie.as_deref(),
            refresh_ttl: emit_ttl,
            ..Default::default()
        },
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
    let who = request("chat_whoami", &json!({}));
    if who["id"] != id {
        return Err("Cannot verify agent identity at this endpoint".into());
    }
    let mut dispatch = mcp::agent_dispatcher(&who, request);
    let mut input = io::stdin().lock();
    let mut out = io::stdout().lock();
    let mut line = Vec::with_capacity(4096);
    loop {
        line.clear();
        if input
            .by_ref()
            .take((MAX_SEND + 1) as u64)
            .read_until(b'\n', &mut line)?
            == 0
        {
            break;
        }
        if line.len() > MAX_SEND {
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
            Ok(v) => dispatch(&v),
            Err(_) => Some(mcp::failure(V::Null, -32700, "Parse error")),
        };
        if let Some(v) = reply {
            writeln!(out, "{v}")?;
            out.flush()?
        }
    }
    Ok(())
}
