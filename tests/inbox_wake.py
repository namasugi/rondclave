#!/usr/bin/env python3
"""Exercise real workerd alarms and a single polling run for ~130 seconds."""
import concurrent.futures as futures
import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import time

from playwright.sync_api import sync_playwright

sys.dont_write_bytecode = True
import e2e  # noqa: E402
from e2e import post  # noqa: E402
from ui.inbox import claim, create_room, lease, read_one, send  # noqa: E402
from ui.passkey_fixture import owner_page, setup_owner  # noqa: E402


# Self-bind a local WorkerEntrypoint. No public test endpoint, provider or
# outbound URL. Record only opaque IDs after checking the entire hint shape.
SINK = """
import { WorkerEntrypoint } from "cloudflare:workers";
export class Capture extends WorkerEntrypoint {
  async fetch(req) {
    const event = await req.json();
    const valid = req.method === "POST" && req.url === "https://inbox.internal/wake" &&
      !req.headers.has("Authorization") && !req.headers.has("Cookie") &&
      Object.keys(event).sort().join(",") === "agent_id,batch_id,channel_id,type" &&
      event.type === "inbox.ready" && event.agent_id === "bot" &&
      [event.channel_id, event.batch_id].every(id => /^[a-f0-9]{64}$/.test(id));
    console.log("LOCAL_HINT=" + JSON.stringify(valid ? [event.channel_id, event.batch_id] : null));
    return new Response(null, {status: valid ? 204 : 400});
  }
}
"""


def local_binding(root):
    config = json.loads((e2e.ROOT / "wrangler.jsonc").read_text())
    config.pop("$schema", None)
    config.pop("build")  # Build from the project root, not the temporary directory.
    subprocess.run(["sh", "scripts/build-worker.sh"], check=True)
    # Freeze the actual build inputs so another Wrangler build cannot hot-reload
    # the worker and tear down a live poll during this two-minute test.
    for pattern in ("cloud/*.js", "cloud/build/*.wasm", "cloud/build/*.bin", "cloud/build/*.js.txt", "cloud/build/web-release.json", "src/*.sql",
                    "web/*.html", "web/*.webmanifest", "web/*.css", "web/*.png", "web/*.svg"):
        for asset in e2e.ROOT.glob(pattern):
            dest = root / asset.relative_to(e2e.ROOT)
            dest.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(asset, dest)
    (root / "node_modules").symlink_to(e2e.ROOT / "node_modules", target_is_directory=True)
    (root / "fixture.mjs").write_text("export {default, Hub} from './cloud/worker.js';\n" + SINK)
    config.update(name="inbox-test", main="fixture.mjs", services=[
        {"binding": "INBOX_WAKE", "service": "inbox-test", "entrypoint": "Capture"},
    ])
    path = root / "wrangler.json"
    path.write_text(json.dumps(config))
    return path


def exercise(log):
    bot = post("admin_add", {"id": "bot", "display_name": "テストAI"})["token"]
    active, normal, direct = [create_room(name) for name in ("会話中", "通常", "メンション")]
    settings = post("admin_inbox", {"id": "bot", "enabled": True, "rooms": [active, normal, direct],
                                    "mode": "notify", "max_per_minute": 3})
    assert settings["dispatch_available"]

    def start(room, run, message):
        job = claim(bot, room, run=run, watch=True)
        post("inbox_finish", read_one(bot, job, message["seq"]), bot)
        return {"watch_id": job["watch_id"], "run_id": run, "room_id": room}

    def hints(expected, timeout=4):
        deadline = time.monotonic() + timeout
        while True:
            entries = [json.loads(line.split("LOCAL_HINT=", 1)[1]) for line in log.read_text().splitlines()
                       if "LOCAL_HINT=" in line]
            if len(entries) >= expected or time.monotonic() >= deadline:
                assert len(entries) == expected and all(entries), ("hint count or shape", len(entries))
                return entries
            time.sleep(.1)

    # These two runs stop checking. A saved watch ID alone is not liveness.
    quiet = [start(room, run, send(room, run)) for room, run in [(normal, "quiet-a"), (direct, "quiet-b")]]
    zero = time.monotonic()

    def until(offset):
        time.sleep(max(0, zero + offset - time.monotonic()))

    def observe(watch):
        seqs = []
        while time.monotonic() - zero < 140:
            result = post("inbox_wait", dict(watch, timeout_s=8), bot)
            if result["status"] == "idle":
                assert 129 <= time.monotonic() - zero < 135
                return seqs
            if result["status"] == "waiting":
                continue
            assert result["status"] == "claimed" and result["watch_id"] == watch["watch_id"]
            page = post("inbox_page", lease(result), bot)
            assert len(page["messages"]) == 1 and not page["has_more"]
            seqs.append(page["messages"][0]["seq"])
            post("inbox_finish", dict(lease(result), receipt=page["receipt"]), bot)
        raise AssertionError("watch remained open after the last post + 60 s")

    first = send(active, "起動", mentions=["bot"], attachments=[e2e.thumbnail_upload()])
    hints(1)
    with futures.ThreadPoolExecutor() as pool:
        monitor = pool.submit(observe, start(active, "one-run", first))
        until(55)
        a = send(active, "55秒", mentions=["bot"])
        until(65)
        hints(1)
        send(normal, "65秒の通常投稿")
        send(direct, "65秒の呼びかけ", mentions=["bot"])
        hints(2)
        for old in quiet:
            assert post("inbox_wait", dict(old, timeout_s=1), bot)["status"] == "idle"
        until(70)
        b = send(active, "70秒", mentions=["bot"])
        until(75)
        send(normal, "75秒の追加")  # Must not postpone the +85 s notification.
        until(82)
        hints(2)
        hints(3, timeout=7)
        assert 84 <= time.monotonic() - zero < 90
        assert monitor.result(timeout=55) == [a["seq"], b["seq"]]
    assert len({channel for channel, _ in hints(3)}) == 3  # no second hint for active


def run():
    with tempfile.TemporaryDirectory(prefix="rondclave-wake-") as directory:
        root = Path(directory)
        log = root / "local.log"
        with e2e.server(True, wrangler_config=local_binding(root), log_path=log) as setup_token:
            with sync_playwright() as pw, owner_page(pw, True) as page:
                e2e.use_session(setup_owner(page, e2e.origin, setup_token))
            exercise(log)
    print("PASS: workerd alarms, private hints, 20 s batching, +55/+70/+130 s sliding watch")


if __name__ == "__main__":
    run()
