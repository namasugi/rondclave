"""Assert the pressed control and the first confirmation frame coincide."""

from playwright.sync_api import expect


def open_confirmation(action, dialog, activate=None, *, motion=True):
    # Capture the source at activation, before a swipe button/menu unmounts.
    action.evaluate("""(b,id) => {
      let source;
      b.addEventListener('click', () => { source = b.getBoundingClientRect().toJSON(); },
        {capture:true, once:true});
      // The previously registered click handler opened the sheet.
      b.addEventListener('click', () => {
        const card = document.getElementById(id).querySelector('.delete-card');
        const [flight] = card.getAnimations();
        const frames = flight?.effect.getKeyframes();
        card.dataset.testFlight = JSON.stringify({source, frames});
      }, {once:true});
    }""", dialog.get_attribute("id"))
    (activate or action.tap)()
    expect(dialog).to_be_visible()
    card = dialog.locator(".delete-card")
    data = card.evaluate("""async el => {
      const flight = JSON.parse(el.dataset.testFlight);
      await Promise.allSettled(el.getAnimations().map(a => a.finished));
      delete el.dataset.testFlight;
      return {...flight, rect:el.getBoundingClientRect().toJSON()};
    }""")
    expect(card).to_have_css("border-top-width", "0px")
    assert dialog.evaluate("el => el.matches(':modal')")
    assert 0 < data["rect"]["height"] <= dialog.bounding_box()["height"]
    if not motion:
        assert "frames" not in data, data
        return
    first, growing, last = data["frames"]
    source, rect = data["source"], data["rect"]
    sx, sy = map(float, first["scale"].split())
    gx, gy = map(float, growing["scale"].split())
    dx, dy = [float(value.removesuffix("px")) for value in first["translate"].split()]
    assert 0 < sx < gx < 1 and 0 < sy < gy < 1, data
    assert last["scale"] == "1", data
    assert abs(source["width"] - rect["width"] * sx) < 1, data
    assert abs(source["height"] - rect["height"] * sy) < 1, data
    assert abs(source["x"] + source["width"]/2 - rect["x"] - rect["width"]/2 - dx) < 2, data
    assert abs(source["y"] + source["height"]/2 - rect["y"] - rect["height"]/2 - dy) < 2, data
