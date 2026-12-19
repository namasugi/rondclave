#!/usr/bin/env python3
"""Loopback-only checks. Requires Playwright Chromium for a disposable passkey."""
import concurrent.futures as futures
import contextlib
import base64
import hashlib
import http.client
import http.server
import json
import os
from pathlib import Path
import secrets
import signal
import socket
import ssl
import struct
import subprocess as sp
import sys
import tempfile
import threading
import time
import re
import zlib

from playwright.sync_api import sync_playwright

sys.dont_write_bytecode = True
from ui.passkey_fixture import login_owner, owner_page, setup_owner  # noqa: E402

ROOT = Path(__file__).resolve().parents[1]
os.chdir(ROOT)
BIN = Path(os.environ.get("CARGO_TARGET_DIR", "target")).resolve() / "debug" / "rclv"
WRANGLER = os.environ.get("WRANGLER", "wrangler")


def free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def fixture_connection(timeout):
    # The only TLS peer here is Wrangler with an ephemeral, self-signed test cert.
    # Restrict the relaxed test trust to this hard-coded loopback endpoint.
    if origin == f"https://localhost:{port}":
        return http.client.HTTPSConnection("localhost", port, timeout=timeout,
                                           context=ssl._create_unverified_context())
    assert origin == f"http://localhost:{port}"
    return http.client.HTTPConnection("localhost", port, timeout=timeout)


@contextlib.contextmanager
def server(cloud, *, persist=None, variables=None, local_tls=None, wrangler_config=None, log_path=None):
    global port, origin, cookie, token_file
    with tempfile.TemporaryDirectory(prefix="rondclave-test-") as directory:
        home = Path(directory)
        port = free_port()
        if local_tls is not None and local_tls != cloud:
            raise ValueError("WebAuthn uses HTTPS on workerd, HTTP on native localhost")
        origin = ("https" if cloud else "http") + f"://localhost:{port}"
        cookie = ""
        token_file = home / "agent-bot.token"
        env = dict(os.environ, RONDCLAVE_HOME=directory, WRANGLER_SEND_METRICS="false",
                   WRANGLER_HIDE_BANNER="true", RONDCLAVE_GUARD="0")
        if cloud:
            dev_vars = home / ".env"
            setup = [BIN, "setup", "--origin", origin, "--out", dev_vars]
            cmd = [WRANGLER, "dev", "--local", "--ip", "127.0.0.1", "--port", str(port),
                   "--inspector-port", str(free_port()), "--env-file", str(dev_vars),
                   "--local-protocol", "https",
                   "--persist-to", str(persist or home / "state")]
            if wrangler_config is not None:
                cmd.extend(["--config", str(wrangler_config)])
            for key, value in (variables or {}).items():
                cmd.extend(["--var", f"{key}:{value}"])
        else:
            for args in [["init"], ["agent", "add", "bot", "--name", "テストAI"]]:
                sp.run([BIN, *args], env=env, check=True, stdout=sp.DEVNULL)
            setup = [BIN, "setup", "--port", str(port)]
            assert (home / "rondclave.sqlite3").is_file()
            assert token_file.stat().st_mode & 0o777 == 0o600
            cmd = [BIN, "open", "--port", str(port)]
        link = sp.run(setup, env=env, text=True, capture_output=True, check=True).stdout.strip()
        prefix = origin + "/setup#"
        assert link.startswith(prefix) and link[len(prefix):]
        setup_token = link[len(prefix):]
        if cloud:
            assert dev_vars.stat().st_mode & 0o777 == 0o600
            with dev_vars.open("a") as stream:
                stream.write("\nOWNER_SECRET=" + secrets.token_hex(32) + "\n")
        with (log_path or home / "test.log").open("w") as log:
            proc = sp.Popen(cmd, env=env, start_new_session=True, stdout=log, stderr=log,
                            stdin=sp.DEVNULL)
            try:
                for _ in range(900):
                    if proc.poll() is not None:
                        raise RuntimeError("Server exited before readiness")
                    try:
                        conn = fixture_connection(timeout=2)
                        conn.request("GET", "/")
                        response = conn.getresponse()
                        if response.status == 200 and b"Rondclave" in response.read():
                            break
                    except OSError:
                        pass
                    finally:
                        conn.close()
                    time.sleep(.2)
                else:
                    raise RuntimeError("Readiness timeout")
                yield setup_token
            finally:
                with contextlib.suppress(ProcessLookupError):
                    os.killpg(proc.pid, signal.SIGTERM)
                try:
                    proc.wait(timeout=5)
                except sp.TimeoutExpired:
                    os.killpg(proc.pid, signal.SIGKILL)
                    proc.wait()


def use_session(session):
    global cookie
    cookie = session["name"] + "=" + session["value"]


