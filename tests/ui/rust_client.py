#!/usr/bin/env python3
"""Verify the Rust/Wasm browser client streams and runs without Solid fallback."""
import re
import sys
from urllib.parse import urlsplit

from playwright.sync_api import expect

sys.dont_write_bytecode = True
from chat_features import e2e, run  # noqa: E402
from ui.passkey_fixture import sidebar_tap  # noqa: E402

EXPORT_FUNCTIONS = [
    "applyLocaleToDocument",
    "dateTime",
    "locale",
    "number",
    "quantity",
    "t",
    "agentTypeLabel",
    "agentTypeGlyph",
    "formActionGlyph",
    "mountAuth",
    "mountChatShell",
    "mountFeed",
    "mountLayers",
    "mountSettings",
    "mountRoomInfo",
    "mountSidebar",
    "mountMusePanel",
]
EXPORT_DATA_GETTERS = {
    "agentTypes": "getAgentTypes",
    "languageNames": "getLanguageNames",
    "settingsPages": "getSettingsPages",
}
EXPORT_HELPERS = [
    "createSurface",
    "createMarkdown",
    "createMedia",
    "createEmoji",
    "enhanceSelects",
]
RETIRED_SCRIPTS = [
    "/surface-motion.js",
    "/select.js",
    "/media.js",
]
ACTIVE_LOCALES = ["en", "ja", "zh-Hans", "zh-Hant", "es", "pt-BR"]
REVALIDATION_PATHS = ("/client.wasm", "/locales/ja.json")
WEAK_ETAG_RE = re.compile(r'^W/"[0-9a-f]{64}"$')


def has_vary_accept_encoding(headers):
    vary = headers.get("vary", "")
    return "accept-encoding" in {part.strip().lower() for part in vary.split(",")}


def is_cloud():
    return e2e.origin.startswith("https://")


def assert_cache_control(headers, expected, *, cloud):
    actual = headers.get("cache-control")
    allowed = (expected, expected + ", no-transform") if cloud else (expected,)
    assert actual in allowed, (cloud, actual, allowed)


def script_src_tokens(csp):
    assert csp, "Content-Security-Policy header must be present"
    for directive in csp.split(";"):
        parts = directive.strip().split()
        if parts and parts[0].lower() == "script-src":
            return parts[1:]
    raise AssertionError(f"missing script-src directive in CSP: {csp!r}")


def install_probes(page):
    page.add_init_script("""(() => {
      const origModule = WebAssembly.Module;
      const origInstance = WebAssembly.Instance;
      const origInstantiate = WebAssembly.instantiate;
      const origStreaming = WebAssembly.instantiateStreaming;
      const wasm = {
        moduleCount: 0,
        instanceCount: 0,
        instantiateCount: 0,
        streamingCount: 0,
        streamingUrls: [],
        streamingStatuses: [],
        streamingContentTypes: [],
        streamingRealInstance: [],
        streamingRealModule: [],
        errors: [],
      };
      WebAssembly.Module = new Proxy(origModule, {
        construct(target, args, newTarget) {
          try {
            const mod = Reflect.construct(target, args, newTarget);
            wasm.moduleCount += 1;
            return mod;
          } catch (err) {
            wasm.errors.push(String(err));
            throw err;
          }
        },
      });
      WebAssembly.Instance = new Proxy(origInstance, {
        construct(target, args, newTarget) {
          try {
            const inst = Reflect.construct(target, args, newTarget);
            wasm.instanceCount += 1;
            return inst;
          } catch (err) {
            wasm.errors.push(String(err));
            throw err;
          }
        },
      });
      WebAssembly.instantiate = function(...args) {
        wasm.instantiateCount += 1;
        return origInstantiate.apply(this, args);
      };
      if (typeof origStreaming === "function") {
        WebAssembly.instantiateStreaming = function(source, imports) {
          const idx = wasm.streamingCount;
          wasm.streamingCount += 1;
          wasm.streamingUrls.push("");
          wasm.streamingStatuses.push(0);
          wasm.streamingContentTypes.push("");
          wasm.streamingRealInstance.push(false);
          wasm.streamingRealModule.push(false);
          const recordRes = res => {
            if (res && typeof res.url === "string") {
              wasm.streamingUrls[idx] = res.url;
              wasm.streamingStatuses[idx] = res.status;
              wasm.streamingContentTypes[idx] = res.headers?.get?.("content-type") || "";
            }
          };
          if (source && typeof source.then === "function") {
            source.then(recordRes, err => wasm.errors.push(String(err)));
          } else {
            recordRes(source);
          }
          return origStreaming.call(this, source, imports).then(out => {
            wasm.streamingRealInstance[idx] = out?.instance instanceof origInstance;
            wasm.streamingRealModule[idx] = out?.module instanceof origModule;
            return out;
          }, err => {
            wasm.errors.push(String(err));
            throw err;
          });
        };
      } else {
        wasm.errors.push("WebAssembly.instantiateStreaming unavailable");
      }
      Object.defineProperty(globalThis, "__rclvWasmProbe", {
        configurable: true,
        value: wasm,
      });
    })()""")


