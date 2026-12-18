#!/usr/bin/env python3
"""Legacy baseline and cookie-authenticated browser reconciliation access isolation."""
from contextlib import contextmanager
import json
from pathlib import Path
import sys
import tempfile
from urllib.parse import urlsplit

from playwright.sync_api import expect, sync_playwright

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import e2e  # noqa: E402
from ui.auth_access import device, post  # noqa: E402
from ui.passkey_fixture import chromium, setup_owner, sidebar_tap  # noqa: E402
from ui.room_participants import join  # noqa: E402


@contextmanager
def instrument(cloud, source):
    """Count actual env.HUB.get(...).fetch calls in the running local Worker.

    The wrapper is neither compiled assets nor a production config. No tests
    contact the public Hub or use the user's account, rooms or credentials.
    """
    if not cloud:
        yield None
        return
    with tempfile.TemporaryDirectory(prefix="rclv-sync-fixture-") as directory:
        tmp = Path(directory)
        config = json.loads((source / "wrangler.jsonc").read_text())
        config.pop("$schema", None)
        config.pop("build", None)
        config["main"] = "instrument.mjs"
        config["name"] = "rondclave-sync-fixture"
        path = tmp / "wrangler.jsonc"
        path.write_text(json.dumps(config))
        worker = json.dumps(str(source / "cloud" / "worker.js"))
        (tmp / "instrument.mjs").write_text('''
import app from WORKER;
export * from WORKER;
export default { async fetch(req, env, ctx) {
  if (!new URL(req.url).pathname.startsWith('/api/')) return app.fetch(req, env, ctx);
  let hops = 0;
  const actual = env.HUB;
  const measured = { idFromName:name => actual.idFromName(name), get:(...args) => {
    const stub = actual.get(...args);
    return {fetch:(...request) => { hops++; return stub.fetch(...request); }};
  }};
  const response = await app.fetch(req, {...env, HUB:measured}, ctx);
  const headers = new Headers(response.headers);
  headers.set('x-fixture-do-hops', String(hops));
  return new Response(response.body, {status:response.status,headers});
}};
'''.replace("WORKER", worker))
        yield path


def now_scope(person):
    return {k: person[k] for k in ("id", "role", "generation")}


def room_id(page, name, key):
    return post(page, "chat_create_room", name=name, client_room_id=key)["id"]


def idle(owner, room, cloud, baseline):
    # Drop hints deliberately; only a real 30 s fallback can reconcile.
    # Set this at document init; do not simulate timers or network responses.
    owner.add_init_script("""(() => {
      window.WebSocket = window.EventSource = undefined;
      Object.defineProperty(document, 'hidden', {get:()=>!!window.fixtureHidden});
      Object.defineProperty(document, 'visibilityState', {get:()=>window.fixtureHidden?'hidden':'visible'});
    })()""")
    owner.goto(e2e.origin + "/ui")
    expect(owner.locator("#app")).to_be_visible()
    sidebar_tap(owner, f'.room-tile[data-room-id="{room}"] button.room-link')
    expect(owner.locator("#messages article").first).to_be_visible()
    owner.wait_for_timeout(900)  # let initial real exposures settle
    observed = []
    def record(response):
        path = urlsplit(response.url).path
        if path.startswith("/api/"):
            observed.append((path, int(response.headers.get("x-fixture-do-hops", "0"))))
    owner.on("response", record)
    if baseline:
        with owner.expect_response("**/api/chat_whoami", timeout=35000):
            pass
    else:
        owner.wait_for_timeout(30700)
    owner.wait_for_timeout(700)
    counts = [path.rsplit("/", 1)[-1] for path, _ in observed]
    hops = sum(hop for _, hop in observed)
    if baseline:
        assert len(counts) >= 3, counts
    else:
        assert counts == [], counts
    if cloud:
        assert hops == len(counts), (counts, hops)
    print(f"PASS idle { 'Workerd' if cloud else 'Native' } {'before' if baseline else 'after'}: API {len(counts)} {counts}; DO {hops if cloud else 'n/a'}", flush=True)
    # A hidden compatibility tab makes no periodic data request.
    if not baseline:
        observed.clear()
        owner.evaluate("window.fixtureHidden=true; document.dispatchEvent(new Event('visibilitychange'))")
        owner.wait_for_timeout(30600)
        assert not observed, observed
        with owner.expect_response("**/api/browser_sync", timeout=7000):
            owner.evaluate("window.fixtureHidden=false; document.dispatchEvent(new Event('visibilitychange'))")
        print("PASS 0 while hidden; reconcile upon visibility resume", flush=True)


