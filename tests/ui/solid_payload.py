#!/usr/bin/env python3
"""Verify composed client assets, raw Wasm, locale catalogs, and CSP on both backends."""
import base64
import gzip
import hashlib
import json
import re
import subprocess
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import e2e  # noqa: E402

ACTIVE_LOCALES = ("en", "ja", "zh-Hans", "zh-Hant", "es", "pt-BR")
DENIED_LOCALES = ("ko", "fr", "en-US", "unknown")
WEAK_ETAG_RE = re.compile(r'^W/"[0-9a-f]{64}"$')
ELIGIBLE_ASSETS = (
    ("/", "index.html", "text/html", False),
    ("/ui", "index.html", "text/html", False),
    ("/invite", "index.html", "text/html", False),
    ("/setup", "index.html", "text/html", False),
    ("/client.wasm", "client.wasm", "application/wasm", True),
    *(
        (f"/locales/{tag}.json", f"locale-{tag}.json", "application/json", True)
        for tag in ACTIVE_LOCALES
    ),
    ("/app.js", "app.js", "text/javascript", False),
    ("/access.js", "access.js", "text/javascript", False),
    ("/markdown.js", "markdown.js", "text/javascript", False),
    ("/emoji.js", "emoji.js", "text/javascript", False),
    ("/theme.js", "theme.js", "text/javascript", False),
    ("/style.css", "style.css", "text/css", False),
    ("/media.css", "media.css", "text/css", False),
    ("/select.css", "select.css", "text/css", False),
    ("/ink-icons.svg", "ink-icons.svg", "image/svg+xml", False),
    ("/logo.svg", "logo.svg", "image/svg+xml", False),
    ("/emoji-search-18.v2.json", "emoji-search-18.v2.json", "application/json", False),
)
IDENTITY_ACCEPT_ENCODINGS = (
    "",
    "gzip, deflate",
    "identity",
    "br;q=0",
    "br;q=0.",
    "br;q=0,br",
    "BR; Q=0.000",
    "*, br;q=0",
    "br;q=0, *",
    "br;q=0.5, identity;q=0.8",
    "*;q=0.5, identity;q=0.8",
    "br;q=1.2",
    "br;q=0.1234",
    "br;q=abc",
)
BROTLI_ACCEPT_ENCODINGS = (
    "BR",
    "gzip, Br ; q=0.5 , deflate",
    "*",
    "gzip, *;q=0.5",
    "br;q=0.8, identity;q=0.8",
    "br;q=0.001, *;q=0",
    "br;q=1.",
    "br;q=1.000",
    "gzip;q=1, br;q=0.25",
    "identity;q=0, br;q=0.2",
)
NOT_ACCEPTABLE_ACCEPT_ENCODINGS = (
    "*;q=0",
    "identity;q=0, br;q=0",
)


def script_src_tokens(csp):
    assert csp, "Content-Security-Policy header must be present"
    for directive in csp.split(";"):
        parts = directive.strip().split()
        if parts and parts[0].lower() == "script-src":
            return parts[1:]
    raise AssertionError(f"missing script-src directive in CSP: {csp!r}")


def assert_csp(cloud, path, csp, *, is_html=False):
    tokens = script_src_tokens(csp)
    if is_html:
        assert "'self'" in tokens, (cloud, path, csp)
        assert "'wasm-unsafe-eval'" in tokens, (cloud, path, csp)
        assert "'unsafe-eval'" not in tokens, (cloud, path, csp)
    else:
        assert tokens == ["'self'"], (cloud, path, csp)


def mime_type(content_type):
    return content_type.split(";", 1)[0].strip().lower()


def header_value(headers, name):
    values = headers.get_all(name)
    return ", ".join(values) if values else ""


def has_vary_accept_encoding(vary):
    return "accept-encoding" in {part.strip().lower() for part in vary.split(",")}


def weak_etag(raw_body):
    return f'W/"{hashlib.sha256(raw_body).hexdigest()}"'


def brotli_decompress_batch(blobs):
    if not blobs:
        return []
    script = (
        "const fs=require('node:fs'),zlib=require('node:zlib');"
        "const items=JSON.parse(fs.readFileSync(0,'utf8'));"
        "process.stdout.write(JSON.stringify("
        "items.map(b=>zlib.brotliDecompressSync(Buffer.from(b,'base64')).toString('base64'))"
        "));"
    )
    payload = json.dumps([base64.b64encode(b).decode("ascii") for b in blobs])
    proc = subprocess.run(
        ["node", "-e", script],
        input=payload,
        text=True,
        capture_output=True,
        check=True,
    )
    return [base64.b64decode(item) for item in json.loads(proc.stdout)]