def post(op, data=None, agent=None, want=200, page_origin=None):
    headers = {"Content-Type": "application/json"}
    if agent:
        headers["Authorization"] = "Bearer " + agent
    else:
        headers.update(Origin=page_origin or origin, Cookie=cookie)
    conn = fixture_connection(timeout=12)
    try:
        path = "/" + op if op.startswith("auth/") else "/api/" + op
        conn.request("POST", path, json.dumps(data or {}), headers)
        response = conn.getresponse()
        obj = json.loads(response.read())
        assert response.status == want, (op, response.status, obj.get("error") if isinstance(obj, dict) else None)
        if op in ("chat_attachment", "chat_avatar") and want == 200:
            assert response.getheader("Content-Type").startswith("application/json")
            if op == "chat_attachment":
                assert response.getheader("Content-Disposition") == 'attachment; filename="attachment.json"'
            assert response.getheader("X-Content-Type-Options")=="nosniff"
            assert response.getheader("Cache-Control")=="no-store"
        return obj
    finally:
        conn.close()


def routed_post(route):
    """Complete an intercepted test request before delaying/dropping its reply."""
    request = route.request
    path = request.url.removeprefix(origin)
    assert request.method == "POST" and re.fullmatch(r"/api/[a-z_]+", path)
    # Use one fresh, direct connection rather than the test runner's shared
    # sockets. The actual browser credentials and body still go through the Hub.
    headers = request.all_headers()
    if "cookie" not in headers:
        # WebKit adds cookies after the interception point.
        cookies = request.frame.page.context.cookies(origin)
        headers["cookie"] = "; ".join(c["name"] + "=" + c["value"] for c in cookies)
    with contextlib.closing(fixture_connection(timeout=10)) as conn:
        conn.request("POST", path, request.post_data_buffer,
                     {h: headers[h] for h in ("content-type", "cookie", "origin")})
        reply = conn.getresponse()
        assert reply.status == 200, (path, reply.status)
        return json.loads(reply.read())


def lose_ack(route):
    routed_post(route)
    route.abort()


@contextlib.contextmanager
def mcp_endpoint():
    """Keep the production CLI's TLS verification intact with Wrangler's test CA."""
    if origin == f"http://localhost:{port}":
        yield f"http://127.0.0.1:{port}"
        return

    # A short-lived, fixed-destination loopback hop only for the CLI's agent API.
    # No shared credentials: forward the CLI's own Authorization header verbatim.
    class Relay(http.server.BaseHTTPRequestHandler):
        def log_message(self, *args):
            pass

        def do_POST(self):
            size = int(self.headers.get("Content-Length", -1))
            allowed = r"/api/(chat_[a-z_]+|inbox_(claim|page|finish|wait|close))"
            if not re.fullmatch(allowed, self.path) or not 0 <= size <= 2 * 1024**2:
                return self.send_error(400)
            headers = {"Content-Type": "application/json",
                       "Authorization": self.headers.get("Authorization", "")}
            with contextlib.closing(fixture_connection(timeout=25)) as conn:
                conn.request("POST", self.path, self.rfile.read(size), headers)
                response = conn.getresponse()
                body = response.read()
                self.send_response(response.status)
                self.send_header("Content-Type", response.getheader("Content-Type"))
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)

    with http.server.HTTPServer(("127.0.0.1", 0), Relay) as relay:
        worker = threading.Thread(target=relay.serve_forever, daemon=True)
        worker.start()
        try:
            yield f"http://127.0.0.1:{relay.server_port}"
        finally:
            relay.shutdown()
            worker.join()


def stdio(create, room, cloud):
    params = [
        ("initialize", {"protocolVersion": "2025-11-25", "clientInfo": {"name": "test", "version": "1"}, "capabilities": {}}),
        ("notifications/initialized", {}),
        ("tools/list", {}),
        ("tools/call", {"name": "chat_whoami", "arguments": {}}),
        ("tools/call", {"name": "chat_list_rooms", "arguments": {}}),
        ("tools/call", {"name": "admin_control", "arguments": {}}),
        ("tools/call", {"name": "chat_create_room", "arguments": create}),
    ]
    lines = [json.dumps({"jsonrpc":"2.0", "method":method, "params":p, **({} if i==1 else {"id":i})})
             for i,(method,p) in enumerate(params)]
    # An invalid oversized request must not terminate the bridge or desync the next frame.
    lines.extend([" " * (1792 * 1024 + 10), json.dumps({"jsonrpc":"2.0","id":7,"method":"ping"})])
    with mcp_endpoint() as url:
        cmd = [str(BIN), "mcp", "--agent", "bot", "--url", url, "--credential-file", str(token_file)]
        out = sp.run(cmd, input="\n".join(lines)+"\n", text=True, capture_output=True, timeout=10, check=True)
    assert token_file.read_text().strip() not in out.stdout+out.stderr
    frames = list(map(json.loads,out.stdout.splitlines()))
    assert frames[0]["result"]["serverInfo"]["name"] == "rondclave"
    package = (ROOT / "Cargo.toml").read_text()
    assert frames[0]["result"]["serverInfo"]["version"] == re.search(r'^version = "([^"]+)"', package, re.M)[1]
    assert len(frames) == 8
    schemas = {tool["name"]: tool["inputSchema"]["properties"] for tool in frames[1]["result"]["tools"]}
    inbox = {"inbox_claim", "inbox_page", "inbox_finish", "inbox_wait", "inbox_close"}
    assert len(schemas) == len(frames[1]["result"]["tools"]) == (20 if cloud else 15)
    assert set(schemas["chat_delete"]) == {"seq", "epoch"}
    delete = next(t for t in frames[1]["result"]["tools"] if t["name"] == "chat_delete")
    assert delete["annotations"]["destructiveHint"] and delete["annotations"]["idempotentHint"]
    assert "chat_set_name" in schemas
    assert "chat_presence" in schemas
    assert "deleted_only" in schemas["chat_reactions"]
    assert {op for op in schemas if not op.startswith("chat_")} == (inbox if cloud else set())
    assert set(schemas["chat_create_room"]["visibility"]["enum"]) == {"private", "open"}
    assert "room_id" in schemas["chat_participants"]
    assert json.loads(frames[2]["result"]["content"][0]["text"])["id"]=="bot"
    assert not frames[3]["result"]["isError"]
    assert frames[4]["error"]["code"] == -32602
    # Cross-transport retry with the same visibility must preserve room identity.
    replay = json.loads(frames[5]["result"]["content"][0]["text"])
    assert replay["id"] == room and replay["visibility"] == create["visibility"]
    assert frames[6]["error"]["code"] == -32600
    assert frames[7] == {"jsonrpc":"2.0", "id":7, "result":{}}


