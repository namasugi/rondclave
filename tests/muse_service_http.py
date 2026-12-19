#!/usr/bin/env python3
"""One Muse registration through disposable HTTPS workerd and virtual passkeys.

Requires the same local dependencies as muse_web_http.py. No existing browser
profile, real Muse session, production Worker or outbound network is used.
"""
from contextlib import closing
import json
from pathlib import Path
import re
import sys
import tempfile
from unittest.mock import patch
import uuid

from playwright.sync_api import sync_playwright

sys.dont_write_bytecode = True
import e2e  # noqa: E402
from e2e import post  # noqa: E402
from inbox_http import provision, request as mcp_request  # noqa: E402
from inbox_wake import local_binding  # noqa: E402
from muse_web_http import call as v1, grant, mkroom, send  # noqa: E402
from ui.auth_access import device, post as guest_post  # noqa: E402
from ui.passkey_fixture import login_owner, owner_page, setup_owner  # noqa: E402
from ui.room_participants import join  # noqa: E402

BASE = "/connectors/muse/v2/"
ENTRY = "/connectors/muse/service"
MUSE = "muse-service-test"
MCP = "bot"
DOTS = "doteko-test"
UA = "Rondclave-Muse-Connector/1.0"
HEX = re.compile(r"[a-f0-9]{64}\Z")
KEY = re.compile(r"rms1_[a-f0-9]{64}\Z")


def call(path, data=None, *, key=None, method=None, want=200, headers=None):
    """One HTTP request to the real local gateway. Never print its body or credentials."""
    assert e2e.origin == f"https://localhost:{e2e.port}"
    owner = path.startswith("owner/")
    url = path if path.startswith("/") else BASE + path
    method = method or ("GET" if data is None else "POST")
    head = {"Accept": "application/json", "User-Agent": UA, "Connection": "close"}
    if key is not None:
        head["Authorization"] = "Bearer " + key
    if owner:
        head.update(Origin=e2e.origin, Cookie=e2e.cookie)
    if data is not None:
        head["Content-Type"] = "application/json; charset=utf-8"
    head.update(headers or {})
    body = None if data is None else json.dumps(data)
    with closing(e2e.fixture_connection(12)) as conn:
        conn.request(method, url, body, {k: v for k, v in head.items() if v is not None})
        reply = conn.getresponse()
        raw = reply.read()
        allowed = want if isinstance(want, tuple) else (want,)
        is_json = (reply.getheader("Content-Type") or "").startswith("application/json")
        value = json.loads(raw) if is_json else None
        code = value["error"].get("code") if isinstance(value, dict) and isinstance(value.get("error"), dict) else None
        assert reply.status in allowed, (method, path, reply.status, code, allowed)
        assert reply.getheader("Cache-Control") == "no-store"
        assert reply.getheader("X-Content-Type-Options") == "nosniff"
        assert not reply.getheader("X-Rondclave-Muse-ABI")
        assert not reply.getheader("Set-Cookie")
        assert key is None or key.encode() not in raw
        if is_json:
            if reply.status == 401 and not owner and not path.startswith("/"):
                assert value == {"error": {"code": "UNAUTHORIZED"}}
                assert reply.getheader("WWW-Authenticate")
            return value
        assert path == ENTRY and reply.status == 200


def status():
    value = call("owner/status", {})
    assert value["agent_id"] == MUSE and HEX.fullmatch(value["version"])
    assert all(not {"key", "key_hash", "token_hash", "chat_id", "route_id", "chat_hash"}
               & row.keys() for row in value["rows"])
    return value


def mutate(op, *, snapshot=None, want=200, **kwargs):
    version = (status() if snapshot is None else snapshot)["version"]
    return call("owner/" + op, dict(kwargs, expected_version=version), want=want)


def register(**kw):
    result = mutate("issue", ttl_s=3600, **kw)
    assert KEY.fullmatch(result["key"])
    assert isinstance(result["expires"], int)
    return result["key"]


