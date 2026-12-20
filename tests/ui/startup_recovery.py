#!/usr/bin/env python3
"""Blocked app/Wasm/locale recovery, real locale change, and ephemeral invite links."""

from urllib.parse import urlsplit

from playwright.sync_api import expect

from chat_features import e2e, run


def assert_blocked_recovery(page, errors, targets, pattern, path, expected_lang, expected_text, expected_hit_path):
    get = page.locator
    start = len(targets)
    page.route(pattern, lambda route: route.abort())
    page.goto(e2e.origin + path, wait_until="load")
    expect(get("html")).to_have_attribute("lang", expected_lang)
    expect(get("#boot-fallback")).to_be_visible()
    expect(get("#boot-message")).to_have_text(expected_text)
    expect(get("#boot-message")).to_be_visible()
    expect(get("#app")).to_be_hidden()
    expect(get("#passkey-login")).to_have_count(0)
    page.wait_for_load_state("networkidle")
    assert any(urlsplit(url).path == expected_hit_path for url in targets[start:]), (
        f"expected blocked request for {expected_hit_path} in {targets[start:]}"
    )
    assert not errors, errors

    page.unroute(pattern)
    page.reload(wait_until="networkidle")
    expect(get("#boot-fallback")).to_have_count(0)
    expect(get("#passkey-login")).to_be_visible()
    expect(get("html")).to_have_attribute("lang", expected_lang)
    assert not errors, errors


def assert_pending_startup(page, errors, pattern, hit_path):
    held = []
    probe = page.context.new_page()
    probe.on("pageerror", lambda exc: errors.append(str(exc)))
    probe.add_init_script(
        "(() => { window.__bootFlash = false; const seen = () => {"
        " const el = document.getElementById('boot-message');"
        " if (el && !el.hidden && el.getClientRects().length) window.__bootFlash = true; };"
        " document.addEventListener('DOMContentLoaded', seen, true);"
        " new MutationObserver(seen).observe(document, {subtree: true, childList: true,"
        " attributes: true, attributeFilter: ['hidden', 'style', 'class']}); })()"
    )
    probe.route(pattern, held.append)
    try:
        with probe.expect_request(lambda req: urlsplit(req.url).path == hit_path):
            probe.goto(e2e.origin + "/ui", wait_until="domcontentloaded")
        expect(probe.locator("#boot-fallback .brand")).to_be_visible()
        expect(probe.locator("#boot-message")).to_be_hidden()
        assert not probe.evaluate("() => window.__bootFlash"), f"#boot-message flashed for {hit_path}"
        assert held, f"expected held request for {hit_path}"
        with probe.expect_response(lambda res: urlsplit(res.url).path == hit_path) as res:
            while held:
                held.pop().continue_()
        assert res.value.ok
        probe.unroute(pattern)
        expect(probe.locator("#boot-fallback")).to_have_count(0)
        expect(probe.locator("#passkey-login")).to_be_visible()
        assert not errors, errors
    finally:
        probe.close()


def exercise(page, _session):
    errors, targets = [], []
    page.on("pageerror", lambda exc: errors.append(str(exc)))
    page.on("request", lambda request: targets.append(request.url))
    for pattern, hit_path in [("**/client.wasm", "/client.wasm"), ("**/locales/ja.json", "/locales/ja.json")]:
        assert_pending_startup(page, errors, pattern, hit_path)
    denial = "**/app.js"
    page.route(denial, lambda route: route.abort())
    page.goto(e2e.origin + "/ui", wait_until="domcontentloaded")
    get = page.locator
    expect(get("#boot-message")).to_have_text("Rondclaveを開けませんでした。ページを再読み込みしてください。")
    expect(get("#boot-message")).to_be_visible()
    expect(get("#app")).to_be_hidden()
    page.evaluate("() => localStorage.setItem('rondclave.locale.v1', 'es')")
    bad_link = "test-fragment-not-a-secret"
    page.goto(e2e.origin + "/invite#" + bad_link, wait_until="domcontentloaded")
    expect(get("html")).to_have_attribute("lang", "es")
    expect(get("#boot-message")).to_contain_text("Vuelve a abrir el enlace original")
    expect(get("#boot-message")).to_be_visible()
    expect(page).to_have_url(e2e.origin + "/ui")
    assert all(bad_link not in target for target in targets)
    assert not page.evaluate("fragment => Object.values(localStorage).includes(fragment)", bad_link)
    assert not page.evaluate("fragment => Object.values(sessionStorage).includes(fragment)", bad_link)
    assert not errors, errors

    # With the same URL now connected, only the real sign-in surface is shown.
    page.unroute(denial)
    page.reload(wait_until="networkidle")
    expect(get("#boot-fallback")).to_have_count(0)
    expect(get("#passkey-login")).to_be_visible()
    page.goto(e2e.origin + "/invite#" + bad_link, wait_until="networkidle")
    expect(get("#login-message")).to_have_text("El enlace está incompleto. Abre la dirección completa que has recibido.")
    expect(page).to_have_url(e2e.origin + "/ui")
    other = page.context.new_page()
    other.goto(e2e.origin + "/ui", wait_until="domcontentloaded")
    get("#passkey-login").focus()
    other.evaluate("() => localStorage.setItem('rondclave.locale.v1', 'en')")
    expect(get("html")).to_have_attribute("lang", "en")
    expect(get("#login-message")).to_have_text("The link is incomplete. Open the full URL you received.")
    expect(get("#passkey-login")).to_be_focused()
    assert all(bad_link not in target for target in targets)
    assert not errors, errors
    other.close()

    # Blocked Wasm binary keeps the localized boot fallback with no unhandled errors.
    assert_blocked_recovery(
        page,
        errors,
        targets,
        "**/client.wasm",
        "/ui",
        "en",
        "Rondclave didn’t load. Reload this page to try again.",
        "/client.wasm",
    )

    # Blocked initial locale catalog scrubs invite links, shows fallback, and recovers.
    page.evaluate("() => localStorage.setItem('rondclave.locale.v1', 'ja')")
    assert_blocked_recovery(
        page,
        errors,
        targets,
        "**/locales/ja.json",
        "/invite#" + bad_link,
        "ja",
        "Rondclaveを開けませんでした。元のリンクをもう一度開いてください。",
        "/locales/ja.json",
    )
    expect(page).to_have_url(e2e.origin + "/ui")
    assert all(bad_link not in target for target in targets)
    assert not page.evaluate("fragment => Object.values(localStorage).includes(fragment)", bad_link)
    assert not page.evaluate("fragment => Object.values(sessionStorage).includes(fragment)", bad_link)
    assert not errors, errors


if __name__ == "__main__":
    run(exercise, "startup recovery")