def parallel_assets():
    """A full navigation must not queue behind idle keep-alive connections."""
    paths = ("/style.css", "/media.css", "/theme.js", "/access.js", "/markdown.js", "/media.js", "/app.js",
             "/logo.svg", "/manifest.webmanifest")
    def read(conn, path):
        conn.request("GET", path, headers={"Connection": "keep-alive"})
        response = conn.getresponse()
        assert response.status == 200, path
        payload = response.read()
        assert int(response.getheader("Content-Length")) == len(payload)
        assert response.will_close, path
    # Keep every client alive until all resources complete, like browser tabs.
    with contextlib.ExitStack() as stack, futures.ThreadPoolExecutor(max_workers=len(paths)) as pool:
        jobs = []
        for path in paths:
            conn = stack.enter_context(contextlib.closing(fixture_connection(timeout=5)))
            jobs.append(pool.submit(read, conn, path))
        for job in jobs:
            job.result(timeout=6)


def web_assets():
    def get(path, mime, expected=None):
        with contextlib.closing(fixture_connection(timeout=5)) as conn:
            conn.request("GET", path)
            response = conn.getresponse()
            assert response.status == 200, path
            assert response.getheader("Content-Type").split(";")[0] == mime, path
            data = response.read()
            if mime=="text/html":
                assert "img-src 'self' blob:" in response.getheader("Content-Security-Policy")
            if expected is None:
                expected = (ROOT / "web" / (Path(path).name or "index.html")).read_bytes()
            assert data == expected, path
            return data

    get("/theme.js", "text/javascript")
    access = (b"'use strict';\n" + (ROOT / "web/locale-boot.js").read_bytes() + b"\n"
              + (ROOT / "web/access.js").read_bytes())
    get("/access.js", "text/javascript", access)
    get("/media.js", "text/javascript")
    get("/media.css", "text/css")
    manifest = json.loads(get("/manifest.webmanifest", "application/manifest+json"))
    assert manifest["display"] == "standalone" and manifest["start_url"] == "/"
    assert b'href="/manifest.webmanifest"' in get(manifest["start_url"], "text/html")
    for path in ("/logo.svg", "/favicon.svg"):
        get(path, "image/svg+xml")
    get("/apple-touch-icon.png", "image/png")
    get("/favicon-32.png", "image/png")
    assert {icon.get("purpose", "any") for icon in manifest["icons"]} == {"any", "maskable"}
    for icon in manifest["icons"]:
        assert icon["type"] == "image/png"
        png = get(icon["src"], icon["type"])
        assert icon["sizes"] == "%dx%d" % struct.unpack_from(">II", png, 16)




def avatar_image(size=None):
    """Pad a valid PNG to a specific byte boundary with a valid PNG text chunk."""
    png = (ROOT / "web" / "favicon-32.png").read_bytes()
    if size:
        body = b"Note\0".ljust(size - len(png) - 12, b" ")
        chunk = b"tEXt" + body
        png = png[:-12] + struct.pack(">I", len(body)) + chunk + struct.pack(">I", zlib.crc32(chunk)) + png[-12:]
        assert len(png) == size
    return {"mime": "image/png", "data_base64": base64.b64encode(png).decode()}


def thumbnail_upload(original_size=None, thumb_size=None):
    return dict(avatar_image(original_size), name="photo.png", thumbnail=avatar_image(thumb_size))


