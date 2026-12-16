#!/usr/bin/env python3
"""Two virtual passkeys and one Inbox reader on a disposable HTTPS workerd."""
from pathlib import Path
import sys

from playwright.sync_api import expect, sync_playwright

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import e2e  # noqa: E402
from ui.auth_access import authenticate, device, post, signed_in  # noqa: E402
from ui.inbox import claim, create_room, lease  # noqa: E402
from ui.passkey_fixture import chromium, close_sidebar, open_sidebar, setup_owner, sidebar_tap  # noqa: E402


def viewer(page):
    info = post(page, "chat_whoami")
    return {key: info[key] for key in ("id", "role", "generation")}


def background(page, hidden):
    # Exercise the browser's visibility path even with two headless contexts.
    page.evaluate("""hidden => {
        Object.defineProperties(document, {
          hidden: {configurable:true, value:hidden},
          visibilityState: {configurable:true, value:hidden ? 'hidden' : 'visible'}
        });
        document.dispatchEvent(new Event('visibilitychange'));
    }""", hidden)


def align(page, seqs):
    for width, height in ((320, 568), (390, 844), (1320, 820)):
        page.set_viewport_size({"width": width, "height": height})
        page.wait_for_function("w => innerWidth === w", arg=width)
        boxes = page.evaluate("""seqs => seqs.map(seq => {
            const row = document.getElementById('msg-' + seq);
            const bounds = s => row.querySelector(s).getBoundingClientRect();
            const dots = bounds('.more'), bubble = bounds('.bubble');
            const stamp = bounds('.delivery'), label = bounds('.read-count');
            return {gap:bubble.left - dots.right, width:dots.width, height:dots.height,
                    before:stamp.right <= dots.left + 1, above:label.bottom <= bounds('time').top + 1,
                    fits:stamp.left >= 0 && bubble.right <= innerWidth};
        })""", seqs)
        assert all(r["width"] >= 44 and r["height"] >= 44 for r in boxes), boxes
        assert all(r["before"] and r["above"] and r["fits"] for r in boxes), boxes
        assert all(0 <= r["gap"] <= 5 for r in boxes), boxes
        assert max(r["gap"] for r in boxes) - min(r["gap"] for r in boxes) < 1
        assert page.locator("#messages").evaluate("e => e.scrollWidth <= e.clientWidth+1")


