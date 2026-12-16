"""Loopback workerd + WebAuthn + SDK descriptors. Only the external Muse link is a fake."""
import asyncio
import hashlib
import json
from pathlib import Path
import sys
import secrets
import shutil
import ssl
import tempfile
from unittest.mock import patch

from musegadget.identity import Identity
from playwright.sync_api import sync_playwright
from websockets.exceptions import InvalidStatus

import gadget
from gadget import DirectSocket, Gadget, GUIDE, Hub, Inbox

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parents[1] / "tests"))
import e2e
import inbox_wake
from e2e import post
from ui.inbox import create_room, send
from ui.passkey_fixture import owner_page, setup_owner


def fixture(root, key):
    path = inbox_wake.local_binding(root)
    shutil.copyfile(HERE / "relay.js", root / "relay.js")
    (root / "fixture.mjs").write_text("""
        import hub from './cloud/worker.js';
        import relay from './relay.js';
        export { Hub } from './cloud/worker.js';
        export { MuseBridge, MuseWake } from './relay.js';
        export default {
          fetch(req, env) {
            const { pathname: path, search } = new URL(req.url);
            if (path === '/redirect') return Response.redirect(env.RCLV_ORIGIN + '/listen', 302);
            if (path === '/listen' || path === '/wake' || path === '/prior') {
              // Local-only, in-process routing to the two simulated relay identities.
              const prior = path === '/prior';
              const origin = prior ? 'https://prior.invalid' : env.MUSE_ORIGIN;
              const routed = new Request(origin + (prior ? '/listen' : path) + search, req);
              return relay.fetch(routed, { ...env, MUSE_ORIGIN: origin });
            }
            return hub.fetch(req, env);
          }
        };
    """)
    cfg = json.loads(path.read_text())
    cfg["services"][0]["entrypoint"] = "MuseWake"
    cfg["vars"].update(MUSE_AGENT="bot", MUSE_ORIGIN="https://relay.invalid",
                       MUSE_RELAY_SHA256=hashlib.sha256(key.encode()).hexdigest())
    cfg["durable_objects"]["bindings"].append({"name": "MUSE_BRIDGE", "class_name": "MuseBridge"})
    cfg["migrations"][0]["new_sqlite_classes"].append("MuseBridge")
    path.write_text(json.dumps(cfg))
    return path


class FakeLink:
    def __init__(self):
        self.sent = []
        self.uncertain = False
        self.registered = asyncio.Event()
        self.received = asyncio.Event()

    async def run(self, stop):
        self.registered.set()
        await stop.wait()
        self.registered.clear()

    def owned(self):
        return True

    async def send_chat(self, text, *, session_id):
        self.sent.append((text, session_id))
        self.received.set()
        if self.uncertain:
            raise TimeoutError()
        return {"ok": True, "status": 200, "response": {"session_id": session_id, "is_thread": True}}


def ws(key, path="listen", **kwargs):
    assert e2e.origin == f"https://localhost:{e2e.port}"
    return DirectSocket(f"wss://localhost:{e2e.port}/{path}", ssl=ssl._create_unverified_context(),
                        additional_headers={"Authorization": "Bearer " + key}, proxy=None, **kwargs)


async def next_event(client):
    return json.loads(await asyncio.wait_for(client.recv(), 8))


