#!/usr/bin/env python3
"""Stdlib-only HTTP integration test for 90-day session cookies and sliding refresh."""
import contextlib
import hashlib
import hmac
import http.client
from http.cookies import SimpleCookie
import json
import os
from pathlib import Path
import secrets
import socket
import sqlite3
import subprocess as sp
import sys
import tempfile
import time

sys.dont_write_bytecode = True

ROOT = Path(__file__).resolve().parents[1]
BIN = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target")) / "debug" / "rclv"
SESSION_TTL = 90 * 86_400


def free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def api_post(port, origin, op, payload, cookie_val, screen_key=None):
    headers = {
        "Content-Type": "application/json",
        "Origin": origin,
        "Cookie": f"rondclave={cookie_val}",
    }
    if screen_key is not None:
        headers["X-Rondclave-Screen"] = screen_key
    with contextlib.closing(http.client.HTTPConnection("localhost", port, timeout=5)) as conn:
        conn.request("POST", f"/api/{op}", json.dumps(payload), headers)
        res = conn.getresponse()
        body = json.loads(res.read())
        return res.status, {k.lower(): v for k, v in res.getheaders()}, body


def session_key_hash(owner_hash, token):
    msg = json.dumps(["browser-session", token], separators=(",", ":")).encode()
    return hmac.new(owner_hash.encode(), msg, hashlib.sha256).hexdigest()


def wait_ready(port):
    deadline = time.monotonic() + 8
    while time.monotonic() < deadline:
        try:
            with socket.create_connection(("127.0.0.1", port), timeout=0.2):
                return
        except OSError:
            time.sleep(0.05)
    raise RuntimeError("rclv server did not start in time")


def main():
    with tempfile.TemporaryDirectory(prefix="rclv-sess-http-") as tmp:
        home = Path(tmp)
        env = dict(os.environ, RONDCLAVE_HOME=tmp)
        sp.run([str(BIN), "init"], env=env, check=True, stdout=sp.DEVNULL)

        secret = (home / "owner.token").read_text().strip()
        owner_hash = hashlib.sha256(secret.encode()).hexdigest()
        raw_cookie = secrets.token_hex(32)
        s_hash = session_key_hash(owner_hash, raw_cookie)
        now = int(time.time())

        db_path = home / "rondclave.sqlite3"
        with sqlite3.connect(db_path) as conn:
            conn.execute(
                "INSERT INTO passkeys(id,identity_id,user_id,credential,stamp,created_at,last_used_at) "
                "VALUES('pk1','boss','u1','{}','st1',?,?)",
                (now, now),
            )
            # Legacy 12h expiry triggers immediate sliding refresh on first HTTP call.
            conn.execute(
                "INSERT INTO browser_sessions(hash,passkey_id,created_at,expires) VALUES(?,'pk1',?,?)",
                (s_hash, now, now + 43200),
            )
            conn.commit()

        port = free_port()
        origin = f"http://localhost:{port}"
        proc = sp.Popen(
            [str(BIN), "open", "--port", str(port)],
            env=env,
            stdout=sp.DEVNULL,
            stderr=sp.PIPE,
        )
        try:
            wait_ready(port)

            # 1. First API call refreshes legacy 12h session to 90d.
            status, headers, who = api_post(port, origin, "chat_whoami", {}, raw_cookie)
            assert status == 200, (status, who)
            assert headers.get("x-rondclave-session-ttl") == str(SESSION_TTL)
            sc = SimpleCookie(headers["set-cookie"])["rondclave"]
            assert sc.value == raw_cookie and len(sc.value) == 64
            assert str(sc["max-age"]) == str(SESSION_TTL)
            assert sc["path"] == "/" and sc["httponly"] and sc["samesite"] == "Strict"

            # 2. Second API call within 24h is throttled (no Set-Cookie or TTL header).
            status, headers, _ = api_post(port, origin, "chat_whoami", {}, raw_cookie)
            assert status == 200
            assert "x-rondclave-session-ttl" not in headers
            assert "set-cookie" not in headers

            # 3. Enable screen lock and verify refresh emits ONLY 64-char cookie (never screen_key).
            viewer = {"id": who["id"], "role": who["role"], "generation": who["generation"]}
            status, headers, locked = api_post(
                port, origin, "session_lock", {"enabled": True, "viewer": viewer}, raw_cookie
            )
            assert status == 200 and locked["locked"] is True
            assert "x-rondclave-session-ttl" not in headers
            screen_key = locked["screen_key"]
            assert len(screen_key) == 64 and screen_key != raw_cookie

            with sqlite3.connect(db_path) as conn:
                conn.execute("UPDATE browser_sessions SET expires = ?", (now + 43200,))
                conn.commit()

            status, headers, _ = api_post(
                port, origin, "chat_whoami", {}, raw_cookie, screen_key=screen_key
            )
            assert status == 200
            assert headers.get("x-rondclave-session-ttl") == str(SESSION_TTL)
            sc = SimpleCookie(headers["set-cookie"])["rondclave"]
            assert sc.value == raw_cookie, f"expected 64-char cookie only, got len={len(sc.value)}"
            assert len(sc.value) == 64 and screen_key not in sc.value
            assert str(sc["max-age"]) == str(SESSION_TTL)

            # 4. Also verify admin_agents response preserves headers when refresh triggers.
            with sqlite3.connect(db_path) as conn:
                conn.execute("UPDATE browser_sessions SET expires = ?", (now + 43200,))
                conn.commit()
            status, headers, agents = api_post(
                port, origin, "admin_agents", {}, raw_cookie, screen_key=screen_key
            )
            assert status == 200 and isinstance(agents, list)
            assert headers.get("x-rondclave-session-ttl") == str(SESSION_TTL)
            sc = SimpleCookie(headers["set-cookie"])["rondclave"]
            assert sc.value == raw_cookie and len(sc.value) == 64

            # 5. Logout clears cookie (Max-Age=0) and omits X-Rondclave-Session-TTL.
            status, headers, out = api_post(
                port, origin, "logout", {}, raw_cookie, screen_key=screen_key
            )
            assert status == 200 and out == {"ok": True}
            assert "x-rondclave-session-ttl" not in headers
            sc = SimpleCookie(headers["set-cookie"])["rondclave"]
            assert sc.value == "" and str(sc["max-age"]) == "0"
        finally:
            proc.terminate()
            proc.wait(timeout=5)


if __name__ == "__main__":
    main()