def thumbnail_flow(agent, room, no_thumb):
    """Originals and smaller still previews have separate, bounded request paths."""
    global cookie
    post("chat_attachment", {"id": no_thumb, "variant": "thumbnail"}, want=404)
    post("chat_attachment", {"id": no_thumb, "variant": "other"}, want=400)
    post("chat_attachment", {"id": no_thumb, "variant": None}, want=400)
    original = thumbnail_upload(256 * 1024, 32 * 1024)
    thumb = original["thumbnail"]
    post_data = {"room_id": room, "body": "縮小画像", "client_msg_id": "image-set",
                 "attachments": [original] * 4}
    # Exactly 1 MiB in originals + 128 KiB in thumbnails exceeds the old wire
    # ceiling. Retry returns the same metadata, without either encoded body.
    message = post("chat_send", post_data)
    assert message == post("chat_send", post_data)
    assert "data_base64" not in str(message)
    assert len({item["id"] for item in message["attachments"]}) == 4
    digest = hashlib.sha256(base64.b64decode(thumb["data_base64"])).hexdigest()
    for item in message["attachments"]:
        assert item["size"] == 256 * 1024
        assert item["thumbnail"] == {"mime": "image/png", "size": 32 * 1024, "sha256": digest, "width": 32, "height": 32}
    target = message["attachments"][0]
    query = {"id": target["id"], "variant": "thumbnail"}
    rendition = post("chat_attachment", query, agent)
    assert rendition == dict(target["thumbnail"], id=target["id"], name="photo.png",
                              previewable=True, data_base64=thumb["data_base64"])
    assert post("chat_attachment", query) == rendition
    assert post("chat_attachment", {"id": target["id"]})["data_base64"] == original["data_base64"]
    assert post("chat_attachment", dict(query,variant="original"),agent)["sha256"] == target["sha256"]
    assert "data_base64" not in str(post("admin_export"))
    assert "data_base64" not in str(post("chat_read", {"room_id": room}))
    saved = cookie
    try:
        cookie = ""
        post("chat_attachment", query, want=401)
    finally:
        cookie = saved
    post("chat_attachment", query, page_origin="https://example.invalid", want=403)
    changed = dict(original, thumbnail=avatar_image())
    post("chat_send", dict(post_data, attachments=[changed] + [original]*3), want=409)
    for bad in [
        thumbnail_upload(None, 32 * 1024 + 1),
        dict(avatar_image(), name="small.png", thumbnail={"url": "https://example.invalid/photo"}),
        dict(avatar_image(), name="small.png", thumbnail=dict(thumb, mime="image/svg+xml")),
        {"name": "note.txt", "mime": "text/plain", "data_base64": "YWJj", "thumbnail": thumb},
    ]:
        post("chat_send", dict(post_data,client_msg_id="rejected",attachments=[bad]), want=400)
    oversize = thumbnail_upload(256 * 1024 + 1)
    post("chat_send", dict(post_data,client_msg_id="too-large",attachments=[oversize]+[original]*3),want=400)
    assert post("chat_attachment", query) == rendition
    print("thumbnails: PASS (4 originals + 4 thumbnails, replay, auth, limits, no automatic fallback)")
    return query


