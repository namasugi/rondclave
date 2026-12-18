#!/usr/bin/env python3
"""Real Native/Workerd browser streams; all identities and messages are synthetic."""
import os
from contextlib import contextmanager
from pathlib import Path
import sys
from unittest.mock import patch
from urllib.parse import urlsplit

from playwright.sync_api import expect, sync_playwright

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import e2e
from ui.auth_access import device, post
from ui.browser_sync import instrument, room_id
from ui.passkey_fixture import chromium, setup_owner, sidebar_tap

READS = {"browser_sync", "chat_read", "chat_list_rooms", "chat_whoami", "chat_participants", "chat_reactions"}


@contextmanager
def enabled(cloud):
    switches = {"RCLV_BROWSER_DELTA": "1"}
    with patch.dict(os.environ, switches), instrument(cloud, e2e.ROOT) as cfg:
        with e2e.server(cloud, variables=switches, wrangler_config=cfg) as token:
            yield token


def run(cloud):
    with enabled(cloud) as token, sync_playwright() as pw, chromium(pw) as browser:
        errors = []
        owner = device(browser, errors)
        session = setup_owner(owner, e2e.origin, token)
        e2e.use_session(session)
        a = room_id(owner, "Synthetic first", "browser-event-first")
        b = room_id(owner, "Synthetic other", "browser-event-other")
        send = lambda room, body: post(owner, "chat_send", room_id=room, body=body, client_msg_id=body)
        send(a, "initial active marker")
        owner.add_init_script("""(() => {
          Object.defineProperty(document,'hidden',{get:()=>!!window.fixtureHidden});
          Object.defineProperty(navigator,'onLine',{get:()=>!window.fixtureOffline});
        })()""")
        reads, frames = [], []
        def observe(response):
            route = urlsplit(response.url).path
            if route.startswith("/api/"):
                name=route.rsplit("/",1)[-1]
                if name in READS: reads.append((name,int(response.headers.get("x-fixture-do-hops","0"))))
        owner.on("response",observe)
        owner.on("websocket",lambda socket: socket.on("framereceived",lambda text:frames.append(text)))
        owner.goto(e2e.origin + "/ui")
        expect(owner.locator("#app")).to_be_visible()
        expect(owner.locator(f'.room-tile[data-room-id="{a}"]')).to_be_visible()
        assert [name for name,_ in reads]==["browser_sync"],reads
        sidebar_tap(owner, f'.room-tile[data-room-id="{a}"] button.room-link')
        expect(owner.get_by_text("initial active marker",exact=True)).to_be_visible()
        assert [name for name,_ in reads]==["browser_sync"],reads
        owner.wait_for_timeout(1250)
        reads.clear()
        send(a,"actual active delta")
        expect(owner.get_by_text("actual active delta",exact=True)).to_be_visible()
        send(b,"inactive body must stay off the selected stream")
        owner.wait_for_timeout(500)
        assert not reads,reads
        if cloud:
            assert any(isinstance(f,str) and "actual active delta" in f for f in frames), frames[-4:]
            assert not any(isinstance(f,str) and "inactive body must stay" in f for f in frames)
        owner.wait_for_timeout(30500)
        assert not reads,reads
        owner.evaluate("window.fixtureHidden=true; document.dispatchEvent(new Event('visibilitychange'))")
        send(a,"while hidden but still connected")
        owner.wait_for_timeout(500)
        assert not reads,reads
        owner.evaluate("window.fixtureHidden=false; document.dispatchEvent(new Event('visibilitychange'))")
        expect(owner.get_by_text("while hidden but still connected",exact=True)).to_be_visible()
        assert not reads,reads
        owner.evaluate("window.fixtureOffline=true; window.dispatchEvent(new Event('offline'))")
        send(a,"missed while disconnected")
        assert owner.get_by_text("missed while disconnected",exact=True).count()==0
        owner.evaluate("window.fixtureOffline=false; window.dispatchEvent(new Event('online'))")
        expect(owner.get_by_text("missed while disconnected",exact=True)).to_be_visible(timeout=15000)
        assert [name for name,_ in reads]==["browser_sync"],reads
        if cloud: assert sum(n for _,n in reads)==1,reads
        assert not errors,errors
        print(f"PASS {'Workerd' if cloud else 'Native'} cold/reconnect once, live/idle/hidden zero read HTTP",flush=True)


if __name__=="__main__":
    run("--cloud" in sys.argv)
