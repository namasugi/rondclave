#!/usr/bin/env python3
"""Real local Workerd, authenticated browser and fake browser/provider push APIs."""
from contextlib import contextmanager
import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import time

from playwright.sync_api import expect, sync_playwright

sys.dont_write_bytecode = True
import e2e
from ui.auth_access import authenticate
from ui.passkey_fixture import add_authenticator, chromium, login_owner, owner_page, setup_owner, sidebar_tap


KEYS = """
const { generateKeyPairSync } = require('node:crypto');
function key() {
 const jwk=generateKeyPairSync('ec',{namedCurve:'prime256v1'}).privateKey.export({format:'jwk'});
 return {d:jwk.d,p:Buffer.concat([Buffer.of(4),Buffer.from(jwk.x,'base64url'),Buffer.from(jwk.y,'base64url')]).toString('base64url')};
}
console.log(JSON.stringify({vapid:key(),device:key(),auth:Buffer.alloc(16,29).toString('base64url')}));
"""


def local_binding(root, keys, enabled):
    config = json.loads((e2e.ROOT / "wrangler.jsonc").read_text())
    config.pop("$schema", None)
    config.pop("build")
    for pattern in ("cloud/*.js", "cloud/build/*.wasm", "cloud/build/*.bin", "cloud/build/*.js.txt", "cloud/build/web-release.json",
                    "src/*.sql", "web/*.html", "web/*.webmanifest", "web/*.css", "web/*.png", "web/*.svg"):
        for asset in e2e.ROOT.glob(pattern):
            dest = root / asset.relative_to(e2e.ROOT)
            dest.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(asset, dest)
    (root / "node_modules").symlink_to(e2e.ROOT / "node_modules", target_is_directory=True)
    worker = root / "cloud/worker.js"
    worker.write_text(worker.read_text().replace('from "./web-push.js"', 'from "./human-push-fixture.js"'))
    # The only HTTP sender here is a synchronous local substitute, not a
    # browser push service. The real Workerd crypto and final consent run first.
    (root / "cloud/human-push-fixture.js").write_text(r"""
      export {checkPushSubscription,pushConfig} from './web-push.js';
      import {deliverHumanPush as real} from './web-push.js';
      export function deliverHumanPush(job,config,opts) {
        return real(job,config,{...opts,send:(url,init)=>{
          if(!/^https:\/\/fcm\.googleapis\.com\/wp\/synthetic-web-push-browser(?:-[0-9]+)?$/.test(url) ||
             init.redirect!=='manual' || init.headers.Cookie || init.body.length<100)
            throw new Error('bad synthetic request');
          console.log('PUSH_FIXTURE_TICKET='+job.ticket);
          return new Response(null,{status:201});
        }});
      }
    """)
    config["name"] = "rondclave-human-push-fixture"
    if enabled:
        config["vars"].update(RCLV_WEB_PUSH_PUBLIC_KEY=keys["vapid"]["p"], RCLV_WEB_PUSH_PRIVATE_KEY=keys["vapid"]["d"])
    path = root / "wrangler.json"
    path.write_text(json.dumps(config))
    return path


