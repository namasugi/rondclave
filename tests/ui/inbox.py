#!/usr/bin/env python3
"""Cloudflare Inbox through the mobile owner UI and agent REST API, on loopback."""
import concurrent.futures as futures
from pathlib import Path
import sys
import tempfile
import time

from playwright.sync_api import expect, sync_playwright

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import e2e  # noqa: E402
from e2e import post  # noqa: E402
from ui.passkey_fixture import login_owner, owner_page, setup_owner, open_sidebar, manage_people, participant_page  # noqa: E402


def create_room(name, visibility="open"):
    return post("chat_create_room", {"name": name, "visibility": visibility, "client_room_id": name})["id"]


def send(room, label, agent=None, **extra):
    return post("chat_send", {"room_id": room, "body": label, "client_msg_id": label, **extra}, agent)


def configure(page, room, private):
    defaults = post("admin_inbox", {"id": "bot"})
    assert not defaults["enabled"] and not defaults["dispatch_available"]
    assert private not in defaults["available_rooms"]
    post("admin_inbox", {"id": "bot", "enabled": True, "rooms": [private]}, want=403)
    post("admin_inbox", {"id": "bot", "enabled": True, "rooms": [room], "mode": "notify"}, want=400)
    page.goto(e2e.origin + "/ui")
    manage_people(page)
    participant_page(page, "bot", "inbox")
    expect(page.locator("#agent-inbox")).to_be_visible()
    expect(page.locator("#inbox-form")).to_be_visible()
    expect(page.locator("#inbox-mode")).to_have_value("off")
    expect(page.locator("#inbox-mode option")).to_have_count(2)
    page.select_option("#inbox-mode", "on")
    expect(page.locator(f'#inbox-rooms input[value="{private}"]')).to_have_count(0)
    page.locator(f'#inbox-rooms input[value="{room}"]').check()
    page.tap("#save-inbox")
    expect(page.locator("#inbox-note")).to_have_text("受信設定を保存しました。")
    settings = post("admin_inbox", {"id": "bot"})
    assert settings["enabled"] and settings["notifications_on"] and settings["mode"] == "poll" and settings["rooms"] == [room]
    assert not settings["ai_mentions"] and settings["max_per_minute"] == 3
    post("admin_inbox", {"id": "bot", "version": defaults["version"], "enabled": False}, want=409)
    open_sidebar(page)
    page.locator(".room-link").filter(has_text="談話室").tap()


def claim(bot, room, run="worker", watch=False):
    result = post("inbox_claim", {"run_id": run, "room_id": room, "watch": watch}, bot)
    assert result["status"] == "claimed" and result["room_id"] == room
    return result


def lease(job):
    return {"batch_id": job["batch_id"], "claim_id": job["claim_id"]}


def read_one(bot, job, seq):
    page = post("inbox_page", lease(job), bot)
    assert not page["has_more"] and [m["seq"] for m in page["messages"]] == [seq]
    return dict(lease(job), receipt=page["receipt"])


def empty(bot):
    assert post("inbox_claim", {"run_id": "idle"}, bot)["status"] == "empty"


def snapshot(page, bot, room, peer):
    """A claim freezes its end, including when the next message arrives mid-page."""
    send(room, "AIからの呼びかけ", peer, mentions=["bot"], epoch=0)
    empty(bot)
    upload = e2e.thumbnail_upload(16384)
    one = send(room, "写真", attachments=[upload])
    send(room, "自分の発言", bot, epoch=0)
    send(room, "別のAIの発言", peer, epoch=0)
    two = send(room, "どうですか", mentions=["bot"])
    assert send(room, "どうですか", mentions=["bot"])["seq"] == two["seq"]
    job = claim(bot, room, watch=True)
    assert job["through_seq"] == two["seq"] and job["watch_id"]
    assert lease(claim(bot, room, watch=True)) == lease(job)
    empty(bot)  # another run cannot claim an active lease
    first = post("inbox_page", dict(lease(job), limit=1), bot)
    assert first["has_more"] and [m["seq"] for m in first["messages"]] == [one["seq"]]
    assert "data_base64" not in str(first)
    post("inbox_finish", dict(lease(job), receipt=first["receipt"]), bot, want=409)
    image = first["messages"][0]["attachments"][0]
    query = {"id": image["id"], "variant": "thumbnail"}
    assert post("chat_attachment", query, bot)["data_base64"] == upload["thumbnail"]["data_base64"]
    next_msg = send(room, "追伸")
    second = post("inbox_page", dict(lease(job), receipt=first["receipt"]), bot)
    assert not second["has_more"] and [m["seq"] for m in second["messages"]] == [two["seq"]]
    done = dict(lease(job), receipt=second["receipt"], reply={"body": "いい写真です", "reply_to": two["seq"]})
    result = post("inbox_finish", done, bot)
    assert result["status"] == "finished" and result["reply_seq"]
    # Retry after a lost response must not write again or consume the later post.
    assert post("inbox_finish", done, bot) == result
    post("inbox_finish", dict(done, reply={"body": "別の返事"}), bot, want=409)
    expect(page.locator("#messages")).to_contain_text("いい写真です")
    log = post("chat_read", {"room_id": room})["messages"]
    replies = [m for m in log if m["seq"] == result["reply_seq"] or m["body"] == "いい写真です"]
    assert len(replies) == 1 and replies[0]["author"]["id"] == "bot" and replies[0]["reply_to"] == two["seq"]
    assert post("chat_whoami", agent=bot)["cursor"] == 0
    watching = {"watch_id": job["watch_id"], "room_id": room, "run_id": "worker"}
    following = post("inbox_wait", dict(watching, timeout_s=1), bot)
    skip = read_one(bot, following, next_msg["seq"])
    assert post("inbox_finish", skip, bot)["reply_seq"] is None
    return watching, query