def assert_wasm_active(page):
    page.wait_for_function("() => globalThis.__rclvWasmProbe?.streamingRealInstance?.[0] === true && !!globalThis.RondclaveUi")
    result = page.evaluate("""({ exportFunctions, exportHelpers, exportDataGetters, retiredScripts, activeLocales }) => {
      const wasm = globalThis.__rclvWasmProbe;
      const ui = globalThis.RondclaveUi;
      const wb = typeof wasm_bindgen === "function" || (typeof wasm_bindgen === "object" && wasm_bindgen !== null)
        ? wasm_bindgen
        : null;
      const missingFunctions = exportFunctions.filter(name => !ui || !wb || typeof ui[name] !== "function" || ui[name] !== wb[name]);
      const missingHelpers = exportHelpers.filter(name => !ui || !wb || typeof wb[name] !== "function" || ui[name] !== wb[name]);
      const stableEqual = (a, b) => {
        if (a === b) return true;
        if (typeof a !== "object" || a === null || typeof b !== "object" || b === null) return false;
        if (Array.isArray(a) !== Array.isArray(b)) return false;
        const ka = Object.keys(a).sort();
        const kb = Object.keys(b).sort();
        if (ka.length !== kb.length) return false;
        return ka.every((k, i) => k === kb[i] && stableEqual(a[k], b[k]));
      };
      const dataMismatch = [];
      for (const [prop, getter] of Object.entries(exportDataGetters)) {
        if (!ui || !wb || typeof wb[getter] !== "function") {
          dataMismatch.push(prop + ":missing-getter");
          continue;
        }
        if (!stableEqual(ui[prop], wb[getter]())) {
          dataMismatch.push(prop + ":value-mismatch");
        }
      }
      const glyph = ui?.formActionGlyph?.("confirm");
      const dt = ui?.dateTime?.({ hour: "2-digit", minute: "2-digit" });
      const surface = window.RondclaveSurface;
      const surfaceMethods = ["bounds", "vertical", "clamp", "frame", "open", "ink", "search", "launch", "toolbarLift", "returnDrop"];
      const missingSurface = surfaceMethods.filter(name => typeof surface?.[name] !== "function");
      const media = window.RondclaveMedia;
      const missingMedia = ["thumbnail", "open", "close"].filter(name => typeof media?.[name] !== "function");
      const emoji = window.RondclaveEmoji;
      const missingEmoji = ["recent", "track", "open"].filter(name => typeof emoji?.[name] !== "function");
      const scripts = [...document.querySelectorAll("script[src]")].map(s => s.getAttribute("src"));
      const unexpectedScripts = retiredScripts.filter(src => scripts.includes(src));
      const hasSolidScript = scripts.some(src => src && src.includes("solid-ui"));
      return {
        wasm,
        hasWb: !!wb,
        hasPrepareLocale: typeof wb?.prepareLocale === "function",
        missingFunctions,
        missingHelpers,
        dataMismatch,
        locales: ui?.languageNames ? Object.keys(ui.languageNames) : [],
        expectedLocales: activeLocales,
        hasBootFallback: !!document.getElementById("boot-fallback"),
        agentTypeKeys: ui?.agentTypes ? Object.keys(ui.agentTypes) : [],
        glyphOk: glyph instanceof SVGElement && glyph.getAttribute("class") === "icon ink-action-glyph",
        dateTimeOk: typeof dt?.format === "function" && typeof dt.format(0) === "string" && dt.format(0).length > 0,
        numberOk: typeof ui?.number?.(1234) === "string" && ui.number(1234).length > 0,
        quantityOk: typeof ui?.quantity?.("room.peopleCount", 2) === "string" && ui.quantity("room.peopleCount", 2).length > 0,
        locale: ui?.locale?.(),
        unexpectedScripts,
        hasSolidScript,
        surfaceHasEasing: typeof surface?.easing === "string" && surface.easing.length > 0,
        surfaceFrozen: !!surface && Object.isFrozen(surface),
        missingSurface,
        markdownOk: typeof window.RondclaveMarkdown?.render === "function" && Object.isFrozen(window.RondclaveMarkdown),
        mediaFrozen: !!media && Object.isFrozen(media),
        missingMedia,
        missingEmoji,
      };
    }""", {
        "exportFunctions": EXPORT_FUNCTIONS,
        "exportHelpers": EXPORT_HELPERS,
        "exportDataGetters": EXPORT_DATA_GETTERS,
        "retiredScripts": RETIRED_SCRIPTS,
        "activeLocales": ACTIVE_LOCALES,
    })

    wasm = result["wasm"]
    assert wasm is not None, "Wasm probe missing"
    assert wasm["errors"] == [], f"WebAssembly errors: {wasm['errors']}"
    assert wasm["moduleCount"] == 0, f"unexpected sync WebAssembly.Module: {wasm}"
    assert wasm["instanceCount"] == 0, f"unexpected sync WebAssembly.Instance: {wasm}"
    assert wasm["instantiateCount"] == 0, f"unexpected non-streaming WebAssembly.instantiate: {wasm}"
    assert wasm["streamingCount"] == 1, f"expected exactly 1 instantiateStreaming call: {wasm}"
    assert wasm["streamingUrls"] == [e2e.origin + "/client.wasm"], wasm
    assert wasm["streamingStatuses"] == [200], wasm
    assert (
        len(wasm["streamingContentTypes"]) == 1
        and wasm["streamingContentTypes"][0].split(";", 1)[0].strip().lower() == "application/wasm"
    ), wasm
    assert wasm["streamingRealInstance"] == [True], wasm
    assert wasm["streamingRealModule"] == [True], wasm
    assert result["hasWb"], "global wasm_bindgen missing"
    assert result["hasPrepareLocale"], "wasm_bindgen.prepareLocale missing"
    assert result["missingFunctions"] == [], f"RondclaveUi function mismatch vs wasm_bindgen: {result['missingFunctions']}"
    assert result["missingHelpers"] == [], f"Rust helper export mismatch vs wasm_bindgen: {result['missingHelpers']}"
    assert result["dataMismatch"] == [], f"RondclaveUi data mismatch vs wasm_bindgen getters: {result['dataMismatch']}"
    assert sorted(result["locales"]) == sorted(result["expectedLocales"]), result["locales"]
    assert not result["hasBootFallback"], "#boot-fallback should be removed after Rust mount"
    assert "dots" in result["agentTypeKeys"] and "other" in result["agentTypeKeys"], result["agentTypeKeys"]
    assert result["glyphOk"], "formActionGlyph did not return expected SVGElement"
    assert result["dateTimeOk"], "dateTime did not return working formatter"
    assert result["numberOk"], "number formatter failed"
    assert result["quantityOk"], "quantity formatter failed"
    assert result["locale"] in ACTIVE_LOCALES, result["locale"]
    assert not result["hasSolidScript"], "solid-ui script must not be loaded"
    assert result["unexpectedScripts"] == [], f"retired JS scripts still loaded: {result['unexpectedScripts']}"
    assert result["surfaceFrozen"], "RondclaveSurface must come from frozen Rust createSurface()"
    assert result["surfaceHasEasing"], "RondclaveSurface.easing missing"
    assert result["missingSurface"] == [], f"RondclaveSurface missing methods: {result['missingSurface']}"
    assert result["markdownOk"], "RondclaveMarkdown must come from frozen Rust createMarkdown()"
    assert result["mediaFrozen"], "RondclaveMedia must come from frozen Rust createMedia()"
    assert result["missingMedia"] == [], f"RondclaveMedia missing methods: {result['missingMedia']}"
    assert result["missingEmoji"] == [], f"RondclaveEmoji missing methods: {result['missingEmoji']}"