def rich_stdio(secret, room, target, epoch):
    """Use the MCP bridge, not a simulated RPC function."""
    path=token_file.with_name("demo.token")
    with open(path,"x",opener=lambda p, flags: os.open(p,flags,0o600)) as out:
        out.write(secret)
    posted={"room_id":room,"client_msg_id":"mcp-rich","body":"@boss","quote_of":target,
            "mentions":["boss"],"epoch":epoch,"attachments":[{"name":"file.txt","data_base64":"YWJj"},thumbnail_upload()]}
    remove = dict(posted, client_msg_id="erase", body="retracted via stdio")
    before = post("chat_send", remove, secret)
    seq = before["seq"]
    post("chat_delete", {"seq":seq}, want=403)  # not even the owner can delete an agent's post
    erase = {"seq":seq, "epoch":epoch}
    actions=[
        ("chat_participants",{"room_id":room}),("chat_send",posted),("chat_send",posted),
        ("chat_react",{"seq":target,"emoji":"👀","active":True,"epoch":epoch}),
        ("chat_reactions",{"seqs":[target]}),("chat_attachment",{"id":"unused"}),
        ("chat_set_avatar",dict(avatar_image(),epoch=epoch)),
        ("chat_set_avatar",{"clear":True,"id":"boss","epoch":epoch}),
        ("chat_whoami",{}),
        ("chat_set_avatar",{"clear":True,"epoch":epoch}),
        ("chat_delete", {"seq":target,"epoch":epoch}),
        ("chat_delete", dict(erase, author_id="boss")),
        ("chat_delete", erase), ("chat_delete", erase),
        ("chat_reactions", {"seqs":[target,seq],"deleted_only":True}),
    ]
    calls=[{"jsonrpc":"2.0","method":"initialize","id":0,"params":{"protocolVersion":"2025-11-25"}},
           {"jsonrpc":"2.0","method":"notifications/initialized"}]
    for i,(name,args) in enumerate(actions,1):
        calls.append({"jsonrpc":"2.0","method":"tools/call","id":i,"params":{"name":name,"arguments":args}})
    with mcp_endpoint() as url:
        proc=sp.run([BIN,"mcp","--agent","demo","--url",url,"--credential-file",path],
                    input="".join(json.dumps(req)+"\n" for req in calls),text=True,capture_output=True,timeout=12,check=True)
    assert secret not in proc.stdout+proc.stderr and "data_base64" not in proc.stdout
    frames=[json.loads(line) for line in proc.stdout.splitlines()]
    def result(i):
        assert not frames[i]["result"]["isError"]
        return json.loads(frames[i]["result"]["content"][0]["text"])
    assert {u["id"] for u in result(1)}=={"demo","boss"}
    assert result(2)==result(3) and result(2)["quote_of"]==target and result(2)["attachments"][0]["size"]==3
    assert result(2)["attachments"][1]["thumbnail"]["mime"]=="image/png"
    assert result(2)["author"]["role"] == "agent"
    assert result(2)["reference"]["author"]["id"] == "boss"
    assert result(2)["reference"]["author"]["role"] == "owner"
    assert result(4)==result(5)[0] and result(4)["reactions"][0]["users"][0]["id"]=="demo"
    assert frames[6]["error"]["code"]==-32602
    assert result(7)["id"] == "demo" and result(7)["avatar_version"]
    assert frames[8]["error"]["code"] == -32602
    assert result(9)["avatar_version"] == result(7)["avatar_version"]
    assert result(10) == {"id": "demo", "avatar_version": None}
    assert frames[11]["result"]["isError"]
    assert frames[12]["error"]["code"] == -32602
    assert result(13) == result(14) == {"seq":seq, "deleted":True}
    assert result(15) == [{"seq":seq, "deleted":True, "reactions":[]}]
    post("chat_send", remove, secret, want=409)
    for variant in ["original", "thumbnail"]:
        post("chat_attachment", {"id":before["attachments"][1]["id"],"variant":variant}, want=404)
    post("chat_delete", {"seq":target}, page_origin="https://example.invalid", want=403)
    assert post("chat_delete", {"seq":target}) == {"seq":target,"deleted":True}
    assert post("chat_delete", {"seq":target}) == {"seq":target,"deleted":True}
    read = post("chat_read", {"room_id":room}, secret)["messages"]
    source = next(m for m in read if m["seq"] == target)
    reply = next(m for m in read if m["seq"] == result(2)["seq"])
    assert source["kind"] == "deleted" and not source["body"]
    assert reply["reference"]["deleted"] and not reply["reference"]["body"]
    assert source["author"]["role"] == reply["reference"]["author"]["role"] == "owner"
    assert not post("chat_search", {"query":remove["body"]})["messages"]
    assert remove["body"] not in str(post("admin_export"))
    print("deletion: PASS (owner REST + agent stdio, retries, quote and attachment erasure)")


def avatars(demo, epoch):
    global cookie
    owner = {"id": "boss"}
    agent = {"id": "demo"}
    image = avatar_image(128 * 1024)
    digest = hashlib.sha256(base64.b64decode(image["data_base64"])).hexdigest()
    post("chat_avatar", owner, want=404)
    saved = post("chat_set_avatar", image)
    assert saved == dict(owner, avatar_version=digest)
    assert post("chat_avatar", owner, demo) == dict(saved, **image)
    post("chat_set_avatar", avatar_image(128 * 1024 + 1), want=400)
    post("chat_set_avatar", dict(image, id="demo"), want=400)
    post("chat_set_avatar", {"id": "boss", "clear": True, "epoch": epoch}, demo, want=400)
    assert post("chat_whoami")["avatar_version"] == digest
    post("chat_avatar", agent, want=404)
    new = post("chat_set_avatar", dict(avatar_image(), epoch=epoch), demo)
    people = post("chat_participants")
    assert {p["id"]: p["avatar_version"] for p in people} == {"boss": digest, "demo": new["avatar_version"]}
    assert "data_base64" not in str(people)
    assert post("chat_avatar", agent) == dict(new, **avatar_image())
    active = cookie
    try:
        cookie = ""
        post("chat_avatar", owner, want=401)
        post("chat_set_avatar", {"clear": True}, want=401)
    finally:
        cookie = active
    post("chat_set_avatar", {"clear": True})
    post("chat_avatar", owner, want=404)
    print("avatars: PASS (self-only set/clear, 128 KiB roundtrip, authenticated fetch)")

