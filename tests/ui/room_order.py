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

    def link(room):
        return tile(room).locator('.room-link')

    before_pins, before_rooms = ordered_ids(True), ordered_ids(False)
    assert set(before_pins) == set(pinned) and set(before_rooms) == set(regular)
    assert [pin for _, pin in order()] == [True] * 2 + [False] * 3
    expect(list_.locator('.room-order,.room-order-options')).to_have_count(0)
    centers = list_.locator('.folio').evaluate_all("""marks => marks.map(mark => {
        const ink = mark.querySelector('svg') || document.createRange();
        if (ink instanceof Range) ink.selectNodeContents(mark);
        const r = ink.getBoundingClientRect();
        return (r.left + r.right) / 2;
    })""")
    assert max(centers) - min(centers) <= 2, centers

    cdp = None if '--webkit' in sys.argv else page.context.new_cdp_session(page)

    def drag(room, target, *, after=False, cancel=False, reverse=False, menu=False, by=0.3):
        source = link(room)
        expect(source).to_be_visible()
        r = source.bounding_box()
        t = tile(target).bounding_box()
        x, y = r['x'] + r['width'] * by, r['y'] + r['height'] / 2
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
        if menu:
            expect(get('#room-actions')).to_be_visible()
            expect(page.locator('.room-drag-preview')).to_have_count(0)
        else:
            page.wait_for_timeout(255)
        for j in range(1, 7):
            event('move', y + (target_y - y) * j / 6)
        expect(tile(room)).to_have_attribute('data-room-dragging', '')
        expect(list_.locator('[data-room-drop]')).to_have_count(1)
        preview = get('.room-drag-preview')
        expect(preview).to_be_visible()
        expect(preview).to_have_attribute('inert', '')
        page.wait_for_function(
            "y => Math.abs(document.querySelector('.room-drag-preview').getBoundingClientRect().top"
            " + document.querySelector('.room-drag-preview').offsetHeight/2 - y) < 2",
            arg=target_y)
        assert preview.locator('.room-name').text_content() == source.locator('.room-name').text_content()
        if reverse:
            event('move', y)
        event('cancel' if cancel else 'up', y if reverse else target_y)
        expect(list_.locator('[data-room-drop]')).to_have_count(0)
        expect(preview).to_have_count(0)
        expect(drawer).to_be_visible()
        expect(get('#room-actions')).to_be_hidden()
        expect(get('#split')).to_have_attribute('data-page', 'welcome')

    drag(before_pins[1], before_pins[0], by=.1)
    assert ordered_ids(True) == before_pins[::-1]
    drag(before_pins[1], before_rooms[2], after=True)
    assert ordered_ids(True) == before_pins
    assert ordered_ids(False) == before_rooms
    drag(before_rooms[2], before_pins[0], menu=True, by=.80)
    moved = [before_rooms[2], *before_rooms[:2]]
    assert ordered_ids(False) == moved
    assert ordered_ids(True) == before_pins
    drag(moved[0], moved[-1], after=True, cancel=True)
    drag(moved[0], moved[-1], after=True, reverse=True)
    assert ordered_ids(False) == moved

    # A focused row can reorder through an unobtrusive hardware shortcut.
    # A plain arrow still belongs to navigation/scrolling, not reordering.
    link(moved[0]).press('ArrowDown')
    assert ordered_ids(False) == moved
    link(moved[0]).press('Alt+ArrowDown')
    assert ordered_ids(False) == [moved[1], moved[0], moved[2]]
    expect(link(moved[0])).to_be_focused()
    link(moved[0]).press('Alt+ArrowUp')
    assert ordered_ids(False) == moved
    expect(link(moved[0])).to_be_focused()
    expect(get('#room-actions')).to_be_hidden()

    if cdp:
        # A quick fling from the body of a room row remains ordinary scroll.
        page.set_viewport_size({'width': 390, 'height': 430})
        scroller = get('#sidebar .sidebar-body')
        page.wait_for_function("() => { const n = document.querySelector('#sidebar .sidebar-body'); "
                               "return n.scrollHeight > n.clientHeight }")
        r = tile(moved[0]).bounding_box()
        x, y = r['x'] + r['width'] * .5, r['y'] + r['height'] * .5
        def fling(kind, y):
            cdp.send('Input.dispatchTouchEvent', {'type': kind, 'touchPoints':
                [] if kind == 'touchEnd' else [{'id': 1, 'x': x, 'y': y}]})
        fling('touchStart', y)
        for dy in (27, 50, 79, 105):
            fling('touchMove', y - dy)
        fling('touchEnd', y - 105)
        page.wait_for_function("() => document.querySelector('#sidebar .sidebar-body').scrollTop > 0")
        expect(get('.room-drag-preview')).to_have_count(0)
        expect(get('#room-actions')).to_be_hidden()
        assert ordered_ids(False) == moved
        page.set_viewport_size({'width': 390, 'height': 900})
        scroller.evaluate('el => { el.scrollTop = 0 }')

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
