#!/usr/bin/env python3
"""Room lifecycle against the real Worker on disposable localhost SQLite."""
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
from ui.inbox import claim, create_room, lease, read_one, send  # noqa: E402
from ui.passkey_fixture import login_owner, owner_page, setup_owner  # noqa: E402


# A local-only observer, not a test API on the Worker. Verify actual disposal
# separately from the public API's immediate denial of access.
FIXTURE = """
import {Hub as Base} from './cloud/worker.js';
import schema from './src/schema.sql';
export {default} from './cloud/worker.js';
export class Hub extends Base {
  constructor(ctx, env) {
    const sql = ctx.storage.sql;
    // Exercise the actual cold-start migration. Fail closed if the previous
    // view survives: it cannot authorize even a single agent.
    if (env.LEGACY_VIEW === '1' && !sql.exec("PRAGMA table_info(rooms)").toArray().length) {
      ctx.storage.transactionSync(() => {
        const prefix = schema.split("CREATE TABLE IF NOT EXISTS room_lifecycle")[0];
        for (const stmt of prefix.split(";")) if (stmt.trim()) sql.exec(stmt);
        sql.exec("CREATE VIEW room_access AS SELECT id AS room_id,'boss' AS viewer," +
                 "'owner' AS role,'private' AS visibility,'write' AS permission,0 AS since_seq FROM rooms");
      });
      console.log("LEGACY_VIEW_INSTALLED");
    }
    super(ctx, env);
    if (sql.exec("SELECT 1 FROM room_purge WHERE after_seq>0 LIMIT 1").toArray().length)
      console.log("ROOM_PURGE_RESUME");
  }
  async alarm() {
    await super.alarm();
    const [row] = this.storage.sql.exec(
      "SELECT NOT EXISTS(SELECT 1 FROM room_lifecycle WHERE deleted=1) AS not_started," +
      "(SELECT COUNT(*) FROM room_purge) AS pending," +
      "(SELECT COUNT(*) FROM messages WHERE room_id IN (SELECT room_id FROM room_lifecycle WHERE deleted=1) " +
      "AND (body<>'' OR kind<>'deleted' OR reply_to IS NOT NULL)) AS retained," +
      "(SELECT COUNT(*) FROM attachment_data) AS originals," +
      "(SELECT COUNT(*) FROM attachment_thumbnails) AS previews").toArray();
    if (Object.values(row).every(v => v === 0)) console.log("ROOM_PURGE_COMPLETE");
  }
}
"""


def wait_for(log, marker):
    deadline = time.monotonic() + 12
    while time.monotonic() < deadline:
        if marker in log.read_text():
            return
        time.sleep(.1)
    raise AssertionError(marker)