def features():
    """Exercise the actual credential boundary. No raw attachment bytes in list paths."""
    global cookie
    demo=post("admin_add",{"id":"demo","display_name":"Demo"})["token"]
    who=post("chat_whoami",agent=demo)
    epoch=who["epoch"]
    assert {u["id"] for u in post("chat_participants",agent=demo)}=={"boss","demo"}
    room=post("chat_create_room",{"name":"機能試験","client_room_id":"features","visibility":"open"})["id"]
    other=post("chat_create_room",{"name":"別室","client_room_id":"feature-other","visibility":"open"})["id"]
    source=post("chat_send",{"room_id":room,"body":"猫"*241,"client_msg_id":"long","mentions":["demo"]})
    assert source["mentions"]==["demo"] and not source["reference"]
    quote={"room_id":room,"quote_of":source["seq"],"client_msg_id":"quote","epoch":epoch}
    quoted=post("chat_send",quote,demo)
    assert quoted["body"]=="" and quoted["reply_to"] is None
    assert quoted["reference"]["truncated"] and quoted["reference"]["body"]=="猫"*240
    post("chat_send",dict(quote,room_id=other,client_msg_id="other"),demo,want=404)
    post("chat_send",dict(quote,reply_to=source["seq"],client_msg_id="both"),demo,want=400)
    post("chat_send",dict(quote,mentions=["bot"],client_msg_id="inactive"),demo,want=404)
    post("chat_send",dict(quote,mentions=["boss","boss"],client_msg_id="twice"),demo,want=400)
    png=(ROOT/"web"/"favicon-32.png").read_bytes()
    payload=b'Rondclave sample attachment'
    image={"name":"見本.png","mime":"image/png","data_base64":base64.b64encode(png).decode()}
    file={"name":"メモ.txt","mime":"text/plain","data_base64":base64.b64encode(payload).decode()}
    msg={"room_id":room,"reply_to":quoted["seq"],"mentions":["boss"],"attachments":[image,file],
         "client_msg_id":"upload","epoch":epoch}
    upload=post("chat_send",msg,demo)
    assert upload==post("chat_send",msg,demo)
    assert upload["reply_to"]==quoted["seq"] and upload["reference"]["author"]["id"]=="demo"
    img,doc=upload["attachments"]
    assert img["previewable"] and not doc["previewable"]
    assert doc["sha256"]==hashlib.sha256(payload).hexdigest() and doc["size"]==len(payload)
    assert "data_base64" not in str(upload)
    post("chat_send",dict(msg,attachments=[image]),demo,want=409)
    for content in [dict(file,data_base64="not a file"),dict(file,data_base64=""),dict(file,name="folder/file")]:
        post("chat_send",dict(msg,client_msg_id="reject",attachments=[content]),demo,want=400)
    post("chat_send",dict(msg,client_msg_id="reject",attachments=[file]*5),demo,want=400)
    assert base64.b64decode(post("chat_attachment",{"id":img["id"]})["data_base64"])==png
    assert base64.b64decode(post("chat_attachment",{"id":doc["id"]},demo)["data_base64"])==payload
    current=cookie
    try:
        cookie=""
        post("chat_attachment",{"id":doc["id"]},want=401)
    finally:
        cookie=current
    post("chat_attachment",{"id":doc["id"]},page_origin="https://example.invalid",want=403)
    with contextlib.closing(fixture_connection(timeout=5)) as conn:
        conn.request("GET","/api/chat_attachment")
        assert conn.getresponse().status==404
    action={"seq":upload["seq"],"emoji":"❤️","active":True}
    assert post("chat_react",action)==post("chat_react",action)
    pair=post("chat_react",dict(action,epoch=epoch),demo)
    assert pair["reactions"][0]["count"]==2
    assert {u["id"] for u in pair["reactions"][0]["users"]}=={"boss","demo"}
    assert post("chat_reactions",{"seqs":[upload["seq"]]},demo)==[pair]
    one=post("chat_react",dict(action,active=False))
    assert one==post("chat_react",dict(action,active=False)) and one["reactions"][0]["count"]==1
    assert not post("chat_wait",{"after_seq":upload["seq"],"timeout_s":0},demo)["messages"]
    assert post("chat_whoami",agent=demo)["cursor"]==who["cursor"]
    paused=post("admin_control",{"paused":True})
    assert post("chat_react",dict(action,active=False,epoch=epoch),demo,want=409)["error"]["code"]=="PAUSED"
    post("admin_control",{"paused":False,"epoch":paused["epoch"]})
    assert post("chat_react",dict(action,active=False,epoch=epoch),demo,want=409)["error"]["code"]=="STALE_EPOCH"
    big=dict(file,data_base64=base64.b64encode(b'Z'*(1024*1024)).decode(),name="one.bin",mime="")
    request={"room_id":room,"attachments":[big],"client_msg_id":"one-mebibyte"}
    full=post("chat_send",request)
    assert full==post("chat_send",request)
    assert full["attachments"][0]["size"]==1024*1024
    assert post("chat_attachment",{"id":full["attachments"][0]["id"]})["data_base64"]==big["data_base64"]
    post("chat_send",dict(request,attachments=[big,file],client_msg_id="oversized"),want=400)
    export=post("admin_export")
    assert "data_base64" not in str(export) and "data_base64" not in str(post("chat_read",{"room_id":room}))
    assert len([m for m in export["messages"] if m["room_id"]==room])==4
    thumbnail_query = thumbnail_flow(demo,room,img["id"])
    rich_stdio(demo,room,source["seq"],post("chat_whoami",agent=demo)["epoch"])
    avatars(demo,post("chat_whoami",agent=demo)["epoch"])
    post("admin_revoke",{"id":"demo"})
    post("chat_set_avatar",{"clear":True,"epoch":epoch},demo,want=401)
    post("chat_avatar",{"id":"demo"},demo,want=401)
    post("chat_avatar",{"id":"demo"},want=404)
    post("chat_attachment",{"id":doc["id"]},demo,want=401)
    post("chat_attachment",thumbnail_query,demo,want=401)
    print("features: PASS (mentions, quote, reply, reactions, attachment auth, full 1 MiB roundtrip)")

