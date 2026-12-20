#!/usr/bin/env python3
"""Compact icon actions and one participant identity across real nested views."""
import os
import sys
from pathlib import Path

from playwright.sync_api import expect

from chat_features import e2e, run
from human_push_http import push
from ui.passkey_fixture import manage_people, participant_page
from ui.room_api_key import choose


def exercise(page, session):
    cloud = '--cloud' in sys.argv
    q=page.locator
    page.set_default_timeout(9000)
    errors=[]
    page.on('pageerror',lambda exc:errors.append(str(exc)))
    long_name='第一テーブルの担当エージェント・' * 4
    token=e2e.post('admin_add',{'id':'dots-example','display_name':long_name,'agent_type':'dots'})['token']
    e2e.post('admin_add',{'id':'second-person','display_name':'別の参加者','agent_type':'codex'})
    room=e2e.post('chat_create_room',{'name':'Fixture','visibility':'private','client_room_id':'ink-actions'})['id']
    e2e.post('admin_grant',{'id':'dots-example','room_id':room,'permission':'write'})
    e2e.post('chat_send',{'room_id':room,'body':'Synthetic activity','client_msg_id':'presence','epoch':0},agent=token)
    page.context.add_cookies([session])
    page.set_viewport_size({'width':320,'height':680})
    page.goto(e2e.origin+'/ui',wait_until='networkidle')
    assert page.request.get(e2e.origin+'/style.css').body()==(e2e.ROOT/'web/style.css').read_bytes()
    manage_people(page)
    band=q('#people-profile')
    expect(band).to_be_hidden()
    participant_page(page,'dots-example')
    expect(band.locator('strong')).to_have_text(long_name)
    expect(band.locator('bdi')).to_have_text('@dots-example')
    expect(band.locator('p')).to_contain_text('最終更新')
    expect(band.locator('.people-agent-type')).to_have_text('Dots')
    avatar=band.locator('.avatar').element_handle()
    edit=band.get_by_role('button',name='AIの種類を変更',exact=True)

    def icon_action(control, label, mark):
        expect(control).to_be_visible()
        expect(control).to_have_accessible_name(label)
        expect(control).to_have_attribute('title',label)
        expect(control).to_have_attribute('data-form-ink',mark)
        expect(control.locator('.ink-action-glyph')).to_have_attribute('aria-hidden','true')
        expect(control.locator('.ink-action-label')).to_have_css('clip-path','inset(50%)')
        control.evaluate("e => Promise.allSettled(e.getAnimations().map(a => a.finished))")
        box=control.bounding_box()
        assert box and box['width']>=43 and box['height']>=43 and box['width']<46 and box['height']<46, box
        return box

    icon_action(edit,'AIの種類を変更','type')
    icon_action(band.get_by_role('button',name='@dots-example の名前を編集',exact=True),'@dots-example の名前を編集','edit')
    edit.tap()
    field=q('.agent-type-form select'); combo=q('.agent-type-form [role=combobox]')
    save=q('.agent-type-form [data-form-ink=confirm]'); cancel=q('.agent-type-form [data-form-ink=cancel]')
    expect(field).to_have_value('dots'); expect(combo).to_have_text('Dots'); expect(save).to_be_disabled()
    close_box=icon_action(cancel,'キャンセル','cancel'); save_box=icon_action(save,'保存','confirm')
    comb=combo.bounding_box()
    assert comb['width']>=115 and comb['x']+comb['width']+2<close_box['x']<save_box['x'], (comb,close_box,save_box)
    assert max(abs(comb['y']-close_box['y']),abs(close_box['y']-save_box['y'])) <= 4, (comb,close_box,save_box)
    expect(band.get_by_role('button',name='無効化')).to_be_hidden()
    captures=os.environ.get('RONDCLAVE_CAPTURE_INK_ACTIONS')
    if captures:
        band.screenshot(path=str(Path(captures)/f'{page.context.browser.version}-type-edit.png'))
    choose(page,'.agent-type-form select','Claude Code')
    expect(save).to_be_enabled()
    cancel.tap()
    expect(edit).to_be_focused()
    expect(band.locator('.people-agent-type')).to_have_text('Dots')
    assert next(p for p in e2e.post('admin_agents') if p['id']=='dots-example')['agent_type']=='dots'
    edit.tap()
    expect(field).to_have_value('dots'); expect(combo).to_have_text('Dots'); expect(save).to_be_disabled()
    combo.press('Space')
    expect(q('.rclv-select-popup')).to_be_visible()
    combo.press('Escape')
    expect(combo).to_be_focused(); expect(q('.rclv-select-popup')).to_have_count(0)
    combo.press('Escape')
    expect(field).to_have_count(0); expect(edit).to_be_focused()

    def same_band(title):
        expect(q('#settings-title-label')).to_have_text(title)
        expect(band).to_be_visible()
        expect(band).to_have_attribute('data-compact','')
        expect(band.locator('strong')).to_have_text(long_name)
        expect(band.locator('bdi')).to_have_text('@dots-example')
        expect(band.locator('p')).to_contain_text('最終更新')
        expect(band.locator('.people-agent-type')).to_have_text('Dots')
        assert avatar.evaluate('node => node === document.querySelector("#people-profile .avatar")')
        assert band.evaluate('e => e.scrollWidth<=e.clientWidth+1 && e.clientHeight<=92')
        assert q('#agents .content').evaluate('e => e.scrollWidth<=e.clientWidth+1')
        expect(edit).to_be_hidden()

    q('#people-connect-open').tap(); same_band('接続')
    if captures:
        band.screenshot(path=str(Path(captures)/f'{page.context.browser.version}-identity.png'))
    q('#people-http-open').tap()
    expect(q('#people-http')).to_be_visible()
    same_band('接続')
    q('#manage-back').tap(); expect(edit).to_be_visible()
    q('#people-permissions-open').tap(); same_band('権限')
    choose(page,'#grant-room','非公開・Fixture')
    expect(q('#save-grant')).to_be_disabled()
    icon_action(q('#save-grant'),'変更を保存','confirm')
    q('#manage-back').tap()

    if cloud:
        expect(q('#people-inbox-open')).to_be_visible()
        q('#people-inbox-open').tap(); same_band('新着通知')
        expect(q('#inbox-form')).to_be_visible()
        icon_action(q('#save-inbox'),'受信設定を保存','confirm')
        choose(page,'#inbox-mode','通知する')
        q(f'#inbox-rooms input[value="{room}"]').check()
        with page.expect_response('**/api/admin_inbox') as update:
            q('#save-inbox').tap()
        assert update.value.ok
        expect(q('#inbox-note')).to_have_text('受信設定を保存しました。')
        assert e2e.post('admin_inbox',{'id':'dots-example'})['rooms']==[room]
        # The compact identity remains fixed while the lower form scrolls.
        scroll=q('#agents .content'); scroll.evaluate('e => e.scrollTop=e.scrollHeight')
        expect(band).to_be_in_viewport()
        q('#manage-back').tap(); expect(edit).to_be_visible()
    else:
        expect(q('#people-inbox-open')).to_be_hidden()
        expect(q('#inbox-form')).to_be_hidden()
        expect(edit).to_be_visible()
    q('#manage-back').tap(); expect(band).to_be_hidden(); expect(band.locator('.avatar')).to_have_count(0)
    q('#people-add-open').tap(); expect(band).to_be_hidden()
    expect(q('#add-agent .primary')).to_have_text('AIを追加')
    q('#manage-back').tap(); participant_page(page,'second-person')
    expect(band.locator('strong')).to_have_text('別の参加者')
    expect(band.locator('bdi')).to_have_text('@second-person')
    expect(band.locator('.people-agent-type')).to_have_text('Codex')
    assert not avatar.evaluate('node => node === document.querySelector("#people-profile .avatar")')
    q('#close-manage').tap(); expect(band).to_be_hidden()
    expect(band.locator('.avatar')).to_have_count(0)

    page.set_viewport_size({'width':1140,'height':820})
    manage_people(page)
    expect(band).to_be_hidden()
    q('#manage-back').tap()
    q('#edit-profile').tap()
    icon_action(q('#profile-save'),'保存','confirm')
    icon_action(q('#profile-cancel'),'キャンセル','cancel')
    q('#profile-cancel').tap()
    q('#open-settings-notifications').tap()
    expect(q('#push-device-state')).to_contain_text('利用できません')
    if cloud:
        icon_action(q('#push-save'),'保存','confirm')
        initial=push('push_settings')['posts']
        q('#push-posts').set_checked(not initial)
        with page.expect_response('**/api/push_preferences') as update:
            q('#push-save').press('Enter')
        assert update.value.ok and push('push_settings')['posts'] is not initial
    else:
        expect(q('#push-preferences')).to_be_hidden()
        expect(q('#push-save')).to_be_hidden()
    expect(q('#push-enable')).to_be_hidden()
    assert not errors,errors


if __name__=='__main__':
    run(exercise,'hand-drawn form actions, anchored participant profile and real preference saves')
