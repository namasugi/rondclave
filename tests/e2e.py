#!/usr/bin/env python3
"""Black-box checks. Uses loopback, disposable files, no external account or deployment."""
import concurrent.futures as futures
import contextlib
import http.client
import json
import os
from pathlib import Path
import secrets
import signal
import socket
import subprocess as sp
import sys
import tempfile
import time
import re

ROOT = Path(__file__).resolve().parents[1]
os.chdir(ROOT)
BIN = Path(os.environ.get("CARGO_TARGET_DIR", "target")).resolve() / "debug" / "rclv"
WRANGLER = os.environ.get("WRANGLER", "wrangler")


def free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


@contextlib.contextmanager
def server(cloud, *, persist=None, variables=None):
    global port, origin, cookie, token_file
    with tempfile.TemporaryDirectory(prefix="rondclave-test-") as directory:
        home = Path(directory)
        port = free_port()
        origin = f"http://127.0.0.1:{port}"
        cookie = ""
        token_file = home / "agent-bot.token"
        env = dict(os.environ, RONDCLAVE_HOME=directory, WRANGLER_SEND_METRICS="false",
                   WRANGLER_HIDE_BANNER="true", RONDCLAVE_GUARD="0")
        if cloud:
            secret = secrets.token_hex(32)
            cmd = [WRANGLER, "dev", "--local", "--ip", "127.0.0.1", "--port", str(port),
                   "--inspector-port", str(free_port()), "--var", "OWNER_SECRET:" + secret,
                   "--persist-to", str(persist or home / "state")]
            for key, value in (variables or {}).items():
                cmd.extend(["--var", f"{key}:{value}"])
        else:
            for args in [["init"], ["agent", "add", "bot", "--name", "テストAI"]]:
                sp.run([BIN, *args], env=env, check=True, stdout=sp.DEVNULL)
            secret = (home / "owner.token").read_text().strip()
            assert (home / "rondclave.sqlite3").is_file()
            assert token_file.stat().st_mode & 0o777 == 0o600
            cmd = [BIN, "open", "--port", str(port)]
        with (home / "test.log").open("w") as log:
            proc = sp.Popen(cmd, env=env, start_new_session=True, stdout=log, stderr=log,
                            stdin=sp.DEVNULL)
            try:
                for _ in range(300):
                    if proc.poll() is not None:
                        raise RuntimeError("Server exited before readiness")
                    try:
                        conn = http.client.HTTPConnection("127.0.0.1", port, timeout=2)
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
                yield secret
            except Exception:
                time.sleep(.7)
                log.flush()
                print((home / "test.log").read_text()[-2500:].replace(secret, "[redacted]"), file=sys.stderr)
                raise
            finally:
                with contextlib.suppress(ProcessLookupError):
                    os.killpg(proc.pid, signal.SIGTERM)
                try:
                    proc.wait(timeout=5)
                except sp.TimeoutExpired:
                    os.killpg(proc.pid, signal.SIGKILL)
                    proc.wait()


def post(op, data=None, agent=None, want=200, page_origin=None):
    global cookie
    headers = {"Content-Type": "application/json"}
    if agent:
        headers["Authorization"] = "Bearer " + agent
    else:
        headers.update(Origin=page_origin or origin, Cookie=cookie)
    conn = http.client.HTTPConnection("127.0.0.1", port, timeout=12)
    try:
        conn.request("POST", "/api/" + op, json.dumps(data or {}), headers)
        response = conn.getresponse()
        obj = json.loads(response.read())
        assert response.status == want, (op, response.status, obj.get("error") if isinstance(obj, dict) else None)
        if op == "login" and want == 200:
            c = response.getheader("Set-Cookie")
            assert c.startswith(("rondclave=", "__Host-rondclave="))
            assert "HttpOnly" in c and "SameSite=Strict" in c
            assert "session" not in obj
            cookie = c.split(";")[0]
        return obj
    finally:
        conn.close()


