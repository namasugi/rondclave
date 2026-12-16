"""Simulate an abandoned HTTP poll and a transient alarm failure, on loopback only."""
import concurrent.futures as futures
import json
from pathlib import Path
import sys
import tempfile
import time

from playwright.sync_api import sync_playwright

sys.dont_write_bytecode = True
import e2e  # noqa: E402
from e2e import post  # noqa: E402
from inbox_wake import local_binding, SINK  # noqa: E402
from ui.inbox import claim, create_room, read_one, send  # noqa: E402
from ui.passkey_fixture import owner_page, setup_owner  # noqa: E402

# Override only one reservation in the disposable workerd fixture. The
# receiving service still validates the real, opaque envelope before logging.
TRANSIENT_FAILURE = """
import {Hub as Base} from './cloud/worker.js';
export {default} from './cloud/worker.js';
export class Hub extends Base {
  constructor(ctx, env) {
    super(ctx, env);
    const setAlarm = this.storage.setAlarm.bind(this.storage);
    let fail = true;
    this.storage.setAlarm = async at => {
      if (fail) {
        fail = false;
        console.log("LOCAL_RESERVATION_FAILURE");
        throw new Error("fixture: transient reservation error");
      }
      return setAlarm(at);
    };
  }
}
"""


def exercise(log):
    bot = post("admin_add", {"id": "bot", "display_name": "試験"})["token"]
    active, lost, revoked = [create_room(name) for name in ("処理中", "切断", "権限解除")]
    post("admin_inbox", {"id": "bot", "enabled": True, "rooms": [active, lost, revoked], "mode": "notify"})

    def watch(room, run):
        first = send(room, run)
        job = claim(bot, room, run=run, watch=True)
        post("inbox_finish", read_one(bot, job, first["seq"]), bot)
        return {"run_id": run, "room_id": room, "watch_id": job["watch_id"], "timeout_s": 5}

    def disconnect(payload):
        conn = e2e.fixture_connection(8)
        try:
            conn.request("POST", "/api/inbox_wait", json.dumps(payload),
                         {"Content-Type": "application/json", "Authorization": "Bearer " + bot})
            time.sleep(.4)
        finally:
            conn.close()

    def events():
        return [json.loads(line.split("LOCAL_HINT=", 1)[1]) for line in log.read_text().splitlines()
                if "LOCAL_HINT=" in line]

    # Nothing else touches the Hub until it recovers this failed reservation.
    initial = send(active, "予約", mentions=["bot"])
    deadline = time.monotonic() + 5
    while time.monotonic() < deadline and not events():
        time.sleep(.1)
    first = events()
    assert len(first) == 1 and first[0] and "LOCAL_RESERVATION_FAILURE" in log.read_text()
    initial_job = claim(bot, active, run="initial")
    assert initial_job["batch_id"] == first[0][1]
    post("inbox_finish", read_one(bot, initial_job, initial["seq"]), bot)

    with futures.ThreadPoolExecutor() as pool:
        live = pool.submit(post, "inbox_wait", watch(active, "live"), bot)
        time.sleep(.4)
        incoming = send(active, "確認", mentions=["bot"])
        done = read_one(bot, live.result(timeout=4), incoming["seq"])
        canceled = pool.submit(post, "inbox_wait", watch(revoked, "revoked"), bot)
        disconnect(watch(lost, "discarded"))
        post("admin_grant", {"id": "bot", "room_id": revoked, "permission": "none"})
        assert canceled.result(timeout=4)["status"] == "idle"
    send(revoked, "対象外")
    start = time.monotonic()
    message = send(lost, "再取得", mentions=["bot"])
    while time.monotonic() - start < 14 and len(events()) < 2:
        time.sleep(.1)
    hints = events()
    assert len(hints) == 2 and all(hints), ("undelivered or duplicate", len(hints))
    job = claim(bot, lost, run="recovered")
    assert job["batch_id"] == hints[1][1]
    post("inbox_finish", read_one(bot, job, message["seq"]), bot)
    # Even if the client disconnect notification propagated immediately, keep
    # the live reader active beyond the provisional handoff deadline.
    time.sleep(max(0, 11 - (time.monotonic() - start)))
    assert events() == hints
    post("inbox_finish", done, bot)


def run():
    with tempfile.TemporaryDirectory(prefix="rondclave-recovery-") as directory:
        root = Path(directory)
        config = local_binding(root)
        (root / "fixture.mjs").write_text(TRANSIENT_FAILURE + SINK)
        log = root / "local.log"
        with e2e.server(True, wrangler_config=config, log_path=log) as setup_token:
            with sync_playwright() as pw, owner_page(pw, True) as page:
                e2e.use_session(setup_owner(page, e2e.origin, setup_token))
            exercise(log)
    print("PASS: workerd abandoned wait, confirmed lease, revocation and alarm recovery")


if __name__ == "__main__":
    run()
