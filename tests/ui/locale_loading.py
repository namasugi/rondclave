#!/usr/bin/env python3
"""On-demand locale catalog loading, race safety, failure recovery, and caching."""
import sys
from urllib.parse import urlparse

from playwright.sync_api import expect

sys.dont_write_bytecode = True
from chat_features import e2e, run  # noqa: E402

LOCALE_KEY = "rondclave.locale.v1"
COPY = {
    "en": ("Sign in", "Sign in with a passkey"),
    "ja": ("ログイン", "パスキーでログイン"),
    "zh-Hans": ("登录", "用通行密钥登录"),
    "zh-Hant": ("登入", "使用通行密鑰登入"),
    "es": ("Iniciar sesión", "Iniciar sesión con una clave de acceso"),
    "pt-BR": ("Entrar", "Entrar com chave de acesso"),
}


def locale_path(url):
    path = urlparse(url).path
    return path if path.startswith("/locales/") and path.endswith(".json") else None


def start_locale(page, tag):
    page.evaluate(
        """tag => {
            const result = window.RondclaveUi.setLocalePreference(tag);
            window.__rclvPendingLocale = result && typeof result.then === "function"
                ? Promise.resolve(result).catch(() => {})
                : null;
        }""",
        tag,
    )


def dispatch_storage_locale(page, tag):
    page.evaluate(
        """([key, tag]) => window.dispatchEvent(new StorageEvent("storage", {
            key,
            newValue: tag,
        }))""",
        [LOCALE_KEY, tag],
    )


def flush_ui(page):
    page.evaluate(
        """async () => {
            const pending = window.__rclvPendingLocale;
            window.__rclvPendingLocale = null;
            if (pending) await pending;
            await new Promise(resolve => setTimeout(resolve, 0));
            await new Promise(resolve =>
                requestAnimationFrame(() => requestAnimationFrame(resolve))
            );
        }"""
    )


def expect_locale(page, tag, *, pref=None, check_storage=True):
    heading, button = COPY[tag]
    get = page.locator
    expect(get("html")).to_have_attribute("lang", tag)
    expect(get("#entry-login > h1")).to_have_text(heading)
    expect(get("#passkey-login")).to_have_text(button)
    expected_pref = tag if pref is None else pref
    state = page.evaluate(
        """key => ({
            locale: window.RondclaveUi.locale(),
            preference: window.RondclaveUi.localePreference(),
            stored: localStorage.getItem(key),
            buttonText: window.RondclaveUi.t("auth.signInWithPasskey"),
        })""",
        LOCALE_KEY,
    )
    assert state["locale"] == tag, state
    assert state["preference"] == expected_pref, state
    assert state["buttonText"] == button, state
    if check_storage:
        expected_stored = None if expected_pref == "system" else expected_pref
        assert state["stored"] == expected_stored, state