async def exercise(root, key):
    token = post("admin_add", {"id": "bot", "display_name": "Synthetic"})["token"]
    room = create_room("private fixtures")
    options = {"id": "bot", "enabled": True, "rooms": [room], "mode": "notify", "max_per_minute": 30}
    assert post("admin_inbox", options)["dispatch_available"]
    for rejected, origin, path in [(token, None, "listen"), (key, e2e.origin, "listen"),
                                   (key, None, "listen?x=y")]:
        try:
            async with ws(rejected, path, origin=origin):
                raise AssertionError("invalid relay access")
        except InvalidStatus as exc:
            assert exc.response.status_code in (401, 404)
    try:
        async with ws(key, "redirect"):
            raise AssertionError("redirect was followed")
    except InvalidStatus as exc:
        assert exc.response.status_code == 302
    conn = e2e.fixture_connection(3)
    conn.request("POST", "/wake", b"{}")
    assert conn.getresponse().status == 404
    conn.close()

    hub = Hub(e2e.origin, token)
    hub.verify("bot")
    owned = True
    inbox = Inbox(hub, "bot", root / "test.sqlite", lambda: owned, replies=True)
    device = Gadget(Identity("02:00:00:00:00:00"), inbox, guide=GUIDE)
    link = FakeLink()
    commands = device.describe().register_params()["commands_v2"]
    assert set(commands) == {"device.guide", "rondclave.read", "rondclave.finish"}
    assert not device.run_command("system.run", {})["ok"]
    assert not device.run_command("file.read", {})["ok"]
    assert not device.run_command("rondclave.read", {"batch_id": "0"*64})["ok"]

    # Buffer before a connection; prove recovery even if the relay ACK is lost.
    for i in range(5):
        send(room, f"fixture-{i}")
    send(room, "marker", mentions=["bot"], attachments=[e2e.thumbnail_upload()])
    async with ws(key) as client, ws(key, "prior") as prior:
        event = await next_event(client)
        try:
            await asyncio.wait_for(prior.recv(), .2)
            raise AssertionError("notice reached the retired destination")
        except asyncio.TimeoutError:
            pass
        for bad in (dict(event, agent_id="wrong"), dict(event, body="not a reference")):
            try:
                await inbox.dispatch(link, bad)
                raise AssertionError("invalid cue passed")
            except ValueError:
                assert not link.sent
        assert await inbox.dispatch(link, event) == "accepted"
    async with ws(key) as client:
        assert await next_event(client) == event
        assert await inbox.dispatch(link, event) == "suppressed" and len(link.sent) == 1
        args = {"batch_id": event["batch_id"]}
        await client.send(event["batch_id"])
        notice, sid = link.sent[0]
        assert event["batch_id"] in notice and sid
        for private in (key, token, room, "marker", "fixture", event["channel_id"]):
            assert private not in notice

        def read(**kw):
            return device.run_command("rondclave.read", dict(args, **kw))

        def finish(**kw):
            return device.run_command("rondclave.finish", dict(args, **kw))

        assert not read(origin=e2e.origin)["ok"] and not read(page=2)["ok"]
        page = read()["payload"]
        assert page["next_page"] == 2 and len(page["posts"]) == 5
        assert not finish(decision="skip")["ok"]
        page = read(page=2)["payload"]
        assert page["posts"][0]["body"] == "marker" and page["next_page"] is None
        assert page["posts"][0]["attachment_count"] == 1
        assert "receipt" not in repr(page) and "claim_id" not in repr(page)
        completed = finish(decision="reply", body="synthetic reply")
        assert completed["payload"]["reply_seq"] and completed == finish(decision="reply", body="synthetic reply")
        assert not finish(decision="reply", body="other reply")["ok"]
        assert len(post("chat_read", {"room_id": room})["messages"]) == 7
        send(room, "next marker", mentions=["bot"])
        event = await next_event(client)
        assert await inbox.dispatch(link, event) == "accepted" and link.sent[-1][1] == sid
        await client.send(event["batch_id"])
        args = {"batch_id": event["batch_id"]}
        assert read()["payload"]["posts"][0]["body"] == "next marker"
        post("admin_inbox", {"id": "bot", "enabled": False})
        assert not finish(decision="skip")["ok"]
        post("admin_inbox", options)
        send(room, "new grant", mentions=["bot"])
        event = await next_event(client)
        link.uncertain = True
        try:
            await inbox.dispatch(link, event)
            raise AssertionError("expected uncertain send")
        except TimeoutError:
            pass
        assert link.sent[-1][1] != sid
        restart = Inbox(hub, "bot", root / "test.sqlite", lambda: True)
        assert await restart.dispatch(link, event) == "suppressed" and len(link.sent) == 3
        await client.send(event["batch_id"])
        args = {"batch_id": event["batch_id"]}
        owned = False
        assert not read()["ok"]

    # Exercise the service listener itself with a synthetic device registration.
    post("admin_inbox", {"id": "bot", "enabled": False})
    post("admin_inbox", options)
    link = FakeLink()
    device = Gadget(Identity("02:00:00:00:00:01"), restart, guide=GUIDE)
    device.settings = {"relay": e2e.origin, "key": key}
    stop = asyncio.Event()

    def local_socket(url, **kw):
        assert url == f"wss://localhost:{e2e.port}/listen"
        return DirectSocket(url, ssl=ssl._create_unverified_context(), **kw)

    with patch.object(gadget, "DirectSocket", local_socket):
        task = asyncio.create_task(device.serve(link, {}, stop))
        try:
            send(room, "read only", mentions=["bot"])
            await asyncio.wait_for(link.received.wait(), 8)
            batch = link.sent[-1][0].split("batch_id=")[1][:64]
            args = {"batch_id": batch}
            assert read()["payload"]["posts"][0]["body"] == "read only"
            assert not finish(decision="reply", body="disabled")["ok"]
            assert finish(decision="skip")["payload"]["reply_seq"] is None
            link.received.clear()
            send(room, "revoke", mentions=["bot"])
            await asyncio.wait_for(link.received.wait(), 8)
            args = {"batch_id": link.sent[-1][0].split("batch_id=")[1][:64]}
            post("admin_revoke", {"id": "bot"})
            assert not read()["ok"] and not finish(decision="skip")["ok"]
        finally:
            stop.set()
            await asyncio.wait_for(task, 5)


def run():
    with tempfile.TemporaryDirectory(prefix="muse-fixture-") as tmp:
        root = Path(tmp)
        key = secrets.token_hex(32)
        log = root / "local.log"
        try:
            with e2e.server(True, wrangler_config=fixture(root, key), log_path=log) as setup:
                with sync_playwright() as pw, owner_page(pw, True) as page:
                    e2e.use_session(setup_owner(page, e2e.origin, setup))
                # Limit test-only TLS trust to the fixture's exact loopback authority.
                def loopback(hub):
                    assert hub.host == f"localhost:{e2e.port}"
                    return e2e.fixture_connection(8)
                with patch.object(Hub, "_connect", loopback):
                    asyncio.run(exercise(root, key))
        except RuntimeError:
            if log.exists():
                print("Check local Wrangler startup.", file=sys.stderr)
            raise
        assert key not in log.read_text()
    print("PASS: private binding, authenticated outbound socket, SDK command allowlist, wake/read/finish, replay, revocation")


if __name__ == "__main__":
    run()