def fake_browser(page, keys, ios=False):
    payload = json.dumps({"ios": ios, "keys": {"p256dh":keys["device"]["p"],"auth":keys["auth"]}})
    page.add_init_script("""(({ios,keys})=>{
      const fixtures='fixture-web-push-';
      const os='fixture-os-notification';
      const fake=window.pushFixture={ios,ask:0,registered:0,off:0,failure:false,trusted:false,keys:false};
      const stored=()=>JSON.parse(localStorage.getItem(fixtures+'subscription') || 'null');
      Object.defineProperty(fake,'permission',{get:()=>localStorage.getItem(os)||'default',
           set:value=>localStorage.setItem(os,value)});
      Object.defineProperty(navigator,'userAgent',{get:()=>fake.ios?'iPhone Safari':'Android Chrome'});
      Object.defineProperty(navigator,'standalone',{value:false});
      window.Notification={get permission(){return fake.permission}};
      window.PushManager=function(){};
      const target=new EventTarget();
      const worker=''+new URL('/push-sw.js',location.origin);
      function current(){
        const row=stored();
        return row && {
          endpoint:'https://fcm.googleapis.com/wp/synthetic-web-push-browser'+(row.id===1?'':'-'+row.id),
          expirationTime:null,
          options:{applicationServerKey:fake.keys==='missing'?null:
             fake.keys==='wrong'?new Uint8Array(65).buffer:Uint8Array.from(row.key).buffer},
          toJSON(){return {keys}},
          unsubscribe(){
            fake.off++;
            localStorage.removeItem(fixtures+'subscription');
            return Promise.resolve(true);
          }
        };
      }
      const r={active:{scriptURL:worker},pushManager:{
        getSubscription:async()=>current(),
        subscribe(options){
           fake.ask++;fake.trusted=navigator.userActivation.isActive;
           if(fake.failure){fake.permission='denied';return Promise.reject(new Error('denied'));}
           fake.permission='granted';
           const id=Number(localStorage.getItem(fixtures+'serial')||0)+1;
           localStorage.setItem(fixtures+'serial',String(id));
           localStorage.setItem(fixtures+'subscription',JSON.stringify({id,key:[...options.applicationServerKey]}));
           return Promise.resolve(current());
        },
      },getNotifications:async()=>[]};
      target.ready=Promise.resolve(r);
      target.register=async()=>{fake.registered++;return r};
      target.getRegistration=async()=>fake.otherWorker ? {active:{scriptURL:location.origin+'/other-worker.js'}} : r;
      Object.defineProperty(navigator,'serviceWorker',{value:target});
    })("""+payload+");")


@contextmanager
def tabbed_owner_page(pw):
    with chromium(pw) as browser:
        context=browser.new_context(viewport={"width":390,"height":780},is_mobile=True,
                                    has_touch=True,locale="ja-JP",ignore_https_errors=True)
        page=context.new_page()
        add_authenticator(page)
        yield page


def binding():
    who=e2e.post("chat_whoami")
    return {k:who[k] for k in ("id","role","generation","push_session")}


def push(op, data=None, *, want=200, viewer=None):
    return e2e.post(op,{"viewer":viewer or binding(),**(data or {})},want=want)


def settings(page):
    sidebar_tap(page,"#sidebar-manage")
    page.locator("#open-settings-notifications").tap()


def reopen_settings(page):
    page.locator("#close-manage").tap()
    expect(page.locator("#management")).to_be_hidden()
    settings(page)


def ticket(log):
    until=time.monotonic()+6
    while time.monotonic()<until:
        values=[line.split("PUSH_FIXTURE_TICKET=")[1].strip() for line in log.read_text().splitlines()
                if "PUSH_FIXTURE_TICKET=" in line]
        if values:
            assert len(values)==1 and len(values[0])==64
            return values[0]
        time.sleep(.08)
    raise AssertionError("No local encrypted send")


