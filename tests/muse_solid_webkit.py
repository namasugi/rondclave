#!/usr/bin/env python3
"""Exercise the hosted Rust/Wasm Muse screens in isolated workerd + mobile WebKit."""

import hashlib
from pathlib import Path
import sys
import tempfile
from urllib.parse import urlsplit
import uuid

from playwright.sync_api import expect, sync_playwright

sys.dont_write_bytecode = True
import e2e  # noqa: E402
from e2e import post  # noqa: E402
from muse_web_http import mkroom  # noqa: E402
from ui.passkey_fixture import owner_page, setup_owner  # noqa: E402


WASM_PROBE_SCRIPT = """(() => {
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
})()"""


def assert_wasm_streamed(page, origin):
    page.wait_for_function("() => globalThis.__rclvWasmProbe?.streamingRealInstance?.[0] === true")
    wasm = page.evaluate("() => globalThis.__rclvWasmProbe")
    assert wasm is not None, "Wasm probe missing"
    assert wasm["errors"] == [], f"WebAssembly errors: {wasm['errors']}"
    assert wasm["moduleCount"] == 0, f"unexpected sync WebAssembly.Module: {wasm}"
    assert wasm["instanceCount"] == 0, f"unexpected sync WebAssembly.Instance: {wasm}"
    assert wasm["instantiateCount"] == 0, f"unexpected non-streaming WebAssembly.instantiate: {wasm}"
    assert wasm["streamingCount"] == 1, f"expected exactly 1 instantiateStreaming call: {wasm}"
    assert wasm["streamingUrls"] == [origin + "/client.wasm"], wasm
    assert wasm["streamingStatuses"] == [200], wasm
    assert wasm["streamingContentTypes"][0].split(";", 1)[0].strip().lower() == "application/wasm", wasm
    assert wasm["streamingRealInstance"] == [True], wasm
    assert wasm["streamingRealModule"] == [True], wasm


def has_vary_accept_encoding(headers):
    vary = headers.get("vary", "")
    return "accept-encoding" in {part.strip().lower() for part in vary.split(",")}


def assert_cache_control(headers, expected, *, cloud):
    actual = headers.get("cache-control")
    allowed = (expected, expected + ", no-transform") if cloud else (expected,)
    assert actual in allowed, (cloud, actual, allowed)


