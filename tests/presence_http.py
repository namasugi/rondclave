#!/usr/bin/env python3
"""Stdlib-only HTTP + SSE integration test for Wave 2 presence & AI read receipts."""
import contextlib
import hashlib
import hmac
import http.client
import json
import os
from pathlib import Path
import secrets
import socket
import sqlite3
import subprocess as sp
import sys
import tempfile
import threading
import time

sys.dont_write_bytecode = True

ROOT = Path(__file__).resolve().parents[1]
BIN = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target")) / "debug" / "rclv"


def free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def session_key_hash(owner_hash, token):
    msg = json.dumps(["browser-session", token], separators=(",", ":")).encode()
    return hmac.new(owner_hash.encode(), msg, hashlib.sha256).hexdigest()


def wait_ready(port):
    deadline = time.monotonic() + 8
    while time.monotonic() < deadline:
        try:
            with socket.create_connection(("localhost", port), timeout=0.2):
                return
        except OSError:
            time.sleep(0.05)
    raise RuntimeError("rclv server did not start in time")


def api_post(port, origin, op, payload, cookie_val=None, bearer=None):
    headers = {"Content-Type": "application/json"}
    if bearer is not None:
        headers["Authorization"] = f"Bearer {bearer}"
    else:
        headers["Origin"] = origin
        headers["Cookie"] = f"rondclave={cookie_val}"
    with contextlib.closing(http.client.HTTPConnection("localhost", port, timeout=5)) as conn:
        conn.request("POST", f"/api/{op}", json.dumps(payload), headers)
        res = conn.getresponse()
        return res.status, json.loads(res.read())


def sse_reader(sock, out_events, stop_event):
    buf = b""
    sock.settimeout(0.2)
    # Skip HTTP response headers
    while b"\r\n\r\n" not in buf and not stop_event.is_set():
        try:
            chunk = sock.recv(4096)
            if not chunk:
                return
            buf += chunk
        except socket.timeout:
            continue
    if b"\r\n\r\n" not in buf:
        return
    rest = buf.split(b"\r\n\r\n", 1)[1]
    text_buf = ""
    # Read chunked HTTP/1.1 body
    while not stop_event.is_set():
        while b"\r\n" not in rest and not stop_event.is_set():
            try:
                chunk = sock.recv(4096)
                if not chunk:
                    return
                rest += chunk
            except socket.timeout:
                continue
        if b"\r\n" not in rest:
            return
        size_line, rest = rest.split(b"\r\n", 1)
        size = int(size_line.split(b";", 1)[0], 16)
        if size == 0:
            return
        while len(rest) < size + 2:
            try:
                chunk = sock.recv(4096)
                if not chunk:
                    return
                rest += chunk
            except socket.timeout:
                if stop_event.is_set():
                    return
        payload = rest[:size].decode("utf-8")
        rest = rest[size + 2:]
        text_buf += payload
        while "\n\n" in text_buf:
            frame, text_buf = text_buf.split("\n\n", 1)
            for line in frame.splitlines():
                if line.startswith("data: "):
                    raw = line[6:]
                    if raw.startswith("{"):
                        out_events.append(json.loads(raw))


def open_sse(port, origin, cookie_val, room, presence):
    sock = socket.create_connection(("localhost", port), timeout=5)
    body = json.dumps({"room": room, **({"presence": True} if presence else {})}).encode()
    req = (
        f"POST /events/live HTTP/1.1\r\n"
        f"Host: localhost:{port}\r\n"
        f"Origin: {origin}\r\n"
        f"Cookie: rondclave={cookie_val}\r\n"
        f"Content-Type: application/json\r\n"
        f"Content-Length: {len(body)}\r\n\r\n"
    ).encode() + body
    sock.sendall(req)
    events = []
    stop = threading.Event()
    t = threading.Thread(target=sse_reader, args=(sock, events, stop), daemon=True)
    t.start()
    return sock, events, stop, t


def wait_for(events, pred, timeout=4.0):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        for ev in list(events):
            if pred(ev):
                return ev
        time.sleep(0.02)
    raise AssertionError(f"timed out waiting for event; seen={events}")


