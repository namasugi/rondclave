#!/usr/bin/env python3
"""Loopback workerd only. Synthetic keys and passkeys; no Muse or Cloudflare traffic."""
from contextlib import closing
import json
from pathlib import Path
import sys
import tempfile
from unittest.mock import patch
import uuid

from playwright.sync_api import expect, sync_playwright

sys.dont_write_bytecode = True
import e2e  # noqa: E402
from e2e import post  # noqa: E402
from inbox_http import provision, request as mcp_request  # noqa: E402
from inbox_wake import local_binding  # noqa: E402
from ui.passkey_fixture import login_owner, owner_page, setup_owner  # noqa: E402

UA = "Rondclave-Muse-Connector/1.0"
BASE = "/connectors/muse/v1/"
MIME = "application/json"


def call(path, body=None, *, token=None, chat=None, want=200, extra=None, method=None):
    head = {"Accept": MIME, "User-Agent": UA}
    if token:
        head["Authorization"] = f"Bearer {token}"
    if chat:
        head["X-Rondclave-Chat"] = chat
    if path.startswith("owner/"):
        head.update(Origin=e2e.origin, Cookie=e2e.cookie)
    head.update(extra or {})
    head = {k:v for k,v in head.items() if v is not None}
    if body is not None:
        head.setdefault("Content-Type", MIME)
        body = json.dumps(body)
    with closing(e2e.fixture_connection(12)) as conn:
        conn.request(method or ("GET" if path == "me" else "POST"), BASE + path, body, head)
        resp = conn.getresponse()
        raw = resp.read()
        assert resp.status == want, (path, resp.status, json.loads(raw).get("error"), want)
        assert resp.getheader("Cache-Control") == "no-store"
        assert resp.getheader("X-Content-Type-Options") == "nosniff"
        assert not resp.getheader("Set-Cookie")
        assert not resp.getheader("X-Rondclave-Muse-ABI")
        assert token is None or token.encode() not in raw
        data = json.loads(raw)
        if want == 401 and not path.startswith("owner/"):
            assert resp.getheader("WWW-Authenticate") == 'Bearer realm="Rondclave Muse"'
            assert data == {"error":{"code":"UNAUTHORIZED"}}
        return data


def mkroom(n):
    return post("chat_create_room", {"name": f"private-{n}", "visibility": "private",
                                      "client_room_id": f"room-{n}"})["id"]


def grant(agent, room, p="write"):
    return post("admin_grant", {"id": agent, "room_id": room, "permission": p})


def send(room, name):
    return post("chat_send", {"room_id": room, "body": name, "client_msg_id": str(uuid.uuid4())})


def mcp_identity(key):
    r = mcp_request({"jsonrpc": "2.0", "id": "who", "method": "tools/call",
                     "params": {"name": "chat_whoami", "arguments": {}}}, key)
    assert json.loads(r["result"]["content"][0]["text"])["id"] == "bot"


