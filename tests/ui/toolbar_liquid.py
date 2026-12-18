#!/usr/bin/env python3
"""Measure the backing strip and real touch targets, including return travel."""
from playwright.sync_api import expect
from chat_features import run, e2e
from ui.passkey_fixture import sidebar_tap

def exercise(page, session):
    e2e.post("chat_create_room", {"name":"Liquid sample","client_room_id":"liquid-demo"})
    page.context.add_cookies([session])
    page.goto(e2e.origin+"/ui",wait_until="networkidle")
    q=page.locator
    errors=[]
    page.on("pageerror",lambda error:errors.append(str(error)))
    bar=q("#sidebar-tools")
    field=q("#filter")

    for phase,control,dialog,close in [
        ("flight","sidebar-manage","management","close-manage"),
        ("spread","add-room","create-dialog","cancel-room"),
    ]:
        sidebar_tap(page,"#sidebar-search-toggle")
        expect(q(f'#sidebar-tools[data-search-motion="{phase}"]')).to_be_attached()
        expect(field).to_be_focused()
        target=q("#"+control).bounding_box()
        page.touchscreen.tap(target["x"]+target["width"]/2,target["y"]+target["height"]/2)
        expect(q("#"+dialog)).to_be_visible()
        q("#"+close).tap()
        expect(q("#"+dialog)).to_be_hidden()
        expect(q(".lift-liquid, .surface-launch")).to_have_count(0)
        expect(field).to_be_hidden()
        assert abs(bar.bounding_box()["width"]-164)<2
        expect(q("#"+control)).to_be_focused()

    sidebar_tap(page,"#sidebar-search-toggle")
    field.fill("Liquid")
    expect(q("#sidebar-tools[data-search-motion]")).to_have_count(0)
    original=bar.bounding_box()["width"]
    original_button=q("#sidebar-manage").bounding_box()
    q("#sidebar-manage").tap()
    expect(q("#management")).to_be_visible()
    expect(q("#manage-card[data-surface-launch]")).to_have_count(0)
    assert abs(bar.bounding_box()["width"]-original+51)<2
    frames=page.evaluate("""() => new Promise(resolve => {
      const bar=document.querySelector('#sidebar-tools');
      const sheet=document.querySelector('#management');
      const close=document.querySelector('#close-manage');
      const samples=[];
      close.click();
      const sample=()=>{
        const a=bar.getBoundingClientRect(), b=sheet.querySelector('#manage-card').getBoundingClientRect();
        samples.push([a.width,!!sheet.querySelector('.lift-liquid[data-lift-linked]'),
          [a.x,a.y,a.width,a.height],[b.x,b.y,b.width,b.height],
          sheet.querySelectorAll('.lift-liquid').length]);
        if(sheet.open) requestAnimationFrame(sample);
        else resolve(samples);
      };
      sample();
    })""")
    assert frames[-1][0] > frames[0][0]+48,frames
    assert all(b[0] >= a[0]-.4 for a,b in zip(frames,frames[1:])),frames
    assert any(f[1] for f in frames) and not frames[-1][1],frames
    expect(field).to_have_value("Liquid")
    expect(field).to_be_visible()
    expect(q("#sidebar-manage")).to_be_focused()
    expect(q(".lift-liquid, .surface-launch, [data-toolbar-lift]")).to_have_count(0)
    assert abs(q("#sidebar-manage").bounding_box()["x"]-original_button["x"])<2
    # A valid-looking but too-small heading slot can reject the animation
    # synchronously after the strip has been captured. The safe fallback
    # must not leave any button narrower, translated, or hidden.
    field.fill("")
    q("#home").focus()
    expect(q("#sidebar-tools[data-search-motion]")).to_have_count(0)
    page.evaluate("""() => {
      const mark=document.querySelector('#settings-mark');
      mark.getBoundingClientRect=()=>{
        const r=document.querySelector('#manage-card').getBoundingClientRect();
        return new DOMRect(r.left-1,r.top-1,4,4);
      };
      document.documentElement.dataset.focusInput='mouse';
      document.querySelector('#sidebar-manage').click();
      delete mark.getBoundingClientRect;
    }""")
    expect(q("#management")).to_be_visible()
    expect(q("[data-toolbar-lift], [data-toolbar-lifted], .lift-liquid")).to_have_count(0)
    assert abs(bar.bounding_box()["width"]-164)<2
    q("#close-manage").tap()
    expect(q("#management")).to_be_hidden()
    expect(q("#sidebar-manage")).to_be_focused()

    # Switching on reduced motion mid-return should not strand the clipped
    # panel, the detached button, or the original keyboard focus.
    sidebar_tap(page,"#sidebar-manage")
    expect(q("#manage-card[data-surface-launch]")).to_have_count(0)
    q("#close-manage").tap()
    expect(q(".returning-drop")).to_have_count(1)
    page.emulate_media(reduced_motion="reduce")
    expect(q("#management")).to_be_hidden()
    expect(q(".returning-drop, .lift-liquid, [data-toolbar-lift]")).to_have_count(0)
    expect(q("#sidebar-manage")).to_be_focused()
    assert abs(bar.bounding_box()["width"]-164)<2
    assert not errors,errors

if __name__=="__main__":
    run(exercise,"liquid toolbar shrink, reverse, and actual moving touch targets")