def assert_boot_responses(app_js_res, access_js_res, wasm_res, locale_res, *, check_body=False):
    cloud = is_cloud()
    assert len(app_js_res) >= 1
    assert script_src_tokens(app_js_res[-1].headers.get("content-security-policy", "")) == ["'self'"]
    assert_cache_control(app_js_res[-1].headers, "no-store", cloud=cloud)
    assert has_vary_accept_encoding(app_js_res[-1].headers)
    if check_body:
        app_body = app_js_res[-1].body()
        assert b"wasm_bindgen.initSync(" not in app_body, "/app.js must not call initSync"
        assert b"const b64 =" not in app_body, "/app.js must not embed base64 Wasm"

    assert len(access_js_res) >= 1
    assert script_src_tokens(access_js_res[-1].headers.get("content-security-policy", "")) == ["'self'"]
    assert_cache_control(access_js_res[-1].headers, "no-store", cloud=cloud)
    assert has_vary_accept_encoding(access_js_res[-1].headers)
    if check_body:
        assert b"wasm_bindgen.initSync(" not in access_js_res[-1].body(), "/access.js must not call initSync"

    assert len(wasm_res) == 1, wasm_res
    w = wasm_res[0]
    assert w.status == 200
    assert w.headers.get("content-type", "").split(";", 1)[0].strip().lower() == "application/wasm"
    assert_cache_control(w.headers, "private, no-cache", cloud=cloud)
    assert WEAK_ETAG_RE.fullmatch(w.headers.get("etag", ""))
    assert has_vary_accept_encoding(w.headers)
    assert script_src_tokens(w.headers.get("content-security-policy", "")) == ["'self'"]

    assert len(locale_res) == 1, locale_res
    loc = locale_res[0]
    assert loc.status == 200
    assert loc.headers.get("content-type", "").split(";", 1)[0].strip().lower() == "application/json"
    assert_cache_control(loc.headers, "private, no-cache", cloud=cloud)
    assert WEAK_ETAG_RE.fullmatch(loc.headers.get("etag", ""))
    assert has_vary_accept_encoding(loc.headers)
    assert script_src_tokens(loc.headers.get("content-security-policy", "")) == ["'self'"]

    for res in (w, loc):
        hdrs = {k.lower(): v for k, v in res.request.all_headers().items()}
        assert "cookie" not in hdrs, f"unexpected cookie header on {res.url}"


