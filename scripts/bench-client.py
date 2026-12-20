#!/usr/bin/env python3
"""Headless Playwright benchmark for the Rust/Wasm rclv client.

Usage:
    python3 scripts/bench-client.py [--engine chromium-default|chromium|webkit] [--rounds 5] [--output out.json]
"""

from __future__ import annotations

import argparse
from contextlib import closing
import hashlib
import json
import math
from pathlib import Path
import re
import shutil
import statistics
import subprocess
import sys
import tempfile
from typing import Any
from urllib.parse import urlsplit

sys.dont_write_bytecode = True
INITIAL_CWD = Path.cwd()
ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / "tests"))

from playwright.sync_api import expect, sync_playwright  # noqa: E402
from ui.chat_features import chromium, e2e, owner_page, setup_owner  # noqa: E402

VIEWPORT = {"width": 390, "height": 780}
LOCALE = "ja-JP"
EXPECTED_DOC_LANG = "ja"
WASM_PATH = "/client.wasm"
LOCALE_PATH = "/locales/ja.json"
ROOM_NAME = "計測室"
ROOM_ID = "bench-room"
AGENT_ID = "bench-agent"
AGENT_NAME = "ベンチAI"
SEED_COUNT = 30
ANIM_MS = 800
MD_WARMUP = 10
MD_CALLS = 200
MD_REPEATS = 4
TIMEOUT_MS = 10000
WASM_MAGIC = b"\x00asm\x01\x00\x00\x00"
BENCH_URL = "https://docs.example.invalid/bench-guide"
LAST_MARKER = "BENCH-LAST-30"
LAST_HEADING = "ベンチ最終確認 / Final Check"
LAST_STRONG = "確認ポイント"
LAST_LINK_TEXT = "参照ガイド"
LAST_BODY = f"## {LAST_HEADING}\n\n**{LAST_STRONG}** `{LAST_MARKER}` — [{LAST_LINK_TEXT}]({BENCH_URL})"
QUERY_RE = re.compile(r"\?[^\s\"'<>#]+")

NODE_COMPRESS_JS = (
    "const crypto = require('node:crypto');"
    "const fs = require('node:fs');"
    "const zlib = require('node:zlib');"
    "const args = process.argv.slice(1);"
    "const out = {};"
    "for (let i = 0; i < args.length; i += 2) {"
    "  const rawPath = args[i];"
    "  const brPath = args[i + 1];"
    "  const b = fs.readFileSync(rawPath);"
    "  const br = fs.readFileSync(brPath);"
    "  const dec = zlib.brotliDecompressSync(br);"
    "  const rawSha = crypto.createHash('sha256').update(b).digest('hex');"
    "  const decSha = crypto.createHash('sha256').update(dec).digest('hex');"
    "  if (dec.length !== b.length || decSha !== rawSha) {"
    "    throw new Error('brotli decompression mismatch for ' + rawPath);"
    "  }"
    "  out[rawPath] = {"
    "    raw: b.length,"
    "    gzip9: zlib.gzipSync(b, { level: 9 }).length,"
    "    brotli11: zlib.brotliCompressSync(b, { params: { [zlib.constants.BROTLI_PARAM_QUALITY]: 11 } }).length,"
    "  };"
    "}"
    "process.stdout.write(JSON.stringify(out));"
)

