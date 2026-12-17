#!/usr/bin/env python3
"""Check that the settings title stays anchored and animates as real text."""
import sys

from playwright.sync_api import expect

sys.dont_write_bytecode = True
from chat_features import e2e, run  # noqa: E402
from ui.passkey_fixture import sidebar_tap  # noqa: E402


def exercise(page, session):
    errors = []
    page.on("pageerror", lambda error: errors.append(str(error)))
    page.context.add_cookies([session])
    page.goto(e2e.origin + "/ui", wait_until="networkidle")
    get = page.locator
    dialog, card = get("#management"), get("#manage-card")
    title, label = get("#settings-title"), get("#settings-title-label")
    back, close, emblem = get("#manage-back"), get("#close-manage"), get("#settings-mark")
    child = get("#open-settings-security")

    def idle():
        card.evaluate("node => Promise.allSettled(node.getAnimations({subtree:true}).map(a => a.finished))")

    def at_rest(name):
        expect(dialog).to_have_accessible_name(name)
        expect(title).to_have_accessible_name(name)
        expect(label).to_have_text(name)
        expect(title.locator(".settings-title-ink")).to_have_count(0)
        assert label.evaluate("n => +getComputedStyle(n).opacity") == 1

    def anchors():
        return [label.bounding_box()["x"], label.bounding_box()["y"], close.bounding_box()["x"]]

    page.emulate_media(reduced_motion="reduce")
    sidebar_tap(page, get("#sidebar-manage"))
    for width in (320, 420, 1240):
        page.set_viewport_size({"width": width, "height": 780})
        at_rest("設定")
        expect(back).to_be_hidden()
        expect(emblem).to_be_visible()
        mark, text = emblem.bounding_box(), label.bounding_box()
        assert 5 < text["x"] - mark["x"] - mark["width"] < 18, (mark, text)
        assert dialog.get_by_role("button", name="設定に戻る").count() == 0
        reference = anchors()
        child.tap()
        at_rest("パスキーとロック")
        expect(title).to_be_focused()
        expect(emblem).to_be_hidden()
        expect(back).to_be_visible()
        assert all(abs(a - b) < 1 for a, b in zip(reference, anchors())), (reference, anchors())
        back.tap()
        at_rest("設定")
        expect(child).to_be_focused()

    page.set_viewport_size({"width": 320, "height": 780})
    title.evaluate("node => node.style.fontSize = '200%'")
    root_x = label.bounding_box()["x"]
    child.tap()
    at_rest("パスキーとロック")
    large = label.bounding_box()
    assert abs(large["x"] - root_x) < 1
    assert large["x"] + large["width"] <= close.bounding_box()["x"]
    assert large["y"] + large["height"] <= get("#settings-pages").bounding_box()["y"]
    back.tap()
    title.evaluate("node => node.style.removeProperty('font-size')")
    page.set_viewport_size({"width": 420, "height": 780})
    page.emulate_media(reduced_motion="no-preference")
    idle()
    title.evaluate("""heading => {
      const rows = [];
      window.titleMotionTrace = rows;
      let running = false;
      const observer = new MutationObserver(() => {
        if (running || !heading.hasAttribute('data-animating')) return;
        running = true;
        const sample = () => {
          const ink = [...heading.querySelectorAll('.settings-title-ink')];
          if (!ink.length) { running = false; return; }
          rows.push(ink.map(n => {
            const c = getComputedStyle(n);
            return {text:n.textContent, alpha:+c.opacity, edge:parseFloat(c.maskPosition),
              x:n.getBoundingClientRect().left, hidden:n.getAttribute('aria-hidden')};
          }));
          requestAnimationFrame(sample);
        };
        requestAnimationFrame(sample);
      });
      observer.observe(heading, {attributes:true,attributeFilter:['data-animating']});
    }""")

    def motion(change, previous, following):
        page.evaluate("window.titleMotionTrace.length = 0")
        x = label.bounding_box()["x"]
        change()
        expect(dialog).to_have_accessible_name(following)
        page.wait_for_function("() => window.titleMotionTrace.length >= 4")
        idle()
        rows = page.evaluate("window.titleMotionTrace")
        painted = [glyph for row in rows for glyph in row]
        assert {glyph["text"] for glyph in painted} == {previous, following}, rows
        assert all(abs(glyph["x"] - x) < 1 and glyph["hidden"] == "true" for glyph in painted), rows
        assert any(.12 < g["alpha"] < .88 for g in painted if g["text"] == previous), rows
        assert any(.12 < g["alpha"] < .88 and 0 < g["edge"] < 80
                   for g in painted if g["text"] == following), rows
        at_rest(following)

    motion(child.tap, "設定", "パスキーとロック")
    motion(back.tap, "パスキーとロック", "設定")
    child.focus()
    motion(lambda: page.keyboard.press("Enter"), "設定", "パスキーとロック")
    motion(lambda: page.keyboard.press("Escape"), "パスキーとロック", "設定")

    # Keyboard reversal in a single render turn never leaves a stale ghost.
    card.evaluate("""() => {
      document.querySelector('#open-settings-security').click();
      document.querySelector('#manage-back').click();
    }""")
    idle()
    at_rest("設定")
    expect(child).to_be_focused()

    child.tap()
    page.emulate_media(reduced_motion="reduce")
    at_rest("パスキーとロック")
    back.tap()
    at_rest("設定")
    close.tap()
    expect(dialog).to_be_hidden()
    sidebar_tap(page, get("#sidebar-manage"))
    at_rest("設定")
    assert not errors, errors


if __name__ == "__main__":
    run(exercise, "settings title motion")
