#!/usr/bin/env python3
"""No automatic reload; switch real Workerd builds with the same origin/session."""
from contextlib import contextmanager
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
import time

from playwright.sync_api import expect

from chat_features import e2e, run
from ui.passkey_fixture import close_sidebar, sidebar_tap

CLOUD = "--cloud" in sys.argv


def raw(method, path, cookie=None, token=None):
    headers = {"Content-Type": "application/json", "Origin": e2e.origin}
    if cookie:
        headers["Cookie"] = cookie
    if token:
        headers["Authorization"] = "Bearer " + token
    conn = e2e.fixture_connection(10)
    try:
        conn.request(method, path, "{}" if method == "POST" else None, headers)
        res = conn.getresponse()
        return res.status, dict(res.getheaders()), res.read()
    finally:
        conn.close()


def release_header(status=200, cookie=None, token=None):
    actual, headers, _ = raw("POST", "/api/chat_whoami", cookie, token)
    assert actual == status, actual
    assert headers["Cache-Control"] == "no-store"
    return json.loads(headers.get("X-Rondclave-Release", "null"))


def bundle_release():
    status, headers, body = raw("GET", "/app.js")
    assert status == 200
    assert headers["Cache-Control"] == "no-store"
    match = re.search(rb"^const runningAppRelease = (.+);$", body, re.M)
    assert match
    return json.loads(match[1])


def next_build(first):
    subprocess.run(["node", "scripts/stamp-web-release.mjs"], check=True)
    stamp = Path("cloud/build/web-release.json")
    assert json.loads(stamp.read_bytes()) == first  # identical inputs, identical identity
    # We only mutate a temporary fixture copy, never the running checkout.
    source = Path("web/app.js")
    source.write_bytes(source.read_bytes() + b"\n/* isolated UI release test */\n")
    subprocess.run(["node", "scripts/precompress-web.mjs"], check=True)
    subprocess.run(["node", "scripts/stamp-web-release.mjs"], check=True)
    target = json.loads(stamp.read_bytes())
    assert first["version"] == target["version"] and first["build"] != target["build"]
    # Wrangler already watches bundled dependencies. Trigger its custom build
    # watcher too, without changing the fingerprint again.
    Path("src/lib.rs").touch()
    end = time.monotonic() + 75
    while time.monotonic() < end:
        try:
            if bundle_release() == target and release_header(cookie=e2e.cookie) == target:
                return target
        except (AssertionError, OSError):
            pass
        time.sleep(.25)
    raise AssertionError("Workerd did not serve the rebuilt assets and metadata")


@contextmanager
def disposable_tree():
    if not CLOUD:
        yield
        return
    root = Path.cwd()
    with tempfile.TemporaryDirectory(prefix="rclv-update-ui-") as scratch:
        copy = Path(scratch)
        for name in ("scripts", "src", "cloud", "web", "frontend", "client"):
            patterns = ("build", "target") if name == "client" else ("build",)
            shutil.copytree(root / name, copy / name, ignore=shutil.ignore_patterns(*patterns))
        for name in ("Cargo.toml", "Cargo.lock", "package.json", "package-lock.json", "wrangler.jsonc"):
            shutil.copy(root / name, copy / name)
        (copy / "node_modules").symlink_to(root / "node_modules", target_is_directory=True)
        (copy / "target").symlink_to(e2e.BIN.parents[1], target_is_directory=True)
        os.chdir(copy)
        try:
            yield
        finally:
            os.chdir(root)