def run():
    cfg = {
        "RCLV_MUSE_WEB": "1",
        "RCLV_MUSE_WEB_AGENT": "tulip",
        "RCLV_MUSE_SERVICE": "1",
        "RCLV_MUSE_REGULAR": "1",
        "RCLV_MUSE_REGULAR_AGENT": "tulip-regular",
    }
    setup, service = "/connectors/muse/setup", "/connectors/muse/service"
    regular_service = "/connectors/muse/regular/service"
    regular_setup = "/connectors/muse/regular/setup"
    with (tempfile.TemporaryDirectory(prefix="muse-solid-webkit-") as tmp,
          sync_playwright() as pw, owner_page(pw, True) as chromium,
          e2e.server(True, persist=Path(tmp), variables=cfg) as token):
        session = setup_owner(chromium, e2e.origin, token)
        e2e.use_session(session)
        post("admin_add", {"id":"tulip", "display_name":"Muse fixture"})
        post("admin_add", {"id":"tulip-regular", "display_name":"Ordinary Muse", "kind":"muse", "agent_type":"muse"})
        room = mkroom("web-kit-room")
        post("admin_grant", {"id":"tulip","room_id":room,"permission":"write"})
        post("admin_inbox", {"id":"tulip","enabled":True,"rooms":[room],"mode":"poll"})
        browser = pw.webkit.launch()
        try:
            context = browser.new_context(viewport={"width":390,"height":784}, is_mobile=True,
                                          has_touch=True, locale="ja-JP", ignore_https_errors=True)
            page = context.new_page()
            for path in (setup, service, regular_service, setup + ".js", service + ".js", regular_service + ".js"):
                assert page.request.get(e2e.origin + path).status == 401
            assert page.request.get(e2e.origin + regular_setup).status == 404
            context.add_cookies([session])
            # Verify the protected static bytes before opening either
            # integration page or generating any credential.
            shared_client = Path("cloud/build/client.js.txt").read_bytes()
            assert shared_client == Path("web/client-bindings.js").read_bytes()
            assert b"wasm_bindgen.initSync(" not in shared_client
            assert b"const b64 =" not in shared_client
            assert b"instantiateStreaming" in shared_client
            wasm_bytes = Path("web/client.wasm").read_bytes()
            expected_wasm_etag = f'W/"{hashlib.sha256(wasm_bytes).hexdigest()}"'
            wasm_res = page.request.get(e2e.origin + "/client.wasm")
            assert wasm_res.status == 200
            assert wasm_res.headers["content-type"].split(";", 1)[0].strip().lower() == "application/wasm"
            assert_cache_control(wasm_res.headers, "private, no-cache", cloud=e2e.origin.startswith("https://"))
            assert wasm_res.headers.get("etag") == expected_wasm_etag
            assert has_vary_accept_encoding(wasm_res.headers)
            assert "script-src 'self'" in wasm_res.headers["content-security-policy"]
            assert "wasm-unsafe-eval" not in wasm_res.headers["content-security-policy"]
            assert wasm_res.body() == wasm_bytes
            for route, name in ((setup, "setup"), (service, "service"), (regular_service, "service")):
                script = page.request.get(e2e.origin + route + ".js")
                assert script.status == 200
                assert script.headers["content-type"].startswith("text/javascript")
                assert script.headers["cache-control"] == "no-store"
                assert "script-src 'self'" in script.headers["content-security-policy"]
                assert "wasm-unsafe-eval" not in script.headers["content-security-policy"]
                expected = b"'use strict';\n" + shared_client + b"\n" + Path(f"web/muse-{name}.js").read_bytes()
                assert b"wasm_bindgen.initSync(" not in expected
                assert script.body() == expected
                style = page.request.get(e2e.origin + route + ".css")
                assert style.status == 200
                assert style.headers["cache-control"] == "no-store"
                assert "script-src 'self'" in style.headers["content-security-policy"]
                assert "wasm-unsafe-eval" not in style.headers["content-security-policy"]
            assert page.request.get(e2e.origin + regular_setup).status == 404
            regular_html = page.request.get(e2e.origin + regular_service)
            assert regular_html.status == 200
            assert regular_html.headers["cache-control"] == "no-store"
            regular_csp = regular_html.headers["content-security-policy"]
            assert "frame-ancestors 'none'" in regular_csp
            assert "default-src 'self'" in regular_csp
            assert "script-src 'self' 'wasm-unsafe-eval'" in regular_csp
            regular_body = regular_html.text()
            assert 'data-muse-connector="regular"' in regular_body
            assert 'href="/connectors/muse/regular/service.css"' in regular_body
            assert 'src="/connectors/muse/regular/service.js"' in regular_body
            assert 'href="/connectors/muse/regular/service"' in regular_body
            assert 'href="/select.css"' in regular_body
            assert 'id="asset-fallback"' in regular_body
            assert "/select.js" not in regular_body
            assert "/surface-motion.js" not in regular_body
            assert "/solid-muse-" not in regular_body
            assert "/solid-ui" not in regular_body
            assert "/locales/" not in regular_body
            errors, csp, locale_requests, wasm_responses = [], [], [], []
            page.on("pageerror", lambda error: errors.append(str(error)))
            page.on("request", lambda req: locale_requests.append(req.url) if "/locales/" in req.url else None)
            page.on("response", lambda res: wasm_responses.append(res)
                    if res.url.startswith(e2e.origin + "/") and urlsplit(res.url).path == "/client.wasm" else None)
            page.add_init_script(WASM_PROBE_SCRIPT)
            page.add_init_script("""document.addEventListener('securitypolicyviolation',
                e => window.csp.push(e.violatedDirective)); window.csp = [];
                Object.defineProperty(navigator, 'clipboard', {value: {writeText: async text => {
                  window.onlyLength = text.length;
                }}});""")

            # Check language selection actually happens on both protected pages.
            for language, setup_title, service_title in (
                ("en", "Connect Muse", "Muse integration"),
                ("ja", "Muse接続", "Muse連携"),
                ("zh-Hans", "连接 Muse", "Muse 集成"),
                ("zh-Hant", "連接 Muse", "Muse 整合"),
                ("es", "Conectar Muse", "Integración de Muse"),
                ("pt-BR", "Conectar Muse", "Integração do Muse"),
                ("it", "Connect Muse", "Muse integration"),
            ):
                for path, title in ((setup, setup_title), (service, service_title)):
                    response = page.goto(e2e.origin + path)
                    assert response.status == 200
                    assert response.headers["cache-control"] == "no-store"
                    html_csp = response.headers["content-security-policy"]
                    assert "frame-ancestors 'none'" in html_csp
                    assert "default-src 'self'" in html_csp
                    assert "script-src 'self' 'wasm-unsafe-eval'" in html_csp
                    if language == "en":
                        body = response.text()
                        assert 'href="/select.css"' in body
                        assert 'id="asset-fallback"' in body
                        assert "/select.js" not in body
                        assert "/surface-motion.js" not in body
                        assert "/solid-muse-" not in body
                        assert "/solid-ui" not in body
                        assert "/locales/" not in body
                    # Unsupported override behaves as system; explicitly model
                    # an unsupported device separately from the Japanese fixture.
                    if language == "it":
                        page.evaluate("""Object.defineProperty(navigator, 'languages', {value:['it-IT']});
                            localStorage.removeItem('rondclave.locale.v1');
                            dispatchEvent(new Event('languagechange'));""")
                    else:
                        page.evaluate("(lang) => localStorage.setItem('rondclave.locale.v1', lang)", language)
                        page.reload()
                    expect(page.locator("h1")).to_have_text(title)
                    expect(page.locator("html")).to_have_attribute("lang", "en" if language == "it" else language)
                    expect(page.locator("#issue" if path == setup else "#issue-key")).to_be_enabled()
                    assert_wasm_streamed(page, e2e.origin)
                    csp.extend(page.evaluate("window.csp"))

            page.evaluate("localStorage.setItem('rondclave.locale.v1', 'ja')")
            page.goto(e2e.origin + service)
            expect(page.locator("#issue-key")).to_be_enabled()
            assert_wasm_streamed(page, e2e.origin)
            response = page.locator("#issue-key")
            with page.expect_response("**/v2/owner/issue") as issued:
                response.click()
            assert issued.value.status == 200
            secret = issued.value.json()["key"]
            assert secret not in page.content()
            expect(page.locator("#copy-key")).to_be_enabled()
            page.locator("#copy-key").click()
            expect(page.locator("#copy-key")).to_be_hidden()
            assert page.evaluate("window.onlyLength") == len(secret)
            page.locator("#room").select_option(room)
            page.locator("#chat").fill("https://muse.ai/thread/" + str(uuid.uuid4()))
            expect(page.locator("#allow-reply")).to_be_enabled()
            with page.expect_response("**/v2/owner/bind") as binding:
                page.locator("#bind-room").click()
            assert binding.value.status == 200
            expect(page.locator("#room-count")).to_have_text("テーブル 1件")
            assert page.locator("#room-links").get_by_text("private-web-kit-room").is_visible()
            page.locator("#room").select_option("")
            page.get_by_role("button", name="private-web-kit-roomの権限を確認").click()
            expect(page.locator("#room + .rclv-select-trigger")).to_contain_text("private-web-kit-room")
            page.locator("#revoke-key").click()
            expect(page.locator("#confirm")).to_be_visible()
            with page.expect_response("**/v2/owner/revoke") as revoked:
                page.locator("#confirm-action").click()
            assert revoked.value.status == 200
            expect(page.locator("#room-count")).to_have_text("テーブル 0件")
            csp.extend(page.evaluate("window.csp"))

            # Exercise the separate legacy bundle and its native fallbacks.
            page.goto(e2e.origin + setup)
            expect(page.locator("#issue")).to_be_enabled()
            assert_wasm_streamed(page, e2e.origin)
            assert page.locator("#room").input_value() == "0"
            page.locator("#chat").fill("https://muse.ai/thread/" + str(uuid.uuid4()))
            page.locator("#expiry").select_option("3600")
            with page.expect_response("**/v1/owner/issue") as issued:
                page.locator("#issue").click()
            assert issued.value.status == 200
            assert issued.value.request.post_data_json["ttl_s"] == 3600
            older = issued.value.json()["key"]
            assert older not in page.content()
            expect(page.locator("#key")).to_be_visible()
            page.locator("#key").click()
            expect(page.locator("#key")).to_be_disabled()
            assert page.evaluate("window.onlyLength") == len(older)
            expect(page.locator("#issue")).to_have_text("キーを再発行")
            expect(page.locator("#issue")).to_be_enabled()
            page.evaluate("window.dispatchEvent(new Event('pagehide'))")
            expect(page.locator("#handoff")).to_be_hidden()
            csp.extend(page.evaluate("window.csp"))

            # Exercise the regular service page under WebKit as well.
            page.goto(e2e.origin + regular_service)
            expect(page.locator("h1")).to_have_text("Muse連携")
            expect(page.locator("#issue-key")).to_be_enabled()
            assert_wasm_streamed(page, e2e.origin)
            csp.extend(page.evaluate("window.csp"))

            assert locale_requests == [], f"Muse standalone pages must not fetch /locales/*: {locale_requests}"
            assert wasm_responses, "expected /client.wasm responses"
            for res in wasm_responses:
                assert res.status == 200
                assert res.headers.get("content-type", "").split(";", 1)[0].strip().lower() == "application/wasm"
                assert_cache_control(res.headers, "private, no-cache", cloud=e2e.origin.startswith("https://"))
                assert res.headers.get("etag") == expected_wasm_etag
                assert has_vary_accept_encoding(res.headers)
                assert "script-src 'self'" in res.headers.get("content-security-policy", "")
                assert "wasm-unsafe-eval" not in res.headers.get("content-security-policy", "")
            assert not csp, csp
            assert not errors, errors
        finally:
            browser.close()
    print("PASS: authenticated workerd + mobile WebKit · streamed Rust/Wasm Muse bundles · regular route · six locales/fallback · no /locales fetch · scope · key isolation")


if __name__ == "__main__":
    run()
