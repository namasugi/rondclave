#!/usr/bin/env python3
"""python3 tests/ui/theme_view.py [--webkit] [--cloud] after cargo build --locked."""

import sys

from playwright.sync_api import expect

sys.dont_write_bytecode = True
from chat_features import e2e, layout, run  # noqa: E402
from ui.passkey_fixture import close_sidebar, open_sidebar, sidebar_tap  # noqa: E402


def luminance(rgb):
    def linear(value):
        v = value / 255
        return v / 12.92 if v <= .04045 else ((v + .055) / 1.055) ** 2.4

    return sum(weight * linear(value) for weight, value in zip((.2126, .7152, .0722), rgb))


def contrast(page, selectors):
    # Composite transparent element backgrounds over their actual ancestors.
    samples = page.evaluate("""async selectors => {
        await Promise.allSettled(document.getAnimations().map(animation => animation.finished))
        const ctx = document.createElement('canvas').getContext('2d')
        function paint(color) {
            ctx.fillStyle = color
            ctx.fillRect(0, 0, 1, 1)
        }
        const pixel = () => [...ctx.getImageData(0, 0, 1, 1).data].slice(0, 3)
        return selectors.map(selector => {
            const node = document.querySelector(selector)
            const layers = []
            for (let el = node; el; el = el.parentElement)
                layers.push(getComputedStyle(el).backgroundColor)
            paint('white')
            layers.reverse().forEach(paint)
            const background = pixel()
            paint(getComputedStyle(node).color)
            return [selector, background, pixel()]
        })
    }""", selectors)
    for selector, background, foreground in samples:
        darker, lighter = sorted(map(luminance, (background, foreground)))
        ratio = (lighter + .05) / (darker + .05)
        assert ratio >= 4.5, (selector, background, foreground, ratio)


def touch_targets(page, selectors):
    # A large icon is not a hit area. Check the control and its actual hit point.
    issues = page.evaluate("""selectors => selectors.flatMap(selector => {
        const controls = [...document.querySelectorAll(selector)];
        if (!controls.length) return [selector + ' missing'];
        return controls.filter(button => {
            const r = button.getBoundingClientRect();
            const hit = document.elementFromPoint(r.left + r.width/2, r.top + r.height/2);
            return r.width < 44 || r.height < 44 || !button.contains(hit) ||
                !(button.getAttribute('aria-label') || button.textContent.trim());
        }).map(button => button.id || selector);
    })""", selectors)
    assert not issues, issues


def exercise(page, session):
    errors = []
    page.on("pageerror", lambda err: errors.append(str(err)))
    page.set_default_timeout(7000)
    get = page.locator
    theme = get("#theme")
    theme_picker = get("#theme + [role=combobox]")

    def device(mode):
        page.emulate_media(color_scheme=mode)
        page.wait_for_function("mode => matchMedia('(prefers-color-scheme: ' + mode + ')').matches", arg=mode)
        page.evaluate("() => new Promise(done => requestAnimationFrame(() => requestAnimationFrame(done)))")

    def appearance(preference, resolved):
        expect(theme).to_have_value(preference)
        expect(get("html")).to_have_attribute("data-theme", resolved)
        expect(get('meta[name="color-scheme"]')).to_have_attribute("content", resolved)
        color = get('meta[name="theme-color"]').get_attribute("content")
        scheme, shell = get("html").evaluate("""el => {
            const style = getComputedStyle(el)
            return [style.colorScheme, style.getPropertyValue('--shell').trim()]
        }""")
        assert (scheme, shell) == (resolved, color)
        rgb = bytes.fromhex(color.removeprefix("#"))
        if resolved == "light":
            assert min(rgb) >= 225 and max(rgb) - min(rgb) <= 10
        else:
            assert max(rgb) <= 65
        return color

    def choose(mode, resolved):
        theme_picker.tap()
        name = {"system": "端末に合わせる", "light": "ライト", "dark": "ダーク"}[mode]
        page.get_by_role("option", name=name, exact=True).tap()
        assert page.evaluate("localStorage.getItem('rondclave.theme')") == mode
        appearance(mode, resolved)
        assert theme_picker.evaluate("el => el.getBoundingClientRect().height >= 44")
        assert get("#settings .content").evaluate("el => el.scrollWidth <= el.clientWidth + 1")
        contrast(page, ["#theme + [role=combobox]", "#avatar-pick", "#pause-info", "#identity-role"])
        open_sidebar(page)
        contrast(page, ["#control", "#sidebar-manage", "#add-room", ".room-link .room-name"])
        close_sidebar(page)

    room = e2e.post("chat_create_room", {"name": "外観", "client_room_id": "theme"})["id"]
    e2e.post("chat_send", {"room_id": room, "client_msg_id": "note",
                           "body": "見本 / sample [Guide](https://example.invalid/) と `code`"})
    page.set_viewport_size({"width": 320, "height": 568})
    page.emulate_media(color_scheme="light")
    page.goto(e2e.origin + "/ui")
    light = appearance("system", "light")
    manifest = page.evaluate("async () => (await fetch(document.querySelector('link[rel=manifest]').href)).json()")
    assert manifest["display"] == "standalone"
    assert manifest["theme_color"] == manifest["background_color"] == light
    expect(get("#passkey-login")).to_be_visible()
    contrast(page, ["#passkey-login"])
    page.context.add_cookies([session])
    page.reload()
    expect(get("#welcome h1")).to_have_accessible_name("Rondclave")
    expect(get("#sidebar")).to_be_visible()
    close_sidebar(page)
    touch_targets(page, ["#open-drawer"])
    page.emulate_media(reduced_motion="reduce")
    sidebar_tap(page, "#sidebar-search-toggle")
    touch_targets(page, ["#bell", "#refresh", "#control", "#drawer-fold", "#sidebar-tools button"])
    assert get("#sidebar-search").evaluate("""el =>
        getComputedStyle(el).animationName === 'none' && !el.getAnimations().length""")
    sidebar_tap(page, '[data-open="settings"]')
    page.emulate_media(reduced_motion="no-preference")
    choose("dark", "dark")
    page.reload()
    appearance("dark", "dark")
    device("dark")
    device("light")
    appearance("dark", "dark")
    sidebar_tap(page, '[data-open="settings"]')
    choose("light", "light")
    device("dark")
    appearance("light", "light")
    sidebar_tap(page, "#sidebar-manage")
    choose("system", "dark")
    page.reload()
    appearance("system", "dark")
    expect(get("#sidebar")).to_be_visible()
    sidebar_tap(page, ".room-link")
    expect(get(".markdown a")).to_be_visible()
    expect(get("#send")).to_be_disabled()
    expect(get("#mention")).to_have_accessible_name("メンション")
    expect(get("#send")).to_have_accessible_name("送信")
    page.fill("#body", "残す下書き")
    expect(get("#send")).to_be_enabled()
    for mode in ("dark", "light", "dark"):
        device(mode)
        appearance("system", mode)
        for width, height in ((1320, 820), (320, 568)):
            layout(page, width, height)
            touch_targets(page, ["#attach", "#mention", "#send", ".more"])
            contrast(page, [".markdown p", ".markdown a", ".markdown code", ".delivery time", ".read-count",
                            "#status", "#control", "#body", "#send", "#attach", "#mention"])
        expect(get("#body")).to_have_value("残す下書き")
    assert not errors, errors


if __name__ == "__main__":
    run(exercise, "themes")