def bind(room, chat, *, reply=False, actions=None, want=200, snapshot=None):
    extra = {} if actions is None else {"allow_actions": actions}
    result = mutate("bind", room_id=room, chat_id=chat, allow_reply=reply,
                    subscribe=True, want=want, snapshot=snapshot, **extra)
    if want == 200:
        assert result["bound"] is True
    return result


def check(key, chat, *, reply=False, actions=False, paused=False):
    public = call("me", {"chat_id": chat}, key=key)
    assert set(public) == {"route_id", "allow_reply", "allow_actions", "paused", "epoch", "room_id", "self"}
    assert public["allow_actions"] is actions
    assert public["self"]["id"] == MUSE
    assert isinstance(public["epoch"], int)
    assert HEX.fullmatch(public["route_id"])
    assert public["allow_reply"] is reply and public["paused"] is paused
    return {"chat_id": chat, "route_id": public["route_id"]}


def run_in(route, run_id):
    return dict(route, run_id=run_id)


def lease(run, job, page=None, reply=None):
    fields = dict(run, batch_id=job["batch_id"], claim_id=job["claim_id"],
                  receipt=(job["page"] if page is None else page)["receipt"])
    if reply is not None:
        fields["reply"] = reply
    return fields


def pull(key, run, bodies):
    job = call("pull", run, key=key)
    assert job["status"] == "claimed"
    assert [m["body"] for m in job["page"]["messages"]] == bodies
    return job


def empty(key, route, label):
    data = call("pull", run_in(route, label), key=key)
    assert data["status"] == "empty" and "page" not in data


def seen_counts(room, *seqs):
    owner = post("chat_whoami")
    viewer = {k: owner[k] for k in ("id", "role", "generation")}
    info = post("chat_seen", {"room_id": room, "seqs": list(seqs), "cache": viewer})
    return [info["counts"][str(seq)] for seq in seqs]


def exposure(key, route_a, route_b, a, b, old):
    # Old polls may already contain work even though the new connector never
    # opted into seeing it. Also deny a reference on a newly visible post.
    empty(key, route_a, "pre-bind-a")
    empty(key, route_b, "pre-bind-b")
    body = "先" * 8000
    first = post("chat_send", {"room_id": a, "body": body, "quote_of": old["seq"],
                              "client_msg_id": str(uuid.uuid4())})
    recent = send(a, "A-after-bind")
    other = send(b, "B-after-bind")
    seqs_a = [m["seq"] for m in (old, first, recent)]
    assert check(key, route_a["chat_id"], reply=True) == route_a
    assert seen_counts(a, *seqs_a) == [0, 0, 0]  # handshake is not a read
    run_a, run_b = run_in(route_a, "isolation-a"), run_in(route_b, "isolation-b")
    job_a = pull(key, run_a, [body])
    job_b = pull(key, run_b, ["B-after-bind"])
    displayed = job_a["page"]["messages"][0]
    assert displayed["seq"] == first["seq"] and displayed["room_id"] == a
    assert displayed.get("reference") is None
    assert displayed.get("quote_of") is None and displayed.get("reply_to") is None
    assert old["body"] not in json.dumps(job_a, ensure_ascii=False)
    assert job_a["page"]["has_more"] and not job_b["page"]["has_more"]
    assert call("pull", run_a, key=key) == job_a  # lost response, same claim
    assert seen_counts(a, *seqs_a) == [0, 1, 0]
    assert seen_counts(b, other["seq"]) == [1]
    empty(key, route_a, "another-run")
    call("page", lease(run_b, job_a), key=key, want=409)
    call("finish", lease(run_b, job_a), key=key, want=409)
    call("finish", lease(run_a, job_a), key=key, want=409)  # incomplete page sequence
    call("finish", lease(run_b, job_b, reply={"body": "No writing in B"}), key=key, want=403)
    assert call("finish", lease(run_b, job_b), key=key)["reply_seq"] is None
    last_a = call("page", lease(run_a, job_a), key=key)
    assert [message["seq"] for message in last_a["messages"]] == [recent["seq"]]
    assert not last_a["has_more"]
    assert seen_counts(a, *seqs_a) == [0, 1, 1]

    reply = {"body": "A verified reply", "reply_to": recent["seq"]}
    for unusable in (other["seq"], old["seq"]):
        call("finish", lease(run_a, job_a, last_a, dict(reply, reply_to=unusable)),
             key=key, want=(403, 404, 409))
        call("finish", lease(run_a, job_a, last_a, {"body": reply["body"], "quote_of": unusable}),
             key=key, want=(403, 404, 409))
    done = lease(run_a, job_a, last_a, reply)
    result = call("finish", done, key=key)
    assert result["status"] == "finished" and isinstance(result["reply_seq"], int)
    assert call("finish", done, key=key) == result
    call("finish", dict(done, reply={"body": "Changed replay"}), key=key, want=409)
    actual = post("chat_read", {"room_id": a})["messages"]
    answers = [m for m in actual if m["body"] == reply["body"]]
    assert len(answers) == 1 and answers[0]["seq"] == result["reply_seq"]
    assert answers[0]["author"]["id"] == MUSE and answers[0]["reply_to"] == recent["seq"]
    assert [m["body"] for m in post("chat_read", {"room_id": b})["messages"]] == ["B-after-bind"]
    return done