def exercise(page, _session):
    errors, locale_fetches = [], []
    page.on("pageerror", lambda exc: errors.append(str(exc)))
    page.on(
        "request",
        lambda req: locale_fetches.append(path) if (path := locale_path(req.url)) else None,
    )

    page.goto(e2e.origin + "/ui", wait_until="networkidle")
    expect(page.locator("#passkey-login")).to_be_visible()
    expect_locale(page, "ja", pref="system")
    assert locale_fetches == ["/locales/ja.json"], locale_fetches

    # Race safety: delayed real es.json must not override a later switch to en.
    page.evaluate(
        """() => {
            const rawFetch = window.fetch;
            const origFetch = rawFetch.bind(window);
            let release;
            const releaseGate = new Promise(resolve => { release = resolve; });
            const gate = {
                rawFetch,
                seen: false,
                fetched: false,
                settled: false,
                released: false,
                status: null,
                error: null,
                promise: null,
                release: () => {
                    gate.released = true;
                    release();
                },
            };
            window.__rclvEsRace = gate;
            window.fetch = (input, init) => {
                const url = typeof input === "string"
                    ? input
                    : (input && input.url) || String(input);
                if (!gate.seen && new URL(url, location.href).pathname === "/locales/es.json") {
                    gate.seen = true;
                    window.fetch = rawFetch;
                    // Ignore cancellation signal for this request only to force an unabortable race.
                    const nextInit = init ? { ...init } : {};
                    delete nextInit.signal;
                    gate.promise = origFetch(input, nextInit).then(
                        async resp => {
                            gate.status = resp.status;
                            const body = await resp.arrayBuffer();
                            const headers = new Headers(resp.headers);
                            headers.delete("content-encoding");
                            headers.delete("content-length");
                            const buffered = new Response(body, {
                                status: resp.status,
                                statusText: resp.statusText,
                                headers,
                            });
                            gate.fetched = resp.ok;
                            if (!resp.ok) gate.error = `HTTP ${resp.status}`;
                            gate.settled = true;
                            await releaseGate;
                            return buffered;
                        },
                        err => {
                            gate.error = String(err);
                            gate.settled = true;
                            throw err;
                        },
                    );
                    return gate.promise;
                }
                return origFetch(input, init);
            };
        }"""
    )
    try:
        start_locale(page, "es")
        page.wait_for_function("() => window.__rclvEsRace && window.__rclvEsRace.settled")
        race = page.evaluate(
            """() => ({
                seen: window.__rclvEsRace.seen,
                fetched: window.__rclvEsRace.fetched,
                status: window.__rclvEsRace.status,
                error: window.__rclvEsRace.error,
            })"""
        )
        assert race == {
            "seen": True,
            "fetched": True,
            "status": 200,
            "error": None,
        }, race
        expect_locale(page, "ja", pref="system")

        with page.expect_response(
            lambda resp: locale_path(resp.url) == "/locales/en.json" and resp.status == 200
        ) as en_resp:
            start_locale(page, "en")
        en_resp.value.finished()
        flush_ui(page)
        expect_locale(page, "en")

        page.evaluate(
            """async () => {
                const gate = window.__rclvEsRace;
                gate.release();
                await gate.promise;
            }"""
        )
        flush_ui(page)
        expect_locale(page, "en")
    finally:
        page.evaluate(
            """() => {
                if (window.__rclvEsRace && window.__rclvEsRace.rawFetch) {
                    window.fetch = window.__rclvEsRace.rawFetch;
                }
                delete window.__rclvEsRace;
            }"""
        )

    # Failed/invalid fetches keep the previous working UI and preference.
    def expect_failed_switch(tag, handler, *, abort=False):
        target = f"/locales/{tag}.json"
        page.route(f"**{target}", handler, times=1)
        page.evaluate(
            """target => {
                const rawFetch = window.fetch;
                const origFetch = rawFetch.bind(window);
                const tracker = {
                    rawFetch,
                    seen: false,
                    settled: false,
                    rejected: false,
                    status: null,
                };
                window.__rclvFetchWait = tracker;
                window.fetch = (input, init) => {
                    const url = typeof input === "string"
                        ? input
                        : (input && input.url) || String(input);
                    if (!tracker.seen && new URL(url, location.href).pathname === target) {
                        tracker.seen = true;
                        window.fetch = rawFetch;
                        return origFetch(input, init).then(
                            resp => {
                                tracker.status = resp.status;
                                if (resp.ok) {
                                    resp.clone().arrayBuffer().then(
                                        () => { tracker.settled = true; },
                                        () => { tracker.settled = true; },
                                    );
                                } else {
                                    tracker.settled = true;
                                }
                                return resp;
                            },
                            err => {
                                tracker.rejected = true;
                                tracker.settled = true;
                                throw err;
                            },
                        );
                    }
                    return origFetch(input, init);
                };
            }""",
            target,
        )
        try:
            if abort:
                with page.expect_event(
                    "requestfailed",
                    predicate=lambda req: locale_path(req.url) == target,
                ):
                    start_locale(page, tag)
            else:
                with page.expect_response(
                    lambda resp: locale_path(resp.url) == target
                ) as failed_resp:
                    start_locale(page, tag)
                failed_resp.value.finished()
            page.wait_for_function(
                "() => window.__rclvFetchWait && window.__rclvFetchWait.seen && window.__rclvFetchWait.settled"
            )
            wait_state = page.evaluate(
                """() => ({
                    rejected: window.__rclvFetchWait.rejected,
                    status: window.__rclvFetchWait.status,
                })"""
            )
            assert wait_state["rejected"] is abort, wait_state
        finally:
            page.evaluate(
                """() => {
                    if (window.__rclvFetchWait && window.__rclvFetchWait.rawFetch) {
                        window.fetch = window.__rclvFetchWait.rawFetch;
                    }
                    delete window.__rclvFetchWait;
                }"""
            )
        flush_ui(page)
        expect_locale(page, "en")

    expect_failed_switch("pt-BR", lambda route: route.abort(), abort=True)
    expect_failed_switch(
        "pt-BR",
        lambda route: route.fulfill(status=500, content_type="text/plain", body="error"),
    )
    expect_failed_switch(
        "zh-Hans",
        lambda route: route.fulfill(status=200, content_type="application/json", body="{not-json"),
    )
    expect_failed_switch(
        "zh-Hans",
        lambda route: route.fulfill(status=200, content_type="application/json", body="[]"),
    )

    # Retrying after transient failure or invalid response succeeds cleanly.
    for tag in ("pt-BR", "zh-Hans"):
        target = f"/locales/{tag}.json"
        with page.expect_response(
            lambda resp, t=target: locale_path(resp.url) == t and resp.status == 200
        ) as resp_info:
            start_locale(page, tag)
        resp_info.value.finished()
        flush_ui(page)
        expect_locale(page, tag)

    # Cross-tab storage event triggers lazy loading for a previously unseen locale.
    with page.expect_response(
        lambda resp: locale_path(resp.url) == "/locales/zh-Hant.json" and resp.status == 200
    ) as zhhant_resp:
        dispatch_storage_locale(page, "zh-Hant")
    zhhant_resp.value.finished()
    flush_ui(page)
    expect_locale(page, "zh-Hant", check_storage=False)

    # Previously loaded winning locales reuse in-memory catalogs with no refetches.
    settled_count = len(locale_fetches)
    for tag in ("ja", "en", "pt-BR", "zh-Hans", "zh-Hant"):
        start_locale(page, tag)
        flush_ui(page)
        expect_locale(page, tag)
    assert len(locale_fetches) == settled_count, locale_fetches[settled_count:]

    # Selecting es always shows the genuine Spanish catalog, and repeats reuse memory.
    with page.expect_response(
        lambda resp: locale_path(resp.url) == "/locales/es.json" and resp.status == 200
    ) as es_resp:
        start_locale(page, "es")
    es_resp.value.finished()
    flush_ui(page)
    expect_locale(page, "es")
    after_es = len(locale_fetches)
    start_locale(page, "en")
    flush_ui(page)
    expect_locale(page, "en")
    start_locale(page, "es")
    flush_ui(page)
    expect_locale(page, "es")
    assert len(locale_fetches) == after_es, locale_fetches[after_es:]

    assert not errors, errors


if __name__ == "__main__":
    run(exercise, "locale loading")
