#!/usr/bin/env python3
"""Test the static asset and DOM renderer in a disposable native or workerd hub.

Requires Playwright. After cargo build --locked, run:
    python3 tests/markdown_render.py [--cloud] [--webkit]
"""
import hashlib
from pathlib import Path
import sys

sys.dont_write_bytecode = True
from ui.chat_features import run  # noqa: E402
import e2e  # noqa: E402


def asset():
    web = Path(__file__).resolve().parents[1] / "web"
    marked = (web / "vendor/marked-18.4.1.umd.js").read_bytes()
    assert hashlib.sha256(marked).hexdigest() == "37cbf86d5a315ddec5bfdbe48e4faa381d58f15bd1fc8d2b304d7dd72adff6bb"
    license_text = (web / "vendor/marked-LICENSE.txt").read_bytes()
    assert b"MarkedJS" in license_text and b"John Gruber" in license_text
    conn = e2e.fixture_connection(timeout=5)
    try:
        conn.request("GET", "/markdown.js")
        resp = conn.getresponse()
        assert resp.status == 200
        assert resp.getheader("Content-Type").startswith("text/javascript")
        assert resp.getheader("X-Content-Type-Options") == "nosniff"
        assert resp.read() == (b"/*\n" + license_text + b"\n*/\n" +
                               marked + b"\n;\n" + (web / "markdown.js").read_bytes())
    finally:
        conn.close()


def check(page, _secret):
    asset()
    external = []
    errors = []

    def local_only(route):
        if route.request.url.startswith(e2e.origin + "/"):
            route.continue_()
        else:
            external.append(route.request.url)
            route.abort()

    page.on("pageerror", lambda exc: errors.append(str(exc)))
    page.route("**/*", local_only)
    page.goto(e2e.origin + "/ui", wait_until="networkidle")
    scripts = page.locator("script[src]").evaluate_all("items => items.map(e => e.getAttribute('src'))")
    assert scripts.index("/markdown.js") < scripts.index("/app.js")
    assert page.evaluate("typeof window.RondclaveMarkdown?.render") == "function", errors
    page.evaluate("""() => {
        const root = document.createElement("article")
        root.id = "renderer-test"
        document.body.append(root)
    }""")
    node = page.locator("#renderer-test")

    def show(source):
        node.evaluate("""(article, source) => {
            const fragment = window.RondclaveMarkdown.render(source, (parent, text) => {
                const marker = document.createElement("mark")
                marker.textContent = text
                parent.append(marker)
            })
            if (!(fragment instanceof DocumentFragment)) throw Error("Expected a fragment")
            article.replaceChildren(fragment)
        }""", source)

    show("# 見出し @demo\n\n**太字** と *斜体* と ~~削除~~\n次の行\n\n"
         "> 引用\n\n- りんご\n- みかん\n\n3. サンプル\n4. 手順\n\n"
         "| 項目 | 値 |\n| :--- | ---: |\n| 種別 | **短文** |")
    for selector, value in [
        ("h1 mark", "見出し @demo"), ("p strong", "太字"), ("em", "斜体"),
        ("del", "削除"), ("blockquote", "引用"), ("ul li:first-child", "りんご"),
        ("ol[start='3'] li:last-child", "手順"),
        (".md-table-wrap th[scope='col']:first-child", "項目"),
        ("tbody td[data-align='right'] strong mark", "短文"),
    ]:
        assert node.locator(selector).text_content() == value, selector
    assert node.locator("br").count() == 1

    show("普通 @demo と **@demo** と [@demo](https://example.invalid/例)\n\n"
         "`@demo` と \\@demo\n\n~~~rust\nlet a = \"@demo <タグ>\";\n~~~")
    assert node.locator("mark").filter(has_text="@demo").count() == 2
    assert not node.locator("a mark, code mark").count()
    assert node.locator("p code").text_content() == "@demo"
    assert node.locator('pre code[data-language="rust"]').text_content() == 'let a = "@demo <タグ>";'
    a = node.locator("a")
    assert a.get_attribute("href") == "https://example.invalid/%E4%BE%8B"
    assert a.get_attribute("target") == "_blank"
    assert {"noopener", "noreferrer"} <= set(a.get_attribute("rel").split())

    show("<b>見本</b>\n\n![山](https://example.invalid/photo.png)\n\n"
         "[メモ](note.txt) [手紙](mailto:guest@example.invalid) [資料](ftp://example.invalid/)\n\n"
         "[外部](http://example.invalid/ok)")
    assert "<b>見本</b>" in node.text_content() and "山" in node.text_content()
    assert node.locator("a").all_text_contents() == ["外部"]
    assert not node.locator("b,img,iframe,object,embed,video,audio,input").count()
    assert not node.locator("[src],[srcset],[style]").count()

    show("~~~one/two\nplain\n~~~")
    assert node.locator("pre code").get_attribute("data-language") is None
    show("🌿" * 8000)
    assert node.text_content() == "🌿" * 8000
    # Dense, ordinary notes use the literal fallback when a display budget is hit.
    many_lines = "\n".join(["項目"] * 1025)
    show(many_lines)
    assert node.text_content() == many_lines and not node.locator("mark").count()
    # Decoration must be atomic if the DOM budget is reached partway through.
    assert page.evaluate("""() => {
        let calls = 0
        const text = "- **a**\\n".repeat(900)
        const result = window.RondclaveMarkdown.render(text, () => { calls++ })
        return !calls && result.textContent === text
    }""")
    show("**もう一度**")
    assert node.locator("strong").text_content() == "もう一度"
    assert not external, external
    assert not errors, errors


if __name__ == "__main__":
    run(check, "Markdown lexer + DOM policy")