# Installed before navigation; samples in-browser performance.now() and intercepts all Wasm APIs.
INIT_JS = r"""(() => {
  const cfg = globalThis.__rclvBenchConfig || {};
  const wasm = {
    modules: 0,
    instances: 0,
    compiles: 0,
    instantiates: 0,
    compileStreaming: 0,
    instantiateStreaming: 0,
    streamingResolved: 0,
    maxBytes: 0,
    streamPaths: [],
    errors: [],
  };
  const noteBytes = x => {
    const n = x?.byteLength ?? x?.buffer?.byteLength ?? 0;
    if (typeof n === "number" && n > wasm.maxBytes) wasm.maxBytes = n;
  };
  const notePath = u => {
    try {
      const p = new URL(String(u || ""), location.href).pathname;
      if (p) wasm.streamPaths.push(p);
    } catch {}
  };
  const watchStream = s => {
    if (typeof s?.url === "string") {
      notePath(s.url);
      return Promise.resolve();
    }
    if (typeof s?.then === "function") {
      return Promise.resolve(s).then(
        r => {
          if (r?.url) notePath(r.url);
        },
        () => {},
      );
    }
    return Promise.resolve();
  };
  if (typeof WebAssembly === "object" && WebAssembly) {
    // Wrap constructors (sync initSync / inline Wasm) and async compile/instantiate APIs.
    for (const [cls, key] of [["Module", "modules"], ["Instance", "instances"]]) {
      WebAssembly[cls] = new Proxy(WebAssembly[cls], {
        construct(target, args, newTarget) {
          if (cls === "Module") noteBytes(args[0]);
          try {
            const res = Reflect.construct(target, args, newTarget);
            wasm[key]++;
            return res;
          } catch (err) {
            wasm.errors.push(String(err).slice(0, 160));
            throw err;
          }
        },
      });
    }
    const methods = [
      ["compile", "compiles", false],
      ["instantiate", "instantiates", false],
      ["compileStreaming", "compileStreaming", true],
      ["instantiateStreaming", "instantiateStreaming", true],
    ];
    for (const [name, key, isStream] of methods) {
      if (typeof WebAssembly[name] !== "function") continue;
      const orig = WebAssembly[name].bind(WebAssembly);
      WebAssembly[name] = function (src, imports) {
        const watched = isStream ? watchStream(src) : null;
        if (!isStream) noteBytes(src);
        wasm[key]++;
        const pending = imports === undefined ? orig(src) : orig(src, imports);
        return pending.then(
          async res => {
            if (watched) await watched;
            if (name === "instantiateStreaming" && res?.instance instanceof WebAssembly.Instance) {
              wasm.streamingResolved++;
            }
            return res;
          },
          err => {
            wasm.errors.push(String(err).slice(0, 160));
            throw err;
          },
        );
      };
    }
  }

  const isVis = (el, inView) => {
    if (!el?.isConnected) return false;
    for (let c = el; c?.nodeType === 1; c = c.parentElement) {
      const s = getComputedStyle(c);
      if (c.hidden || s.display === "none" || s.visibility === "hidden" || Number(s.opacity) === 0) {
        return false;
      }
    }
    const r = el.getBoundingClientRect();
    return (
      r.width > 0 &&
      r.height > 0 &&
      (!inView || (r.bottom > 0 && r.top < innerHeight && r.right > 0 && r.left < innerWidth))
    );
  };

  const waitUntil = pred => new Promise(resolve => {
    let done = false;
    let raf = 0;
    const obs = new MutationObserver(() => {
      if (!done && !raf) raf = requestAnimationFrame(tick);
    });
    const tick = () => {
      raf = 0;
      if (done) return;
      let ok = false;
      try {
        ok = pred();
      } catch {}
      if (ok) {
        done = true;
        obs.disconnect();
        resolve(performance.now());
      } else {
        raf = requestAnimationFrame(tick);
      }
    };
    obs.observe(document, {
      childList: true,
      subtree: true,
      attributes: true,
      attributeFilter: ["hidden", "class", "style", "open", "aria-hidden"],
    });
    raf = requestAnimationFrame(tick);
  });

  const armClick = (sel, pred) => new Promise(resolve => {
    const onClick = ev => {
      const hit = ev.target?.closest?.(sel);
      if (!hit || (sel === ".room-link" && !hit.textContent?.includes(cfg.roomName))) return;
      document.removeEventListener("click", onClick, true);
      const t0 = performance.now();
      waitUntil(pred).then(t1 => resolve(t1 - t0));
    };
    document.addEventListener("click", onClick, true);
  });

  const WAIT_TIMEOUT_MS = 12000;
  const withTimeout = (promise, label, ms = WAIT_TIMEOUT_MS) => {
    if (!promise) return Promise.reject(new Error(`${label} not armed`));
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => reject(new Error(`${label} timed out after ${ms}ms`)), ms);
      promise.then(
        val => {
          clearTimeout(timer);
          resolve(val);
        },
        err => {
          clearTimeout(timer);
          reject(err);
        },
      );
    });
  };

  const navPromise = waitUntil(() => {
    const app = document.getElementById("app");
    return (
      cfg.roomName &&
      app &&
      !app.hidden &&
      [...document.querySelectorAll(".room-link")].some(
        el => el.textContent?.includes(cfg.roomName) && isVis(el, true),
      )
    );
  });

  let roomPromise = null;
  let sendPromise = null;
  let rafPromise = null;

  globalThis.__rclvBench = Object.freeze({
    waitNav: () => withTimeout(navPromise, "waitNav"),
    armRoomOpen: s => {
      roomPromise = armClick(".room-link", () => {
        if (
          document.getElementById("title")?.textContent?.trim() !== s.roomName ||
          !isVis(document.getElementById("body"), true) ||
          !isVis(document.getElementById("send"), true)
        ) {
          return false;
        }
        const msg = document.getElementById("msg-" + s.lastSeq);
        const md = msg?.querySelector(".text.markdown");
        return (
          isVis(msg, true) &&
          isVis(md, false) &&
          !!md.textContent?.includes(s.marker) &&
          !!(
            md.querySelector("h2") &&
            md.querySelector("strong") &&
            md.querySelector("code") &&
            md.querySelector("a")?.getAttribute("href") === s.linkUrl
          )
        );
      });
    },
    waitRoomOpen: () => withTimeout(roomPromise, "waitRoomOpen"),
    armSend: text => {
      sendPromise = armClick("#send", () =>
        [...document.querySelectorAll('#messages article[id^="msg-"]')].some(
          el =>
            /^msg-\d+$/.test(el.id) &&
            !el.classList.contains("pending") &&
            el.textContent?.includes(text) &&
            isVis(el, true),
        ),
      );
    },
    waitSend: () => withTimeout(sendPromise, "waitSend"),
    startRaf: ms => {
      rafPromise = new Promise(resolve => {
        const onClick = ev => {
          if (!ev.target?.closest?.("#open-drawer")) return;
          document.removeEventListener("click", onClick, true);
          const gaps = [];
          const t0 = performance.now();
          let last = t0;
          const tick = () => {
            const now = performance.now();
            gaps.push(now - last);
            last = now;
            if (now - t0 >= ms) {
              resolve({ windowMs: now - t0, gaps });
            } else {
              requestAnimationFrame(tick);
            }
          };
          requestAnimationFrame(tick);
        };
        document.addEventListener("click", onClick, true);
      });
    },
    awaitRaf: () => withTimeout(rafPromise, "awaitRaf"),
    probe: () => {
      const jsPaths = [];
      const wasmPaths = [];
      const localePaths = [];
      const seen = new Set();
      const dupes = new Set();
      for (const entry of performance.getEntriesByType("resource")) {
        let u;
        try {
          u = new URL(String(entry.name || ""), location.href);
        } catch {
          continue;
        }
        if (u.origin !== location.origin) continue;
        const p = u.pathname;
        const isW = p.endsWith(".wasm");
        const isL = p.startsWith("/locales/");
        const isJ = !isL && (entry.initiatorType === "script" || p.endsWith(".js") || p.endsWith(".mjs"));
        if (!isW && !isL && !isJ) continue;
        if (seen.has(p)) dupes.add(p);
        else seen.add(p);
        if (isW) wasmPaths.push(p);
        else if (isL) localePaths.push(p);
        else jsPaths.push(p);
      }
      const md = globalThis.RondclaveMarkdown;
      const wbType = typeof wasm_bindgen;
      return {
        wasm,
        docLang: document.documentElement.lang,
        hasWasmBindgen: wbType === "function" || (wbType === "object" && wasm_bindgen !== null),
        hasMarkdown: typeof md?.render === "function" && Object.isFrozen(md),
        jsPaths: [...new Set(jsPaths)].sort(),
        wasmPaths: [...new Set(wasmPaths)].sort(),
        localePaths: [...new Set(localePaths)].sort(),
        duplicatePaths: [...dupes].sort(),
      };
    },
    runMd: s => {
      const api = window.RondclaveMarkdown;
      if (typeof api?.render !== "function") {
        throw new Error("window.RondclaveMarkdown.render missing");
      }
      const host = document.createElement("div");
      const frag = api.render(s.sample);
      if (!(frag instanceof DocumentFragment)) {
        throw new Error("render did not return DocumentFragment");
      }
      host.replaceChildren(frag);
      const anchors = [...host.querySelectorAll("a")];
      if (anchors.length !== s.repeats) {
        throw new Error(`Expected ${s.repeats} anchors, got ${anchors.length}`);
      }
      for (const a of anchors) {
        const rel = (a.getAttribute("rel") || "").split(/\s+/);
        if (
          a.getAttribute("href") !== s.linkUrl ||
          a.getAttribute("target") !== "_blank" ||
          !rel.includes("noopener") ||
          !rel.includes("noreferrer")
        ) {
          throw new Error("Unsafe anchor");
        }
      }
      if (host.querySelector("img, script, u, a[href^='javascript:']")) {
        throw new Error("Disallowed Markdown HTML");
      }
      if (
        host.querySelectorAll("h2").length !== s.repeats ||
        host.querySelectorAll("table th").length !== s.repeats * 3
      ) {
        throw new Error("Unexpected Markdown structure");
      }
      for (const needle of s.expectedText) {
        if (!host.textContent?.includes(needle)) {
          throw new Error(`Missing Markdown text: ${needle}`);
        }
      }
      // Untimed warmup + timed batch (total / calls avoids single-call timer quantization).
      for (let i = 0; i < s.warmup; i++) {
        host.replaceChildren(api.render(s.sample));
        if (!host.childNodes.length) throw new Error("Empty warmup render");
      }
      let checksum = 0;
      const t0 = performance.now();
      for (let i = 0; i < s.calls; i++) {
        host.replaceChildren(api.render(s.sample));
        if (!host.childNodes.length) throw new Error("Empty timed render");
        checksum += host.childNodes.length;
      }
      const totalMs = performance.now() - t0;
      if (host.querySelectorAll("a").length !== s.repeats || !host.textContent?.includes(s.expectedText[0])) {
        throw new Error("Post-benchmark mismatch");
      }
      return { totalMs, perCallMs: totalMs / s.calls, checksum };
    },
  });
})();
"""


