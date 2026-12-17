#!/usr/bin/env python3
"""Blocked app asset recovery, real locale change, and ephemeral invite links."""

from playwright.sync_api import expect

from chat_features import e2e, run


def exercise(page, _session):
    errors, targets = [], []
    page.on("pageerror", lambda exc: errors.append(str(exc)))
    page.on("request", lambda request: targets.append(request.url))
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


if __name__ == "__main__":
    run(exercise, "startup recovery")
