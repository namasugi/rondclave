"""Disposable owner sessions created only through the real WebAuthn UI."""

from contextlib import contextmanager
import os

from playwright.sync_api import expect


def add_authenticator(page):
    """Attach an in-memory, user-verifying passkey to a Chromium page."""
    cdp = page.context.new_cdp_session(page)
    cdp.send("WebAuthn.enable")
    result = cdp.send("WebAuthn.addVirtualAuthenticator", {"options": {
        "protocol": "ctap2", "transport": "internal", "hasResidentKey": True,
        "hasUserVerification": True, "isUserVerified": True,
        "automaticPresenceSimulation": True,
    }})
    return cdp, result["authenticatorId"]


def chromium(playwright):
    return playwright.chromium.launch(
        executable_path=os.environ.get("RONDCLAVE_CHROMIUM"),
        args=["--disable-gpu", "--disable-software-rasterizer"],
    )


@contextmanager
def owner_page(playwright, cloud):
    browser = chromium(playwright)
    try:
        page = browser.new_page(viewport={"width": 390, "height": 780}, is_mobile=True,
                                has_touch=True, locale="ja-JP", ignore_https_errors=cloud)
        add_authenticator(page)
        yield page
    finally:
        browser.close()


def _authenticate(page, origin, button):
    with page.expect_response(origin + "/auth/finish") as finish:
        page.locator(button).click()
    assert finish.value.status == 200, finish.value.status
    assert "session" not in finish.value.json()
    # Read only cookies for this fixture. Never print, persist or return the recovery code.
    name = "__Host-rondclave" if origin.startswith("https://") else "rondclave"
    cookies = [c for c in page.context.cookies(origin) if c["name"] == name]
    assert len(cookies) == 1
    session = cookies[0]
    assert session["httpOnly"] and session["sameSite"] == "Strict" and session["path"] == "/"
    assert session["secure"] == origin.startswith("https://")
    return session


def setup_owner(page, origin, token, display_name="オーナー"):
    page.goto(origin + "/setup#" + token)
    page.locator("#setup-name").fill(display_name)
    session = _authenticate(page, origin, "#passkey-setup")
    code = page.locator("#recovery-code")
    expect(code).to_be_visible()
    assert code.input_value()
    page.locator("#recovery-saved").click()
    expect(page.locator("#app")).to_be_visible()
    return session


def login_owner(page, origin):
    page.context.clear_cookies()
    page.goto(origin + "/ui")
    session = _authenticate(page, origin, "#passkey-login")
    expect(page.locator("#app")).to_be_visible()
    return session


def open_sidebar(page, method="tap"):
    """Use the same sidebar whether it is docked or a touch drawer."""
    # Wait for async startup so #management and initial #room-drawer state are mounted.
    expect(page.locator("#app")).to_be_visible()
    if page.locator("#management").is_visible():
        getattr(page.locator("#close-manage"), method)()
        expect(page.locator("#management")).to_be_hidden()
    if page.evaluate("matchMedia('(max-width: 760px)').matches"):
        drawer = page.locator("#room-drawer")
        if drawer.is_visible():
            page.locator("#sidebar").evaluate("""async el => {
                await Promise.allSettled(el.getAnimations().map(a => a.finished));
                await new Promise(requestAnimationFrame);
            }""")
        if not drawer.is_visible():
            getattr(page.locator("#open-drawer"), method)()
        expect(drawer).to_be_visible()
        page.locator("#sidebar").evaluate("""async el =>
            Promise.allSettled(el.getAnimations().map(a => a.finished))""")
    expect(page.locator("#sidebar")).to_be_visible()


def close_sidebar(page):
    drawer = page.locator("#room-drawer")
    if drawer.is_visible():
        page.keyboard.press("Escape")
        expect(drawer).to_be_hidden()


def sidebar_tap(page, selector, method="tap"):
    open_sidebar(page, method)
    control = page.locator(selector) if isinstance(selector, str) else selector
    selects_room = control.evaluate("e => !!e.closest('.room-link, .sidebar-hit')")
    getattr(control, method)()
    if selects_room:
        expect(page.locator("#room-drawer")).to_be_hidden()


def manage_people(page, method="tap"):
    sidebar_tap(page, "#sidebar-manage", method)
    getattr(page.locator("#manage-people"), method)()



def participant_page(page, person, *destinations, method="tap"):
    # Route through the same visible participant roster and controls as an owner.
    for _ in range(3):
        if page.locator("#people-list").is_visible():
            break
        getattr(page.locator("#manage-back"), method)()
    row = page.locator(f'#people-list button[data-person-id="{person}"]')
    getattr(row, method)()
    expect(page.locator("#people-detail")).to_be_visible()
    for destination in destinations:
        getattr(page.locator(f"#people-{destination}-open"), method)()
        expect(page.locator(f"#people-{destination}")).to_be_visible()


def approve_participant_change(page, method="tap"):
    dialog = page.locator("#people-confirm")
    expect(dialog).to_be_visible()
    getattr(dialog.locator(".primary, .delete-commit"), method)()
