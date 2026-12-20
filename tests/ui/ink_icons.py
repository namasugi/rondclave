#!/usr/bin/env python3
"""Exercise the same-origin pen silhouettes in the deployed UI and both themes."""

from xml.etree import ElementTree as ET
from playwright.sync_api import expect

from chat_features import run, e2e


def exercise(page, session):
    page.context.add_cookies([session])
    with page.expect_response("**/ink-icons.svg") as request:
        page.goto(e2e.origin + "/ui", wait_until="networkidle")
    response = request.value
    assert response.ok and response.headers["content-type"] == "image/svg+xml"
    source = ET.fromstring(response.body())
    symbols = {symbol.attrib["id"] for symbol in source}
    local = page.locator(".defs symbol:has(use)").evaluate_all("nodes => nodes.map(node => node.id)")
    assert symbols == set(local)
    page.evaluate("""ids => {
        const tray = document.createElement('section');
        tray.id = 'ink-qa';
        ids.forEach(id => {
            const glyph = window.RondclaveUi.icon(id);
            glyph.style.width = glyph.style.height = '16px';
            tray.append(glyph);
        });
        document.body.prepend(tray);
    }""", sorted(symbols))
    for mode in ("light", "dark"):
        page.emulate_media(color_scheme=mode)
        expect(page.locator("html")).to_have_attribute("data-theme", mode)
        drawn = page.locator("#ink-qa > svg").evaluate_all("""nodes =>
            nodes.map(glyph => {
                const use = glyph.firstElementChild;
                const drawing = use.getBBox();
                return [use.getAttribute('href'), drawing.width, drawing.height,
                        getComputedStyle(glyph).color];
            })
        """)
        assert len(drawn) == len(symbols)
        assert all(w >= 5 and h >= 1 for _, w, h, _ in drawn), drawn
        if mode == "light":
            colors = [draw[-1] for draw in drawn]
        else:
            assert all(draw[-1] != colors[i] for i, draw in enumerate(drawn))


if __name__ == "__main__":
    run(exercise, "hand-drawn glyphs")