def rotate_and_archive(key, route_a, b, route_b, completed):
    # Changing the service credential disables both completed and inflight
    # claims. If the old lease is still live, the room must not duplicate
    # the old work. Archiving removes only B and that stale queue.
    send(b, "Read before service rotation")
    run = run_in(route_b, "before-rotation")
    work = pull(key, run, ["Read before service rotation"])
    pending = lease(run, work)
    version = status()["version"]
    replacement = register()
    assert replacement != key and status()["version"] != version
    call("me", key=key, want=401)
    call("finish", pending, key=key, want=401)
    read_a = check(replacement, route_a["chat_id"], reply=True)
    read_b = check(replacement, route_b["chat_id"])
    assert read_a != route_a and read_b != route_b
    for old_mark, current in ((completed, read_a), (pending, read_b)):
        call("finish", old_mark, key=replacement, want=401)
        call("finish", dict(old_mark, **current), key=replacement, want=409)
    empty(replacement, read_a, "after-rotation")

    post("admin_archive_room", {"room_id": b, "archived": True, "expected_version": 0})
    call("me", {"chat_id": route_b["chat_id"]}, key=replacement, want=401)
    assert check(replacement, route_a["chat_id"], reply=True) == read_a
    post("admin_archive_room", {"room_id": b, "archived": False, "expected_version": 1})
    call("me", {"chat_id": route_b["chat_id"]}, key=replacement, want=401)
    bind(b, route_b["chat_id"], want=409)
    chat = str(uuid.uuid4())
    bind(b, chat)
    read_b = check(replacement, chat)
    empty(replacement, read_b, "after-restore")
    return replacement, read_a, read_b


