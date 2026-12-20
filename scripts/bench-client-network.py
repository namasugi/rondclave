#!/usr/bin/env python3
"""Local Chromium cold/warm network timing benchmark for native rclv /ui.

Usage:
    python3 scripts/bench-client-network.py [--rounds 3] [--output out.json]
"""

from __future__ import annotations

import argparse
import json
from pathlib import Path
import statistics
import sys
from typing import Any
from urllib.parse import urlsplit

sys.dont_write_bytecode = True
INITIAL_CWD = Path.cwd()
ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / "tests"))

from playwright.sync_api import sync_playwright  # noqa: E402
import e2e  # noqa: E402

VIEWPORT = {"width": 390, "height": 780}
LOCALE = "ja-JP"
RATES = (10, 50, 1)
PROBES = (
    "/client.wasm",
    "/locales/ja.json",
    "/access.js",
    "/app.js",
    "/theme.js",
    "/emoji.js",
    "/markdown.js",
)
REVAL_PROBES = PROBES[:2]
TIMEOUT_MS = 30000
READY_JS = (
    "(() => { function capture() { const el = document.getElementById('passkey-login');"
    " if (el && el.getClientRects().length && !el.disabled"
    " && getComputedStyle(el).visibility === 'visible') window.readyMs = performance.now();"
    " else requestAnimationFrame(capture); } requestAnimationFrame(capture); })()"
)
WAIT_JS = (
    "() => window.readyMs > 0 && performance.getEntriesByName('first-contentful-paint').length > 0"
)
EVAL_JS = (
    "() => ({ ready: window.readyMs,"
    " fcp: performance.getEntriesByName('first-contentful-paint')[0].startTime,"
    " resources: performance.getEntriesByType('resource').map(r => {"
    " const u = new URL(r.name, location.href);"
    " return [u.origin, u.protocol, u.pathname, r.initiatorType,"
    " r.encodedBodySize, r.transferSize, r.responseEnd, r.startTime]; }) })"
)


def verify_binary(path: Path) -> None:
    if path.is_symlink() or not path.is_file() or not (path.stat().st_mode & 0o111):
        raise RuntimeError(f"Missing or invalid release binary: {path}")


def verify_origin(origin: str) -> None:
    parts = urlsplit(origin)
    if (
        parts.scheme != "http"
        or parts.hostname not in ("127.0.0.1", "localhost")
        or parts.username is not None
        or parts.password is not None
        or parts.path
        or parts.query
        or parts.fragment
    ):
        raise RuntimeError(f"Refusing non-loopback HTTP origin: {parts.scheme}://{parts.hostname}")