def run():
    subprocess.run(["sh","scripts/build-worker.sh"],check=True)
    keys=json.loads(subprocess.check_output(["node","-e",KEYS]))
    with tempfile.TemporaryDirectory(prefix="rclv-human-push-http-") as tmp, sync_playwright() as pw:
        root=Path(tmp)
        stock=root/"stock"
        live=root/"enabled"
        stock.mkdir(); live.mkdir()
        with e2e.server(True,wrangler_config=local_binding(stock,keys,False)) as setup, owner_page(pw,True) as page:
            fake_browser(page,keys)
            e2e.use_session(setup_owner(page,e2e.origin,setup))
            settings(page)
            expect(page.locator("#push-device-state")).to_contain_text("利用できません")
            expect(page.locator("#push-enable")).to_be_hidden()
            assert page.evaluate("pushFixture.registered") == 0
        log=live/"capture.log"
        with e2e.server(True,wrangler_config=local_binding(live,keys,True),log_path=log) as setup, tabbed_owner_page(pw) as page:
            fake_browser(page,keys,ios=True)
            e2e.use_session(setup_owner(page,e2e.origin,setup))
            settings(page)
            expect(page.locator("#push-device-state")).to_contain_text("ホーム画面")
            expect(page.locator("#push-enable")).to_be_hidden()
            assert page.evaluate("pushFixture.registered") == 0
            page.evaluate("pushFixture.ios=false;pushFixture.otherWorker=true")
            reopen_settings(page)
            expect(page.locator("#push-device-state")).to_contain_text("設定できませんでした")
            expect(page.locator("#push-enable")).to_be_hidden()
            assert page.evaluate("pushFixture.registered") == 0
            page.evaluate("pushFixture.otherWorker=false;pushFixture.failure=true")
            reopen_settings(page)
            expect(page.locator("#push-enable")).to_be_visible()
            assert page.evaluate("pushFixture.ask") == 0
            page.locator("#push-enable").evaluate("button => button.click()")
            assert page.evaluate("pushFixture.ask") == 0
            page.locator("#push-enable").tap()
            expect(page.locator("#push-device-state")).to_contain_text("ブロック")
            expect(page.locator("#push-enable")).to_be_hidden()
            assert page.evaluate("pushFixture.ask") == 1
            assert push("push_settings")["device_active"] is False
            page.evaluate("pushFixture.failure=false;pushFixture.permission='default'")
            reopen_settings(page)
            expect(page.locator("#push-enable")).to_be_visible()
            page.locator("#push-enable").tap()
            expect(page.locator("#push-device-state")).to_contain_text("オン")
            assert page.evaluate("pushFixture.ask") == 2
            assert page.evaluate("pushFixture.trusted") is True
            expect(page.locator("#push-mentions")).to_be_checked()
            expect(page.locator("#push-approvals")).to_be_checked()
            expect(page.locator("#push-posts")).not_to_be_checked()
            room=e2e.post("chat_create_room",{"name":"Synthetic table","client_room_id":"notify"})["id"]
            bot=e2e.post("admin_add",{"id":"bot","display_name":"Synthetic participant"})["token"]
            e2e.post("admin_grant",{"id":"bot","room_id":room,"permission":"write"})
            e2e.post("chat_send",{"room_id":room,"body":"Synthetic notification body","client_msg_id":"notify",
                                    "mentions":["boss"],"epoch":0},agent=bot)
            t=ticket(log)
            assert push("push_open",{"ticket":t})["room_id"]==room
            page.goto(e2e.origin+"/ui?fresh-fixture=1#push="+t)
            expect(page.locator("#room")).to_be_visible()
            expect(page.locator("#feed")).to_contain_text("Synthetic notification body")
            page.locator("#peek-mobile").tap()
            expect(page.locator("#table-push-enabled")).to_be_checked()
            page.locator("#table-push-enabled").uncheck()
            expect(page.locator("#table-push-enabled")).to_be_enabled()
            assert push("push_table",{"room_id":room})["enabled"] is False
            assert push("push_open",{"ticket":t},want=404)["error"]["code"]=="NOT_FOUND"
            client=page.evaluate('JSON.parse(localStorage.getItem("rclv:web-push-device:v1")).device')
            status=push("push_settings",{"device":client})
            assert status["device_active"] is True
            stale=binding()
            # A second tab sharing the cookie must not apply its stale draft
            # after the exact browser login changes (even for the same owner).
            sibling=page.context.new_page()
            try:
                sibling.goto(e2e.origin+"/ui")
                seen=sibling.evaluate("""async () =>
                    (await (await fetch('/api/chat_whoami',{method:'POST',
                     headers:{'Content-Type':'application/json'},body:'{}'})).json()).push_session""")
                assert seen==stale["push_session"]
                e2e.use_session(login_owner(page,e2e.origin))
                assert binding()["push_session"]!=stale["push_session"]
                result=sibling.evaluate("""async payload => {
                     const r=await fetch('/api/push_preferences',{method:'POST',
                        headers:{'Content-Type':'application/json'},body:JSON.stringify(payload)});
                     return [r.status,(await r.json()).error?.code];
                  }""",{"viewer":stale,"revision":status["revision"],"mentions":False,"replies":False,
                          "posts":False,"approvals":False})
                assert result==[401,"UNAUTHORIZED"]
            finally:
                sibling.close()
            assert push("push_settings",{"device":client})["device_active"] is True
            assert push("push_open",{"ticket":t},want=404)["error"]["code"]=="NOT_FOUND"
            push("push_disconnect",{"device":client})
            # Stale in-flight opt-in from an older consent revision cannot
            # supersede the later explicit preference.
            old={"device":client,"device_revision":status["device_revision"],"vapid_key":keys["vapid"]["p"],"subscription":{
                  "endpoint":"https://fcm.googleapis.com/wp/synthetic-web-push-browser",
                  "p256dh":keys["device"]["p"],"auth":keys["auth"],"expires":None}}
            assert push("push_subscribe",old,want=409)["error"]["code"]=="CONFLICT"
            newer=push("push_settings",{"device":client})
            assert newer["device_active"] is False
            assert push("push_subscribe",{**old,"device_revision":newer["device_revision"],
                        "vapid_key":keys["device"]["p"]},want=409)["error"]["code"]=="CONFLICT"
            # Existing but mismatched or missing applicationServerKey never
            # reads as Active or gets forwarded into a new server registration.
            page.evaluate("pushFixture.ios=false;pushFixture.keys='wrong'")
            settings(page)
            expect(page.locator("#push-enable")).to_have_text("通知を再設定")
            expect(page.locator("#push-device-state")).to_contain_text("鍵が変わりました")
            expect(page.locator("#push-disable")).to_be_hidden()
            page.evaluate("pushFixture.keys='missing'")
            reopen_settings(page)
            expect(page.locator("#push-enable")).to_have_text("通知を再設定")
            page.locator("#push-enable").tap()
            expect(page.locator("#push-enable")).to_have_text("この端末で有効にする")
            assert page.evaluate("pushFixture.off")==1
            page.evaluate("pushFixture.keys=false")
            page.locator("#push-enable").tap()
            expect(page.locator("#push-device-state")).to_contain_text("オン")
            owner_cookie=next(c for c in page.context.cookies(e2e.origin) if c["name"].endswith("rondclave"))
            assert push("push_settings",{"device":client})["device_active"] is True
            with owner_page(pw,True) as guest:
                invite=e2e.post("admin_invite",{"permission":"read"})
                guest.goto(e2e.origin+"/invite#"+invite["token"])
                guest.fill("#join-name","Synthetic other account")
                authenticate(guest,"#passkey-join","invite")
                number=guest.locator("#verification-number").text_content()
                assert number.strip().isdigit()
                e2e.post("admin_approve",{"id":invite["id"],"confirmation":number})
                authenticate(guest,"#pending-login","login")
                guest_cookie=next(c for c in guest.context.cookies(e2e.origin) if c["name"].endswith("rondclave"))
            # Reuse exactly the same installation; app sees a newly signed-in
            # account, not just expired browser auth. No old actor is sent.
            page.context.add_cookies([guest_cookie])
            page.goto(e2e.origin+"/ui")
            expect(page.locator('#app[data-role="member"]')).to_be_visible()
            page.wait_for_function("!localStorage.getItem('rclv:web-push-device:v1')")
            assert page.evaluate("pushFixture.off")==1
            assert push("push_settings",{"device":client})["device_active"] is True
            e2e.use_session(guest_cookie)
            assert push("push_settings",{"device":client})["device_active"] is False
            assert push("push_open",{"ticket":t},want=404)["error"]["code"]=="NOT_FOUND"
            page.evaluate("pushFixture.ios=false")
            settings(page)
            page.locator("#push-enable").tap()
            expect(page.locator("#push-device-state")).to_contain_text("オン")
            new_device=page.evaluate('JSON.parse(localStorage.getItem("rclv:web-push-device:v1")).device')
            assert new_device!=client and push("push_settings",{"device":new_device})["device_active"] is True
            e2e.use_session(owner_cookie)
            assert push("push_settings",{"device":client})["device_active"] is True
            e2e.use_session(guest_cookie)
            fresh=binding()
            push("logout",{"push_device":new_device})
            assert e2e.post("push_settings",{"viewer":fresh},want=401)["error"]["code"]=="UNAUTHORIZED"
    print("PASS: stock unavailable, iPhone guidance, Android trusted tap, private delivery, two-tab consent, repair, and shared-install account switch")


if __name__=="__main__":
    run()