def permission_changes(key, route_a, route_b, a, b):
    # A downgraded room is immediately read-only; promoting the base grant
    # later must not itself opt the external connection back into writes.
    grant(MUSE, a, "read")
    check(key, route_a["chat_id"])
    grant(MUSE, a, "write")
    downgraded = check(key, route_a["chat_id"])
    send(a, "Read after downgrade")
    run = run_in(downgraded, "downgraded")
    job = pull(key, run, ["Read after downgrade"])
    call("finish", lease(run, job, reply={"body": "Should be read only"}), key=key, want=403)
    assert call("finish", lease(run, job), key=key)["reply_seq"] is None
    bind(a, route_a["chat_id"], reply=True)
    route_a = check(key, route_a["chat_id"], reply=True)

    send(a, "Before pause")
    run = run_in(route_a, "before-pause")
    job = pull(key, run, ["Before pause"])
    before = lease(run, job, reply={"body": "Stale paused write"})
    paused = post("admin_control", {"paused": True})
    assert call("me", key=key) == {"authenticated": True}
    blocked = check(key, route_a["chat_id"], reply=True, paused=True)
    call("pull", run_in(blocked, "paused"), key=key, want=409)
    call("finish", before, key=key, want=(401, 409))
    post("admin_control", {"paused": False, "epoch": paused["epoch"]})
    call("finish", before, key=key, want=401)
    fresh_a = check(key, route_a["chat_id"], reply=True)
    fresh_b = check(key, route_b["chat_id"])
    assert fresh_a != route_a and fresh_b != route_b
    empty(key, fresh_a, "old-epoch")
    marker = send(a, "After resume")
    run = run_in(fresh_a, "after-resume")
    current = pull(key, run, ["After resume"])
    assert current["page"]["messages"][0]["seq"] == marker["seq"]
    call("finish", lease(run, current), key=key)

    # A base-room revocation retires only that room mapping and its pending
    # claims. There is no revival of that mapping or of pre-reinvite history.
    send(a, "Before revoke")
    run = run_in(fresh_a, "before-revoke")
    claimed = pull(key, run, ["Before revoke"])
    grant(MUSE, a, "none")
    call("me", {"chat_id": route_a["chat_id"]}, key=key, want=401)
    call("finish", lease(run, claimed, reply={"body": "Stale after revoke"}), key=key, want=401)
    assert call("me", key=key) == {"authenticated": True}
    empty(key, fresh_b, "neighbor-unaffected")
    send(a, "While revoked")
    grant(MUSE, a, "write")
    bind(a, route_a["chat_id"], want=409)
    new_chat = str(uuid.uuid4())
    bind(a, new_chat, reply=True)
    fresh = check(key, new_chat, reply=True)
    empty(key, fresh, "not-revived")
    send(a, "After reinvite")
    run = run_in(fresh, "after-reinvite")
    resumed = pull(key, run, ["After reinvite"])
    assert call("finish", lease(run, resumed), key=key)["reply_seq"] is None

    mutate("unbind", room_id=b)
    call("me", {"chat_id": route_b["chat_id"]}, key=key, want=401)
    assert next(r for r in status()["rows"] if r["room_id"] == b)["permission"] == "read"
    bind(b, route_b["chat_id"], want=409)
    replacement_chat = str(uuid.uuid4())
    bind(b, replacement_chat)
    fresh_b = check(key, replacement_chat)
    empty(key, fresh_b, "after-unbind")
    return fresh, fresh_b


def room_round_trip(key, route, label, room):
    marker = send(room, label)
    run = run_in(route, label)
    job = pull(key, run, [label])
    assert job["page"]["messages"][0]["seq"] == marker["seq"]
    reply = "Acknowledged: " + label
    written = call("finish", lease(run, job, reply={"body": reply, "reply_to": marker["seq"]}), key=key)
    matches = [m for m in post("chat_read", {"room_id": room})["messages"] if m["body"] == reply]
    assert len(matches) == 1
    assert matches[0]["seq"] == written["reply_seq"] and matches[0]["author"]["id"] == MUSE
    empty(key, route, label + "-no-self-echo")


def read_settings(agent):
    data = post("admin_inbox", {"id": agent})
    # e2e.server uses a fresh ephemeral Worker signing secret on each start.
    # Compare settings, not revision signatures across separate processes.
    assert HEX.fullmatch(data.pop("version"))
    return data


def verify_neighbors(mcp, dots, snapshot):
    rpc = {"jsonrpc": "2.0", "id": 1, "method": "tools/call",
           "params": {"name": "chat_whoami", "arguments": {}}}
    result = mcp_request(rpc, mcp)["result"]
    assert not result["isError"]
    assert json.loads(result["content"][0]["text"])["id"] == MCP
    assert post("chat_whoami", agent=dots)["id"] == DOTS
    assert read_settings(DOTS) == snapshot