def pct95(vals: list[float]) -> float:
    ordered = sorted(vals)
    rank = 0.95 * (len(ordered) - 1)
    lo = math.floor(rank)
    hi = math.ceil(rank)
    return float(ordered[lo] + (ordered[hi] - ordered[lo]) * (rank - lo))


def safe_url(url: str) -> str:
    parts = urlsplit(url)
    return f"{parts.scheme}://{parts.netloc}{parts.path}" if parts.scheme else parts.path


def sha256_file(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as fh:
        for chunk in iter(lambda: fh.read(65536), b""):
            digest.update(chunk)
    return digest.hexdigest()


def verify_binary() -> Path:
    bin_path = e2e.BIN
    if bin_path.is_symlink() or not bin_path.is_file() or not (bin_path.stat().st_mode & 0o111):
        raise RuntimeError(f"Missing or invalid executable binary: {bin_path}")
    return bin_path


def seed_room(owner: dict[str, Any]) -> int:
    agent_token = e2e.post("admin_add", {"id": AGENT_ID, "display_name": AGENT_NAME})["token"]
    epoch = e2e.post("chat_whoami", agent=agent_token)["epoch"]
    room_id = e2e.post(
        "chat_create_room",
        {"visibility": "open", "name": ROOM_NAME, "client_room_id": ROOM_ID},
    )["id"]
    last_seq = 0
    for i in range(SEED_COUNT):
        n = i + 1
        from_agent = (i % 2 == 0) or (i == SEED_COUNT - 1)
        mention = f"@{owner['handle']}" if from_agent else f"@{AGENT_ID}"
        templates = (
            f"メッセージ {n}: 進捗を確認しました。次回リリース前のテスト項目を整理しています。",
            f"### 確認メモ {n}\n\n**重要** な点と *補足* を記載します。{mention} と `{mention}`。",
            f"> 引用ブロック {n}: 原文を保持したまま差分を確認します。\n\n- 項目 A-{n}\n- 項目 B-{n}\n\n1. 手順 1\n2. 手順 2",
            f"コード確認 {n}:\n\n```text\nstep={n}\nstatus=ok\nvalue=bench_{n}\n```\n\n[設計メモ](https://docs.example.invalid/note-{n})",
            f"| 対象 | 状態 | 番号 |\n| --- | --- | --- |\n| UI | 確認済み | {n} |\n| MD | 準備完了 | {n + 100} |",
        )
        payload: dict[str, Any] = {
            "room_id": room_id,
            "client_msg_id": f"bench-msg-{n:02d}",
            "body": LAST_BODY if i == SEED_COUNT - 1 else templates[i % 5],
        }
        if i != SEED_COUNT - 1 and i % 5 == 1:
            payload["mentions"] = [owner["id"] if from_agent else AGENT_ID]
        if from_agent:
            payload["epoch"] = epoch
        last_seq = int(e2e.post("chat_send", payload, agent=agent_token if from_agent else None)["seq"])
    return last_seq


def md_sample() -> dict[str, Any]:
    block = (
        f"## 計測ブロック / Benchmark\n\n**太字** と *斜体* と `inline_code()` を含む文章です。"
        f"リンク: [{LAST_LINK_TEXT}]({BENCH_URL})。 [危険](javascript:alert(1)) <u>raw_html</u> "
        f"![図](https://images.example.invalid/x.png)\n\n"
        f"> 引用テキスト: 描画性能と安全性を同時に確認します。\n\n"
        f"- 箇条書き 1\n- 箇条書き 2\n\n1. 番号付き 1\n2. 番号付き 2\n\n"
        f"| 列A | 列B | 列C |\n| --- | --- | --- |\n| alpha | beta | 42 |\n| gamma | delta | 99 |\n\n"
        f"```text\nconst marker = '{LAST_MARKER}';\n```\n"
    )
    return {
        "sample": "\n".join([block] * MD_REPEATS),
        "repeats": MD_REPEATS,
        "warmup": MD_WARMUP,
        "calls": MD_CALLS,
        "linkUrl": BENCH_URL,
        "expectedText": [
            "計測ブロック / Benchmark",
            "太字",
            "inline_code()",
            "javascript:alert(1)",
            "<u>raw_html</u>",
            "引用テキスト",
            LAST_MARKER,
        ],
    }


def fetch_local(
    path: str, headers: dict[str, str] | None = None
) -> tuple[int, dict[str, str], bytes]:
    if not path.startswith("/"):
        raise RuntimeError(f"Non-root-relative path refused: {safe_url(path)}")
    with closing(e2e.fixture_connection(timeout=10)) as conn:
        conn.request("GET", path, headers=headers or {})
        resp = conn.getresponse()
        resp_headers: dict[str, str] = {}
        for k, v in resp.getheaders():
            lk = k.lower()
            resp_headers[lk] = f"{resp_headers[lk]}, {v}" if lk in resp_headers else v
        return resp.status, resp_headers, resp.read()


def _parse_csv_header(headers: dict[str, str], name: str) -> list[str]:
    return [part.strip().lower() for part in headers.get(name, "").split(",") if part.strip()]


def _validate_vary_ae(path: str, label: str, headers: dict[str, str]) -> str:
    if "accept-encoding" not in _parse_csv_header(headers, "vary"):
        raise RuntimeError(
            f"GET {path} ({label}) missing Vary: Accept-Encoding (got {headers.get('vary')!r})"
        )
    return headers["vary"]


def _validate_cache_policy(
    kind: str, path: str, label: str, headers: dict[str, str], expected_etag: str | None
) -> None:
    cc_tokens = _parse_csv_header(headers, "cache-control")
    if kind in ("wasm", "locale"):
        if set(cc_tokens) != {"private", "no-cache"}:
            raise RuntimeError(
                f"GET {path} ({label}) expected Cache-Control: private, no-cache "
                f"(got {headers.get('cache-control')!r})"
            )
        if expected_etag is None or headers.get("etag") != expected_etag:
            raise RuntimeError(
                f"GET {path} ({label}) ETag mismatch: expected {expected_etag!r}, "
                f"got {headers.get('etag')!r}"
            )
    else:
        if "no-store" not in cc_tokens:
            raise RuntimeError(
                f"GET {path} ({label}) missing Cache-Control: no-store "
                f"(got {headers.get('cache-control')!r})"
            )
        if "etag" in headers:
            raise RuntimeError(
                f"GET {path} ({label}) unexpected ETag on no-store resource: {headers.get('etag')!r}"
            )


def _validate_mime(kind: str, path: str, label: str, headers: dict[str, str]) -> None:
    ct = headers.get("content-type", "").split(";", 1)[0].strip().lower()
    if kind == "html":
        if ct != "text/html":
            raise RuntimeError(f"GET {path} ({label}) unexpected Content-Type={ct!r}")
    elif kind == "js":
        if "javascript" not in ct and "ecmascript" not in ct:
            raise RuntimeError(f"GET {path} ({label}) unexpected Content-Type={ct!r}")
    elif kind == "wasm":
        if ct != "application/wasm":
            raise RuntimeError(f"GET {path} ({label}) unexpected Content-Type={ct!r}")
    elif kind == "locale":
        if ct != "application/json":
            raise RuntimeError(f"GET {path} ({label}) unexpected Content-Type={ct!r}")


def _validate_asset(kind: str, path: str, status: int, headers: dict[str, str], body: bytes) -> str:
    if status != 200:
        raise RuntimeError(f"GET {path} returned HTTP {status}")
    if "content-encoding" in headers:
        raise RuntimeError(
            f"GET {path} (identity) unexpectedly encoded: Content-Encoding={headers.get('content-encoding')!r}"
        )
    _validate_vary_ae(path, "identity", headers)
    _validate_mime(kind, path, "identity", headers)
    digest = hashlib.sha256(body).hexdigest()
    expected_etag = f'W/"{digest}"' if kind in ("wasm", "locale") else None
    _validate_cache_policy(kind, path, "identity", headers, expected_etag)
    if kind == "wasm":
        if not body.startswith(WASM_MAGIC):
            raise RuntimeError(f"GET {path} failed Wasm magic check")
    elif kind == "locale":
        try:
            parsed = json.loads(body.decode("utf-8"))
        except (UnicodeDecodeError, json.JSONDecodeError) as exc:
            raise RuntimeError(f"GET {path} returned invalid UTF-8 JSON: {exc}") from exc
        if not isinstance(parsed, dict) or not parsed:
            raise RuntimeError(f"GET {path} must return a non-empty JSON object")
    return digest


def _validate_br_asset(
    kind: str,
    path: str,
    status: int,
    headers: dict[str, str],
    body: bytes,
    expected_etag: str | None,
) -> tuple[str, str]:
    if status != 200:
        raise RuntimeError(f"GET {path} (br) returned HTTP {status}")
    if _parse_csv_header(headers, "content-encoding") != ["br"]:
        raise RuntimeError(
            f"GET {path} (br) expected Content-Encoding: br (got {headers.get('content-encoding')!r})"
        )
    vary = _validate_vary_ae(path, "br", headers)
    _validate_mime(kind, path, "br", headers)
    _validate_cache_policy(kind, path, "br", headers, expected_etag)
    if not body:
        raise RuntimeError(f"GET {path} (br) returned empty body")
    return headers["content-encoding"], vary


def _validate_revalidation(
    kind: str,
    path: str,
    status: int,
    headers: dict[str, str],
    body: bytes,
    expected_etag: str,
) -> None:
    if status != 304:
        raise RuntimeError(f"GET {path} (revalidation) expected HTTP 304, got HTTP {status}")
    if body:
        raise RuntimeError(f"GET {path} (revalidation) expected empty 304 body, got {len(body)} bytes")
    if "content-encoding" in headers:
        raise RuntimeError(
            f"GET {path} (revalidation) 304 must not set Content-Encoding "
            f"(got {headers.get('content-encoding')!r})"
        )
    _validate_vary_ae(path, "revalidation", headers)
    _validate_cache_policy(kind, path, "revalidation", headers, expected_etag)


def measure_assets(probe: dict[str, Any], cached: dict[str, Any] | None) -> dict[str, Any]:
    """Fetch loaded JS, Wasm, and locale bodies outside timing; verify identity, br, and 304 contracts."""
    status, headers, ui_body = fetch_local("/ui")
    _validate_asset("html", "/ui", status, headers, ui_body)
    csp = next(
        (
            part.strip().split()[1:]
            for part in (headers.get("content-security-policy") or "").split(";")
            if part.strip().lower().startswith("script-src ")
        ),
        None,
    )
    if csp is None or not probe["jsPaths"]:
        raise RuntimeError(f"Invalid /ui response (HTTP {status}) or missing script-src/JS entries")
    items: list[dict[str, Any]] = []
    for kind, paths in (
        ("js", probe["jsPaths"]),
        ("wasm", probe["wasmPaths"]),
        ("locale", probe["localePaths"]),
    ):
        for p in paths:
            s, h, body = fetch_local(p)
            raw_digest = _validate_asset(kind, p, s, h, body)
            expected_etag = f'W/"{raw_digest}"' if kind in ("wasm", "locale") else None

            bs, bh, br_body = fetch_local(p, {"Accept-Encoding": "br"})
            content_encoding, vary = _validate_br_asset(kind, p, bs, bh, br_body, expected_etag)
            br_digest = hashlib.sha256(br_body).hexdigest()

            if expected_etag is not None:
                rs, rh, rbody = fetch_local(
                    p, {"Accept-Encoding": "br", "If-None-Match": expected_etag}
                )
                _validate_revalidation(kind, p, rs, rh, rbody, expected_etag)
                reval_status: int | None = rs
                reval_bytes = len(rbody)
            else:
                reval_status = None
                reval_bytes = len(br_body)

            items.append(
                {
                    "kind": kind,
                    "path": p,
                    "raw_body": body,
                    "raw_sha256": raw_digest,
                    "br_body": br_body,
                    "br_sha256": br_digest,
                    "br_actual": len(br_body),
                    "content_encoding": content_encoding,
                    "vary": vary,
                    "cache_control": bh["cache-control"],
                    "etag": expected_etag,
                    "revalidation_status": reval_status,
                    "revalidation_body_bytes": reval_bytes,
                }
            )
    sig = tuple(
        (
            it["kind"],
            it["path"],
            it["raw_sha256"],
            it["br_sha256"],
            it["content_encoding"],
            it["vary"],
            it["cache_control"],
            it["etag"],
            it["revalidation_status"],
            it["revalidation_body_bytes"],
        )
        for it in items
    )
    if cached is not None:
        if (
            cached["_sig"] != sig
            or cached["csp_script_src"] != csp
            or cached["duplicate_paths"] != probe["duplicatePaths"]
        ):
            raise RuntimeError("Loaded static assets or CSP changed between rounds")
        return cached
    node = shutil.which("node")
    if not node:
        raise RuntimeError("node is required for gzip-9/brotli-11 estimates and brotli verification")
    with tempfile.TemporaryDirectory(prefix="rclv-bench-z-") as tmp:
        raw_files = [str(Path(tmp) / f"{i}.raw") for i in range(len(items))]
        br_files = [str(Path(tmp) / f"{i}.br") for i in range(len(items))]
        for raw_fp, br_fp, it in zip(raw_files, br_files, items):
            Path(raw_fp).write_bytes(it["raw_body"])
            Path(br_fp).write_bytes(it["br_body"])
        pair_args = [fp for pair in zip(raw_files, br_files) for fp in pair]
        sizes = json.loads(subprocess.check_output([node, "-e", NODE_COMPRESS_JS, *pair_args], text=True))
    buckets: dict[str, list[dict[str, Any]]] = {"js": [], "wasm": [], "locale": []}
    seen_hashes: set[str] = set()
    dup_hashes: set[str] = set()
    for it, raw_fp in zip(items, raw_files):
        digest = it["raw_sha256"]
        if digest in seen_hashes:
            dup_hashes.add(digest)
        seen_hashes.add(digest)
        buckets[it["kind"]].append(
            {
                "path": it["path"],
                **sizes[raw_fp],
                "sha256": digest,
                "br_actual": it["br_actual"],
                "br_sha256": it["br_sha256"],
                "content_encoding": it["content_encoding"],
                "vary": it["vary"],
                "cache_control": it["cache_control"],
                "etag": it["etag"],
                "revalidation_status": it["revalidation_status"],
                "revalidation_body_bytes": it["revalidation_body_bytes"],
            }
        )

    def sum_kind(kind: str, key: str) -> int:
        return sum(int(item[key]) for item in buckets[kind])

    jr, jg, jb, ja, jrev = (
        sum_kind("js", k) for k in ("raw", "gzip9", "brotli11", "br_actual", "revalidation_body_bytes")
    )
    wr, wg, wb, wa, wrev = (
        sum_kind("wasm", k) for k in ("raw", "gzip9", "brotli11", "br_actual", "revalidation_body_bytes")
    )
    lr, lg, lb, la, lrev = (
        sum_kind("locale", k) for k in ("raw", "gzip9", "brotli11", "br_actual", "revalidation_body_bytes")
    )
    return {
        "_sig": sig,
        "csp_script_src": csp,
        "measurement_labels": {
            "estimates": "offline node zlib (gzip-9 / brotli-11) computed from raw identity responses",
            "br_actual": (
                "emulated direct GET with Accept-Encoding: br against local fixture "
                "(body bytes only, headers/framing excluded)"
            ),
            "revalidation": (
                "emulated conditional GET with Accept-Encoding: br and If-None-Match for "
                "private, no-cache wasm/locale (304 empty body); no-store js retained at "
                "br_actual body bytes (headers/framing excluded)"
            ),
        },
        "js": buckets["js"],
        "wasm": buckets["wasm"],
        "locale": buckets["locale"],
        "js_raw": jr,
        "js_gzip9": jg,
        "js_brotli11": jb,
        "js_br_actual": ja,
        "js_revalidation_body_bytes": jrev,
        "wasm_raw": wr,
        "wasm_gzip9": wg,
        "wasm_brotli11": wb,
        "wasm_br_actual": wa,
        "wasm_revalidation_body_bytes": wrev,
        "locale_raw": lr,
        "locale_gzip9": lg,
        "locale_brotli11": lb,
        "locale_br_actual": la,
        "locale_revalidation_body_bytes": lrev,
        "total_raw": jr + wr + lr,
        "total_gzip9": jg + wg + lg,
        "total_brotli11": jb + wb + lb,
        "total_br_actual": ja + wa + la,
        "total_revalidation_body_bytes": jrev + wrev + lrev,
        "duplicate_paths": probe["duplicatePaths"],
        "duplicate_sha256": sorted(dup_hashes),
    }


def check_boot_contract(
    probe: dict[str, Any],
    assets: dict[str, Any],
    wasm_requests: list[tuple[str, str]],
    locale_requests: list[tuple[str, str]],
    wasm_statuses: list[tuple[str, int]],
    locale_statuses: list[tuple[str, int]],
) -> None:
    w = probe["wasm"]
    if w["errors"]:
        raise RuntimeError(f"Wasm error(s): {w['errors']}")
    if not probe["hasWasmBindgen"] or not probe["hasMarkdown"]:
        raise RuntimeError("Missing wasm_bindgen or frozen RondclaveMarkdown")
    if "'wasm-unsafe-eval'" not in assets["csp_script_src"]:
        raise RuntimeError("CSP script-src is missing 'wasm-unsafe-eval'")
    if probe["docLang"] != EXPECTED_DOC_LANG:
        raise RuntimeError(
            f"Expected document lang {EXPECTED_DOC_LANG!r} for locale {LOCALE}, got {probe['docLang']!r}"
        )
    if (
        w["modules"]
        or w["instances"]
        or w["compiles"]
        or w["instantiates"]
        or w["compileStreaming"]
    ):
        raise RuntimeError(f"Unexpected non-streaming WebAssembly fallback: {w}")
    if (
        w["instantiateStreaming"] != 1
        or w["streamingResolved"] != 1
        or w["streamPaths"] != [WASM_PATH]
    ):
        raise RuntimeError(f"Expected exactly one streaming {WASM_PATH}: {w}")
    if wasm_requests != [("GET", WASM_PATH)] or wasm_statuses != [(WASM_PATH, 200)]:
        raise RuntimeError(
            f"Expected single GET {WASM_PATH} HTTP 200; requests={wasm_requests}, statuses={wasm_statuses}"
        )
    if locale_requests != [("GET", LOCALE_PATH)] or locale_statuses != [(LOCALE_PATH, 200)]:
        raise RuntimeError(
            f"Expected single GET {LOCALE_PATH} HTTP 200; requests={locale_requests}, statuses={locale_statuses}"
        )
    if (
        [x["path"] for x in assets["wasm"]] != [WASM_PATH]
        or [x["path"] for x in assets["locale"]] != [LOCALE_PATH]
        or assets["wasm_raw"] <= 1024
        or assets["locale_raw"] <= 0
        or WASM_PATH in assets["duplicate_paths"]
        or LOCALE_PATH in assets["duplicate_paths"]
    ):
        raise RuntimeError(
            f"Static asset check failed: wasm={assets['wasm']}, locale={assets['locale']}, "
            f"duplicates={assets['duplicate_paths']}"
        )


def wait_anims(page: Any, sel: str) -> None:
    page.locator(sel).evaluate(
        "async el => {"
        "  await Promise.allSettled(el.getAnimations({ subtree: true }).map(a => a.finished));"
        "  await new Promise(r => requestAnimationFrame(() => requestAnimationFrame(r)));"
        "}"
    )


def launch_browser(pw: Any, engine: str) -> Any:
    if engine == "webkit":
        return pw.webkit.launch()
    if engine == "chromium-default":
        return pw.chromium.launch()
    return chromium(pw)


def run_trial(
    pw: Any,
    engine: str,
    rnum: int,
    md_spec: dict[str, Any],
    cached: dict[str, Any] | None,
) -> tuple[dict[str, Any], dict[str, Any], str]:
    with e2e.server(False) as setup_token:
        with owner_page(pw, False) as owner:
            session = setup_owner(owner, e2e.origin, setup_token)
            e2e.use_session(session)
        last_seq = seed_room(e2e.post("chat_whoami"))
        origin = e2e.origin
        browser = launch_browser(pw, engine)
        ver = browser.version
        errors: list[str] = []
        wasm_requests: list[tuple[str, str]] = []
        locale_requests: list[tuple[str, str]] = []
        wasm_statuses: list[tuple[str, int]] = []
        locale_statuses: list[tuple[str, int]] = []
        rec = True
        try:
            ctx = browser.new_context(
                viewport=dict(VIEWPORT),
                is_mobile=True,
                has_touch=True,
                locale=LOCALE,
                ignore_https_errors=False,
            )
            try:
                ctx.add_cookies([session])
                page = ctx.new_page()
                page.set_default_timeout(TIMEOUT_MS)

                def on_pageerror(exc: Any) -> None:
                    if rec:
                        errors.append(f"pageerror: {QUERY_RE.sub('?<redacted>', str(exc))[:200]}")

                def on_console(msg: Any) -> None:
                    if rec and msg.type == "error":
                        errors.append(f"console: {QUERY_RE.sub('?<redacted>', msg.text)[:200]}")

                def on_request(req: Any) -> None:
                    if not rec:
                        return
                    if not (
                        req.url.startswith(origin + "/")
                        or req.url.startswith(("data:", "blob:"))
                        or req.url == "about:blank"
                    ):
                        errors.append(f"external: {safe_url(req.url)}")
                        return
                    if not req.url.startswith(origin + "/"):
                        return
                    path = urlsplit(req.url).path
                    method = req.method.upper()
                    if path == WASM_PATH or path.endswith(".wasm"):
                        wasm_requests.append((method, path))
                    elif path.startswith("/locales/"):
                        locale_requests.append((method, path))

                def on_response(resp: Any) -> None:
                    if not rec:
                        return
                    path = urlsplit(resp.url).path
                    if resp.status >= 400:
                        errors.append(f"http {resp.status}: {path}")
                    if resp.url.startswith(origin + "/"):
                        if path == WASM_PATH or path.endswith(".wasm"):
                            wasm_statuses.append((path, resp.status))
                        elif path.startswith("/locales/"):
                            locale_statuses.append((path, resp.status))

                def on_requestfailed(req: Any) -> None:
                    if rec:
                        path = urlsplit(req.url).path
                        if path != "/events":
                            errors.append(f"failed: {path}")

                page.on("pageerror", on_pageerror)
                page.on("console", on_console)
                page.on("request", on_request)
                page.on("response", on_response)
                page.on("requestfailed", on_requestfailed)

                page.add_init_script(
                    "globalThis.__rclvBenchConfig = "
                    + json.dumps({"roomName": ROOM_NAME})
                    + ";\n"
                    + INIT_JS
                )
                page.goto(origin + "/ui", wait_until="commit")
                nav_ms = float(page.evaluate("() => globalThis.__rclvBench.waitNav()"))
                link = page.locator(".room-link").filter(has_text=ROOM_NAME)
                expect(link).to_be_visible()
                wait_anims(page, "#room-drawer")

                page.evaluate(
                    "s => globalThis.__rclvBench.armRoomOpen(s)",
                    {
                        "roomName": ROOM_NAME,
                        "lastSeq": last_seq,
                        "marker": LAST_MARKER,
                        "linkUrl": BENCH_URL,
                    },
                )
                link.tap()
                room_ms = float(page.evaluate("() => globalThis.__rclvBench.waitRoomOpen()"))

                last_md = page.locator(f"#msg-{last_seq} .text.markdown")
                anchor = page.locator(f"#msg-{last_seq} .text.markdown a")
                expect(page.locator(f"#msg-{last_seq}")).to_be_visible()
                expect(last_md.locator("h2")).to_have_text(LAST_HEADING)
                expect(last_md.locator("strong")).to_have_text(LAST_STRONG)
                expect(last_md.locator("code")).to_have_text(LAST_MARKER)
                expect(anchor).to_have_text(LAST_LINK_TEXT)
                expect(anchor).to_have_attribute("href", BENCH_URL)
                expect(anchor).to_have_attribute("target", "_blank")
                if not {"noopener", "noreferrer"} <= set((anchor.get_attribute("rel") or "").split()):
                    raise RuntimeError("Unsafe rel on last message link")
                expect(page.locator("#body")).to_be_visible()
                expect(page.locator("#send")).to_be_visible()
                expect(page.locator("#messages article")).to_have_count(SEED_COUNT)
                drawer = page.locator("#room-drawer")
                expect(drawer).to_be_hidden()

                sent_text = f"計測送信 r{rnum}"
                page.locator("#body").fill(sent_text)
                expect(page.locator("#send")).to_be_enabled()
                wait_anims(page, "#split")
                page.evaluate("t => globalThis.__rclvBench.armSend(t)", sent_text)
                with page.expect_response(
                    lambda r: r.url == f"{origin}/api/chat_send" and r.request.method == "POST"
                ) as resp:
                    page.locator("#send").click()
                if not resp.value.ok:
                    raise RuntimeError(f"chat_send HTTP {resp.value.status}")
                sent_seq = int(resp.value.json()["seq"])
                send_ms = float(page.evaluate("() => globalThis.__rclvBench.waitSend()"))
                expect(page.locator(f"#msg-{sent_seq}")).to_be_visible()
                expect(page.locator(f"#msg-{sent_seq}")).to_contain_text(sent_text)
                expect(page.locator("#messages article")).to_have_count(SEED_COUNT + 1)
                expect(drawer).to_be_hidden()

                wait_anims(page, "#room-drawer")
                page.evaluate("ms => globalThis.__rclvBench.startRaf(ms)", ANIM_MS)
                page.locator("#open-drawer").click()
                raf = page.evaluate("() => globalThis.__rclvBench.awaitRaf()")
                if not drawer.evaluate("el => el.open === true"):
                    raise RuntimeError("#room-drawer did not open")
                expect(drawer).to_be_visible()
                expect(page.locator("#sidebar")).to_be_visible()
                gaps = [float(g) for g in raf["gaps"]]
                if len(gaps) < 2 or float(raf["windowMs"]) < ANIM_MS - 10:
                    raise RuntimeError(f"Insufficient rAF samples: {len(gaps)} in {raf['windowMs']:.1f}ms")

                md = page.evaluate("s => globalThis.__rclvBench.runMd(s)", md_spec)
                probe = page.evaluate("() => globalThis.__rclvBench.probe()")
                rec = False
                if errors:
                    raise RuntimeError(f"Browser error(s): {errors}")
            finally:
                rec = False
                ctx.close()
        finally:
            browser.close()

        assets = measure_assets(probe, cached)
        check_boot_contract(probe, assets, wasm_requests, locale_requests, wasm_statuses, locale_statuses)
        w = probe["wasm"]
        return (
            {
                "round": rnum,
                "nav_to_room_link_visible_ms": nav_ms,
                "room_tap_to_ready_ms": room_ms,
                "send_click_to_article_visible_ms": send_ms,
                "drawer_open_raf_p95_ms": pct95(gaps),
                "drawer_open_raf_max_ms": max(gaps),
                "drawer_open_raf_over_25ms_ratio": sum(g > 25.0 for g in gaps) / len(gaps),
                "drawer_open_raf_frames": len(gaps),
                "markdown_batch_ms": float(md["totalMs"]),
                "markdown_per_call_ms": float(md["perCallMs"]),
                "wasm_modules": int(w["modules"]),
                "wasm_instances": int(w["instances"]),
                "wasm_compiles": int(w["compiles"]),
                "wasm_instantiates": int(w["instantiates"]),
                "wasm_compile_streaming": int(w["compileStreaming"]),
                "wasm_instantiate_streaming": int(w["instantiateStreaming"]),
                "wasm_streaming_resolved": int(w["streamingResolved"]),
                "wasm_requests": len(wasm_requests),
                "locale_requests": len(locale_requests),
            },
            assets,
            ver,
        )


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description="Benchmark the Rust/Wasm rclv client.")
    ap.add_argument(
        "--engine",
        choices=("chromium-default", "chromium", "webkit"),
        default="chromium-default",
    )
    ap.add_argument("--rounds", type=int, default=5)
    ap.add_argument("--output", type=str, default=None)
    args = ap.parse_args(argv)
    if args.rounds < 1:
        ap.error("--rounds must be >= 1")
    out_path = (
        (Path(args.output) if Path(args.output).is_absolute() else (INITIAL_CWD / args.output).resolve())
        if args.output
        else None
    )
    bin_path = verify_binary()
    bin_hash = sha256_file(bin_path)
    md_spec = md_sample()
    rows: list[dict[str, Any]] = []
    assets_cache: dict[str, Any] | None = None
    engine_version = ""
    with sync_playwright() as pw:
        for idx in range(args.rounds):
            row, assets, ver = run_trial(pw, args.engine, idx + 1, md_spec, assets_cache)
            if engine_version and engine_version != ver:
                raise RuntimeError(f"Browser version changed mid-run: {engine_version!r} vs {ver!r}")
            engine_version = ver
            if assets_cache is None:
                assets_cache = assets
            rows.append(row)
            print(
                f"r{idx + 1}/{args.rounds}: "
                f"nav={row['nav_to_room_link_visible_ms']:.1f}ms "
                f"room={row['room_tap_to_ready_ms']:.1f}ms "
                f"send={row['send_click_to_article_visible_ms']:.1f}ms "
                f"raf95={row['drawer_open_raf_p95_ms']:.1f}ms "
                f"md={row['markdown_per_call_ms']:.3f}ms",
                file=sys.stderr,
            )
    assert assets_cache is not None
    med_keys = (
        "nav_to_room_link_visible_ms",
        "room_tap_to_ready_ms",
        "send_click_to_article_visible_ms",
        "drawer_open_raf_p95_ms",
        "drawer_open_raf_over_25ms_ratio",
        "markdown_batch_ms",
        "markdown_per_call_ms",
    )
    rel_bin = str(bin_path.relative_to(ROOT)) if bin_path.is_relative_to(ROOT) else str(bin_path)
    report = {
        "schema_version": 4,
        "engine": args.engine,
        "engine_version": engine_version,
        "locale": LOCALE,
        "viewport": {**VIEWPORT, "is_mobile": True, "has_touch": True},
        "rounds": args.rounds,
        "binary": rel_bin,
        "binary_sha256": bin_hash,
        "workload": {
            "seeded_messages": SEED_COUNT,
            "animation_window_ms": ANIM_MS,
            "md_warmup": MD_WARMUP,
            "md_calls": MD_CALLS,
            "md_block_repeats": MD_REPEATS,
            "md_input_chars": len(md_spec["sample"]),
        },
        "assets": {k: val for k, val in assets_cache.items() if k != "_sig"},
        "medians": {k: float(statistics.median(r[k] for r in rows)) for k in med_keys},
        "rows": rows,
    }
    encoded = json.dumps(report, ensure_ascii=False, indent=2) + "\n"
    if out_path:
        out_path.parent.mkdir(parents=True, exist_ok=True)
        out_path.write_text(encoded, encoding="utf-8")
        print(f"wrote {out_path}", file=sys.stderr)
    else:
        sys.stdout.write(encoded)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