def fetch(conn, path, headers=None, method="GET", body=None, *, expect_http11=False):
    if headers and any(k.lower() == "accept-encoding" for k in headers):
        conn.request(method, path, body=body, headers=headers)
    else:
        payload_bytes = body.encode("utf-8") if isinstance(body, str) else body
        conn.putrequest(method, path, skip_accept_encoding=True)
        if payload_bytes is not None:
            conn.putheader("Content-Length", str(len(payload_bytes)))
        for key, value in (headers or {}).items():
            conn.putheader(key, value)
        conn.endheaders(payload_bytes)
    response = conn.getresponse()
    if expect_http11:
        assert response.version == 11, (path, response.version)
    payload = response.read()
    return response.status, response.headers, payload


def assert_native_cacheable_framing(path, headers, expected_length):
    assert header_value(headers, "Connection").lower() == "close", (path, headers.get("Connection"))
    assert not headers.get_all("Transfer-Encoding"), (path, headers.get_all("Transfer-Encoding"))
    assert header_value(headers, "Content-Length") == str(expected_length), (
        path, headers.get("Content-Length"), expected_length,
    )


def assert_eligible_headers(cloud, path, headers, *, expected_mime, cacheable, is_html, expected_encoding, expected_etag=None):
    assert mime_type(header_value(headers, "Content-Type")) == expected_mime, (cloud, path, headers.get("Content-Type"))
    assert header_value(headers, "Content-Encoding") == expected_encoding, (cloud, path, headers.get("Content-Encoding"))
    assert has_vary_accept_encoding(header_value(headers, "Vary")), (cloud, path, headers.get("Vary"))
    expected_cache = "private, no-cache" if cacheable else "no-store"
    if cloud and expected_encoding == "br":
        # Worker appends no-transform on pre-encoded br responses only.
        expected_cache += ", no-transform"
    assert header_value(headers, "Cache-Control") == expected_cache, (cloud, path, headers.get("Cache-Control"))
    assert_csp(cloud, path, header_value(headers, "Content-Security-Policy"), is_html=is_html)
    etag = header_value(headers, "ETag")
    if cacheable:
        assert WEAK_ETAG_RE.fullmatch(etag), (cloud, path, etag)
        if expected_etag is not None:
            assert etag == expected_etag, (cloud, path, etag, expected_etag)
    else:
        assert not etag, (cloud, path, etag)
    return etag


def assert_not_modified(cloud, path, headers, payload, expected_etag, *, br_requested=False):
    assert payload == b"", (cloud, path, len(payload))
    content_encoding = header_value(headers, "Content-Encoding")
    if cloud and br_requested:
        # Local Wrangler Miniflare may add Content-Encoding: br even to an empty 304.
        assert content_encoding in ("", "br"), (cloud, path, content_encoding)
    else:
        assert not content_encoding, (cloud, path, content_encoding)
    assert has_vary_accept_encoding(header_value(headers, "Vary")), (cloud, path, headers.get("Vary"))
    expected_cache = "private, no-cache, no-transform" if (cloud and br_requested) else "private, no-cache"
    assert header_value(headers, "Cache-Control") == expected_cache, (cloud, path, headers.get("Cache-Control"))
    assert header_value(headers, "ETag") == expected_etag, (cloud, path, headers.get("ETag"), expected_etag)
    assert_csp(cloud, path, header_value(headers, "Content-Security-Policy"))


def assert_not_acceptable(cloud, path, headers, payload):
    assert payload == b"", (cloud, path, len(payload))
    assert not header_value(headers, "Content-Encoding"), (cloud, path, headers.get("Content-Encoding"))
    assert has_vary_accept_encoding(header_value(headers, "Vary")), (cloud, path, headers.get("Vary"))
    assert header_value(headers, "Cache-Control") == "no-store", (cloud, path, headers.get("Cache-Control"))
    assert not header_value(headers, "ETag"), (cloud, path, headers.get("ETag"))


