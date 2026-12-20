#!/usr/bin/env python3
"""python3 tests/ui/markdown_view.py [--webkit] [--cloud] after cargo build --locked."""

import sys

from playwright.sync_api import expect

sys.dont_write_bytecode = True
from chat_features import e2e, layout, run  # noqa: E402
from ui.passkey_fixture import sidebar_tap  # noqa: E402


def exercise(page, session):
    errors, outside = [], []
    page.on("pageerror", lambda err: errors.append(str(err)))
    page.set_default_timeout(7000)

    def local_only(route):
        if route.request.url.startswith(e2e.origin + "/"):
            return route.continue_()
        outside.append(route.request.url)
        route.abort()

    page.route("**/*", local_only)
    # Capture the copy action without writing to the host's clipboard.
    page.add_init_script("""Object.defineProperty(navigator, 'clipboard', {
        value: {writeText: async text => { window.copied = text }}
    })""")
    owner = e2e.post("chat_whoami")
    owner_id, owner_handle = owner["id"], owner["handle"]
    owner_mention = "@" + owner_handle
    agent = e2e.post("admin_add", {"id": "reader", "display_name": "レビュアー"})["token"]
    room = e2e.post("chat_create_room", {"visibility": "open", "name": "編集室", "client_room_id": "drafts"})["id"]
    url = "https://docs.example.invalid/guide"
    long_line = "release_" * 100
    source = f"""## 配信準備 / Release notes

**確認事項** と *review*。 {owner_mention} と `{owner_mention}`。

> Keep the original. 原文を維持します。

- 草案
- Review

1. Check
2. 公開

| Scope | 状態 | ID |
| --- | --- | --- |
| iOS | 確認済み | {long_line} |

```text
**literal** {owner_mention}
{long_line}
```

[使い方 / Guide]({url})

![案内図](https://images.example.invalid/map.png)

<u>文字として表示</u>"""
    post = e2e.post("chat_send", {
        "room_id": room, "client_msg_id": "guide", "body": source, "mentions": [owner_id],
        "epoch": e2e.post("chat_whoami", agent=agent)["epoch"]
    }, agent=agent)
    assert post["mentions"] == [owner_id]
    assert post["mention_handles"] == {owner_id: owner_handle}
    page.context.add_cookies([session])
    page.goto(e2e.origin + "/ui", wait_until="networkidle")
    sidebar_tap(page, ".room-link")
    rendered = page.locator(f"#msg-{post['seq']} .text.markdown")
    expect(rendered.locator("h2")).to_have_text("配信準備 / Release notes")
    expect(rendered.locator("strong")).to_have_text("確認事項")
    expect(rendered.locator("em")).to_have_text("review")
    expect(rendered.locator("blockquote")).to_contain_text("原文を維持します。")
    expect(rendered.locator("ul li")).to_have_text(["草案", "Review"])
    expect(rendered.locator("ol li")).to_have_text(["Check", "公開"])
    expect(rendered.locator("table th")).to_have_text(["Scope", "状態", "ID"])
    expect(rendered.locator("tbody td")).to_have_text(["iOS", "確認済み", long_line])
    expect(rendered.locator("p code")).to_have_text(owner_mention)
    expect(rendered.locator("pre code")).to_have_text(f"**literal** {owner_mention}\n" + long_line)
    rendered.locator(".copy-code").tap()
    assert page.evaluate("window.copied") == f"**literal** {owner_mention}\n" + long_line
    expect(rendered.locator(".mention")).to_have_text(owner_mention)
    expect(rendered.locator(".mention")).to_have_attribute("data-id", owner_id)
    expect(rendered.locator("code .mention, code strong, u, img")).to_have_count(0)
    expect(rendered).to_contain_text("<u>文字として表示</u>")
    expect(rendered).to_contain_text("案内図")
    anchor = rendered.locator("a")
    expect(anchor).to_have_text("使い方 / Guide")
    expect(anchor).to_have_attribute("href", url)
    expect(anchor).to_have_attribute("target", "_blank")
    assert {"noopener", "noreferrer"} <= set(anchor.get_attribute("rel").split())

    # Let only the code/table area scroll horizontally, not the conversation.
    field = page.locator("#body")
    for width, height in ((1440, 900), (320, 640), (320, 350)):
        field.focus()
        layout(page, width, height)
        page.wait_for_function("""() => ['#feed', '.text.markdown', '#composer'].every(selector => {
            const el = document.querySelector(selector)
            return el.scrollWidth <= el.clientWidth + 1
        })""")
    for selector in ("pre", ".md-table-wrap"):
        assert rendered.locator(selector).evaluate("el => { el.scrollLeft = 40; return el.scrollLeft > 0 }")

    # Pressing Enter while typing code must not complete a participant's name.
    for draft in ("```text\n@rea", "例: `@rea"):
        field.fill("確認 @rea")
        expect(page.locator("#mention-options")).to_be_visible()
        field.fill(draft)
        expect(page.locator("#mention-options")).to_be_hidden()
        field.press("Enter")
        assert field.input_value() == draft + "\n"

    # The original Markdown is durable. Code examples are not recipients.
    reply = f"**@reader** 見ました。`{owner_mention}`\n\n```text\n{owner_mention}\n```"
    field.fill(reply)
    with page.expect_response("**/api/chat_send") as event:
        page.tap("#send")
    sent = event.value.json()
    assert event.value.ok and sent["mentions"] == ["reader"]
    saved = e2e.post("chat_read", {"room_id": room}, agent=agent)["messages"]
    assert [row["body"] for row in saved] == [source, reply]
    article = page.locator(f"#msg-{sent['seq']}")
    expect(article.locator("strong .mention")).to_have_text("@reader")
    expect(article.locator("code .mention")).to_have_count(0)
    assert not outside, outside
    assert not errors, errors


if __name__ == "__main__":
    run(exercise, "Markdown")