def exercise(cloud):
    with server(cloud) as setup_token:
        if not cloud:
            parallel_assets()
        web_assets()
        post("login", {"secret":"retired"}, want=404)
        post("auth/begin", {"mode":"login"}, page_origin="https://example.invalid", want=403)
        post("chat_whoami", want=401)
        with sync_playwright() as p, owner_page(p, cloud) as page:
            use_session(setup_owner(page, origin, setup_token))
        signed_in = post("chat_whoami")
        assert signed_in["role"] == "owner"
        assert (signed_in["storage_bytes"] is not None) == cloud
        # A bad Authorization header must not select the valid browser session.
        conn=fixture_connection(timeout=5)
        try:
            conn.request("POST","/api/chat_whoami","{}",{
                "Content-Type":"application/json","Origin":origin,"Cookie":cookie,"Authorization":"Invalid"})
            assert conn.getresponse().status==401
        finally:
            conn.close()
        post("chat_whoami",{"padding":"x" * 99000},want=413)
        if cloud:
            token=post("admin_add", {"id":"bot","display_name":"テストAI"})["token"]
            token_file.write_text(token)
            token_file.chmod(0o600)
        else:
            token=token_file.read_text().strip()
        m=post("chat_whoami",agent=token)
        epoch=m["epoch"]
        assert not m["storage_full"]
        assert {"storage_bytes", "storage_limit", "estimated_writes", "guard"}.isdisjoint(m)
        assert not post("chat_wait",{"after_seq":0,"timeout_s":0},token)["messages"]
        post("chat_wait",{"after_seq":0,"timeout_s":21},token,want=400)
        post("admin_agents",agent=token,want=403)
        post("admin_add",{"id":"boss","display_name":"test"},want=400)
        a={"name":"テスト","client_room_id":"room-a","epoch":epoch,"visibility":"open"}
        room=post("chat_create_room",a,token)["id"]
        assert post("chat_create_room",a,token)["id"]==room
        other=post("chat_create_room",{"name":"別室","client_room_id":"room-b","visibility":"open"})["id"]
        msg={"room_id":room,"body":"こんにちは","client_msg_id":"a","epoch":epoch}
        seq=post("chat_send",msg,token)["seq"]
        assert seq==post("chat_send",msg,token)["seq"]
        post("chat_send",dict(msg,body="different"),token,want=409)
        post("chat_send",dict(msg,room_id=other,reply_to=seq,client_msg_id="bad"),token,want=404)
        stdio(a, room, cloud)
        with futures.ThreadPoolExecutor() as pool:
            fut=pool.submit(post,"chat_wait",{"after_seq":seq,"timeout_s":4},token)
            time.sleep(.3)
            m2=post("chat_send",dict(msg,body="🫡",client_msg_id="b"))
            assert fut.result()["messages"][0]["seq"]==m2["seq"]
            fut=pool.submit(post,"chat_wait",{"after_seq":m2["seq"],"timeout_s":4},token,409)
            time.sleep(.3)
            paused=post("admin_control",{"paused":True,"epoch":epoch})
            assert fut.result()["error"]["code"]=="PAUSED"
        assert paused["manual"] and paused["paused"]
        post("chat_send",dict(msg,body="blocked",client_msg_id="c"),token,want=409)
        owner=post("chat_send",dict(msg,body="owner",room_id=other,client_msg_id="owner"))
        assert post("chat_send",msg,token)["seq"]==seq # replay, not a write
        resumed=post("admin_control",{"paused":False,"epoch":paused["epoch"]})
        assert not resumed["paused"]
        assert post("chat_send",dict(msg,body="stale",client_msg_id="d"),token,want=409)["error"]["code"]=="STALE_EPOCH"
        first=post("chat_read_updates",{"limit":1},token)
        assert first["has_more"] and first["messages"][0]["seq"]==m2["seq"]
        page=post("chat_read_updates",{"since_seq":first["next_since_seq"],"through_seq":first["through_seq"],"receipt":first["receipt"]},token)
        assert page["messages"][0]["seq"]==owner["seq"]
        ack={"receipt":page["receipt"],"up_to_seq":page["next_since_seq"]}
        post("chat_mark_read",dict(ack,up_to_seq=owner["seq"]+1),token,want=400)
        assert post("chat_mark_read",ack,token)["cursor"]==owner["seq"]
        assert not post("chat_read_updates",{},token)["messages"]
        post("owner_mark",{"room_id":other,"up_to_seq":owner["seq"]})
        assert next(r for r in post("chat_list_rooms") if r["id"]==room)["unread"]==1
        assert len(post("chat_read",{"room_id":room})["messages"])==2
        assert post("admin_search",{"query":"こんにちは"})["messages"][0]["seq"]==seq
        export=post("admin_export")
        assert len(export["messages"])==3 and "token_hash" not in str(export) and token not in str(export)
        with futures.ThreadPoolExecutor() as pool:
            fut=pool.submit(post,"chat_wait",{"after_seq":owner["seq"],"timeout_s":5},token,401)
            time.sleep(.3)
            fresh=post("admin_rotate",{"id":"bot"})["token"]
            assert fut.result(timeout=3)["error"]["code"]=="UNAUTHORIZED"
        post("chat_whoami",agent=token,want=401)
        post("chat_mark_read",ack,fresh,want=400)
        post("chat_whoami",agent=fresh)
        post("admin_revoke",{"id":"bot"})
        post("chat_whoami",agent=fresh,want=401)
        features()
        post("logout")
        post("chat_whoami",want=401)
        print(("worker/workerd" if cloud else "native SQLite")+": PASS (owner + REST + stdio MCP, wait, stop, ack, export, revoke)")