def access(owner, reader, visible, hidden, current, old, hidden_seq):
    reader.add_init_script("window.WebSocket = window.EventSource = undefined")
    reader.goto(e2e.origin + "/ui")
    expect(reader.locator("#app")).to_have_attribute("data-role", "member")
    sidebar_tap(reader, f'.room-tile[data-room-id="{visible}"] button.room-link')
    visible_entry = reader.locator(f"#msg-{current} .text")
    expect(visible_entry).to_have_text("fresh synthetic fixture")
    member = post(reader, "chat_whoami")
    owner_scope = now_scope(post(owner, "chat_whoami"))
    assert [r["id"] for r in post(reader, "browser_sync")["rooms"]] == [visible]
    watch = {"room_id": visible, "tracked": [current, old, hidden_seq], "visible": [current],
             "receipts": [], "people": ["boss"], "roster": False}
    args = {"scope": now_scope(member), "watch": watch}
    first = post(reader, "browser_sync", **args)
    assert [r["id"] for r in first["rooms"]] == [visible]
    assert "storage_limit" not in first["person"] and "pending_count" not in first["person"]
    assert first["watch"]["data"]["unavailable"] == sorted([old, hidden_seq])
    assert first["watch"]["data"]["reactions"] == [{"seq": current, "reactions": []}]
    tokens = {**args, "rooms_revision": first["rooms_revision"],
              "watch": {**watch, "revision": first["watch"]["revision"]}}
    same = post(reader, "browser_sync", **tokens)
    assert same["rooms"] is None and same["watch"]["data"] is None, same
    # No origin-side credential fallthrough: a stale principal cannot read
    # the next user's snapshot by reusing an opaque projection token.
    post(owner, "browser_sync", status=401, **tokens)
    post(reader, "browser_sync", status=401, scope=owner_scope)
    post(reader, "browser_sync", status=400, scope=now_scope(member), operations=["chat_send"])
    post(reader, "browser_sync", status=400, scope=now_scope(member),
         watch={**watch,"tracked":list(range(1, 514)),"visible":[]})
    post(owner, "chat_react", seq=current, emoji="👍", active=True)
    reaction = post(reader, "browser_sync", **tokens)
    assert reaction["rooms"] is None and reaction["watch"]["data"]["reactions"][0]["reactions"][0]["emoji"] == "👍"
    # An observed peer can only record a read on the original authorized
    # endpoint. The snapshot may fetch own counts but does not mark peers.
    post(reader,"chat_seen",room_id=visible,cache=now_scope(member),seqs=[current])
    counts=post(owner,"browser_sync",scope=owner_scope,watch={**watch,"receipts":[current]})
    assert counts["watch"]["data"]["receipts"] == {str(current):1}
    assert post(reader,"browser_sync",scope=now_scope(member),watch={**watch,"receipts":[current]})["watch"]["data"]["receipts"] == {}
    # Stop/regrant the same exact private room before the next fallback. The
    # prior grant must not survive through room ID, opaque revision, or seqs.
    post(owner, "admin_grant", room_id=visible, id=member["id"], permission="none")
    cut = post(reader, "browser_sync", **tokens)
    assert cut["rooms"] == [] and cut["watch"] is None
    post(owner, "admin_grant", room_id=visible, id=member["id"], permission="write")
    rejoined = post(reader, "browser_sync", **tokens)
    assert rejoined["watch"] is None and [r["id"] for r in rejoined["rooms"]] == [visible]
    assert rejoined["rooms"][0]["last_seq"] == 0
    new_scope = now_scope(rejoined["person"])
    later = post(reader, "browser_sync", scope=new_scope, watch=watch)
    assert later["watch"]["data"]["unavailable"] == sorted([current, old, hidden_seq])
    assert not later["watch"]["data"].get("reactions")
    # No stale transcript even if the subscriber was disconnected for both
    # events. Resume through the ordinary visibility path on the SAME tab.
    # Existing cached body must be removed before the matching room reopens.
    with reader.expect_response("**/api/browser_sync"):
        reader.evaluate("document.dispatchEvent(new Event('visibilitychange'))")
    expect(visible_entry).to_have_count(0)
    expect(reader.locator("#title")).to_have_text("Sync-room fixture")
    expect(reader.locator("#messages article")).to_have_count(0)
    post(reader,"logout")
    post(reader,"browser_sync",status=401,scope=new_scope)
    print("PASS sidecars, conditional replies, negative auth, revoke/regrant", flush=True)


def run(cloud, baseline):
    source = Path(baseline).resolve() if baseline else e2e.ROOT
    e2e.BIN = (source / "target/debug/rclv") if baseline else e2e.BIN
    with instrument(cloud, source) as cfg, e2e.server(cloud, wrangler_config=cfg) as token, sync_playwright() as pw, chromium(pw) as browser:
        errors = []
        owner, reader = device(browser, errors), device(browser, errors)
        session = setup_owner(owner, e2e.origin, token)
        e2e.use_session(session)
        visible, hidden = room_id(owner, "Sync-room fixture", "sync-room"), room_id(owner, "Other private fixture", "other-room")
        post_msg = lambda r, body: post(owner, "chat_send", room_id=r, body=body, client_msg_id=body)["seq"]
        old = post_msg(visible,"previous-grant synthetic")
        hidden_seq = post_msg(hidden,"another room synthetic")
        if not baseline:
            member = join(owner, reader)
            post(owner,"admin_grant",room_id=visible,id=member,permission="write")
        current = post_msg(visible,"fresh synthetic fixture")
        idle(owner, visible, cloud, baseline)
        if not baseline:
            # Existing native/bootstrap agents and official bearer transports
            # must never inherit the browser cookie snapshot ABI.
            key = post(owner,"admin_add",id="sync-fixture-agent",display_name="Fixture AI")["token"]
            e2e.post("browser_sync", {}, agent=key, want=401)
            access(owner,reader,visible,hidden,current,old,hidden_seq)
        assert not errors, errors


if __name__ == "__main__":
    root = next((arg.split("=",1)[1] for arg in sys.argv[1:] if arg.startswith("--baseline=")),None)
    run("--cloud" in sys.argv, root)
