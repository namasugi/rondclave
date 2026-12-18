#!/usr/bin/env python3
"""Notification settings on real Workerd, without an external Push provider."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

from playwright.sync_api import expect, sync_playwright

import e2e
from human_push_http import KEYS, fake_browser, local_binding, push, settings
from ui.passkey_fixture import chromium, owner_page, setup_owner


GEOMETRY = """node => {
  const label=node.labels[0];
  const caption=[...label.childNodes].find(n=>n.nodeType===3 && n.textContent.trim());
  const range=document.createRange(); range.selectNode(caption);
  const box=n=>{const {left,top,right,bottom,width,height}=n.getBoundingClientRect();
    return {left,top,right,bottom,width,height};};
  const style=getComputedStyle(node);
  return {label:box(label),text:box(range),control:box(node),rectCount:range.getClientRects().length,
    appearance:style.appearance,track:style.backgroundImage,stroke:style.borderTopLeftRadius,
    across:style.backgroundPositionX,outline:style.outlineStyle};
}"""


def geometries(page):
    rows=[]
    for item in ('mentions','replies','posts','approvals'):
        p=page.locator('#push-'+item)
        expect(p).to_be_visible(); expect(p).to_have_role('checkbox')
        state=p.evaluate(GEOMETRY)
        a,b,c=state['label'],state['text'],state['control']
        assert (c['width'],c['height'])==(40,22),state
        assert 44<=a['height']<=62 and a['left']<=b['left']<b['right']<c['left'],state
        assert abs(a['right']-c['right'])<2 and state['rectCount']<=2,state
        assert abs((a['top']+a['bottom'])-(c['top']+c['bottom']))<2,state
        assert state['appearance']=='none' and state['track'].startswith('radial-gradient'),state
        assert int(state['stroke'].removesuffix('px'))>=20,state
        rows.append(a)
    assert all(abs(b['top']-a['bottom'])<2 for a,b in zip(rows,rows[1:])),rows
    for selector in ('#push-preferences','#settings-notifications > .content'):
        assert page.locator(selector).evaluate('n=>n.scrollWidth<=n.clientWidth+1'),selector
    return rows


def verify_preferences(page):
    # In this local fixture, store real Hub preferences even with delivery
    # unavailable. Both the label hit area and native Space retain behavior.
    q=page.locator
    value=push('push_settings')['posts']
    control=q('#push-posts'); dimensions=control.evaluate(GEOMETRY)
    label=q('label:has(> #push-posts)')
    label.tap(position={'x':8,'y':dimensions['label']['height']/2})
    expect(control).to_be_checked(checked=not value)
    expect(q('#push-save')).to_be_enabled()
    with page.expect_response('**/api/push_preferences') as saved:
        q('#push-save').tap()
    assert saved.value.ok and push('push_settings')['posts'] is not value
    expect(q('#push-save')).to_be_disabled()
    control.focus(); expect(control).to_be_focused()
    page.keyboard.press('Space'); expect(control).to_be_checked(checked=value)
    assert control.evaluate(GEOMETRY)['outline']!='none'
    with page.expect_response('**/api/push_preferences') as saved:
        q('#push-save').press('Enter')
    assert saved.value.ok and push('push_settings')['posts'] is value
    expect(q('#push-save')).to_be_disabled()


def trial(engine,session,keys,width,locale,color,configured):
    with engine.new_context(viewport={'width':width,'height':720},locale=locale,color_scheme=color,
                            ignore_https_errors=True,is_mobile=True,has_touch=True) as ctx:
        ctx.add_cookies([session]); page=ctx.new_page(); page.set_default_timeout(8000)
        page.add_init_script(f"localStorage.setItem('rondclave.locale.v1','{locale[:2]}')")
        fake_browser(page,keys,ios=False)
        errors=[]; attempts=[]
        page.on('pageerror',lambda exc:errors.append(str(exc)))
        page.on('request',lambda req:attempts.append(req.url) if not req.url.startswith(e2e.origin) else None)
        page.goto(e2e.origin+'/ui',wait_until='networkidle')
        assert page.request.get(e2e.origin+'/style.css').body()==(e2e.ROOT/'web/style.css').read_bytes()
        expect(page.locator('html')).to_have_attribute('data-theme',color)
        settings(page)
        q=page.locator
        expect(q('#push-preferences')).to_be_visible()
        q('#settings-notifications').evaluate('n=>Promise.allSettled(n.getAnimations({subtree:true}).map(a=>a.finished))')
        rows=geometries(page)
        captures=os.environ.get('RONDCLAVE_CAPTURE_PUSH_LAYOUT')
        if captures and width==320:
            q('#push-preferences').screenshot(path=str(Path(captures)/f'{engine.version}-{locale}-{color}.png'))
        if configured:
            # The fixture stubs OS and delivery; this is not live push or an
            # attempt to enable a real device. The Hub accepts the local test
            # browser's configuration and the same settings form stays put.
            expect(q('#push-device-state')).to_contain_text('オフ')
            expect(q('#push-enable')).to_be_visible()
            assert page.evaluate('() => pushFixture.ask')==0
            q('#push-enable').tap()
            expect(q('#push-device-state')).to_contain_text('オン')
            assert page.evaluate('() => pushFixture.ask')==1 and push('push_settings')['available']
            geometries(page)
            q('#push-disable').tap()
            expect(q('#push-device-state')).to_contain_text('オフ')
            geometries(page)
        else:
            disabled='利用できません' if locale=='ja-JP' else 'no tiene configuradas'
            expect(q('#push-device-state')).to_contain_text(disabled)
            expect(q('#push-enable')).to_be_hidden()
            if width==375: verify_preferences(page)
            if locale=='es-ES':
                row=q('label:has(> #push-posts)')
                row.evaluate("""n=>{
                    [...n.childNodes].find(x=>x.nodeType===3 && x.textContent.trim()).textContent=
                      'Mensajes nuevos de todas las personas de esta mesa, incluso en el dispositivo conectado';
                }""")
                long=q('#push-posts').evaluate(GEOMETRY)
                assert 2<=long['rectCount']<=4 and long['text']['right']<long['control']['left'],long
                assert long['control']['width']==40,long
        assert not attempts and not errors, (attempts,errors)
        print(f"{width}px {locale} {color}: compact preference rows {[round(r['height']) for r in rows]}px; "
              f"{'fake OFF → ON → OFF' if configured else 'stock unavailable'}",flush=True)


def run():
    webkit='--webkit' in sys.argv
    keys=json.loads(subprocess.check_output(['node','-e',KEYS]))
    with tempfile.TemporaryDirectory(prefix='rclv-push-preference-layout-') as tmp, sync_playwright() as pw:
        for configured in (False,True):
            fixture=Path(tmp)/('configured' if configured else 'stock'); fixture.mkdir()
            with e2e.server(True,wrangler_config=local_binding(fixture,keys,configured)) as setup:
                with owner_page(pw,True) as owner:
                    fake_browser(owner,keys)
                    session=setup_owner(owner,e2e.origin,setup); e2e.use_session(session)
                engine=pw.webkit.launch() if webkit else chromium(pw)
                try:
                    cases=[(375,'ja-JP','light')] if configured else [
                        (320,'ja-JP','light'),(375,'ja-JP','light'),(420,'ja-JP','dark'),(320,'es-ES','dark')]
                    for width,locale,color in cases:
                        trial(engine,session,keys,width,locale,color,configured)
                    print(f"notification preference layout and native save PASS · {engine.browser_type.name} {engine.version}")
                finally:
                    engine.close()


if __name__=='__main__':
    run()