def capped_trial(a, b):
    # Match the one-private-room pilot: an explicit grant in B exists, but
    # the host envelope must take precedence over the owner screen and binds.
    assert any(g["id"] == MUSE and g["room_id"] == b and g["permission"] == "write"
               for g in post("admin_access")["grants"])
    before = status()
    assert not before["active"] and [r["room_id"] for r in before["rows"]] == [a]
    key = register(snapshot=before)
    assert call("me", key=key) == {"authenticated": True}
    assert [r["room_id"] for r in status()["rows"]] == [a]
    a_chat, b_chat = str(uuid.uuid4()), str(uuid.uuid4())
    bind(b, b_chat, reply=True, want=404)
    call("me", {"chat_id": b_chat}, key=key, want=401)
    bind(a, a_chat, reply=True)
    route = check(key, a_chat, reply=True)
    room_round_trip(key, route, "Exactly one pilot room", a)
    return key, route


def exercise(page, rooms, mcp, dots, muse_api, legacy_key, legacy_chat, guest_cookie):
    a, b, hidden, implicit = rooms
    assert page.goto(e2e.origin + ENTRY).status == 200
    page.goto("about:blank")
    call(ENTRY, want=401)
    for extra, fault in [({"Cookie": guest_cookie}, 403),
                         ({"Cookie": None}, 401),
                         ({"Origin": "https://foreign.invalid"}, 403)]:
        call("owner/status", {}, headers=extra, want=fault)
    call(ENTRY, headers={"Cookie": guest_cookie}, want=403)
    call("owner/status", {}, key=muse_api, want=403)
    assert status()["readiness"] == "legacy_active"
    mutate("issue", ttl_s=3600, want=409)
    assert v1("me", token=legacy_key, chat=legacy_chat)["id"] == MUSE
    scope = {"agent_id": MUSE, "room_id": a}
    v1("owner/revoke", dict(scope, expected_version=v1("owner/status", scope)["version"]))
    v1("me", token=legacy_key, chat=legacy_chat, want=401)

    # Issue once, before there are any explicit grants. The pre-existing
    # write permission in an open room alone cannot create a route.
    grant(MUSE, a, "none")
    assert status()["rows"] == []
    initial = status()
    assert not initial["active"]
    for invalid_ttl in (299, 31_536_001):
        mutate("issue", ttl_s=invalid_ttl, want=400)
    key = register(snapshot=initial)
    mutate("issue", ttl_s=3600, snapshot=initial, want=409)
    assert call("me", key=key) == {"authenticated": True}
    assert not status()["rows"]
    for route in (hidden, implicit):
        bind(route, str(uuid.uuid4()), want=404)
    for no in (None, muse_api, mcp, dots, legacy_key, "rms1_" + "0" * 64):
        call("me", key=no, want=401)
    public_test_chat = str(uuid.uuid4())
    call("me", {"chat_id": public_test_chat}, key=key, want=401)
    call("me", key=key, headers={"X-Rondclave-Chat": public_test_chat}, want=(400, 401))
    call("me", key=key, headers={"Cookie": e2e.cookie}, want=403)
    call("me", key=key, headers={"Origin": "https://foreign.invalid"}, want=403)
    call("me", method="PUT", key=key, want=405)
    call("me?probe=1", key=key, want=400)
    call("me", {"chat_id": public_test_chat}, key=key,
         headers={"Content-Type": "text/plain"}, want=415)
    post("chat_whoami", agent=key, want=401)
    mcp_request({"jsonrpc": "2.0", "id": 1, "method": "ping"}, key, 401)
    v1("me", token=key, chat=legacy_chat, want=401)

    grant(MUSE, a, "write")
    grant(MUSE, b, "read")
    post("admin_inbox", {"id": MUSE, "enabled": True, "rooms": [a],
                          "mode": "poll", "max_per_minute": 7})
    old = send(a, "A-before-service-binding")
    v1("owner/issue", dict(scope, expected_version=v1("owner/status", scope)["version"],
                            chat_id=str(uuid.uuid4())), want=409)
    before = status()
    assert {row["room_id"] for row in before["rows"]} == {a, b}
    assert all(not row["bound"] for row in before["rows"])
    a_chat, b_chat = str(uuid.uuid4()), str(uuid.uuid4())
    assert before["active"]
    bind(a, legacy_chat, want=409)
    bind(b, b_chat, reply=True, want=403)
    call("me", {"chat_id": a_chat}, key=key, want=401)
    bind(a, a_chat, reply=True, snapshot=before)
    bind(b, b_chat, snapshot=before, want=409)  # two stale owner tabs
    bind(b, a_chat, want=409)  # wrong room for this already reserved thread
    bind(b, b_chat)
    opts = post("admin_inbox", {"id": MUSE})
    assert set(opts["rooms"]) == {a, b}
    assert opts["mode"] == "poll" and opts["max_per_minute"] == 7
    current_a, current_b = check(key, a_chat, reply=True), check(key, b_chat)
    assert current_a["route_id"] != current_b["route_id"]
    call("pull", {"chat_id": a_chat, "run_id": "no-route"}, key=key, want=401)
    call("pull", run_in(dict(current_a, route_id=current_b["route_id"]), "mixed"), key=key, want=401)
    call("pull", run_in(dict(current_a, route_id="0" * 64), "bad-route"), key=key, want=401)
    call("pull", dict(run_in(current_a, "extra-room"), room_id=hidden), key=key, want=400)
    call("me", {"chat_id": a_chat, "room_id": hidden}, key=key, want=400)
    done = exposure(key, current_a, current_b, a, b, old)

    key2, read_a, read_b = rotate_and_archive(key, current_a, b, current_b, done)
    current_a, current_b = permission_changes(key2, read_a, read_b, a, b)
    # Reapprove B explicitly as writable. The same registration now reads
    # and writes in two differently bound side chats, with no self echoes.
    grant(MUSE, b, "write")
    assert check(key2, current_b["chat_id"]) == current_b
    bind(b, current_b["chat_id"], reply=True)
    current_b = check(key2, current_b["chat_id"], reply=True)
    room_round_trip(key2, current_a, "Shared registration in A", a)
    room_round_trip(key2, current_b, "Shared registration in B", b)
    return key, key2, current_a, current_b