def exercise(owner, guest):
    room = create_room("製本室")
    private = create_room("別室", visibility="private")

    def send(key, body, **extra):
        return post(owner, "chat_send", room_id=room, client_msg_id=key, body=body, **extra)["seq"]

    def counts(*seqs):
        data = post(owner, "chat_seen", cache=viewer(owner), room_id=room, seqs=seqs)
        assert set(data) == {"counts"}
        return [data["counts"].get(str(seq)) for seq in seqs]

    def show(page):
        sidebar_tap(page, page.locator(".room-link").filter(has_text="製本室"))

    old = send("before", "承認前")
    invitation = post(owner, "admin_invite", permission="write")
    guest.goto(e2e.origin + "/invite#" + invitation["token"])
    guest.fill("#join-name", "ブックデザイン")
    authenticate(guest, "#passkey-join", "invite")
    code = guest.locator("#verification-number").text_content()
    uid = post(owner, "admin_approve", id=invitation["id"], confirmation=code)["id"]
    authenticate(guest, "#pending-login", "login")
    signed_in(guest, "member")
    stale = viewer(guest)
    secret = post(owner, "chat_send", room_id=private, client_msg_id="private", body="別室")["seq"]
    first = send("top", "最初のページ")
    middle = [send("draft-" + str(i), "見本の写真を待っています。" * 4) for i in range(16)]
    bot = post(owner, "admin_add", id="pilot", display_name="Pilot")["token"]
    post(owner, "admin_inbox", id="pilot", rooms=[room], enabled=True, mode="poll")
    post(guest, "chat_send", room_id=room, client_msg_id="member", body="届きました。")
    one = send("one", "了解")
    two = send("two", "これで進めます。", mentions=["pilot"])
    last = send("last", "見開きの間隔を少し広くすると、読みやすくなると思います。", quote_of=first)
    assert counts(first, one, two, last) == [0, 0, 0, 0]
    post(guest, "chat_seen", status=401, cache=viewer(owner), room_id=room, seqs=[one])
    post(guest, "chat_seen", status=400, cache=stale, room_id=room, seqs=[one], id="pilot")
    post(guest, "chat_seen", status=400, cache=stale, room_id=room, seqs=[one] * 151)
    post(guest, "chat_seen", status=404, cache=stale, room_id=room, seqs=[one, old])
    post(guest, "chat_seen", status=404, cache=stale, room_id=room, seqs=[one, secret])
    post(guest, "chat_seen", status=404, cache=stale, room_id=private, seqs=[secret])
    e2e.post("chat_seen", {"cache": stale, "room_id": room, "seqs": [two]}, bot, want=403)
    # Neither prefetch, the independent unread cursor, nor an Inbox claim counts.
    post(guest, "chat_read", room_id=room, cache=stale)
    post(guest, "owner_mark", room_id=room, up_to_seq=last)
    e2e.post("chat_read", {"room_id": room}, bot)
    job = lease(claim(bot, room))
    assert counts(one, two, last) == [0, 0, 0]
    show(owner)
    label = lambda seq: owner.locator(f"#msg-{seq} .read-count")
    expect(label(one)).to_be_attached()
    expect(label(one)).to_be_hidden()
    background(guest, True)
    show(guest)
    expect(guest.locator(f"#msg-{two}")).to_be_attached()
    guest.wait_for_timeout(600)
    assert counts(one, two, last) == [0, 0, 0]
    first_page = e2e.post("inbox_page", dict(job, limit=2), bot)
    assert first_page["has_more"] and first_page["messages"][-1]["seq"] == one
    assert e2e.post("inbox_page", dict(job, limit=2), bot) == first_page
    assert counts(one, two, last) == [1, 0, 0]
    expect(label(one)).to_have_text("既読 1")
    expect(label(two)).to_be_hidden()
    page = e2e.post("inbox_page", dict(job, receipt=first_page["receipt"]), bot)
    assert not page["has_more"] and page["messages"][-1]["seq"] == last
    expect(label(two)).to_have_text("既読 1")
    assert counts(first, one, two, last) == [0, 1, 1, 1]
    assert e2e.post("chat_whoami", agent=bot)["cursor"] == 0
    # A foreground tab under the sidebar still isn't a view.
    background(guest, False)
    guest.locator("#open-drawer").evaluate("el => el.click()")
    open_sidebar(guest)
    guest.wait_for_timeout(650)
    assert counts(one, two, last) == [1, 1, 1]
    close_sidebar(guest)
    expect(label(two)).to_have_text("既読 2")
    assert counts(first, middle[7], one, two, last) == [0, 0, 2, 2, 2]
    # Duplicate device requests and quote previews must not inflate counts.
    assert post(guest, "chat_seen", cache=stale, room_id=room, seqs=[two, two]) == {"counts": {}}
    assert counts(two) == [2]
    expect(guest.locator(f"#msg-{two} .read-count")).to_have_count(0)
    expect(owner.locator(".message:not(.mine) .read-count")).to_have_count(0)
    expect(guest.locator(".message.mine .read-count")).to_have_text("既読 2")
    assert "counts" not in str(post(guest, "chat_read", room_id=room))
    guest.locator("#feed").evaluate("e => e.scrollTop = 0")
    guest.wait_for_timeout(650)
    assert counts(first, middle[7]) == [1, 0]
    align(owner, [one, two, last])
    # The same id under a new grant must see neither old posts nor old reads.
    post(owner, "admin_grant", room_id=room, id=uid, permission="none")
    post(owner, "admin_grant", room_id=room, id=uid, permission="read")
    post(guest, "chat_seen", status=409, cache=stale, room_id=room, seqs=[one])
    fresh = viewer(guest)
    post(guest, "chat_seen", status=404, cache=fresh, room_id=room, seqs=[one])
    assert counts(first, two) == [0, 1]
    expect(label(two)).to_have_text("既読 1")
    post(owner, "admin_grant", room_id=room, id="pilot", permission="none")
    e2e.post("inbox_page", job, bot, want=409)
    assert counts(two) == [0]
    expect(label(two)).to_be_hidden()
    post(owner, "chat_delete", seq=two)
    assert counts(two) == [None]
    expect(owner.locator(f"#msg-{two} .deleted-label")).to_be_visible()
    expect(owner.locator(f"#msg-{two} time")).to_have_count(1)


if __name__ == "__main__":
    with e2e.server(True) as token, sync_playwright() as p:
        errors = []
        browser = chromium(p)
        try:
            owner = device(browser, errors)
            e2e.use_session(setup_owner(owner, e2e.origin, token))
            exercise(owner, device(browser, errors))
            assert not errors, errors
            print("workerd: independent readers, visibility, page cuts, dedup, grants, layout PASS")
        finally:
            browser.close()