def served_assets(cloud):
    with e2e.server(cloud):
        conn = e2e.fixture_connection(20)
        raw_by_path = {}
        br_len_by_path = {}
        etag_by_path = {}
        br_checks = []
        try:
            for path, name, expected_mime, cacheable in ELIGIBLE_ASSETS:
                is_html = name == "index.html"
                status, headers, raw_body = fetch(conn, path, expect_http11=not cloud and cacheable)
                assert status == 200, (cloud, path, status)
                expected_etag = weak_etag(raw_body) if cacheable else None
                etag = assert_eligible_headers(
                    cloud, path, headers,
                    expected_mime=expected_mime, cacheable=cacheable, is_html=is_html,
                    expected_encoding="", expected_etag=expected_etag,
                )
                raw_by_path[path] = raw_body
                if cacheable:
                    etag_by_path[path] = etag
                    if not cloud:
                        assert_native_cacheable_framing(path, headers, len(raw_body))

                status, headers, br_body = fetch(
                    conn, path, headers={"Accept-Encoding": "br"},
                    expect_http11=not cloud and cacheable,
                )
                assert status == 200, (cloud, path, "br", status)
                assert_eligible_headers(
                    cloud, path, headers,
                    expected_mime=expected_mime, cacheable=cacheable, is_html=is_html,
                    expected_encoding="br", expected_etag=expected_etag,
                )
                if cacheable:
                    br_len_by_path[path] = len(br_body)
                    if not cloud:
                        assert_native_cacheable_framing(path, headers, br_len_by_path[path])
                br_checks.append((path, br_body))

            for alias in ("/ui", "/invite", "/setup"):
                assert raw_by_path[alias] == raw_by_path["/"], (cloud, alias)

            if not cloud:
                # Constrain the q/406 matrix to native; local Wrangler Miniflare's outer
                # ensureAcceptableEncoding wrapper reorders/re-encodes responses and maps
                # some rejected encodings (e.g. *;q=0) to 415. The Worker matrix is tested directly in Node.
                for path in ("/client.wasm", "/locales/ja.json", "/style.css"):
                    for value in NOT_ACCEPTABLE_ACCEPT_ENCODINGS:
                        status, headers, payload = fetch(conn, path, headers={"Accept-Encoding": value})
                        assert status == 406, (cloud, path, value, status)
                        assert_not_acceptable(cloud, path, headers, payload)

                # Run the full q-parameter matrix on a small locale to avoid redundant multi-MB transfers.
                sample_path = "/locales/ja.json"
                sample_etag = etag_by_path[sample_path]
                for value in IDENTITY_ACCEPT_ENCODINGS:
                    status, headers, payload = fetch(
                        conn, sample_path, headers={"Accept-Encoding": value}, expect_http11=True,
                    )
                    assert status == 200, (cloud, sample_path, value, status)
                    assert_eligible_headers(
                        cloud, sample_path, headers,
                        expected_mime="application/json", cacheable=True, is_html=False,
                        expected_encoding="", expected_etag=sample_etag,
                    )
                    assert_native_cacheable_framing(sample_path, headers, len(raw_by_path[sample_path]))
                    assert payload == raw_by_path[sample_path], (cloud, sample_path, value)
                for value in BROTLI_ACCEPT_ENCODINGS:
                    status, headers, payload = fetch(
                        conn, sample_path, headers={"Accept-Encoding": value}, expect_http11=True,
                    )
                    assert status == 200, (cloud, sample_path, value, status)
                    assert_eligible_headers(
                        cloud, sample_path, headers,
                        expected_mime="application/json", cacheable=True, is_html=False,
                        expected_encoding="br", expected_etag=sample_etag,
                    )
                    assert_native_cacheable_framing(sample_path, headers, br_len_by_path[sample_path])
                    br_checks.append((sample_path, payload))
            else:
                # Local Wrangler dev may re-encode even a Worker br response to gzip for mixed browser headers.
                status, headers, payload = fetch(
                    conn, "/client.wasm", headers={"Accept-Encoding": "gzip, deflate, br, zstd"},
                )
                assert status == 200, (cloud, "/client.wasm", "mixed-ae", status)
                assert mime_type(header_value(headers, "Content-Type")) == "application/wasm", (
                    cloud, "/client.wasm", headers.get("Content-Type"),
                )
                assert has_vary_accept_encoding(header_value(headers, "Vary")), (
                    cloud, "/client.wasm", headers.get("Vary"),
                )
                assert header_value(headers, "Cache-Control") == "private, no-cache, no-transform", (
                    cloud, "/client.wasm", headers.get("Cache-Control"),
                )
                assert header_value(headers, "ETag") == etag_by_path["/client.wasm"], (
                    cloud, "/client.wasm", headers.get("ETag"), etag_by_path["/client.wasm"],
                )
                assert_csp(cloud, "/client.wasm", header_value(headers, "Content-Security-Policy"))
                encoding = header_value(headers, "Content-Encoding").lower()
                if encoding == "gzip":
                    assert gzip.decompress(payload) == raw_by_path["/client.wasm"], (
                        cloud, "/client.wasm", "mixed-ae gzip decoded bytes mismatch raw identity body",
                    )
                elif encoding == "br":
                    br_checks.append(("/client.wasm", payload))
                else:
                    raise AssertionError((cloud, "/client.wasm", "mixed-ae unexpected Content-Encoding", encoding))

            stale_etag = 'W/"' + ("0" * 64) + '"'
            for path, etag in etag_by_path.items():
                expected_mime = "application/wasm" if path == "/client.wasm" else "application/json"
                strong_etag = etag[2:]
                inm_matches = (
                    (etag, {"Accept-Encoding": "br"}),
                    (etag, None),
                    (strong_etag, {"Accept-Encoding": "br"}),
                    ("*", {"Accept-Encoding": "br"}),
                    (f"{stale_etag}, {etag}", {"Accept-Encoding": "br"}),
                    (f"{stale_etag}, {strong_etag}", None),
                ) if path in ("/client.wasm", "/locales/ja.json") else (
                    (etag, {"Accept-Encoding": "br"}),
                )
                for inm, extra in inm_matches:
                    req_headers = {"If-None-Match": inm, **(extra or {})}
                    status, headers, payload = fetch(
                        conn, path, headers=req_headers, expect_http11=not cloud,
                    )
                    assert status == 304, (cloud, path, req_headers, status)
                    br_requested = bool(extra and extra.get("Accept-Encoding") == "br")
                    assert_not_modified(cloud, path, headers, payload, etag, br_requested=br_requested)
                    if not cloud:
                        expected_length = br_len_by_path[path] if br_requested else len(raw_by_path[path])
                        assert_native_cacheable_framing(path, headers, expected_length)

                status, headers, payload = fetch(
                    conn, path, headers={"If-None-Match": stale_etag, "Accept-Encoding": "br"},
                    expect_http11=not cloud,
                )
                assert status == 200, (cloud, path, "stale-br", status)
                assert_eligible_headers(
                    cloud, path, headers,
                    expected_mime=expected_mime, cacheable=True, is_html=False,
                    expected_encoding="br", expected_etag=etag,
                )
                if not cloud:
                    assert_native_cacheable_framing(path, headers, br_len_by_path[path])
                br_checks.append((path, payload))

                if path in ("/client.wasm", "/locales/ja.json"):
                    status, headers, payload = fetch(
                        conn, path, headers={"If-None-Match": stale_etag},
                        expect_http11=not cloud,
                    )
                    assert status == 200, (cloud, path, "stale-identity", status)
                    assert_eligible_headers(
                        cloud, path, headers,
                        expected_mime=expected_mime, cacheable=True, is_html=False,
                        expected_encoding="", expected_etag=etag,
                    )
                    if not cloud:
                        assert_native_cacheable_framing(path, headers, len(raw_by_path[path]))
                    assert payload == raw_by_path[path], (cloud, path, "stale-identity")

            # On cloud, request identity for ineligible assets/404s/API so local Wrangler does not
            # auto-encode them; direct Worker tests verify no encoding on ineligible routes with br.
            ineligible_headers = None if cloud else {"Accept-Encoding": "br"}
            status, headers, motion = fetch(conn, "/surface-motion.js", headers=ineligible_headers)
            assert status == 200, (cloud, "/surface-motion.js", status)
            assert header_value(headers, "Content-Type").startswith("text/javascript"), (cloud, "/surface-motion.js", headers.get("Content-Type"))
            assert header_value(headers, "Cache-Control") == "no-store", (cloud, "/surface-motion.js", headers.get("Cache-Control"))
            assert not header_value(headers, "Content-Encoding"), (cloud, "/surface-motion.js", headers.get("Content-Encoding"))
            assert_csp(cloud, "/surface-motion.js", header_value(headers, "Content-Security-Policy"))

            for path in (
                *(f"/locales/{tag}.json" for tag in DENIED_LOCALES),
                "/nonexistent-csp-check",
                "/br/manifest.json",
                "/br/client.wasm.br",
            ):
                status, headers, _ = fetch(conn, path, headers=ineligible_headers)
                assert status == 404, (cloud, path, status)
                assert header_value(headers, "Cache-Control") == "no-store", (cloud, path, headers.get("Cache-Control"))
                assert not header_value(headers, "Content-Encoding"), (cloud, path, headers.get("Content-Encoding"))
                assert_csp(cloud, path, header_value(headers, "Content-Security-Policy"))

            status, headers, _ = fetch(
                conn,
                "/api/chat_whoami",
                headers={
                    "Content-Type": "application/json",
                    "Origin": e2e.origin,
                    **(ineligible_headers or {}),
                },
                method="POST",
                body=b"{}",
            )
            assert status == 401, (cloud, "/api/chat_whoami", status)
            assert header_value(headers, "Cache-Control") == "no-store", (cloud, "/api/chat_whoami", headers.get("Cache-Control"))
            assert not header_value(headers, "Content-Encoding"), (cloud, "/api/chat_whoami", headers.get("Content-Encoding"))
        finally:
            conn.close()

        decoded = brotli_decompress_batch([blob for _, blob in br_checks])
        for (path, _), dec in zip(br_checks, decoded):
            assert dec == raw_by_path[path], (cloud, path, "br decoded bytes mismatch raw identity body")

        body = raw_by_path["/app.js"]
        match = re.match(br"'use strict';\nconst runningAppRelease = (.+);\n", body)
        assert match, "the update controller's release stamp must be present"
        release = json.loads(match[1])
        assert re.fullmatch(r"\d+\.\d+\.\d+[A-Za-z0-9.+-]{0,38}", release["version"])
        assert re.fullmatch("[0-9a-f]{64}", release["build"])
        locales = {tag: raw_by_path[f"/locales/{tag}.json"] for tag in ACTIVE_LOCALES}
        return body[match.end():], raw_by_path["/access.js"], motion, raw_by_path["/client.wasm"], locales