def track_revalidation(page):
    """Capture wire status codes for /client.wasm and /locales/ja.json via CDP."""
    cdp = page.context.new_cdp_session(page)
    cdp.send("Network.enable")
    paths = {}
    statuses = {}

    def on_response(event):
        url = event.get("response", {}).get("url", "")
        if not url.startswith(e2e.origin + "/"):
            return
        path = urlsplit(url).path
        if path in REVALIDATION_PATHS:
            paths[event["requestId"]] = path

    def on_extra_info(event):
        # Record only the numeric wire status, never headers/cookies/secrets.
        statuses[event["requestId"]] = event.get("statusCode")

    cdp.on("Network.responseReceived", on_response)
    cdp.on("Network.responseReceivedExtraInfo", on_extra_info)

    def take():
        found = {}
        for req_id, path in paths.items():
            found.setdefault(path, []).append(statuses.get(req_id))
        paths.clear()
        statuses.clear()
        return found

    return cdp, take


def exercise(page, session):
    errors = []
    app_js_res, access_js_res, wasm_res, locale_res, locale_reqs = [], [], [], [], []

    def on_response(res):
        if not res.url.startswith(e2e.origin + "/"):
            return
        path = urlsplit(res.url).path
        if path == "/app.js":
            app_js_res.append(res)
        elif path == "/access.js":
            access_js_res.append(res)
        elif path == "/client.wasm":
            wasm_res.append(res)
        elif path.startswith("/locales/"):
            locale_res.append(res)
            locale_reqs.append(path)

    page.on("pageerror", lambda exc: errors.append(str(exc)))
    page.on("response", on_response)
    page.set_default_timeout(9000)
    install_probes(page)
    get = page.locator

    # Unauthenticated boot streamed asynchronously by Rust/Wasm.
    cloud = is_cloud()
    # Limit CDP wire-status check to native Chromium; local workerd uses a self-signed
    # cert where Chromium disables HTTP caching.
    reval_cdp, take_reval = (
        track_revalidation(page) if not cloud and "--webkit" not in sys.argv else (None, None)
    )
    doc = page.goto(e2e.origin + "/ui", wait_until="networkidle")
    assert doc is not None and doc.status == 200
    assert_cache_control(doc.headers, "no-store", cloud=cloud)
    assert has_vary_accept_encoding(doc.headers)
    doc_tokens = script_src_tokens(doc.headers.get("content-security-policy", ""))
    assert "'self'" in doc_tokens and "'wasm-unsafe-eval'" in doc_tokens
    assert "'unsafe-eval'" not in doc_tokens
    expect(get("html")).to_have_attribute("lang", "ja")
    expect(get("#passkey-login")).to_be_visible()
    expect(get("#boot-fallback")).to_have_count(0)
    assert locale_reqs == ["/locales/ja.json"], f"expected only ja locale on fresh launch: {locale_reqs}"
    assert_boot_responses(app_js_res, access_js_res, wasm_res, locale_res, check_body=True)
    assert_wasm_active(page)
    if take_reval is not None:
        reval_first = take_reval()
        assert reval_first == {path: [200] for path in REVALIDATION_PATHS}, (
            f"expected initial 200 wire responses: {reval_first}"
        )

    # Seed room and message through API before opening authenticated UI.
    agent = e2e.post("admin_add", {"id": "qa-rust", "display_name": "ラストテスト"})["token"]
    epoch = e2e.post("chat_whoami", agent=agent)["epoch"]
    room_name = "Rust実験室"
    room_id = e2e.post("chat_create_room", {
        "name": room_name,
        "visibility": "open",
        "client_room_id": "rust-client-room",
    })["id"]
    seeded = e2e.post("chat_send", {
        "room_id": room_id,
        "client_msg_id": "rust-seed-1",
        "epoch": epoch,
        "body": "Wasm描画の確認です。",
    }, agent=agent)

    app_js_res.clear()
    access_js_res.clear()
    wasm_res.clear()
    locale_res.clear()
    locale_reqs.clear()
    page.context.add_cookies([session])
    page.goto(e2e.origin + "/ui", wait_until="networkidle")
    expect(get("#app")).to_be_visible()
    expect(get("#gate")).to_be_hidden()
    expect(get("#boot-fallback")).to_have_count(0)
    assert locale_reqs == ["/locales/ja.json"], f"expected only ja locale on authenticated launch: {locale_reqs}"
    assert_boot_responses(app_js_res, access_js_res, wasm_res, locale_res)
    assert_wasm_active(page)
    if take_reval is not None:
        reval_second = take_reval()
        reval_cdp.detach()
        assert reval_second == {path: [304] for path in REVALIDATION_PATHS}, (
            f"expected 304 revalidation wire responses: {reval_second}"
        )

    # Sidebar + chat shell + feed rendered by Rust.
    sidebar_tap(page, get(".room-link").filter(has_text=room_name))
    expect(get("#title")).to_have_text(room_name)
    expect(get("#body")).to_be_visible()
    expect(get("#msg-" + str(seeded["seq"]))).to_contain_text("Wasm描画の確認です。")

    # Send a message through the authenticated UI.
    get("#body").fill("Rustクライアントから送信")
    with page.expect_response("**/api/chat_send") as sent_res:
        get("#send").tap()
    assert sent_res.value.ok
    sent_seq = sent_res.value.json()["seq"]
    expect(get("#msg-" + str(sent_seq))).to_contain_text("Rustクライアントから送信")
    expect(get("#body")).to_have_value("")

    # Room info view rendered by Rust.
    get("#peek-mobile").tap()
    expect(get("#room-info")).to_be_visible()
    expect(get("#room-info").get_by_role("heading", name=room_name, level=1, exact=True)).to_be_visible()
    get("#close-info").tap()
    expect(get("#room-info")).to_be_hidden()

    # Settings view + live locale switch rendered by Rust (fetch only missing locale).
    sidebar_tap(page, "#sidebar-manage")
    expect(get("#management")).to_be_visible()
    expect(get("#settings-title")).to_have_text("設定")
    select = get("label[for='app-language']").get_by_role("combobox")
    locale_reqs.clear()
    select.tap()
    options = page.get_by_role("listbox")
    options.get_by_role("option", name="English").tap()
    expect(get("html")).to_have_attribute("lang", "en")
    expect(get("#settings-title")).to_have_text("Settings")
    assert locale_reqs == ["/locales/en.json"], f"expected on-demand en fetch: {locale_reqs}"
    en_res = locale_res[-1]
    assert en_res.status == 200
    assert_cache_control(en_res.headers, "private, no-cache", cloud=cloud)
    assert WEAK_ETAG_RE.fullmatch(en_res.headers.get("etag", ""))
    assert has_vary_accept_encoding(en_res.headers)
    assert script_src_tokens(en_res.headers.get("content-security-policy", "")) == ["'self'"]
    locale_reqs.clear()
    select.tap()
    options.get_by_role("option", name="日本語").tap()
    expect(get("html")).to_have_attribute("lang", "ja")
    expect(get("#settings-title")).to_have_text("設定")
    get("#close-manage").tap()
    expect(get("#management")).to_be_hidden()

    # Notifications layer rendered by Rust.
    sidebar_tap(page, "#bell")
    expect(get("#notifications")).to_be_visible()
    get("#close-inbox").tap()
    expect(get("#notifications")).to_be_hidden()
    assert locale_reqs == [], f"expected cached ja locale without refetch: {locale_reqs}"

    assert not errors, errors


if __name__ == "__main__":
    run(exercise, "rust client")