def watch(bot, room, other, watching):
    """A live wait is scoped to one room. Only a new eligible post resolves it."""
    before = post("inbox_wait", dict(watching, timeout_s=1), bot)
    assert before["status"] == "waiting"
    with futures.ThreadPoolExecutor() as pool:
        pending = pool.submit(post, "inbox_wait", dict(watching, timeout_s=6), bot)
        time.sleep(.3)
        send(other, "別室の発言")
        latest = post("chat_read", {"room_id": room})["messages"][-1]
        post("chat_react", {"seq": latest["seq"], "emoji": "👍", "active": True})
        assert not pending.done()
        incoming = send(room, "続き")
        received = pending.result(timeout=3)
    assert received["status"] == "claimed" and received["watch_id"] == watching["watch_id"]
    post("inbox_finish", read_one(bot, received, incoming["seq"]), bot)
    assert post("inbox_close", watching, bot)["status"] == "closed"
    assert post("inbox_wait", dict(watching, timeout_s=1), bot)["status"] == "idle"
    empty(bot)


def revoke_and_resume(bot, room, other, query):
    options = {"id": "bot", "rooms": [room], "enabled": True, "mode": "poll",
               "ai_mentions": True, "max_per_minute": 3}
    queued = send(room, "権限変更前")
    post("admin_grant", {"id": "bot", "room_id": other, "permission": "read"})
    stale = read_one(bot, claim(bot, room), queued["seq"])
    post("admin_grant", {"id": "bot", "room_id": room, "permission": "none"})
    post("chat_attachment", query, bot, want=404)
    send(room, "退出中")
    post("admin_grant", {"id": "bot", "room_id": room, "permission": "write"})
    assert not post("admin_inbox", {"id": "bot"})["enabled"]
    post("admin_inbox", options)
    post("chat_attachment", query, bot, want=404)
    post("inbox_finish", stale, bot, want=409)
    current = send(room, "再招待後")
    live = read_one(bot, claim(bot, room), current["seq"])
    paused = post("admin_control", {"paused": True})
    post("inbox_finish", live, bot, want=409)
    resumed = post("admin_control", {"paused": False, "epoch": paused["epoch"]})
    post("inbox_finish", live, bot, want=409)
    empty(bot)
    return resumed["epoch"]


def change_filter(bot, peer, room, epoch):
    """Eligibility is decided at send time, never retroactively at read time."""
    def toggle(allow):
        settings = post("admin_inbox", {"id": "bot", "enabled": True, "rooms": [room],
                                        "mode": "poll", "ai_mentions": allow})
        assert settings["ai_mentions"] == allow

    before = send(room, "設定変更前")
    toggle(False)
    send(room, "対象外のメンション", peer, epoch=epoch, mentions=["bot"])
    toggle(True)
    included = send(room, "対象のメンション", peer, epoch=epoch, mentions=["bot"])
    toggle(False)
    after = send(room, "設定変更後")
    job = claim(bot, room)
    page = post("inbox_page", lease(job), bot)
    assert not page["has_more"]
    assert [m["seq"] for m in page["messages"]] == [before["seq"], included["seq"], after["seq"]]
    post("inbox_finish", dict(lease(job), receipt=page["receipt"]), bot)
    toggle(True)
    empty(bot)


def run():
    with tempfile.TemporaryDirectory(prefix="rondclave-inbox-") as state, \
            sync_playwright() as pw, owner_page(pw, True) as page:
        with e2e.server(True, persist=state) as setup_token:
            e2e.use_session(setup_owner(page, e2e.origin, setup_token))
            assert post("chat_whoami")["inbox_supported"]
            bot = post("admin_add", {"id": "bot", "display_name": "テストAI"})["token"]
            room = create_room("談話室")
            other = create_room("別室")
            private = create_room("個別", "private")
            send(room, "登録前")
            post("admin_inbox", {"id": "bot"}, bot, want=403)
            post("inbox_claim", {"run_id": "owner"}, want=403)
            configure(page, room, private)
            peer = post("admin_add", {"id": "peer", "display_name": "別のAI"})["token"]
            watching, query = snapshot(page, bot, room, peer)
            page.goto("about:blank")
            watch(bot, room, other, watching)
            epoch = revoke_and_resume(bot, room, other, query)
            send(room, "再開後の発言", bot, epoch=epoch)
            send(room, "AI同士の通常投稿", peer, epoch=epoch)
            empty(bot)
            change_filter(bot, peer, room, epoch)
            queued = send(room, "他のAIからメンション", peer, epoch=epoch, mentions=["bot"])
        # A different workerd process must see the same pending batch and settings.
        with e2e.server(True, persist=state):
            e2e.use_session(login_owner(page, e2e.origin))
            assert post("admin_inbox", {"id": "bot"})["ai_mentions"]
            done = read_one(bot, claim(bot, room), queued["seq"])
            assert post("inbox_finish", done, bot)["reply_seq"] is None
            empty(bot)
            post("admin_inbox", {"id": "bot", "enabled": False})
            send(room, "設定オフ", mentions=["bot"])
            empty(bot)
            assert not post("admin_inbox", {"id": "bot"})["enabled"]
    print("PASS: workerd Inbox (owner UI, claim/page/finish, watch, access, recovery)")


if __name__ == "__main__":
    run()