if __name__ == "__main__":
    client_bindings = Path("web/client-bindings.js").read_bytes()
    app_js = Path("web/app.js").read_bytes()
    wasm_bytes = Path("web/client.wasm").read_bytes()
    assert b"wasm_bindgen.initSync(" not in client_bindings, "web/client-bindings.js must not call initSync"
    assert b"const b64 =" not in client_bindings, "web/client-bindings.js must not embed base64 Wasm"
    assert b"instantiateStreaming" in client_bindings, "web/client-bindings.js must support streaming instantiation"
    assert b"wasm_bindgen" in client_bindings, "web/client-bindings.js must define wasm_bindgen"
    assert b"wasm_bindgen.initSync(" not in app_js, "web/app.js must not call initSync"
    assert b"prepareLocale" in app_js, "web/app.js must call prepareLocale during async bootstrap"
    assert wasm_bytes[:4] == b"\x00asm" and len(wasm_bytes) > 1024, "web/client.wasm must be a valid Wasm module"

    expected_app = client_bindings + b"\n" + app_js
    expected_access = (b"'use strict';\n" + Path("web/locale-boot.js").read_bytes() + b"\n" +
                       Path("web/access.js").read_bytes())
    assert b"wasm_bindgen.initSync(" not in expected_access, "access bundle must not call initSync"
    expected_motion = Path("web/surface-motion.js").read_bytes()
    expected_locales = {}
    for tag in ACTIVE_LOCALES:
        raw = Path(f"web/locales/{tag}.json").read_bytes()
        parsed = json.loads(raw.decode("utf-8"))
        assert isinstance(parsed, dict) and parsed, f"web/locales/{tag}.json must be a non-empty JSON object"
        assert all(isinstance(k, str) and k and isinstance(v, str) for k, v in parsed.items()), (
            f"web/locales/{tag}.json must map string keys to string values"
        )
        expected_locales[tag] = raw

    expected = (expected_app, expected_access, expected_motion, wasm_bytes, expected_locales)
    assert served_assets(False) == expected
    assert served_assets(True) == expected
    print(
        "native + Workerd: identical /app.js, /access.js, /surface-motion.js, /client.wasm and 6 /locales/*.json payloads with br/Vary/ETag/304/cache policy and CSP ·",
        hashlib.sha256(expected_app).hexdigest(),
        hashlib.sha256(expected_access).hexdigest(),
        hashlib.sha256(expected_motion).hexdigest(),
        hashlib.sha256(wasm_bytes).hexdigest(),
    )