def run():
    with (tempfile.TemporaryDirectory(prefix="muse-web-test-") as tmp,
          sync_playwright() as pw, owner_page(pw, True) as page):
        state = Path(tmp) / "state"
        chat = str(uuid.uuid4())
        other_chat = str(uuid.uuid4())
        test_port = e2e.free_port()
        other_port = e2e.free_port()
        def same():
            return patch.object(e2e, "free_port", side_effect=[test_port, e2e.free_port()])
        choice = {"RCLV_MUSE_WEB": "1", "RCLV_MUSE_WEB_AGENT": "tulip"}
        log = Path(tmp) / "workerd.log"
        with e2e.server(True, persist=state) as setup:
            call("me", want=404)
            call("owner/issue", {}, want=404)
            e2e.use_session(setup_owner(page, e2e.origin, setup))
            page.goto("about:blank")
            agent = post("admin_add", {"id": "tulip", "display_name": "テスト"})["token"]
            mcp_agent = post("admin_add", {"id": "bot", "display_name": "旧コネクタ"})["token"]
            a, b, c = [mkroom(n) for n in "abc"]
            send(a, "non-granted history")
            for room in (a, b, c):
                grant("tulip", room)
            grant("bot", c, "read")
            post("admin_inbox", {"id": "tulip", "enabled": True, "rooms": [a, b], "mode": "poll"})
            post("admin_inbox", {"id": "bot", "enabled": True, "rooms": [c], "mode": "poll"})
        mcp_key, mcp_config = provision(Path(tmp), mcp_agent, f"https://localhost:{test_port}")
        choice.update(mcp_config)
        for bad in ({"RCLV_MUSE_WEB": "1"}, dict(choice, RCLV_MUSE_WEB_AGENT="bot"),
                    dict(choice, RCLV_MUSE_WEB_ROOM="invalid")):
            with same(), e2e.server(True, persist=state, variables=bad):
                call("me", want=404)
                call("owner/list", {}, want=404)
        with same(), e2e.server(True, persist=state, variables=choice, log_path=log):
            e2e.use_session(login_owner(page, e2e.origin))
            page.goto("about:blank")
            mcp_identity(mcp_key)
            spec = {"agent_id": "tulip", "room_id": a, "chat_id": chat}
            args = {"agent_id": "tulip", "room_id": a}
            call("owner/issue", spec, extra={"Origin": "https://untrusted.invalid"}, want=403)
            call("owner/issue", spec, extra={"Origin": "null"}, want=403)
            call("owner/issue", spec, extra={"Origin": None}, want=403)
            call("owner/issue", spec, extra={"Origin": "not an origin"}, want=403)
            call("owner/issue", spec, token=agent, want=403)
            call("owner/issue", dict(spec, room_id=c), want=404)
            call("owner/issue", dict(spec, agent_id="bot", room_id=c), want=404)
            rows = call("owner/list", {})["rows"]
            assert len(rows) == 2 and all(row["agent_id"] == "tulip" for row in rows)
            call("owner/issue", spec, want=409)
            status = call("owner/status", args)
            assert not status["active"] and not status["bound"]
            spec["expected_version"] = status["version"]
            call("owner/issue", dict(spec, ttl_s=2), want=400)
            call("owner/issue", dict(spec, ttl_s=31536001), want=400)
            key = call("owner/issue", spec)["key"]
            assert key.startswith("rm1_") and key != agent
            call("owner/issue", spec, want=409)
            call("me", token=key, chat=other_chat, want=401)
            call("me", token=key, chat=chat, extra={"Cookie": e2e.cookie}, want=403)
            call("me", token=key, chat=chat, extra={"Origin": "https://else.invalid"}, want=403)
            call("me?x=one", token=key, chat=chat, method="GET", want=400)
            call("me", token=key, chat=chat, method="PUT", want=405)
            call("me", token=mcp_key, chat=chat, want=401)
            call("me", token=agent, chat=chat, want=401)
            mcp_request({"jsonrpc": "2.0", "id": 1, "method": "ping"}, key, 401)
            post("chat_whoami", agent=key, want=401)
            who = call("me", token=key, chat=chat)
            assert who["id"] == "tulip" and who["room_id"] == a and not who["allow_reply"]
            assert "channel_id" not in who and "key_hash" not in who
            # Same proven Bearer-only GET as a basic protected form, followed
            # by chat alignment through the ordinary JSON payload. Neither
            # check acquires work or exposes authorization failure details.
            assert call("me", token=key) == {"authenticated":True}
            assert call("me", token=key, extra={"Authorization":"bearer " + key}) == {"authenticated":True}
            call("me", want=401)
            call("me", token="rm1_" + "0" * 64, want=401)
            call("me", token=key, extra={"Authorization":"Bearer Bearer " + key}, want=401)
            call("me", token=key, extra={"Authorization":"Bearer " + key + ", Bearer " + key}, want=401)
            assert call("me", {"chat_id":chat}, token=key, method="POST") == who
            assert call("me", {"chat_id":chat}, token=key, chat=chat, method="POST") == who
            call("me", {"chat_id":other_chat}, token=key, method="POST", want=401)
            call("me", {"chat_id":other_chat}, token=key, chat=chat, method="POST", want=401)
            call("me", {"chat_id":None}, token=key, chat=chat, method="POST", want=401)
            call("me", {}, token=key, method="POST", want=401)
            call("me", {"chat_id":chat,"room_id":b}, token=key, method="POST", want=400)
            call("me", [], token=key, method="POST", want=400)
            next_status = call("owner/status", dict(args, room_id=b))
            call("owner/issue", dict(spec, room_id=b, expected_version=next_status["version"]), want=409)
            r = page.goto(e2e.origin + "/connectors/muse/setup")
            assert r.status == 200 and r.headers["cache-control"] == "no-store"
            page.locator("#room").select_option(label=f"テスト (@tulip) / private-b · {b[-6:]}")
            page.locator("#chat").fill("https://muse.ai.invalid/thread/" + other_chat)
            page.get_by_role("button", name="キーを発行", exact=True).click()
            expect(page.get_by_role("status")).to_contain_text("対象のMuseサイドチャット")
            page.locator("#chat").fill("https://muse.ai/thread/" + other_chat)
            page.context.grant_permissions(["clipboard-read","clipboard-write"], origin=e2e.origin)
            page.get_by_role("button", name="接続手順をコピー").click()
            expect(page.get_by_role("status")).to_contain_text("接続手順をコピーしました")
            steps = page.evaluate("navigator.clipboard.readText()")
            assert steps.index("GET me") < steps.index("POST me") < steps.index("POST pull")
            assert f'{{"chat_id":"{other_chat}"}}' in steps and key not in steps
            page.context.clear_permissions()
            with page.expect_response("**/connectors/muse/v1/owner/issue") as issued:
                page.get_by_role("button", name="キーを発行", exact=True).click()
            assert issued.value.status == 200
            other_key = issued.value.json()["key"]
            assert other_key != key
            expect(page.get_by_role("button", name="キーをコピー", exact=True)).to_be_visible()
            assert other_key not in page.content()
            page.locator("#chat").fill("https://muse.ai/thread/" + chat)
            expect(page.get_by_role("button", name="キーをコピー", exact=True)).to_be_hidden()
            page.evaluate("window.dispatchEvent(new Event('pagehide'))")
            expect(page.get_by_role("button", name="キーをコピー", exact=True)).to_be_hidden()
            page.goto("about:blank")
            send(b, "must never appear in a")
            send(a, "safe to read but not reply")
            opts = {"token": key, "chat": chat}
            call("pull", {"run_id": "r", "room_id": b}, **opts, want=400)
            call("pull", {"run_id": "r"}, **opts, extra={"Content-Type": "text/plain"}, want=415)
            call("pull", {"run_id":"no-marker"}, token=key, want=401)
            call("pull", {"run_id":"wrong","chat_id":other_chat}, token=key, want=401)
            call("pull", {"run_id":"no-auth","chat_id":chat}, want=401)
            call("pull", {"run_id": "x" * (96 * 1024)}, **opts, want=413)
            first = call("pull", {"run_id": "read"}, **opts)
            assert call("pull", {"run_id":"read","chat_id":chat}, token=key) == first
            assert call("pull", {"run_id": "busy"}, **opts)["status"] == "empty"
            assert first["status"] == "claimed"
            assert [x["body"] for x in first["page"]["messages"]] == ["safe to read but not reply"]
            fence = {k: first[k] for k in ("batch_id", "claim_id")}
            done = dict(fence, receipt=first["page"]["receipt"], run_id="read")
            call("finish", dict(done, reply={"body": "must not send"}), **opts, want=403)
            call("finish", dict(done, run_id="wrong"), **opts, want=409)
            call("finish", done, token=other_key, chat=other_chat, want=409)
            assert call("finish", done, **opts)["reply_seq"] is None
            version = call("owner/status", args)["version"]
            # Rotating the room credential never changes another connector.
            key2 = call("owner/issue", dict(spec, allow_reply=True, expected_version=version))["key"]
            call("owner/issue", dict(spec, expected_version=version), want=409)
            call("me", token=key, chat=chat, want=401)
            call("me", token=key, want=401)
            mcp_identity(mcp_key)
            send(a, "一" * 8000)
            send(a, "答えてください")
            opts = {"token": key2, "chat": chat}
            second = call("pull", {"run_id":"write","chat_id":chat}, token=key2)
            assert [x["body"] for x in second["page"]["messages"]] == ["一" * 8000]
            assert second["page"]["has_more"]
            fence = {k: second[k] for k in ("batch_id", "claim_id")}
            page_args = dict(fence, receipt=second["page"]["receipt"], run_id="write")
            # An incomplete read cannot skip or reply as if it finished.
            call("finish", page_args, **opts, want=409)
            call("page", page_args, token=key2, want=401)
            continuation = call("page", dict(page_args,chat_id=chat), token=key2)
            assert [x["body"] for x in continuation["messages"]] == ["答えてください"]
            assert not continuation["has_more"]
            done = dict(fence, receipt=continuation["receipt"], run_id="write", reply={"body": "reply once"})
            assert call("finish", dict(done, reply=None), **opts, want=400)
            call("finish", dict(done, reply={"body":"ignored","room_id":b}), **opts, want=400)
            call("finish", done, token=key2, want=401)
            recorded = call("finish", dict(done,chat_id=chat), token=key2)["reply_seq"]
            call("finish", dict(done, reply={"body":"edited"}), **opts, want=409)
            assert recorded and call("finish", done, **opts)["reply_seq"] == recorded
            assert [m["body"] for m in post("chat_read", {"room_id":a,"after_seq":recorded-1})["messages"]] == ["reply once"]
            # Keep origin-scoped, independent keys through a restart. Stopped
            # agents see policy but cannot pull. Old claims do not cross epochs.
            before_pause = call("owner/status", args)["version"]
            guard=post("chat_whoami")["epoch"]
            post("admin_control",{"paused":True,"epoch":guard})
            assert call("me", **opts)["paused"] is True
            call("pull", {"run_id":"paused"}, **opts, want=409)
            post("admin_control",{"paused":False,"epoch":post("chat_whoami")["epoch"]})
            call("finish", done, **opts, want=409)
            call("owner/issue", dict(spec, expected_version=before_pause), want=409)
        assert not any(value in log.read_text() for value in (key, key2, other_key, agent, chat, other_chat))
        # A deployment can narrow the trial to one private room even if the
        # owner had issued a second key previously. No other provider changes.
        with same(), e2e.server(True, persist=state, variables=dict(choice, RCLV_MUSE_WEB_ROOM=a)):
            e2e.use_session(login_owner(page, e2e.origin))
            page.goto("about:blank")
            assert [r["room_id"] for r in call("owner/list", {})["rows"]] == [a]
            assert call("me", **opts)["room_id"] == a
            call("me", token=other_key, chat=other_chat, want=401)
            call("me", token=other_key, want=401)
            assert call("me",token=key2) == {"authenticated":True}
            call("owner/status", dict(args, room_id=b), want=404)
            mcp_identity(mcp_key)
        with (patch.object(e2e, "free_port", side_effect=[other_port, e2e.free_port()]),
              e2e.server(True, persist=state, variables=choice)):
            call("me", **opts, want=401)
        with same(), e2e.server(True, persist=state, variables=dict(choice,MAINTENANCE="owner-only")):
            call("me", **opts, want=503)
        with same(), e2e.server(True, persist=state, variables=choice):
            e2e.use_session(login_owner(page, e2e.origin))
            page.goto("about:blank")
            assert call("me", **opts)["allow_reply"]
            grant("tulip", a, "read")
            assert not call("me", **opts)["allow_reply"]
            grant("tulip", a)
            assert not call("me", **opts)["allow_reply"]
            call("owner/revoke", args, want=409)
            call("owner/revoke",dict(args,expected_version=version),want=409)
            current=call("owner/status",args)["version"]
            assert call("owner/revoke", dict(args,expected_version=current))=={"active":False}
            call("me", **opts, want=401)
            call("me", token=key2, want=401)
            assert not call("owner/status",args)["active"]
            rotate = dict(spec, expected_version=call("owner/status", args)["version"])
            call("owner/issue", rotate)
            call("owner/revoke", dict(args, expected_version=call("owner/status", args)["version"]))
            call("owner/issue", rotate, want=409)
            assert call("me", token=other_key, chat=other_chat)["room_id"]==b
            old_grant = call("owner/status", args)["version"]
            grant("tulip",a,"none")
            grant("tulip",a)
            post("admin_inbox", {"id":"tulip","enabled":True,"rooms":[a,b],"mode":"poll"})
            new_chat = str(uuid.uuid4())
            call("owner/issue", dict(spec, expected_version=old_grant, chat_id=new_chat), want=409)
            spec["expected_version"] = call("owner/status",args)["version"]
            call("owner/issue",spec,want=409)
            renewed = call("owner/issue",dict(spec,chat_id=new_chat))["key"]
            assert renewed != key2
            post("admin_archive_room", {"room_id":a, "expected_version":0, "archived":True})
            call("me", token=renewed, chat=new_chat, want=401)
            post("admin_archive_room", {"room_id":a, "expected_version":1, "archived":False})
            call("me", token=renewed, chat=new_chat, want=401)
            assert call("me", token=other_key, chat=other_chat)["room_id"] == b
            post("admin_rotate",{"id":"tulip"})
            call("me", token=other_key, chat=other_chat, want=401)
            mcp_identity(mcp_key)

            # A locked cookie may load only the empty shell. Actual owner
            # data requires the screen key from a newly verified passkey.
            post("admin_inbox", {"id":"tulip","enabled":True,"rooms":[b],"mode":"poll"})
            page.goto(e2e.origin + "/connectors/muse/setup")
            page.evaluate("localStorage.setItem('rondclave.returnLock','on')")
            viewer = {k: post("chat_whoami")[k] for k in ("id","role","generation")}
            locked = post("session_lock", {"viewer":viewer, "enabled":True})
            assert locked["locked"] and locked["screen_key"]
            assert call("owner/list", {}, want=401)["error"]["code"] == "SCREEN_LOCKED"
            call("owner/status", args, want=401)
            call("owner/issue", spec, want=401)
            call("owner/revoke", args, want=401)
            page.reload()
            expect(page.locator("#room option")).to_have_count(0)
            expect(page.get_by_role("status")).to_contain_text("ロック中")
            with page.expect_response("**/auth/finish") as finished:
                page.get_by_role("button", name="パスキーで確認", exact=True).click()
            assert finished.value.status == 200 and finished.value.json()["screen_key"]
            expect(page.locator("#room option")).to_have_count(1)
            expect(page.locator("#room option").first).to_contain_text("テスト (@tulip)")
            page.evaluate("window.dispatchEvent(new Event('pagehide'))")
            expect(page.locator("#room option")).to_have_count(0)
    print("PASS: loopback Muse Bearer-only probe, JSON/legacy alignment, room scope, reply/skip, rotation, restart, UI and separate MCP")

