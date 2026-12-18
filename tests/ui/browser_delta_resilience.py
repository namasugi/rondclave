#!/usr/bin/env python3
"""Exercise independent scope deadlines and an authenticated old-host downgrade."""
import sys
from pathlib import Path
from urllib.parse import urlsplit
from playwright.sync_api import expect,sync_playwright

sys.dont_write_bytecode=True
sys.path.insert(0,str(Path(__file__).resolve().parents[1]))
import e2e
from ui.auth_access import device,post
from ui.browser_delta import enabled,room_id
from ui.passkey_fixture import chromium,setup_owner,sidebar_tap


def run():
    with enabled(True) as token,sync_playwright() as pw,chromium(pw) as browser:
        errors=[]
        owner=device(browser,errors)
        e2e.use_session(setup_owner(owner,e2e.origin,token))
        room=room_id(owner,"Scope deadline fixture","deadline-room")
        post(owner,"chat_send",room_id=room,body="exact scope deadline marker",client_msg_id="deadline-marker")
        owner.add_init_script("""(() => {
          const send=WebSocket.prototype.send;
          WebSocket.prototype.send=function(text) {
            if (this.url.endsWith('/ws/live') && typeof text==='string') {
              if (!this.fixtureScopeObserved) {
                this.fixtureScopeObserved=true;
                this.addEventListener('message',({data})=>{
                  if (typeof data==='string' && data.startsWith('{"type":"snapshot"')) window.fixtureBaseline=true;
                });
              }
              if (text==='rclv-delta-ping/v3') window.scopePings=(window.scopePings||0)+1;
              if (window.dropScope && text.startsWith('{"type":"scope"')) {
                window.dropCount=(window.dropCount||0)+1;
                return;
              }
            }
            return send.call(this,text);
          };
          Object.defineProperty(navigator,'onLine',{get:()=>!window.fixtureOffline});
        })()""")
        reads=[]
        pongs=[]
        owner.on("response",lambda r: reads.append(urlsplit(r.url).path))
        owner.on("websocket",lambda ws:ws.on("framereceived",lambda f:pongs.append(f) if
                                             f=="rclv-delta-pong/v3" else None))
        owner.goto(e2e.origin+"/ui")
        expect(owner.locator("#app")).to_be_visible()
        # Settings/notifications are explicit reads, not an automatic live fallback.
        with owner.expect_response("**/api/admin_access"):
            owner.locator("#bell").click()
        owner.keyboard.press("Escape")
        owner.wait_for_function("window.fixtureBaseline===true")
        owner.evaluate("window.dropScope=true")
        sidebar_tap(owner,f'.room-tile[data-room-id="{room}"] button.room-link')
        owner.wait_for_function("window.dropCount===1")
        expect(owner.get_by_text("exact scope deadline marker",exact=True)).to_have_count(0)
        assert "/api/chat_read" not in reads,reads
        reads.clear()
        owner.evaluate("window.dropScope=false; document.dispatchEvent(new Event('visibilitychange'))")
        owner.wait_for_timeout(500)
        assert pongs,pongs
        with owner.expect_response("**/api/browser_sync",timeout=17500): pass
        expect(owner.get_by_text("exact scope deadline marker",exact=True)).to_be_visible()
        assert reads.count("/api/browser_sync")==1 and "/api/chat_read" not in reads,reads
        # Turn off only the fixture's transport capability; retain a genuine
        # server response/current browser credential and assert no v3 loop.
        def older(route):
            reply=route.fetch()
            headers=reply.headers.copy()
            headers.pop("x-rondclave-live",None)
            route.fulfill(response=reply,headers=headers)
        owner.route("**/api/browser_sync",older)
        owner.evaluate("window.fixtureOffline=true; window.dispatchEvent(new Event('offline'))")
        reads.clear()
        with owner.expect_response("**/api/browser_sync"):
            owner.evaluate("window.fixtureOffline=false; window.dispatchEvent(new Event('online'))")
        expect(owner.locator("#app")).to_be_visible()
        owner.wait_for_timeout(1800)
        count=reads.count("/api/browser_sync")
        owner.wait_for_timeout(4500)
        assert reads.count("/api/browser_sync")==count<=3,reads
        assert not errors,errors
    print("PASS real explicit notices read, missing scope ACK recovered despite pong, and same-session old-host downgrade",flush=True)

if __name__=="__main__": run()