def main():
    with tempfile.TemporaryDirectory(prefix="rclv-pres-http-") as tmp:
        home = Path(tmp)
        env = dict(os.environ, RONDCLAVE_HOME=tmp, RCLV_BROWSER_DELTA="1")
        sp.run([str(BIN), "init"], env=env, check=True, stdout=sp.DEVNULL)
        sp.run([str(BIN), "agent", "add", "bot", "--name", "Bot"], env=env, check=True, stdout=sp.DEVNULL)
        bot_token = (home / "agent-bot.token").read_text().strip()

        secret = (home / "owner.token").read_text().strip()
        owner_hash = hashlib.sha256(secret.encode()).hexdigest()
        owner_cookie = secrets.token_hex(32)
        member_cookie = secrets.token_hex(32)
        now = int(time.time())

        db_path = home / "rondclave.sqlite3"
        with sqlite3.connect(db_path) as conn:
            conn.execute(
                "INSERT INTO identities(id,display_name,role,kind,created_at) VALUES('alice','Alice','agent','human',?)",
                (now,),
            )
            conn.execute("INSERT INTO membership(id,role,permission,since_seq) VALUES('alice','member','write',0)")
            conn.execute(
                "INSERT INTO passkeys(id,identity_id,user_id,credential,stamp,created_at,last_used_at) "
                "VALUES('pk-owner','boss','u0','{}','s0',?,?),('pk-alice','alice','u1','{}','s1',?,?)",
                (now, now, now, now),
            )
            conn.execute(
                "INSERT INTO browser_sessions(hash,passkey_id,created_at,expires) VALUES(?,'pk-owner',?,?),(?,'pk-alice',?,?)",
                (session_key_hash(owner_hash, owner_cookie), now, now + 86400,
                 session_key_hash(owner_hash, member_cookie), now, now + 86400),
            )
            conn.commit()

        port = free_port()
        origin = f"http://localhost:{port}"
        proc = sp.Popen([str(BIN), "open", "--port", str(port)], env=env, stdout=sp.DEVNULL, stderr=sp.PIPE)
        try:
            wait_ready(port)

            st, room_obj = api_post(
                port, origin, "chat_create_room",
                {"name": "General", "visibility": "open", "client_room_id": "g1"},
                cookie_val=owner_cookie,
            )
            assert st == 200
            room = room_obj["id"]

            # Legacy SSE subscriber (no presence: true) and presence-enabled SSE subscriber.
            s_old, ev_old, stop_old, t_old = open_sse(port, origin, owner_cookie, room, presence=False)
            s_new, ev_new, stop_new, t_new = open_sse(port, origin, owner_cookie, room, presence=True)
            try:
                snap = wait_for(ev_new, lambda e: e.get("type") == "snapshot")
                assert snap["cursor"] == 1
                wait_for(ev_old, lambda e: e.get("type") == "snapshot")

                # 1. Human typing -> out-of-band presence frame with no cursor field.
                st, res = api_post(port, origin, "chat_presence", {"room_id": room, "state": "typing"}, cookie_val=member_cookie)
                assert st == 200 and res == {"ok": True, "ttl_s": 6}
                p1 = wait_for(ev_new, lambda e: e.get("type") == "presence" and len(e["items"]) == 1)
                assert "cursor" not in p1
                assert p1["items"][0]["id"] == "alice" and p1["items"][0]["state"] == "typing"

                # 2. Agent thinking -> both alice and bot in presence items.
                st, res = api_post(port, origin, "chat_presence", {"room_id": room, "state": "thinking"}, bearer=bot_token)
                assert st == 200 and res == {"ok": True, "ttl_s": 45}
                p2 = wait_for(ev_new, lambda e: e.get("type") == "presence" and len(e["items"]) == 2)
                assert {x["id"]: x["state"] for x in p2["items"]} == {"alice": "typing", "bot": "thinking"}

                # 3. Bot sends message -> delta cursor is 2 (no cursor gap!) and bot clears from presence.
                st, msg = api_post(
                    port, origin, "chat_send",
                    {"room_id": room, "body": "done thinking", "client_msg_id": "b1", "epoch": 0},
                    bearer=bot_token,
                )
                assert st == 200
                delta = wait_for(ev_new, lambda e: e.get("type") == "delta")
                assert delta["cursor"] == 2
                p3 = wait_for(
                    ev_new,
                    lambda e: e.get("type") == "presence" and [x["id"] for x in e["items"]] == ["alice"],
                )
                assert p3["items"][0]["id"] == "alice"

                # 4. Alice clears typing -> empty presence items.
                st, res = api_post(port, origin, "chat_presence", {"room_id": room, "state": "idle"}, cookie_val=member_cookie)
                assert st == 200 and res == {"ok": True, "ttl_s": 0}
                wait_for(ev_new, lambda e: e.get("type") == "presence" and e["items"] == [])

                # 5. Legacy subscriber NEVER received any presence frame.
                assert not any(e.get("type") == "presence" for e in ev_old)

                # 6. chat_seen include_ai toggle works cleanly over HTTP.
                st, who = api_post(port, origin, "chat_whoami", {}, cookie_val=owner_cookie)
                assert st == 200
                cache = {"id": who["id"], "role": who["role"], "generation": who["generation"]}
                st, plain_seen = api_post(
                    port, origin, "chat_seen",
                    {"room_id": room, "seqs": [msg["seq"]], "cache": cache},
                    cookie_val=owner_cookie,
                )
                assert st == 200 and set(plain_seen.keys()) == {"counts"}
                st, ai_seen = api_post(
                    port, origin, "chat_seen",
                    {"room_id": room, "seqs": [msg["seq"]], "cache": cache, "include_ai": True},
                    cookie_val=owner_cookie,
                )
                assert st == 200 and set(ai_seen.keys()) == {"counts", "ai_counts"}
            finally:
                stop_old.set()
                stop_new.set()
                s_old.close()
                s_new.close()
                t_old.join(timeout=2)
                t_new.join(timeout=2)
        finally:
            proc.terminate()
            proc.wait(timeout=5)


if __name__ == "__main__":
    main()