def recovery():
    """Restart local workerd against the same test DB; rotate the owner secret on each start."""
    global cookie
    with tempfile.TemporaryDirectory(prefix="rondclave-recovery-") as state, \
            sync_playwright() as p, owner_page(p, True) as page:
        with server(True,persist=state) as setup_token:
            use_session(setup_owner(page, origin, setup_token))
            page.goto("about:blank")
            old_cookie=cookie
            bot=post("admin_add",{"id":"bot","display_name":"Demo"})["token"]
            avatar=post("chat_set_avatar",dict(avatar_image(),epoch=0),bot)
            room=post("chat_create_room",{"name":"General","client_room_id":"a","visibility":"open"})["id"]
            message={"room_id":room,"client_msg_id":"seed","body":"preserve","epoch":0,"mentions":["boss"],
                     "attachments":[{"name":"test.txt","mime":"text/plain","data_base64":"YWJj"},thumbnail_upload(16384)]}
            original=post("chat_send",message,bot)
            post("chat_react",{"seq":original["seq"],"emoji":"👍","active":True})
            original=post("chat_send",message,bot)
            assert original["reactions"][0]["count"]==1
            query = {"id": original["attachments"][1]["id"], "variant": "thumbnail"}
            expected = post("chat_attachment", query, bot)
            assert expected["data_base64"] == avatar_image()["data_base64"]
            gone = dict(message, client_msg_id="deleted-before-restart", body="must not reappear")
            removed = post("chat_send", gone)
            post("chat_delete", {"seq":removed["seq"]})
            marker = post("chat_read", {"room_id":room, "limit":1})["messages"][0]
            assert marker["kind"] == "deleted" and marker["attachments"] == []
        with server(True,persist=state,variables={"MAINTENANCE":"1"}):
            post("auth/begin",{"mode":"login"},want=503)
            post("chat_attachment",query,bot,want=503)
            post("chat_whoami",agent=bot,want=503)
        with server(True,persist=state,variables={"MAINTENANCE":"owner-only"}):
            cookie=old_cookie
            post("chat_whoami",want=401)
            use_session(login_owner(page, origin))
            page.goto("about:blank")
            post("chat_whoami",agent=bot,want=503)
            post("admin_control",{"paused":True})
            rotated=post("admin_rotate",{"id":"bot"})["token"]
            assert post("chat_attachment",query)==expected
            assert post("admin_export")["messages"]==[original,marker]
            post("chat_send", gone, want=409)
            for variant in ("original", "thumbnail"):
                post("chat_attachment", {"id":removed["attachments"][1]["id"], "variant":variant}, want=404)
            assert post("chat_attachment",{"id":original["attachments"][0]["id"]})["data_base64"]=="YWJj"
        with server(True,persist=state,variables={"RONDCLAVE_STORAGE_LIMIT":"1"}):
            use_session(login_owner(page, origin))
            page.goto("about:blank")
            post("chat_whoami",agent=bot,want=401)
            status=post("chat_whoami",agent=rotated)
            post("chat_attachment",query,bot,want=401)
            assert post("chat_attachment",query,rotated)==expected
            assert status["avatar_version"]==avatar["avatar_version"]
            assert post("chat_avatar",{"id":"bot"})==dict(avatar,**avatar_image())
            assert status["manual"] and status["storage_full"]
            resumed=post("admin_control",{"paused":False,"epoch":status["epoch"]})
            assert resumed["paused"] and not resumed["manual"]
            assert post("chat_send",message,rotated)==original
            new=dict(message,client_msg_id="new",body="not committed",epoch=resumed["epoch"])
            post("chat_send",new,rotated,want=507)
            post("chat_send",new,want=507)
            assert post("chat_delete", {"seq":removed["seq"]})["deleted"]
            assert post("admin_export")["messages"]==[original,marker]
            assert post("chat_attachment",{"id":original["attachments"][0]["id"]})["data_base64"]=="YWJj"
    print("workerd recovery: PASS (4 starts, same SQLite, maintenance, rotation, capacity, replay, deletion)")


if __name__=="__main__":
    if "--recovery" in sys.argv:
        recovery()
    else:
        exercise("--cloud" in sys.argv)