def exercise(page, session):
    def short(release):
        return "v" + release["version"] + " · " + release["build"][:8]

    def open_management():
        sidebar_tap(page, "#sidebar-manage")

    def open_room(name, tab=None):
        tab = tab or page
        sidebar_tap(tab, tab.locator(".room-link").filter(has_text=name))
        expect(tab.locator("#title")).to_have_text(name)
        expect(tab.locator("#body")).to_be_visible()

    def prepare(tab):
        tab.on("pageerror", lambda exc: errors.append(str(exc)))
        tab.set_default_timeout(9000)
        tab.emulate_media(reduced_motion="reduce")
        tab.add_init_script("""() => Object.defineProperty(navigator, 'standalone', {
          value: true, configurable: true
        })""")

    def discover(release):
        # A check already in flight when the fixture swaps builds can still
        # return the earlier release. Wait for the check for this build.
        def saw_current(response):
            return (response.url.endswith(("/api/chat_whoami", "/api/browser_sync"))
                    and json.loads(response.headers.get("x-rondclave-release", "null")) == release)

        with page.expect_response(saw_current):
            page.evaluate("document.dispatchEvent(new Event('visibilitychange'))")

    def expect_updated(release, requests):
        expect(get("#room-drawer")).to_be_visible()
        expect(get("#sidebar .room-link").filter(has_text="ひとつめ")).to_be_visible()
        expect(get("#welcome")).not_to_have_attribute("hidden", "")
        expect(get("#room")).to_have_attribute("hidden", "")
        expect(get("#management")).to_be_hidden()
        expect(get("#notifications")).to_be_hidden()
        expect(get("#update-dot")).to_be_hidden()
        assert navigations == [e2e.origin + "/ui"] * requests, navigations
        open_management()
        expect(get("#current-release")).to_have_text(short(release))
        expect(get("#apply-release")).to_have_text("更新を確認")

    errors = []
    prepare(page)
    first = bundle_release()
    assert release_header(401) is None
    owner_session = session["name"] + "=" + session["value"]
    assert release_header(cookie=owner_session) == first
    agent = e2e.post("admin_add", {"id": "qa-version", "display_name": "テスト用"})["token"]
    assert release_header(token=agent) is None
    for i, name in enumerate(("ひとつめ", "ふたつめ")):
        e2e.post("chat_create_room", {"name": name, "client_room_id": "version-test-" + str(i)})
    page.context.add_cookies([session])
    page.goto(e2e.origin + "/ui")
    get = page.locator
    expect(get("#app")).to_be_visible()
    expect(get("#update-dot")).to_be_hidden()
    open_management()
    expect(get("#current-release")).to_have_text(short(first))
    assert page.evaluate("!navigator.serviceWorker?.controller")
    get("#apply-release").tap()
    expect(get("#release-status")).to_have_text("現在のバージョンが最新です。")
    if not CLOUD:
        assert not errors, errors
        return
    open_room("ひとつめ")
    get("#body").fill("送っていない文")
    get("#body").blur()
    open_room("ふたつめ")

    # Keep two copies of the old build open on the same origin so one live
    # build swap covers both update buttons without a second compiler run.
    other_context = page.context.browser.new_context(
        viewport=page.viewport_size, is_mobile=True, has_touch=True,
        locale="ja-JP", ignore_https_errors=True,
    )
    other_context.add_cookies([session])
    notices = other_context.new_page()
    prepare(notices)
    notices.goto(e2e.origin + "/ui")
    expect(notices.locator("#room-drawer")).to_be_visible()
    open_room("ふたつめ", notices)
    page.bring_to_front()

    navigations = []
    for tab in (page, notices):
        tab.on("request", lambda req, tab=tab: navigations.append(req.url)
               if req.is_navigation_request() and req.frame == tab.main_frame else None)
    target = next_build(first)
    discover(target)
    sidebar_tap(page, "#bell")
    expect(get("#update-dot")).to_be_visible()
    expect(get("#noticed-release")).to_have_text(short(target))
    get("#apply-noticed-release").tap()
    expect(get("#noticed-release-status")).to_contain_text("下書き")
    assert not navigations
    get("#close-inbox").tap()
    expect(get("#notifications")).to_be_hidden()
    open_room("ひとつめ")
    expect(get("#body")).to_have_value("送っていない文")
    get("#body").fill("")
    get("#body").blur()

    get("#pick").set_input_files({"name": "synthetic.txt", "mimeType": "text/plain", "buffer": b"not sent"})
    expect(get("#draft-files")).to_contain_text("synthetic.txt")
    open_management()
    expect(get("#current-release")).to_have_text(short(first))
    expect(get("#apply-release")).to_have_text("更新")
    get("#apply-release").tap()
    expect(get("#release-status")).to_contain_text("下書き")
    assert not navigations
    get("#close-manage").tap()
    expect(get("#management")).to_be_hidden()
    close_sidebar(page)
    expect(get("#draft-files")).to_contain_text("synthetic.txt")
    get("#draft-files button").tap()
    expect(get("#draft-files")).to_be_hidden()
    open_management()
    with page.expect_navigation():
        get("#apply-release").tap()
    expect_updated(target, 1)

    # Simulate the history state an already-open pre-fix build would save
    # when it invokes location.reload() with a conversation beneath the drawer.
    page = notices
    get = page.locator
    page.bring_to_front()
    if not get("#update-dot").is_visible():
        discover(target)
    sidebar_tap(page, "#bell")
    expect(get("#noticed-release")).to_have_text(short(target))
    room_id = next(r["id"] for r in e2e.post("chat_list_rooms", {}) if r["name"] == "ふたつめ")
    page.evaluate("""id => history.replaceState({ rclvUpdateRoom: id, until: Date.now() + 30000 }, '')""",
                  room_id)
    with page.expect_navigation():
        get("#apply-noticed-release").tap()
    expect_updated(target, 2)
    assert page.evaluate("history.state === null")
    if screenshot := os.environ.get("RONDCLAVE_RELEASE_SCREENSHOT"):
        get("#app-release").screenshot(path=screenshot, animations="disabled")
    assert not errors, errors


if __name__ == "__main__":
    with disposable_tree():
        run(exercise, "app update")
