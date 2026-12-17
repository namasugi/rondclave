#!/usr/bin/env python3
"""Move pinned/unpinned rooms through their real sidebar without navigation."""
import sys

from playwright.sync_api import expect

sys.dont_write_bytecode = True
from chat_features import e2e, run  # noqa: E402
from ui.passkey_fixture import open_sidebar, sidebar_tap  # noqa: E402


def exercise(page, session):
    errors = []
    page.on('pageerror', lambda error: errors.append(str(error)))
    page.set_viewport_size({'width': 390, 'height': 900})

    def create(key):
        return e2e.post('chat_create_room', {
            'client_room_id': key, 'name': '作業室 ' + key, 'visibility': 'open'
        })['id']

    pinned = [create('pin-a'), create('pin-b')]
    regular = [create('reg-a'), create('reg-b'), create('reg-c')]
    for room in pinned:
        e2e.post('chat_pin_room', {'room_id': room, 'pinned': True})

    page.context.add_cookies([session])
    page.goto(e2e.origin + '/ui')
    get = page.locator
    drawer, list_ = get('#room-drawer'), get('#rooms')
    expect(list_.locator('.room-tile')).to_have_count(5)
    open_sidebar(page)

    def order():
        return list_.locator('.room-tile').evaluate_all(
            "rows => rows.map(n => [n.dataset.roomId, n.querySelector('.room-link').hasAttribute('data-pinned')])")

    def ordered_ids(pin):
        return [id_ for id_, pinned_ in order() if pinned_ == pin]

    def tile(room):
        return list_.locator(f'[data-room-id="{room}"]')

    def handle(room):
        return tile(room).locator('.room-order')

    def link(room):
        return tile(room).locator('.room-link')

    before_pins, before_rooms = ordered_ids(True), ordered_ids(False)
    assert set(before_pins) == set(pinned) and set(before_rooms) == set(regular)
    assert [pin for _, pin in order()] == [True] * 2 + [False] * 3

    cdp = None if '--webkit' in sys.argv else page.context.new_cdp_session(page)

    def drag(room, target, *, after=False, cancel=False, reverse=False):
        source = handle(room)
        expect(source).to_be_visible()
        r = source.bounding_box()
        t = tile(target).bounding_box()
        x, y = r['x'] + r['width'] / 2, r['y'] + r['height'] / 2
        target_y = t['y'] + t['height'] * (.82 if after else .2)

        def event(kind, py):
            if cdp:
                points = [{'id': 1, 'x': x, 'y': py}] if kind in ('down', 'move') else []
                type_ = {'down': 'touchStart', 'move': 'touchMove', 'up': 'touchEnd', 'cancel': 'touchCancel'}[kind]
                cdp.send('Input.dispatchTouchEvent', {'type': type_, 'touchPoints': points})
            else:
                source.evaluate("""(n, [kind,x,y]) => n.dispatchEvent(new PointerEvent('pointer' + kind, {
                    pointerType:'touch', isPrimary:true, pointerId:1, button:0, clientX:x, clientY:y, bubbles:true
                }))""", [kind, x, py])

        event('down', y)
        for j in range(1, 7):
            event('move', y + (target_y - y) * j / 6)
        expect(tile(room)).to_have_attribute('data-room-dragging', '')
        expect(list_.locator('[data-room-drop]')).to_have_count(1)
        if reverse:
            event('move', y)
        event('cancel' if cancel else 'up', y if reverse else target_y)
        expect(list_.locator('[data-room-drop]')).to_have_count(0)
        expect(drawer).to_be_visible()
        expect(get('#room-actions')).to_be_hidden()
        expect(get('#split')).to_have_attribute('data-page', 'welcome')

    drag(before_pins[1], before_pins[0])
    assert ordered_ids(True) == before_pins[::-1]
    drag(before_pins[1], before_rooms[2], after=True)
    assert ordered_ids(True) == before_pins
    assert ordered_ids(False) == before_rooms
    drag(before_rooms[2], before_pins[0])
    moved = [before_rooms[2], *before_rooms[:2]]
    assert ordered_ids(False) == moved
    assert ordered_ids(True) == before_pins
    drag(moved[0], moved[-1], after=True, cancel=True)
    drag(moved[0], moved[-1], after=True, reverse=True)
    assert ordered_ids(False) == moved

    # A pointer-only alternative to dragging and a hardware keyboard path.
    handle(moved[0]).tap()
    options = tile(moved[0]).locator('.room-order-options')
    expect(options.get_by_role('button', name='上へ移動')).to_be_disabled()
    handle(moved[0]).tap()
    expect(options).to_have_count(0)
    handle(moved[0]).press('Enter')
    expect(options.get_by_role('button', name='下へ移動')).to_be_focused()
    page.keyboard.press('Escape')
    expect(handle(moved[0])).to_be_focused()
    expect(options).to_have_count(0)
    handle(moved[0]).tap()
    options.get_by_role('button', name='下へ移動').tap()
    assert ordered_ids(False) == [moved[1], moved[0], moved[2]]
    handle(moved[0]).press('ArrowUp')
    assert ordered_ids(False) == moved
    expect(handle(moved[0])).to_be_focused()
    expect(get('#room-actions')).to_be_hidden()

    # Reload keeps the personal browser order, not shared Hub state.
    raw = [r['id'] for r in e2e.post('chat_list_rooms')]
    assert [r for r in raw if r in regular] == before_rooms
    page.reload()
    expect(list_.locator('.room-tile')).to_have_count(5)
    open_sidebar(page)
    assert ordered_ids(False) == moved and ordered_ids(True) == before_pins

    def menu(room):
        tile(room).locator('.room-more').press('Enter')
        expect(get('#room-actions')).to_be_visible()

    # Archiving a different room must leave the open conversation/draft alone.
    sidebar_tap(page, link(moved[0]))
    name = get('#title').text_content()
    get('#body').fill('ここに下書き')
    open_sidebar(page)
    menu(moved[1])
    get('[data-room-op="archive"]').tap()
    expect(tile(moved[1])).to_have_count(0)
    expect(get('#title')).to_have_text(name)
    expect(get('#body')).to_have_value('ここに下書き')
    expect(drawer).to_be_visible()

    # Removing the active room clears its protected state, not the sidebar.
    menu(moved[0])
    get('[data-room-op="archive"]').tap()
    expect(tile(moved[0])).to_have_count(0)
    expect(get('#split')).to_have_attribute('data-page', 'welcome')
    expect(get('#body')).to_have_value('')
    expect(drawer).to_be_visible()
    expect(get('#room-actions')).to_be_hidden()

    # Active-room delete uses the same original confirmation and hold guard.
    sidebar_tap(page, link(moved[2]))
    expect(drawer).to_be_hidden()
    open_sidebar(page)
    menu(moved[2])
    get('[data-room-op="delete"]').tap()
    hold = get('#hold-room-delete')
    expect(hold).to_be_visible()
    hold.focus()
    page.keyboard.down('Space')
    expect(hold).to_have_attribute('data-held', '')
    with page.expect_response('**/api/admin_delete_room') as removal:
        page.keyboard.up('Space')
    assert removal.value.ok
    expect(tile(moved[2])).to_have_count(0)
    expect(get('#room-confirm')).to_be_hidden()
    expect(drawer).to_be_visible()
    assert ordered_ids(True) == before_pins
    assert not errors, errors


if __name__ == '__main__':
    run(exercise, 'sidebar ordering and removal')