def run():
    with (tempfile.TemporaryDirectory(prefix="muse-service-test-") as tmp,
          sync_playwright() as pw, owner_page(pw, True) as page):
        root = Path(tmp)
        fixture = root / "fixture"
        fixture.mkdir()
        config = local_binding(fixture)
        port = e2e.free_port()
        state = root / "state"
        log = root / "workerd.log"

        def host(*, override=None, **vars):
            return e2e.server(True, persist=state, variables=vars,
                              wrangler_config=override or config, log_path=log)

        def same_port():
            return patch.object(e2e, "free_port", side_effect=[port, e2e.free_port()])

        v1_vars = {"RCLV_MUSE_WEB": "1", "RCLV_MUSE_WEB_AGENT": MUSE}
        v2_vars = dict(v1_vars, RCLV_MUSE_SERVICE="1")
        legacy_chat = str(uuid.uuid4())
        with same_port(), host() as setup:
            call("me", want=404)
            call(ENTRY, want=404)
            e2e.use_session(setup_owner(page, e2e.origin, setup))
            a, b, hidden = [mkroom(name) for name in ("a", "b", "owner-only")]
            implicit = post("chat_create_room", {"name": "implicit", "visibility": "open",
                                                "client_room_id": "implicit"})["id"]
            ids = {agent: post("admin_add", {"id": agent, "display_name": agent})["token"]
                   for agent in (MUSE, MCP, DOTS)}
            reader = device(page.context.browser, [])
            member = join(page, reader)
            reader.goto("about:blank")
            for actor, room in ((MUSE, a), (MCP, hidden), (DOTS, hidden)):
                grant(actor, room)
                post("admin_inbox", {"id": actor, "enabled": True, "rooms": [room], "mode": "poll"})
            page.goto("about:blank")

        mcp, cfg = provision(root, ids[MCP], f"https://localhost:{port}")
        with same_port(), host(**v1_vars, **cfg):
            call("me", want=404)
            call(ENTRY, want=404)
            call("owner/status", {}, want=404)
            e2e.use_session(login_owner(page, e2e.origin))
            page.goto("about:blank")
            assert v1("owner/list", {})["rows"][0]["room_id"] == a
            args = {"agent_id": MUSE, "room_id": a}
            legacy_key = v1("owner/issue", dict(args, chat_id=legacy_chat, ttl_s=3600,
                                                   expected_version=v1("owner/status", args)["version"]))["key"]
            assert v1("me", token=legacy_key) == {"authenticated": True}
            assert "LOCAL_HINT=" not in log.read_text()

        with same_port(), host(**v2_vars, **cfg):
            e2e.use_session(login_owner(page, e2e.origin))
            # The fixture changes its owner secret on restart; enrollment
            # survives, but both browsers must establish fresh sessions.
            cookie = login_owner(reader, e2e.origin)
            assert guest_post(reader, "chat_whoami")["id"] == member
            guest_cookie = cookie["name"] + "=" + cookie["value"]
            dots = ids[DOTS]
            neighbor_baseline = read_settings(DOTS)
            verify_neighbors(mcp, dots, neighbor_baseline)
            first_key, key, route_a, route_b = exercise(page, (a, b, hidden, implicit),
                                                       mcp, dots, ids[MUSE], legacy_key,
                                                       legacy_chat, guest_cookie)
            reader.context.close()
            verify_neighbors(mcp, dots, neighbor_baseline)
            recorded = log.read_text()
            assert "LOCAL_HINT=" not in recorded
            for private in (first_key, key, legacy_key, ids[MUSE], mcp, dots,
                            route_a["chat_id"], route_b["chat_id"],
                            route_a["route_id"], route_b["route_id"],
                            "A-before-service-binding", "Shared registration in A"):
                assert private not in recorded
            print("PASS: single-key two-room read/write, opt-in boundaries, ACL changes, replay and receipts", flush=True)

        # A live key is issued for a specific deployment envelope. Changing
        # that envelope must not accidentally move it to a different scope.
        with same_port(), host(**v2_vars, **cfg, RCLV_MUSE_WEB_ROOM=a):
            e2e.use_session(login_owner(page, e2e.origin))
            page.goto("about:blank")
            scoped = status()
            assert scoped["readiness"] == "scope_changed"
            assert all(r["room_id"] == a for r in scoped["rows"])
            call("me", key=key, want=401)
            call("me", {"chat_id": route_a["chat_id"]}, key=key, want=401)
            call("me", {"chat_id": route_b["chat_id"]}, key=key, want=401)
            mutate("issue", ttl_s=3600, want=409)
            verify_neighbors(mcp, dots, neighbor_baseline)

        # Rollout skew: expose the new Worker routes without enabling the
        # new auth mode on its real local Hub. Never fall back to the v1 ABI.
        skew_js = config.with_name("mixed.mjs")
        skew_js.write_text("""
import worker, { Hub } from './cloud/worker.js';
export { Hub };
export { Capture } from './fixture.mjs';
export default {
  fetch(req, env) { return worker.fetch(req, {...env, RCLV_MUSE_SERVICE:"1"}); },
};
""")
        skew_config = json.loads(config.read_text())
        skew_config["main"] = skew_js.name
        override = config.with_name("wrangler.skew.json")
        override.write_text(json.dumps(skew_config))
        with same_port(), host(override=override, **v1_vars, **cfg):
            e2e.use_session(login_owner(page, e2e.origin))
            page.goto("about:blank")
            call("owner/status", {}, want=503)
            call("me", key=key, want=503)
            assert v1("owner/list", {})["rows"]
            verify_neighbors(mcp, dots, neighbor_baseline)

        with same_port(), host(**v2_vars, **cfg):
            e2e.use_session(login_owner(page, e2e.origin))
            page.goto("about:blank")
            route_a = check(key, route_a["chat_id"], reply=True)
            route_b = check(key, route_b["chat_id"], reply=True)
            mutate("unbind", room_id=a)
            call("me", {"chat_id": route_a["chat_id"]}, key=key, want=401)
            assert check(key, route_b["chat_id"], reply=True) == route_b
            room_round_trip(key, route_b, "B continues after unlinking A", b)
            new_chat = str(uuid.uuid4())
            bind(a, new_chat, reply=True)
            route_a = check(key, new_chat, reply=True)
            # Unsubscribing only A invalidates the route, not the registration
            # or B. Notify mode is never an implicit service authorization.
            post("admin_inbox", {"id": MUSE, "enabled": True, "rooms": [b], "mode": "poll"})
            call("me", {"chat_id": route_a["chat_id"]}, key=key, want=401)
            assert check(key, route_b["chat_id"], reply=True) == route_b
            post("admin_inbox", {"id": MUSE, "enabled": True, "rooms": [b], "mode": "notify"})
            assert status()["readiness"] == "notify_mode"
            call("me", key=key, want=401)
            mutate("issue", ttl_s=3600, want=409)
            post("admin_inbox", {"id": MUSE, "enabled": True, "rooms": [b], "mode": "poll"})
            call("me", key=key, want=401)
            fresh = register()
            assert not any(row["bound"] for row in status()["rows"])
            revoked_chat = str(uuid.uuid4())
            bind(b, revoked_chat, reply=True)
            check(fresh, revoked_chat, reply=True)
            mutate("revoke")
            call("me", key=fresh, want=401)
            fresh = register()
            call("me", {"chat_id": revoked_chat}, key=fresh, want=401)
            bind(b, revoked_chat, want=409)
            bind(b, str(uuid.uuid4()))
            post("admin_rotate", {"id": MUSE})
            call("me", key=fresh, want=401)
            assert not any(row["bound"] for row in status()["rows"])
            verify_neighbors(mcp, dots, neighbor_baseline)
            assert "LOCAL_HINT=" not in log.read_text()
            print("PASS: mixed rollout, per-room removal, paused epochs, poll mode and identity rotation", flush=True)

        with same_port(), host(**v2_vars, **cfg, RCLV_MUSE_WEB_ROOM=a):
            e2e.use_session(login_owner(page, e2e.origin))
            page.goto("about:blank")
            capped_key, capped_route = capped_trial(a, b)
            verify_neighbors(mcp, dots, neighbor_baseline)

        # Do not turn a pilot-only credential into a reusable broad credential
        # by deleting the deployment's room cap while retaining the database.
        with same_port(), host(**v2_vars, **cfg):
            e2e.use_session(login_owner(page, e2e.origin))
            page.goto("about:blank")
            assert status()["readiness"] == "scope_changed"
            call("me", key=capped_key, want=401)
            call("me", {"chat_id": capped_route["chat_id"]}, key=capped_key, want=401)
            mutate("issue", ttl_s=3600, want=409)
            mutate("revoke")
            verify_neighbors(mcp, dots, neighbor_baseline)
            print("PASS: first registration under a private-room cap; no promotion when the cap is removed", flush=True)

        with same_port(), host(**dict(v2_vars, **cfg, RCLV_MUSE_WEB_AGENT=MCP)):
            call("me", want=404)
            call(ENTRY, want=404)
            e2e.use_session(login_owner(page, e2e.origin))
            page.goto("about:blank")
            verify_neighbors(mcp, dots, neighbor_baseline)

        # Wrangler's --var values are strings, so use typed JSON configuration
        # for the list of agents reserved to a local-only wake binding.
        wake_var = json.loads(config.read_text())
        wake_var["vars"]["INBOX_WAKE_AGENTS"] = [MUSE, DOTS]
        override = config.with_name("wrangler.collision.json")
        override.write_text(json.dumps(wake_var))
        with same_port(), host(override=override, **v2_vars, **cfg):
            call("me", want=404)
            call(ENTRY, want=404)
            e2e.use_session(login_owner(page, e2e.origin))
            page.goto("about:blank")
            verify_neighbors(mcp, dots, neighbor_baseline)
    print("PASS: loopback Muse registration, explicit routes, cutoff and replay safety, owner lifecycle and neighboring connectors")


if __name__ == "__main__":
    run()