def exercise(notify):
    with tempfile.TemporaryDirectory(prefix="rooms-") as tmp, \
            sync_playwright() as pw, owner_page(pw, True) as page:
        root = Path(tmp)
        config = local_binding(root)
        (root / "fixture.mjs").write_text(FIXTURE + SINK)
        if not notify:
            raw = json.loads(config.read_text())
            del raw["services"]
            config.write_text(json.dumps(raw))
        state = root / "test-db"
        log = root / "test.log"
        with e2e.server(True, persist=state, wrangler_config=config, log_path=log,
                        variables={"LEGACY_VIEW": "1"}) as setup:
            e2e.use_session(setup_owner(page, e2e.origin, setup))
            page.goto("about:blank")
            wait_for(log, "LEGACY_VIEW_INSTALLED")
            bot = post("admin_add", {"id": "bot", "display_name": "試験"})["token"]
            room, other = create_room("編集前"), create_room("共有")
            for i in range(35):
                send(room, f"履歴-{i}")
            post("chat_pin_room", {"room_id": room, "pinned": True})
            post("admin_rename_room", {"room_id": room, "name": "旅の計画", "expected_version": 0})
            meta = {"room_id": room, "expected_version": 1}
            post("admin_archive_room", dict(meta, archived=True), bot, want=403)
            post("admin_delete_room", meta, want=400)
            post("admin_delete_room", dict(meta, confirm_room_id=other), want=400)
            post("admin_delete_room", dict(meta, confirm_room_id=room, expected_version=0), want=409)
            config_args = {"id": "bot", "rooms": [room, other], "enabled": True,
                           "mode": "notify" if notify else "poll"}
            post("admin_inbox", config_args)
            msg = send(room, "日本語と HELLO", attachments=[e2e.thumbnail_upload(16384)])
            image = {"id": msg["attachments"][0]["id"], "variant": "thumbnail"}
            post("chat_attachment", image, bot)
            assert post("chat_list_rooms", {"query": "hello"})[0]["match_seq"] == msg["seq"]
            assert post("chat_list_rooms", {"query": "旅"})[0]["match_seq"] is None
            job = claim(bot, room, watch=True)
            done = read_one(bot, job, msg["seq"])
            with futures.ThreadPoolExecutor() as pool:
                waiter = pool.submit(post, "chat_wait", {"room_id": room, "after_seq": msg["seq"],
                                                          "timeout_s": 6}, bot, 404)
                time.sleep(.3)
                post("admin_archive_room", dict(meta, archived=True))
                assert waiter.result(timeout=3)["error"]["code"] == "NOT_FOUND"
            assert post("admin_archived_rooms")[0]["room_version"] == 2
            archive_read = "admin_read_archived_room"
            history = dict(meta, expected_version=2, limit=2)
            post(archive_read, history, bot, want=403)
            recent = post(archive_read, history)
            assert recent["has_more"] and [m["body"] for m in recent["messages"]] == ["履歴-34", "日本語と HELLO"]
            assert set(recent["messages"][1]["attachments"][0]) == {"name", "size", "mime"}
            history["before_seq"] = recent["next_before_seq"]
            assert [r["id"] for r in post("chat_list_rooms")] == [other]
            assert not post("chat_list_rooms", {"query": "旅"})
            post("chat_attachment", image, want=404)
            post("inbox_page", lease(job), bot, want=409)
            post("inbox_finish", dict(done, reply={"body": "old"}), bot, want=409)
        # Maintenance suspends the alarm after the synchronous first page.
        # The next normal startup must resume from the persisted checkpoint.
        with e2e.server(True, persist=state, wrangler_config=config, log_path=log,
                        variables={} if notify else {"MAINTENANCE": "owner-only"}):
            e2e.use_session(login_owner(page, e2e.origin))
            page.goto("about:blank")
            post("chat_read", {"room_id": room}, want=404)
            assert [m["body"] for m in post(archive_read, history)["messages"]] == ["履歴-32", "履歴-33"]
            post("admin_archive_room", dict(meta, archived=False, expected_version=2))
            post(archive_read, history, want=404)
            post("chat_attachment", image)
            assert post("admin_inbox", {"id": "bot"})["rooms"] == [other]
            keep = send(other, "触らない")
            assert post("chat_list_rooms")[0]["pinned"]
            post("admin_archive_room", dict(meta, archived=True, expected_version=3))
            post(archive_read, history, want=409)
            post("admin_delete_room", dict(meta, confirm_room_id=room, expected_version=4))
            post(archive_read, dict(meta, expected_version=5), want=404)
            post("admin_archive_room", dict(meta, archived=False, expected_version=5), want=404)
            assert not post("admin_archived_rooms")
            post("chat_attachment", image, want=404)
            assert post("admin_export")["messages"] == [keep]
            if notify:
                send(other, "すぐに通知", mentions=["bot"])
                wait_for(log, "LOCAL_HINT=")
                assert log.read_text().count("LOCAL_HINT=") == 1
                wait_for(log, "ROOM_PURGE_COMPLETE")
        with e2e.server(True, persist=state, wrangler_config=config, log_path=log):
            e2e.use_session(login_owner(page, e2e.origin))
            assert not post("admin_archived_rooms")
            assert [r["id"] for r in post("chat_list_rooms")] == [other]
            post("chat_read", {"room_id": room}, bot, want=404)
            if not notify:
                wait_for(log, "ROOM_PURGE_RESUME")
                wait_for(log, "ROOM_PURGE_COMPLETE")
    print(f"PASS: workerd room lifecycle, restart and alarm (wake binding: {notify})")


if __name__ == "__main__":
    exercise(False)
    exercise(True)
