//! Setup is a local operator command, never an unauthenticated HTTP endpoint.
use super::{hash, native, write_token, App, Auth, Hub, USAGE};
use qrcode::{render::unicode::Dense1x2, QrCode};
use serde_json::json;
use std::{
    io::{self, IsTerminal},
    path::Path,
};
use url::Url;

pub fn local_origin(port: u16) -> String {
    if port == 80 {
        "http://localhost".to_owned()
    } else {
        format!("http://localhost:{port}")
    }
}

fn worker_origin(value: &str) -> App<()> {
    let url = Url::parse(value)?;
    let domain = url.domain().ok_or("Use a DNS name, not an IP address")?;
    if url.scheme() != "https"
        || url.origin().ascii_serialization() != value
        || url.port() == Some(0)
        || domain.len() > 253
        || domain.ends_with('.')
        || !(domain.contains('.') || domain == "localhost")
        || domain.split('.').any(|label| {
            label.is_empty()
                || label.len() > 63
                || label.starts_with('-')
                || label.ends_with('-')
                || !label
                    .bytes()
                    .all(|ch| ch.is_ascii_alphanumeric() || ch == b'-')
        })
    {
        return Err("Use the canonical HTTPS origin, e.g. https://chat.example.com".into());
    }
    Ok(())
}

fn show(link: &str, qr: bool) {
    // Only the operator terminal gets the QR; the link is the only stdout
    // record for callers that open the URL without logging it.
    if qr && io::stdout().is_terminal() && io::stderr().is_terminal() {
        if let Ok(code) = QrCode::new(link.as_bytes()) {
            let art = code.render::<Dense1x2>().module_dimensions(1, 1).build();
            for line in art.lines() {
                eprintln!("\x1b[30;107m{line}\x1b[0m");
            }
        }
    }
    eprintln!("Private setup link, valid for 10 minutes. Do not share or log it.");
    println!("{link}");
}

pub fn worker(origin: &str, path: &str) -> App<()> {
    worker_origin(origin)?;
    let token = native::random().map_err(|_| "OS random unavailable")?;
    let expires = native::now().map_err(|_| "Clock unavailable")? + 600;
    // This file contains only the digest and configuration. Never export the
    // setup capability itself or rotate an existing Hub's signing secret.
    write_token(
        Path::new(path),
        &format!(
            "RCLV_ORIGIN={origin}\nRCLV_SETUP_HASH={}\nRCLV_SETUP_EXPIRES={expires}",
            hash(&token)
        ),
    )?;
    eprintln!("Install the three settings in the Worker before opening the link.");
    show(&format!("{origin}/setup#{token}"), true);
    Ok(())
}

/// No network or owner secret. The connector gets a fresh capability, not
/// the agent token. The Worker gets just its origin/agent-bound verifier.
pub fn inbox_key(origin: &str, id: &str, file: &Path, out: &Path) -> App<()> {
    use std::{fs::DirBuilder, os::unix::fs::DirBuilderExt};
    worker_origin(origin)?;
    if !(1..=48).contains(&id.len())
        || id == rondclave::OWNER
        || !id
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'_' | b'-'))
    {
        return Err("Expected an agent ID".into());
    }
    let token = super::read_token(file)?;
    if token.bytes().any(|c| c.is_ascii_uppercase()) {
        return Err("Expected a lowercase agent token".into());
    }
    let key = format!(
        "ri1_{}",
        native::random().map_err(|_| "OS random unavailable")?
    );
    let expires = native::now().map_err(|_| "Clock unavailable")? + rondclave::mcp::KEY_TTL;
    let verifier = rondclave::mcp::inbox_verifier(origin, id, expires, &hash(&token), &key);
    DirBuilder::new().mode(0o700).create(out)?;
    super::secure(out, true)?;
    write_token(&out.join("connector.token"), &key)?;
    write_token(
        &out.join(".env.inbox"),
        &format!("RCLV_INBOX_MCP={verifier}"),
    )?;
    let date = time::OffsetDateTime::from_unix_timestamp(expires)?
        .format(&time::format_description::well_known::Rfc3339)?;
    eprintln!("Inbox key expires {date}. Worker: .env.inbox; connector only: connector.token.");
    Ok(())
}

pub fn local(hub: &mut Hub, port: u16) -> App<()> {
    if port == 0 {
        return Err(USAGE.into());
    }
    let origin = local_origin(port);
    let reply = hub
        .call(Auth::LocalAdmin, "admin_setup", &json!({"origin":origin}))
        .map_err(|f| match f.0 {
            "CONFLICT" => "An owner is already enrolled. Use a passkey or the recovery code.",
            _ => f.1,
        })?;
    let token = reply.data["token"].as_str().ok_or("Setup is unavailable")?;
    show(&format!("{origin}/setup#{token}"), false);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn origins_are_canonical() {
        assert_eq!(local_origin(80), "http://localhost");
        assert_eq!(local_origin(8080), "http://localhost:8080");
        for ok in ["https://chat.example", "https://localhost:8443"] {
            assert!(worker_origin(ok).is_ok());
        }
        for no in [
            "http://chat.example",
            "https://127.0.0.1",
            "https://chat.example:443",
            "https://chat.example:0",
            "https://chat.example./",
            "https://user@chat.example",
            "https://chat.example/path",
            "https://chat.example?x",
            "https://chat.example#x",
        ] {
            assert!(worker_origin(no).is_err(), "{no}");
        }
    }
}