# The wrapper only exists in this loopback fixture. It changes the outer
# Worker's policy and leaves the imported real Hub on its configured policy,
# deterministically representing the mixed-version interval during deploy.
SKEW = """
import worker, {Hub as CurrentHub} from './cloud/worker.js';
export class Hub extends CurrentHub {
  async fetch(req) {
    if (this.env.FIXTURE_OLD_PROBE === "1" && req.method === "POST" &&
        (await req.clone().json()).auth === "muse_web_probe_v1")
      return Response.json({error:{code:"UNAUTHORIZED"}},{status:401});
    return super.fetch(req);
  }
}
export default {
  fetch(req, env) {
    const room = req.headers.get("X-Fixture-Outer-Room");
    return worker.fetch(req, room ? {...env, RCLV_MUSE_WEB_ROOM: room} : env);
  },
};
"""


def readiness():
    with (tempfile.TemporaryDirectory(prefix="muse-readiness-") as tmp,
          sync_playwright() as pw, owner_page(pw, True) as page):
        root = Path(tmp) / "fixture"
        root.mkdir()
        config = local_binding(root)
        fixture = root / "fixture.mjs"
        fixture.write_text(fixture.read_text().split("\n",1)[1] + SKEW)
        state, port = Path(tmp) / "state", e2e.free_port()
        options = {"RCLV_MUSE_WEB": "1", "RCLV_MUSE_WEB_AGENT": "tulip"}
        entry = "/connectors/muse/setup"
        lists = "**/connectors/muse/v1/owner/list"
        issue = page.get_by_role("button", name="キーを発行", exact=True)
        retry = page.get_by_role("button", name="設定を読み直す", exact=True)
        notice = page.get_by_role("status")
        chat = str(uuid.uuid4())

        def host(**more):
            return e2e.server(True, persist=state, variables=dict(options, **more), wrangler_config=config)

        def same():
            return patch.object(e2e, "free_port", side_effect=[port, e2e.free_port()])

        def pending(expected, hint):
            # Distinguish a successful API with no candidate from an HTTP
            # error or a static shell that never ran JavaScript.
            assert call("owner/list", {}) == {"rows": [], "has_more": False, "readiness": expected}
            requests = []
            def counted(route):
                requests.append(1)
                route.continue_()
            page.route(lists, counted)
            try:
                assert page.goto(e2e.origin + entry).status == 200
                expect(notice).to_contain_text(hint)
                expect(retry).to_be_visible()
                expect(issue).to_be_disabled()
                expect(page.locator("#room option")).to_have_count(0)
                assert len(requests) == 1, (expected, len(requests))
            finally:
                page.unroute(lists, counted)

        with same(), host(FIXTURE_OLD_PROBE="1") as setup:
            e2e.use_session(setup_owner(page, e2e.origin, setup))
            pending("agent_unavailable", "Muse専用AIが見つかりません")
            post("admin_add", {"id":"tulip","display_name":"試用コネクタ"})
            a, b = [mkroom(n) for n in ("eligible", "other")]
            open_room = post("chat_create_room", {"name":"open", "visibility":"open",
                                                 "client_room_id":"open"})["id"]
            pending("grant_missing", "閲覧を許可")
            grant("tulip",a,"read")
            grant("tulip",b)
            grant("tulip",open_room)
            # Notification mode is not manual readiness, even with grants.
            cfg = {"id":"tulip","enabled":True,"rooms":[a,b,open_room]}
            post("admin_inbox", dict(cfg,mode="notify"))
            pending("poll_missing", "「AIが確認」")
            post("admin_inbox", dict(cfg,mode="poll"))
            retry.click()
            expect(issue).to_be_enabled()
            expect(notice).to_have_text("接続先を確認しました。")
            expect(page.locator("#room option")).to_have_count(3)

            # New narrow Worker + older unrestricted Hub: even valid owner
            # requests and an otherwise valid unused revision cannot cross.
            args_b = {"agent_id":"tulip","room_id":b}
            prev = call("owner/status",args_b)
            skew = {"X-Fixture-Outer-Room": a}
            err = call("owner/issue",dict(args_b,chat_id=chat,expected_version=prev["version"]),
                       extra=skew,want=503)
            assert err["error"]["code"] == "MUSE_ROLLOUT_PENDING"
            assert call("owner/status",args_b) == prev and not prev["bound"]
            no_cookie = call("owner/list",{},extra=dict(skew,Cookie=None),want=401)
            assert no_cookie == {"error":{"code":"UNAUTHORIZED"}}
            assert a not in json.dumps(err) and b not in json.dumps(err)
            valid = call("owner/issue",dict(args_b,chat_id=chat,expected_version=prev["version"]))["key"]
            assert call("me",token=valid,chat=chat)["room_id"] == b
            assert call("me",{"chat_id":chat},token=valid,method="POST")["room_id"] == b
            assert call("me",token=valid,want=503)["error"]["code"] == "UNAVAILABLE"
            disabled = call("me",token=valid,chat=chat,extra=skew,want=503)
            assert disabled["error"]["code"] == "UNAVAILABLE"
            page.goto("about:blank")
        with same(), host(RCLV_MUSE_WEB_ROOM=open_room):
            e2e.use_session(login_owner(page, e2e.origin))
            pending("room_unavailable", "非公開テーブルが見つかりません")
            page.goto("about:blank")
        with same(), host(RCLV_MUSE_WEB_ROOM=a):
            e2e.use_session(login_owner(page, e2e.origin))
            # A stopped JS load must be independently visible, not confused
            # with a genuine empty list or a locked session.
            asset = "**/connectors/muse/setup.js"
            page.route(asset, lambda route: route.abort())
            assert page.goto(e2e.origin + entry).status == 200
            expect(page.locator("#asset-fallback")).to_be_visible()
            # A stopped bundle has not selected a locale; the static HTML is English.
            expect(page.locator("#issue")).to_be_disabled()
            page.unroute(asset)

            hits = []
            def transient(route):
                hits.append(1)
                override = {"X-Fixture-Outer-Room": b} if len(hits) <= 2 else {}
                route.continue_(headers={**route.request.headers, **override})
            page.route(lists, transient)
            assert page.reload().status == 200
            expect(notice).to_have_text("接続先を確認しました。",timeout=8_000)
            expect(page.locator("#asset-fallback")).to_be_hidden()
            expect(page.locator("#room option")).to_have_count(1)
            expect(page.locator("#room option").first).to_contain_text("private-eligible")
            expect(issue).to_be_enabled()
            expect(page.locator("#reply")).to_be_disabled()
            assert len(hits) == 3, len(hits)
            page.unroute(lists, transient)

            hits.clear()
            def persistent(route):
                hits.append(1)
                route.continue_(headers={**route.request.headers,"X-Fixture-Outer-Room":b})
            page.route(lists, persistent)
            assert page.reload().status == 200
            expect(notice).to_contain_text("配備した設定をまだ確認できません",timeout=8_000)
            expect(page.locator("#room option")).to_have_count(0)
            expect(issue).to_be_disabled()
            expect(retry).to_be_visible()
            assert len(hits) == 4, len(hits)
            page.unroute(lists, persistent)
            retry.click()
            expect(issue).to_be_enabled()
            expect(page.locator("#room option")).to_have_count(1)
            assert call("owner/list",{})["rows"][0]["room_id"] == a
            assert not call("owner/status",{"agent_id":"tulip","room_id":a})["bound"]
            call("me",token=valid,chat=chat,want=401)
    print("PASS: staged readiness and asset load, deterministic missing settings, bounded mixed-policy retry, one private room")


if __name__ == "__main__":
    run()
    readiness()