def stdio():
    params = [
        ("initialize", {"protocolVersion": "2025-11-25", "clientInfo": {"name": "test", "version": "1"}, "capabilities": {}}),
        ("notifications/initialized", {}),
        ("tools/list", {}),
        ("tools/call", {"name": "chat_whoami", "arguments": {}}),
        ("tools/call", {"name": "chat_list_rooms", "arguments": {}}),
        ("tools/call", {"name": "admin_control", "arguments": {}}),
    ]
    lines = [json.dumps({"jsonrpc":"2.0", "method":method, "params":p, **({} if i==1 else {"id":i})})
             for i,(method,p) in enumerate(params)]
    cmd = [str(BIN), "mcp", "--agent", "bot", "--url", origin, "--credential-file", str(token_file)]
    # An invalid oversized request must not terminate the bridge or desync the next frame.
    lines.extend([" " * (96 * 1024 + 10), json.dumps({"jsonrpc":"2.0","id":6,"method":"ping"})])
    out = sp.run(cmd, input="\n".join(lines)+"\n", text=True, capture_output=True, timeout=10, check=True)
    assert token_file.read_text().strip() not in out.stdout+out.stderr
    frames = list(map(json.loads,out.stdout.splitlines()))
    assert frames[0]["result"]["serverInfo"]["name"] == "rondclave"
    package = (ROOT / "Cargo.toml").read_text()
    assert frames[0]["result"]["serverInfo"]["version"] == re.search(r'^version = "([^"]+)"', package, re.M)[1]
    assert len(frames)==7 and len(frames[1]["result"]["tools"])==8
    assert json.loads(frames[2]["result"]["content"][0]["text"])["id"]=="bot"
    assert not frames[3]["result"]["isError"]
    assert frames[4]["error"]["code"] == -32602
    assert frames[5]["error"]["code"] == -32600
    assert frames[6] == {"jsonrpc":"2.0", "id":6, "result":{}}


def exercise(cloud):
    with server(cloud) as secret:
        post("login", {"secret":secret}, page_origin="https://example.invalid", want=403)
        post("chat_whoami", want=401)
        post("login", {"secret":"invalid"}, want=401)
        post("login", {"secret":secret})
        # A bad Authorization header must not select the valid browser session.
        conn=http.client.HTTPConnection("127.0.0.1",port,timeout=5)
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
        assert (m["storage_bytes"] is not None) == cloud
        assert not post("chat_wait",{"after_seq":0,"timeout_s":0},token)["messages"]
        post("chat_wait",{"after_seq":0,"timeout_s":21},token,want=400)
        post("admin_agents",agent=token,want=403)
        post("admin_add",{"id":"boss","display_name":"test"},want=400)
        a={"name":"テスト","client_room_id":"room-a","epoch":epoch}
        room=post("chat_create_room",a,token)["id"]
        assert post("chat_create_room",a,token)["id"]==room
        other=post("chat_create_room",{"name":"別室","client_room_id":"room-b"})["id"]
        msg={"room_id":room,"body":"こんにちは","client_msg_id":"a","epoch":epoch}
        seq=post("chat_send",msg,token)["seq"]
        assert seq==post("chat_send",msg,token)["seq"]
        post("chat_send",dict(msg,body="different"),token,want=409)
        post("chat_send",dict(msg,room_id=other,reply_to=seq,client_msg_id="bad"),token,want=404)
        stdio()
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
        post("logout")
        post("chat_whoami",want=401)
        print(("worker/workerd" if cloud else "native SQLite")+": PASS (owner + REST + stdio MCP, wait, stop, ack, export, revoke)")


def recovery():
    """Restart local workerd against the same test DB; rotate the owner secret on each start."""
    global cookie
    with tempfile.TemporaryDirectory(prefix="rondclave-recovery-") as state:
        with server(True,persist=state) as secret:
            post("login",{"secret":secret})
            old_cookie=cookie
            bot=post("admin_add",{"id":"bot","display_name":"Demo"})["token"]
            room=post("chat_create_room",{"name":"General","client_room_id":"a"})["id"]
            message={"room_id":room,"client_msg_id":"seed","body":"preserve","epoch":0}
            original=post("chat_send",message,bot)
        with server(True,persist=state,variables={"MAINTENANCE":"1"}) as secret:
            post("login",{"secret":secret},want=503)
            post("chat_whoami",agent=bot,want=503)
        with server(True,persist=state,variables={"MAINTENANCE":"owner-only"}) as secret:
            cookie=old_cookie
            post("chat_whoami",want=401)
            post("login",{"secret":secret})
            post("chat_whoami",agent=bot,want=503)
            post("admin_control",{"paused":True})
            rotated=post("admin_rotate",{"id":"bot"})["token"]
            assert post("admin_export")["messages"]==[original]
        with server(True,persist=state,variables={"RONDCLAVE_STORAGE_LIMIT":"1"}) as secret:
            post("login",{"secret":secret})
            post("chat_whoami",agent=bot,want=401)
            status=post("chat_whoami",agent=rotated)
            assert status["manual"] and status["storage_full"]
            resumed=post("admin_control",{"paused":False,"epoch":status["epoch"]})
            assert resumed["paused"] and not resumed["manual"]
            assert post("chat_send",message,rotated)==original
            new=dict(message,client_msg_id="new",body="not committed",epoch=resumed["epoch"])
            post("chat_send",new,rotated,want=507)
            post("chat_send",new,want=507)
            assert post("admin_export")["messages"]==[original]
    print("workerd recovery: PASS (4 starts, same SQLite, maintenance, rotation, capacity, replay)")


if __name__=="__main__":
    if "--recovery" in sys.argv:
        recovery()
    else:
        exercise("--cloud" in sys.argv)
