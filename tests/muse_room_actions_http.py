#!/usr/bin/env python3
"""Scoped Muse room actions through a real local HTTPS Worker and synthetic passkeys."""
from concurrent.futures import ThreadPoolExecutor
import base64
from pathlib import Path
import secrets
import tempfile
import time
import uuid

from playwright.sync_api import sync_playwright

import e2e  # noqa: E402
from e2e import post  # noqa: E402
from inbox_wake import local_binding  # noqa: E402
from muse_service_http import MUSE, bind, call, lease, pull, register, run_in  # noqa: E402
from muse_web_http import grant, mkroom, send  # noqa: E402
from ui.passkey_fixture import owner_page, setup_owner  # noqa: E402


def exercise():
    a, b, unrelated = [mkroom(label) for label in ("paired A", "paired B", "unpaired")]
    muse = post("admin_add", {"id": MUSE, "display_name": "Muse fixture"})["token"]
    elsewhere = "different-participant"
    post("admin_add", {"id": elsewhere, "display_name": "Not in A"})
    for room in (a, b, unrelated):
        grant(MUSE, room, "write")
    grant(elsewhere, b, "write")

    def send_file(room, body, data, **other):
        return post("chat_send", dict(other, room_id=room, body=body, client_msg_id=uuid.uuid4().hex,
                                    attachments=[{"name": "fixture.bin", "data_base64": data}]))
    small = base64.b64encode(b"test bytes").decode()
    old = send_file(a, "Before explicit pairing", small)
    foreign = send_file(unrelated, "Unpaired message", small)
    old_seq, foreign_seq = old["seq"], foreign["seq"]
    who = post("chat_whoami")
    assert (who["id"], who["handle"]) == ("boss", "owner")
    post("my_profile", {"viewer": {k: who[k] for k in ("id", "role", "generation")},
                        "expected_handle": who["handle"], "expected_display_name": who["display_name"],
                        "handle": "fixture-host", "display_name": "Roundtable host"})
    owner_author = {"id": "boss", "handle": "fixture-host", "display_name": "Roundtable host",
                    "role": "owner", "kind": "human"}

    key = register()
    a_chat, b_chat = (str(uuid.uuid4()) for _ in range(2))

    def capabilities(chat):
        return call("me", {"chat_id": chat}, key=key)

    def envelope(chat, state=None, **args):
        caps = capabilities(chat) if state is None else state
        return dict(args, chat_id=chat, route_id=caps["route_id"])

    def action(op, chat=a_chat, state=None, want=200, **args):
        return call(op, envelope(chat, state, **args), key=key, want=want)

    bind(a, a_chat, actions=True, want=403)  # cannot opt in on a read route
    bind(a, a_chat, reply=True)  # legacy owner operation, no silent permission expansion
    bind(b, b_chat, reply=True, actions=True)
    assert capabilities(a_chat)["allow_actions"] is False
    assert capabilities(b_chat)["allow_actions"] is True
    current = send_file(a, "After pairing, quotes earlier material", small, quote_of=old_seq)
    seq = current["seq"]
    b_msg = send_file(b, "Only paired B can read this", small)
    assert post("chat_whoami", agent=muse)["cursor"] == 0

    # History/participants are scoped even if the underlying agent belongs to B and a third room.
    visible = action("read")["messages"]
    assert [msg["seq"] for msg in visible] == [seq]
    assert visible[0]["author"] == owner_author
    assert visible[0]["reference"] is None and visible[0]["quote_of"] is None
    assert not action("read", before_seq=seq)["messages"]
    assert action("read", room_id=b, want=400)["error"]["code"] == "INVALID_INPUT"
    assert {row["id"] for row in action("participants")} == {"boss", MUSE}
    assert elsewhere in {row["id"] for row in action("participants", b_chat)}
    assert action("reactions", seqs=[seq]) == [{"seq": seq, "reactions": []}]
    assert action("reactions", seqs=[seq, seq], want=400)["error"]["code"] == "INVALID_INPUT"
    assert action("reactions", seqs=[], deleted_only=True) == []
    for hidden in (old_seq, foreign_seq, b_msg["seq"], 99_999_999):
        assert action("reactions", seqs=[seq, hidden], want=404)["error"]["code"] == "NOT_FOUND"
    for msg in (old, foreign, b_msg):
        action("attachment", id=msg["attachments"][0]["id"], want=404)
    file_id = current["attachments"][0]["id"]
    assert action("attachment", id=file_id)["data_base64"] == small
    assert post("chat_whoami", agent=muse)["cursor"] == 0

    before = capabilities(a_chat)
    reaction = dict(seq=seq, emoji="👍", active=True, epoch=before["epoch"])
    action("react", want=403, **reaction)
    action("send", want=403, body="No implicit writes", client_msg_id="x", epoch=before["epoch"])
    action("delete", want=403, seq=seq, epoch=before["epoch"])
    bind(a, a_chat, reply=True, actions=True)
    approved = capabilities(a_chat)
    action("react", state=before, want=401, **reaction)  # reapproval fences old routes
    assert approved["allow_actions"] is True and approved["room_id"] == a
    added = action("react", **reaction)
    assert added["reactions"][0]["count"] == 1
    assert added["reactions"][0]["users"][0]["id"] == MUSE
    assert action("react", **reaction) == added
    assert post("chat_reactions", {"seqs": [seq]}) == [added]
    removed = action("react", **dict(reaction, active=False))
    assert removed == {"seq": seq, "reactions": []}
    assert action("react", **dict(reaction, active=False)) == removed
    action("delete", seq=seq, epoch=approved["epoch"], want=403)  # not ours
    action("react", **dict(reaction, seq=b_msg["seq"]), want=404)
    action("react", **dict(reaction, emoji="not an emoji"), want=400)

    # Keep an atomically finished Inbox reply distinct from a standalone send.
    run = run_in(envelope(a_chat), "manual-pull")
    claimed = pull(key, run, ["After pairing, quotes earlier material"])
    retrieved = claimed["page"]["messages"][0]
    assert retrieved["author"] == owner_author and retrieved["reference"] is None
    run_receipt = lease(run, claimed, reply={"body": "Atomic receipt", "reply_to": seq})
    receipt = call("finish", run_receipt, key=key)
    assert receipt["reply_seq"] and call("finish", run_receipt, key=key) == receipt

    # A valid agent-sized attachment requires the normal chat_send body budget,
    # not the old 96 KiB Muse inbox limit.
    large = base64.b64encode(secrets.token_bytes(100_000)).decode()
    request = dict(body="Standalone send", client_msg_id="same-in-two-chats",
                   epoch=approved["epoch"], reply_to=seq, mentions=["boss"],
                   attachments=[{"name": "muse.bin", "data_base64": large}])
    action("send", **dict(request, reply_to=old_seq), want=404)
    action("send", **dict(request, reply_to=b_msg["seq"]), want=404)
    written = action("send", **request)
    assert written["author"]["id"] == MUSE and written["author"]["role"] == "agent"
    assert written["mentions"] == ["boss"]
    assert written["reply_to"] == seq and written["room_id"] == a
    assert written["reference"]["author"] == {k: v for k, v in owner_author.items() if k != "kind"}
    assert action("send", **request) == written
    b_written = action("send", b_chat, **dict(request, reply_to=b_msg["seq"]))
    assert b_written["room_id"] == b and b_written["seq"] != written["seq"]
    out_file = written["attachments"][0]["id"]
    assert action("attachment", id=out_file)["data_base64"] == large
    action("delete", seq=b_written["seq"], epoch=approved["epoch"], want=404)

    # Normal admin pause/restore fences reactions, waiters and old handles.
    live = capabilities(a_chat)
    paused = post("admin_control", {"paused": True})
    action("react", state=live, want=401, **reaction)
    action("react", **dict(reaction, epoch=paused["epoch"]), want=409)
    action("wait", after_seq=written["seq"], timeout_s=0, want=409)
    post("admin_control", {"paused": False, "epoch": paused["epoch"]})
    assert action("wait", after_seq=written["seq"], timeout_s=0)["messages"] == []
    with ThreadPoolExecutor(max_workers=1) as workers:
        waiter = workers.submit(action, "wait", after_seq=written["seq"], timeout_s=5)
        time.sleep(.4)
        send(b, "A wait must not return this")
        fresh = send(a, "A wait can see this")
        waited = waiter.result()["messages"]
        assert [m["seq"] for m in waited] == [fresh["seq"]]
        assert waited[0]["author"] == owner_author

    # Replays preserve normal tombstones and remove file and reaction sidecars.
    delete = dict(seq=written["seq"], epoch=capabilities(a_chat)["epoch"])
    assert action("delete", **delete) == action("delete", **delete) == {"seq": written["seq"], "deleted": True}
    assert action("reactions", seqs=[written["seq"]], deleted_only=True)[0]["deleted"]
    action("attachment", id=out_file, want=404)
    assert post("chat_whoami", agent=muse)["cursor"] == 0  # independent of Inbox

    # A downgrade removes the extra opt-in; restoring the room grant and
    # ordinary reply permission cannot silently authorize room actions again.
    stale = capabilities(a_chat)
    grant(MUSE, a, "read")
    action("read", state=stale, want=401)
    assert capabilities(a_chat)["allow_actions"] is False
    grant(MUSE, a, "write")
    bind(a, a_chat, reply=True)
    assert capabilities(a_chat)["allow_actions"] is False
    assert capabilities(b_chat)["allow_actions"] is True
    key = register()  # rotating the key retains existing approved bindings and retry scope
    assert action("send", b_chat, **dict(request, reply_to=b_msg["seq"])) == b_written
    grant(MUSE, a, "none")
    call("read", envelope(a_chat, stale), key=key, want=401)
    assert [m["seq"] for m in action("read", b_chat)["messages"]][-2] == b_written["seq"]
    call("room-create", envelope(b_chat), key=key, want=404)


def run():
    with (tempfile.TemporaryDirectory(prefix="muse-room-actions-") as tmp,
          sync_playwright() as pw, owner_page(pw, True) as page):
        root = Path(tmp)
        config = local_binding(root)
        with e2e.server(True, wrangler_config=config, variables={
            "RCLV_MUSE_WEB": "1",
            "RCLV_MUSE_WEB_AGENT": MUSE,
            "RCLV_MUSE_SERVICE": "1",
        }) as setup:
            e2e.use_session(setup_owner(page, e2e.origin, setup))
            page.goto("about:blank")
            exercise()
    print("PASS: Scoped Muse room reads, reactions, post/delete, attachments, wait, epochs and explicit consent")


if __name__ == "__main__":
    run()
