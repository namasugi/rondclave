#!/usr/bin/env python3
"""Synthetic notch layout. Run with [--cloud] [--webkit]; not an iOS device test."""
import sys

from playwright.sync_api import Error, expect

sys.dont_write_bytecode = True
from chat_features import e2e, layout, run  # noqa: E402
from ui.passkey_fixture import close_sidebar, open_sidebar, sidebar_tap  # noqa: E402


def exercise(page, session):
    get = page.locator
    cdp = None if "--webkit" in sys.argv else page.context.new_cdp_session(page)
    room = e2e.post("chat_create_room", {"name": "窓辺で考える秋の制作ノートと紙見本の長い部屋名", "client_room_id": "safe-area"})["id"]
    e2e.post("chat_send", {"room_id": room, "client_msg_id": "sample", "body": "のんびり話す"})

    def inset(px):
        if cdp:
            try:
                cdp.send("Emulation.setSafeAreaInsetsOverride", {"insets": {
                    "top": px, "right": 0, "bottom": 34, "left": 0}})
                return
            except Error as err:
                if "wasn't found" not in str(err):
                    raise
        # WebKit's desktop automation cannot emulate the iPhone system chrome.
        page.evaluate("""top => {
            document.documentElement.style.setProperty('--safe-top', top + 'px');
            document.documentElement.style.setProperty('--bottom', '34px');
        }""", px)

    def top_padding(selector, px):
        expect(get(selector)).to_have_css("padding-top", f"{px}px")

    # Model installation separately from viewport insets. Override the CSS
    # fallback to reproduce a shorter dynamic viewport, not the JS measurement.
    page.add_init_script("Object.defineProperty(navigator,'standalone',{value:true,configurable:true})")
    page.context.add_cookies([session])
    page.goto(e2e.origin + "/ui", wait_until="networkidle")
    expect(get('meta[name="apple-mobile-web-app-status-bar-style"]')).to_have_count(0)
    expect(get("#welcome")).to_be_visible()
    expect(get("html[data-installed]")).to_have_count(1)
    page.evaluate("""() => {
        $('app').style.height = 'var(--screen-height,calc(100dvh - 68px))';
    }""")
    close_sidebar(page)

    for width, height, top, theme, canvas in (
        (320, 568, 0, "light", "rgb(248, 249, 249)"),
        (390, 844, 47, "dark", "rgb(24, 26, 28)"),
        (420, 900, 68, "light", "rgb(248, 249, 249)"),
    ):
        page.set_viewport_size({"width": width, "height": height})
        page.emulate_media(color_scheme=theme)
        inset(top)
        top_padding("#app", top)
        expect(get("#app")).to_have_css("background-color", canvas)
        assert get("#app").bounding_box()["width"] == width
        assert top <= get("#open-drawer").bounding_box()["y"] < top + 16
        open_sidebar(page)
        top_padding("#room-drawer #sidebar", top)
        drawer_box = get("#room-drawer #sidebar").bounding_box()
        tools_box = get("#sidebar-tools").bounding_box()
        assert drawer_box["width"] == width
        assert abs(drawer_box["y"] + drawer_box["height"] - tools_box["y"] - tools_box["height"] - 34) <= 1
        # The top layer should use the same inset once, not stack over the app's inset.
        for selector in ("#home", "#bell", "#refresh", "#drawer-fold"):
            assert top <= get(selector).bounding_box()["y"] < top + 26, selector
        page.tap("#bell")
        expect(get("#notifications")).to_be_visible()
        assert get("#inbox-grip").bounding_box()["y"] >= top
        page.tap("#close-inbox")
        expect(get("#notifications")).to_be_hidden()
        close_sidebar(page)
        sidebar_tap(page, ".room-link")
        layout(page, width, height)
        expect(get("#app")).to_have_css("height", f"{height}px")
        assert get("#body").bounding_box()["y"] > top + 44
        expect(get("#composer")).to_have_css("padding-bottom", "34px")
        app = get("#app").bounding_box()
        line = get("#composer .write-line").bounding_box()
        assert abs(app["y"] + app["height"] - line["y"] - line["height"] - 34) <= 1
        assert abs(app["height"] - height) <= 1
        assert get("#feed").bounding_box()["y"] == 0
        assert top <= get("#peek-mobile").bounding_box()["y"] < top + 16
        title = get("#title").bounding_box()
        drawer_button = get("#open-drawer").bounding_box()
        info_button = get("#peek-mobile").bounding_box()
        assert drawer_button["x"] + drawer_button["width"] + 8 <= title["x"] < width / 2
        assert title["x"] + title["width"] + 8 <= info_button["x"]
        expect(get("#title")).to_have_css("text-align", "start")
        # The ink animation clips a separate label, not the header layout box.
        label = get("#title .room-title-label")
        expect(label).to_have_css("text-overflow", "ellipsis")
        assert label.evaluate("el => el.scrollWidth > el.clientWidth")
        assert not any(x in get("#title").evaluate("e => getComputedStyle(e).fontFamily")
                       for x in ("Mincho", "Serif CJK"))
        assert get("#messages article").first.bounding_box()["y"] >= top + 58
        assert get("#room .pane-header").evaluate("""e => {
          const s = getComputedStyle(e,'::before');
          return (s.backdropFilter || s.webkitBackdropFilter).includes('blur') &&
            (s.maskImage || s.webkitMaskImage).includes('gradient');
        }""")
        open_sidebar(page)
        page.tap("#home")
        expect(get("#welcome")).to_be_visible()
        expect(get("#room-drawer")).to_be_hidden()

    # Rotation with the software keyboard dismissed must never cover the
    # gesture inset. An open keyboard replaces that inset, even if env() did
    # not change. The same session returns to the original composer position.
    sidebar_tap(page, ".room-link")
    for w, h in [(900,420), (420,900)]:
        layout(page, w, h)
        expect(get("#app")).to_have_css("height", f"{h}px")
        line = get("#composer .write-line").bounding_box()
        assert abs(h - line["y"] - line["height"] - 34) <= 1, line
    field = get("#body")
    page.clock.install()
    page.clock.pause_at(page.evaluate("Date.now() / 1000 + 1"))

    def viewport(height, top=0, *, notify=True):
        page.evaluate("""([height, top, notify]) => {
            Object.defineProperties(visualViewport, {
                height: {value: height, configurable: true},
                offsetTop: {value: top, configurable: true}
            });
            if (notify) visualViewport.dispatchEvent(new Event('resize'));
        }""", [height, top, notify])
        page.clock.run_for(32)

    def check_footer(bottom, gap, *, typing):
        box = get("#composer .write-line").bounding_box()
        assert abs(bottom - box["y"] - box["height"] - gap) <= 1, (bottom, gap, box)
        expect(get("html[data-typing]")).to_have_count(int(typing))
        expect(get("#composer")).to_have_css("padding-bottom", f"{gap}px")
        if not typing:
            assert get("#app").bounding_box()["height"] == 900

    # A home-screen app can resume with stale JavaScript viewport reports
    # even when the fixed layout has its full height. No keyboard is active.
    page.evaluate("window.savedHeight = Object.getOwnPropertyDescriptor(window, 'innerHeight')")
    for inner, visible in ((832, 832), (832, 900), (968, 900)):
        page.evaluate("""height => {
            Object.defineProperty(window, 'innerHeight', {value: height, configurable: true});
            window.dispatchEvent(new Event('pageshow'));
        }""", inner)
        viewport(visible)
        page.clock.run_for(600)
        check_footer(900, 34, typing=False)
        expect(get("#mention")).to_be_visible()
        expect(get("#hide-keys")).to_be_hidden()
    page.evaluate("""() => {
        if (window.savedHeight) Object.defineProperty(window, 'innerHeight', window.savedHeight);
        else delete window.innerHeight;
        delete window.savedHeight;
    }""")
    viewport(900)

    # Real iOS 27.2 Web Clip opens the chat keyboard with both reported
    # heights reduced and an equal native pan. Apply it on the first fit,
    # not only when a later resize or the quiet-period callback remeasures.
    page.evaluate("window.savedHeight = Object.getOwnPropertyDescriptor(window, 'innerHeight')")
    field.tap()
    page.evaluate("Object.defineProperty(window, 'innerHeight', {value:470, configurable:true})")
    viewport(470, 430)
    expect(get("#app")).to_have_css("top", "430px")
    expect(get("html[data-typing]")).to_have_count(1)
    field.blur()
    page.evaluate("""() => {
        if (window.savedHeight) Object.defineProperty(window, 'innerHeight', window.savedHeight);
        else delete window.innerHeight;
        delete window.savedHeight;
    }""")
    viewport(900)
    check_footer(900, 34, typing=False)

    for installed in (True, False):
        if not installed:
            page.evaluate("""() => {
                delete navigator.standalone;
                $('app').style.removeProperty('height');
                window.dispatchEvent(new Event('pageshow'));
            }""")
            page.clock.run_for(32)
            expect(get("html[data-installed]")).to_have_count(0)
        check_footer(900, 34, typing=False)
        # A blur can precede the last resize. Follow the animation, but don't
        # keep the intermediate height when the final resize never arrives.
        for silent_recovery in (True, False):
            field.tap()
            viewport(470, 130)
            page.clock.run_for(600)
            check_footer(600, 5, typing=True)
            if silent_recovery:
                # A move to a non-editor can dismiss the keyboard too.
                get("#attach").focus()
            else:
                field.blur()
            viewport(788)
            check_footer(788, 5, typing=True)
            if silent_recovery:
                # Read changes that WebKit made visible without firing an
                # event. A 360ms fallback at the end would show a stale dock.
                viewport(840, notify=False)
                check_footer(840, 5, typing=True)
                viewport(900, notify=False)
                check_footer(900, 34, typing=False)
            else:
                viewport(832)  # WebKit still reports a 68px shortfall.
            page.clock.run_for(600)
            check_footer(900, 34, typing=False)
            viewport(900)
        # Refocusing during dismissal must cancel the pending release.
        field.tap()
        viewport(470, 130)
        field.blur()
        viewport(788)
        field.tap()
        viewport(470, 130)
        page.clock.run_for(600)
        check_footer(600, 5, typing=True)
        field.blur()
        page.evaluate("""() => {
            delete visualViewport.height;
            delete visualViewport.offsetTop;
            visualViewport.dispatchEvent(new Event('resize'));
        }""")
        page.clock.run_for(32)
        check_footer(900, 34, typing=False)

        # The drawer uses the same fitted viewport. Silent keyboard reports
        # must move it too, whether blur retracts an empty search or preserves
        # a query. The button's own opening animation is independent.
        page.clock.resume()
        open_sidebar(page)
        page.clock.pause_at(page.evaluate("Date.now() / 1000 + 1"))
        search = get("#filter")
        loupe = get("#sidebar-search-toggle")
        drawer = get("#room-drawer")
        for query in ("", "窓辺"):
            expect(drawer).to_be_visible()
            loupe.tap()
            expect(search).to_be_focused()
            if query:
                search.fill(query)
            viewport(470, 130)
            search.blur()
            viewport(788)
            viewport(840, notify=False)
            assert abs(drawer.evaluate("e => e.getBoundingClientRect().bottom") - 840) <= 1
            viewport(900, notify=False)
            assert abs(drawer.evaluate("e => e.getBoundingClientRect().bottom") - 900) <= 1
            expect(get("html[data-typing]")).to_have_count(0)
            expect(loupe).to_have_attribute("aria-expanded", "true" if query else "false")
            if query:
                expect(search).to_have_value(query)
                page.keyboard.press("Escape")
        # Native Safari can delay one final resize by ~465ms after search
        # blur. Do not move the toolbar beneath a still-reported keyboard
        # when the ordinary 360ms fallback expires.
        loupe.tap()
        viewport(470)
        search.blur()
        page.clock.run_for(410)
        assert abs(drawer.evaluate("e => e.getBoundingClientRect().bottom") - 470) <= 1
        viewport(900)
        assert abs(drawer.evaluate("e => e.getBoundingClientRect().bottom") - 900) <= 1
        expect(get("html[data-typing]")).to_have_count(0)

        if installed:
            tools = get("#sidebar-tools")
            # WAAPI runs on the engine's real clock even when Playwright is
            # replaying viewport events from a paused clock. Count the calls,
            # not whether such a short animation has already finished.
            tools.evaluate("""e => {
                const animate = e.animate;
                e.dataset.dockMotionCount = '0';
                e.animate = function (frames, options) {
                    if (frames.some(frame => frame.translate != null)) {
                        e.dataset.dockMotionCount = String(Number(e.dataset.dockMotionCount) + 1);
                    }
                    return animate.call(this, frames, options);
                };
            }""")
            motions = 0

            def animating_dock():
                return tools.evaluate("""e => e.getAnimations().some(a =>
                    a.effect?.getKeyframes().some(frame => frame.translate != null))""")

            for reduced in ("reduce", "no-preference"):
                page.emulate_media(reduced_motion=reduced)
                page.wait_for_function(
                    "reduced => matchMedia('(prefers-reduced-motion: reduce)').matches === reduced",
                    arg=reduced == "reduce",
                )
                loupe.evaluate("node => node.click()")
                expect(search).to_be_focused()
                viewport(470)
                search.blur()
                viewport(900)
                motions += int(reduced == "no-preference")
                expect(tools).to_have_attribute("data-dock-motion-count", str(motions))
                # Refocusing the actual search input cancels the easing.
                loupe.evaluate("node => node.click()")
                expect(search).to_be_focused()
                assert not animating_dock()
                page.keyboard.press("Escape")
            page.emulate_media(reduced_motion="no-preference")

        page.keyboard.press("Escape")
        page.clock.run_for(420)
        expect(drawer).to_be_hidden()

    # No home indicator: leave the normal mobile gutter.
    page.evaluate("document.documentElement.style.setProperty('--bottom','0px')")
    check_footer(900, 10, typing=False)


if __name__ == "__main__":
    run(exercise, "safe-area layout")
