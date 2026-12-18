#!/usr/bin/env python3
"""Real Workerd room preference and native switch, with local-only push fixtures."""
import json
import os
from pathlib import Path
import sys
import tempfile

from playwright.sync_api import expect, sync_playwright

import e2e
from human_push_http import push, settings
from ui.passkey_fixture import chromium, owner_page, setup_owner, sidebar_tap


METRICS = """(node) => {
  const label=node.labels[0];
  const bell=label.querySelector('.icon');
  const range=document.createRange();
  range.selectNode([...label.childNodes].find(n=>n.nodeType===3 && n.textContent.trim()));
  const rect=n=>{const {left,top,right,bottom,width,height}=n.getBoundingClientRect();
    return {left,top,right,bottom,width,height};};
  const style=getComputedStyle(node);
  return {label:rect(label), bell:rect(bell), text:rect(range), box:rect(node),
    people:rect(document.getElementById('room-people')), lineCount:range.getClientRects().length,
    appearance:style.appearance, rounding:parseFloat(style.borderTopLeftRadius),
    painted:style.backgroundImage.startsWith('radial-gradient'), font:parseFloat(getComputedStyle(label).fontSize),
    geometry:getComputedStyle(label).gridTemplateColumns,color:style.backgroundColor};
}"""


def trial(engine, session, room, width, locale, theme):
    mobile=width < 760
    name="このテーブルの通知" if locale=="ja-JP" else "Notificaciones de la mesa"
    with engine.new_context(viewport={"width":width,"height":800},is_mobile=mobile,has_touch=mobile,
                            locale=locale,color_scheme=theme,ignore_https_errors=True) as context:
        context.add_cookies([session]); page=context.new_page()
        page.set_default_timeout(8000)
        page.add_init_script(f"localStorage.setItem('rondclave.locale.v1', '{locale[:2]}')")
        errors=[]
        page.on("pageerror",lambda exc: errors.append(str(exc)))
        page.goto(e2e.origin+"/ui",wait_until="networkidle")
        assert page.request.get(e2e.origin+"/style.css").body()==(e2e.ROOT/"web/style.css").read_bytes()
        method="tap" if mobile else "click"
        sidebar_tap(page,".room-link",method)
        q=page.locator
        expect(q("html")).to_have_attribute("data-theme",theme)
        getattr(q("#peek-mobile"),method)()
        switch=page.get_by_role("switch",name=name,exact=True)
        expect(switch).to_be_enabled()
        expect(switch).to_be_checked()
        expect(q("#room-people")).to_be_visible()
        q("#room-info").evaluate("e => Promise.allSettled(e.getAnimations().map(a=>a.finished))")
        position=switch.evaluate(METRICS)
        a,b,c,d=map(position.get,("label","bell","text","box"))
        assert a["height"]>=44 and a["height"]<=55, position
        assert position["lineCount"]==1 and c["height"]<position["font"]*1.6, position
        assert a["left"]<=b["left"]<b["right"]<c["left"]<c["right"]<d["left"],position
        assert abs(d["right"]-a["right"])<2 and abs(a["bottom"]-position["people"]["top"])<25,position
        assert (d["width"],d["height"]) == (40,22), position
        assert position["appearance"]=="none" and position["painted"] and position["rounding"]>=20,position
        assert abs((b["top"]+b["bottom"])-(d["top"]+d["bottom"]))<2,position
        # Long labels must distribute over usable space instead of forming a
        # narrow vertical column or displacing the accessible trailing switch.
        if width==320 and locale.startswith('es'):
            q("#table-push-control label").evaluate("""n => {
              const text=[...n.childNodes].find(x=>x.nodeType===3 && x.textContent.trim());
              text.textContent='Notificaciones de esta mesa para todos los dispositivos conectados';
            }""")
            wrapped=q("#table-push-enabled").evaluate(METRICS)
            assert 2<=wrapped['lineCount']<=3 and wrapped['label']['height']<79,wrapped
            assert wrapped['text']['right']<wrapped['box']['left'],wrapped
            assert wrapped['box']['width']==40,wrapped
            q("#table-push-control label").evaluate("""(n,label) => {
              [...n.childNodes].find(x=>x.nodeType===3 && x.textContent.trim()).textContent=label;
            }""",name)
        if width==375 or not mobile:
            # Hit the LABEL text, not the visible 40×22 switch; the full row
            # acts as a native input. The accepted value lives in the real Hub.
            label=q("#table-push-control label")
            getattr(label,method)(position={"x":c["left"]-a["left"]+6,"y":a["height"]/2})
            expect(switch).to_be_enabled()
            expect(switch).not_to_be_checked()
            assert push("push_table",{"room_id":room})["enabled"] is False
            switch.focus(); expect(switch).to_be_focused(); switch.press("Space")
            expect(switch).to_be_enabled(); expect(switch).to_be_checked()
            assert push("push_table",{"room_id":room})["enabled"] is True
        if width==420 and locale=="ja-JP":
            getattr(q("#close-info"),method)()
            expect(q("#room-info")).to_be_hidden()
            sidebar_tap(page,"#bell",method)
            expect(q("#notifications")).to_be_visible()
            expect(q("#inbox-title-label")).to_have_text("お知らせ")
            q("#close-inbox").tap(); expect(q("#notifications")).to_be_hidden()
            settings(page)
            # A local table preference is not device permission or delivery.
            # This stock fixture has no provider capability or keys.
            expect(q("#push-device-state")).to_contain_text("利用できません")
            expect(q("#push-enable")).to_be_hidden()
        captures=os.environ.get("RONDCLAVE_CAPTURE_TABLE_NOTIFY")
        if captures and width==320:
            q("#table-push-control").screenshot(path=str(Path(captures)/f'{engine.version}-{locale}-{theme}.png'))
        assert not errors,errors
        print(f"{width}px {locale} {theme}: {a['height']:.0f}px row, one line and 40×22px native switch",flush=True)


def run():
    webkit="--webkit" in sys.argv
    with tempfile.TemporaryDirectory(prefix="rondclave-table-notify-") as tmp, sync_playwright() as pw:
        # This browser-only suite reuses already-built production assets.
        stock=json.loads((e2e.ROOT/"wrangler.jsonc").read_text())
        stock.pop("build")
        stock.pop("$schema",None)
        stock["main"]=str(e2e.ROOT/stock["main"])
        config=Path(tmp)/"wrangler.json"
        config.write_text(json.dumps(stock))
        with e2e.server(True,wrangler_config=config) as setup:
            with owner_page(pw,True) as owner:
                session=setup_owner(owner,e2e.origin,setup)
                e2e.use_session(session)
                room=e2e.post("chat_create_room",{"name":"Fixture table","client_room_id":"table-notify"})["id"]
            engine=pw.webkit.launch() if webkit else chromium(pw)
            try:
                for width,lang,theme in [(320,"ja-JP","light"),(375,"ja-JP","light"),(420,"ja-JP","dark"),
                                         (320,"es-ES","dark"),(1100,"es-ES","light")]:
                    trial(engine,session,room,width,lang,theme)
                print(f"table notification layout + real scoped preference PASS · {'webkit' if webkit else 'chromium'} {engine.version}")
            finally:
                engine.close()


if __name__=="__main__":
    run()
