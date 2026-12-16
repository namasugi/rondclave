#!/usr/bin/env python3
"""Grouped bubble layout and separate message controls. Run with [--cloud] [--webkit]."""
import re
import sys

from playwright.sync_api import expect

sys.dont_write_bytecode = True
from chat_features import e2e, layout, run  # noqa: E402
from theme_view import contrast  # noqa: E402
from ui.passkey_fixture import close_sidebar, sidebar_tap  # noqa: E402


def exercise(page, session):
    get = page.locator
    room = e2e.post("chat_create_room", {"name": "製本室", "client_room_id": "bubbles", "visibility": "open"})["id"]
    a, b = [e2e.post("admin_add", {"id": agent, "display_name": "ハナ"})["token"]
            for agent in ("hana-a", "hana-b")]
    epoch = e2e.post("chat_whoami", agent=a)["epoch"]

    def send(key, body, agent=None, **rest):
        return e2e.post("chat_send", {"room_id": room, "client_msg_id": key, "body": body,
                                    "epoch": epoch, **rest}, agent=agent)["seq"]

    a1 = send("a1", "今月の扉絵、紙を変えてみました。", a)
    a2 = send("a2", "少しだけ青を落とした案です。", a)
    b1 = send("b1", "別のハナです。", b)
    b2 = send("b2", "翌朝のメモです。", b)
    system = send("sys", "システムのお知らせ", b)
    b3 = send("b3", "見本も追加しました。", b)
    mine1 = send("m1", "確認しました。\n\n[資料](https://example.invalid/) と `紙` を見ます。")
    mine2 = send("m2", "引用も見てください。", quote_of=b3)
    mine3 = send("m3", "", attachments=[{"name": "とても長い確認資料のファイル名.txt",
                                         "mime": "text/plain", "data_base64": "YWJj"}])
    e2e.post("chat_react", {"seq": a2, "emoji": "👍", "active": True})

    def fixture_history(route):
        data = e2e.routed_post(route)
        # The backend need not expose a system-message writer to test how
        # its renderer handles a non-text record or crossing midnight.
        for msg in data["messages"]:
            msg["created_at"] = ("2026-12-14" if msg["seq"] <= b1 else "2026-12-15") + "T12:00:00.000Z"
            if msg["seq"] == system:
                msg["kind"] = "system"
        route.fulfill(status=200, json=data)

    page.context.add_cookies([session])
    page.route("**/api/chat_read", fixture_history)
    page.goto(e2e.origin + "/ui", wait_until="networkidle")
    sidebar_tap(page, ".room-link")
    def row(seq):
        return get(f"#msg-{seq}")
    expect(row(mine3)).to_be_visible()
    continued = re.compile(r"\bcontinued\b")
    continues = re.compile(r"\bcontinues\b")
    expect(row(a1)).to_have_class(continues)
    expect(row(a2)).to_have_class(continued)
    expect(row(b1)).not_to_have_class(continued)
    expect(row(b2)).not_to_have_class(continued)
    expect(row(system)).not_to_have_class(continued)
    expect(row(b3)).not_to_have_class(continued)
    expect(row(mine2)).to_have_class(continued)
    expect(row(mine3)).to_have_class(continued)
    expect(get("#messages .divider")).to_have_count(2)
    expect(get("#messages article")).to_have_count(9)
    expect(get("#messages .reply")).to_have_count(0)
    assert "ハナ" in row(a2).aria_snapshot() and "@hana-a" in row(a2).aria_snapshot()
    expect(row(a2).locator(".meta")).to_have_css("width", "1px")
    expect(row(a2).locator(".reaction")).to_have_attribute("aria-pressed", "true")
    expect(row(mine2).locator(".quote")).to_contain_text("見本も追加")
    expect(row(mine3).locator(".download-file")).to_have_accessible_name(re.compile("確認資料"))

    for width, height, theme in (
        (320, 568, "light"), (390, 844, "dark"), (1320, 820, "light"), (320, 568, "dark")
    ):
        page.emulate_media(color_scheme=theme, reduced_motion="reduce")
        layout(page, width, height)
        peers = [row(seq).locator(".bubble").bounding_box() for seq in (a1, a2, b3)]
        own = [row(seq).locator(".bubble").bounding_box() for seq in (mine1, mine2, mine3)]
        feed = get("#feed").bounding_box()
        assert max(p["x"] for p in peers) - min(p["x"] for p in peers) < 1
        assert max(p["x"] + p["width"] for p in own) - min(p["x"] + p["width"] for p in own) < 1
        assert min(p["x"] + p["width"] for p in own) > max(p["x"] + p["width"] for p in peers)
        assert own[1]["y"] - own[0]["y"] - own[0]["height"] <= 6
        assert own[2]["y"] - own[1]["y"] - own[1]["height"] <= 6
        assert all(p["x"] >= feed["x"] and p["x"] + p["width"] <= feed["x"] + feed["width"]
                   for p in peers + own)
        assert get("#messages").evaluate("el => el.scrollWidth <= el.clientWidth + 1")
        contrast(page, [f"#msg-{a1} .text", f"#msg-{mine1} .text", f"#msg-{mine1} a", f"#msg-{mine2} .quote"])

    row(a2).locator(".more").tap()
    reply = row(a2).locator(".reply-action")
    expect(reply).to_be_visible()
    reply.tap()
    expect(get("#reply-label")).to_contain_text("少しだけ青")
    get("#cancel-reply").tap()

    e2e.post("chat_delete", {"seq": mine2})
    sidebar_tap(page, "#refresh")
    close_sidebar(page)
    expect(row(mine2).locator(".deleted-label")).to_be_visible()
    expect(row(mine1)).not_to_have_class(continues)
    expect(row(mine3)).not_to_have_class(continued)
    expect(get("#messages article")).to_have_count(9)


if __name__ == "__main__":
    run(exercise, "message bubbles")