def run_pair(pw: Any, origin: str, rate: int, round_num: int):
    target_url = f"{origin}/ui"
    with pw.chromium.launch() as browser:
        page = browser.new_page(
            locale=LOCALE,
            viewport=VIEWPORT,
            is_mobile=True,
            has_touch=True,
            ignore_https_errors=False,
        )
        status: dict[str, int] = {}
        paths: dict[str, str] = {}
        codes: dict[str, str] = {}
        errors: list[str] = []
        page.on("pageerror", lambda ex: errors.append(str(ex)[:116]))
        dev = page.context.new_cdp_session(page)
        dev.send("Network.enable")
        if rate:
            bps = 125000 * rate
            dev.send(
                "Network.emulateNetworkConditions",
                {
                    "offline": False,
                    "latency": 50,
                    "downloadThroughput": bps,
                    "uploadThroughput": bps,
                },
            )

        def on_response(msg: dict[str, Any]) -> None:
            parsed = urlsplit(msg["response"]["url"])
            if parsed.scheme in ("data", "blob", "about"):
                return
            resp_origin = f"{parsed.scheme}://{parsed.netloc}"
            if resp_origin != origin:
                errors.append(f"unexpected origin: {parsed.scheme}://{parsed.hostname}")
                return
            if parsed.path in PROBES:
                paths[msg["requestId"]] = parsed.path
                codes[parsed.path] = next(
                    (
                        v
                        for k, v in msg["response"]["headers"].items()
                        if k.lower() == "content-encoding"
                    ),
                    "identity",
                )

        def on_extra(msg: dict[str, Any]) -> None:
            status[msg["requestId"]] = msg["statusCode"]

        dev.on("Network.responseReceived", on_response)
        dev.on("Network.responseReceivedExtraInfo", on_extra)
        page.add_init_script(READY_JS)

        for cold in (True, False):
            status.clear()
            paths.clear()
            codes.clear()
            page.goto(target_url, wait_until="commit")
            page.wait_for_function(WAIT_JS, timeout=TIMEOUT_MS)
            assert not errors, errors
            page_parts = urlsplit(page.url)
            assert f"{page_parts.scheme}://{page_parts.netloc}" == origin, "unexpected page origin"
            assert page_parts.path == "/ui", f"unexpected page path: {page_parts.path}"
            info = page.evaluate(EVAL_JS)
            files = []
            for orig, proto, path, init, enc, xfer, end, start in info["resources"]:
                if proto in ("data:", "blob:") and init != "script":
                    continue
                assert orig == origin, f"unexpected resource origin: {orig}"
                if (
                    path.endswith(".wasm")
                    or path.startswith("/locales/")
                    or init == "script"
                    or path.endswith((".js", ".mjs"))
                ):
                    assert path in PROBES, f"unexpected JS/Wasm/locale resource: {path}"
                    files.append([path, enc, xfer, end, start])
            assert sorted(p for p, *_ in files) == sorted(PROBES), [p for p, *_ in files]
            assert [p for p, *_ in files if p.startswith("/locales/")] == ["/locales/ja.json"]
            statuses = {p: status.get(req_id) for req_id, p in paths.items()}
            assert set(statuses) == set(PROBES), statuses
            actual = sum(b for p, b, *_ in files if statuses[p] == 200)
            phase = "cold" if cold else "warm"
            print(
                rate,
                round_num,
                phase,
                round(info["fcp"]),
                round(info["ready"]),
                actual,
                [(p, statuses[p], codes[p]) for p in REVAL_PROBES],
                file=sys.stderr,
                flush=True,
            )
            assert all(
                statuses[p] == (200 if cold or p not in REVAL_PROBES else 304) for p in PROBES
            ), statuses
            assert all(codes[p] == "br" for p in PROBES), codes
            yield {
                "cold": cold,
                "rate": rate,
                "round": round_num,
                "received": actual,
                "status": statuses,
                "encoding": dict(codes),
                "ready": info["ready"],
                "fcp": info["fcp"],
                "files": files,
            }


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="Benchmark native /ui network timing.")
    parser.add_argument("--rounds", type=int, default=3)
    parser.add_argument("--output", type=str, default=None)
    args = parser.parse_args(argv)
    if args.rounds < 1:
        parser.error("--rounds must be >= 1")
    out_path = (
        (
            Path(args.output)
            if Path(args.output).is_absolute()
            else (INITIAL_CWD / args.output).resolve()
        )
        if args.output
        else None
    )
    bin_path = ROOT / "target" / "release" / "rclv"
    verify_binary(bin_path)
    e2e.BIN = bin_path.resolve()
    results: list[dict[str, Any]] = []
    if out_path is not None:
        out_path.parent.mkdir(parents=True, exist_ok=True)
    with e2e.server(False), sync_playwright() as pw:
        verify_origin(e2e.origin)
        for round_num in range(1, args.rounds + 1):
            for rate in RATES:
                for row in run_pair(pw, e2e.origin, rate, round_num):
                    results.append(row)
                    if out_path is not None:
                        out_path.write_text(json.dumps(results, indent=2) + "\n", encoding="utf-8")
    if out_path is None:
        sys.stdout.write(json.dumps(results, indent=2) + "\n")
    for rate, cold in sorted({(r["rate"], r["cold"]) for r in results}):
        sel = [r for r in results if r["rate"] == rate and r["cold"] == cold]
        medians = [
            round(statistics.median(r[k] for r in sel), 1) for k in ("fcp", "ready", "received")
        ]
        print("median", "native", rate, "cold" if cold else "warm", medians, file=sys.stderr)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
