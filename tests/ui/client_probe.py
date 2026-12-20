"""Test-only read-only observer injected into bootClient via Playwright routing."""


def observe_client(page):
    """Install a route on app.js before navigation to expose read-only client state."""
    anchor = "wasm_bindgen.bindApp({"
    probe = (
        "window.__clientProbe = Object.freeze({"
        "get active(){return active && {loaded: active.loaded, pending: !!active.pending, box: active.box};},"
        "get replyAligned(){return !!replyAlignment;},"
        "get idle(){return !refreshing && !dirty && requests.size === 0;}"
        "});\n  "
    )

    def inject(route):
        response = route.fetch()
        assert response.ok, response.status
        body = response.text()
        assert body.count(anchor) == 1, body.count(anchor)
        headers = {
            k: v
            for k, v in response.headers.items()
            if k.lower() not in ("content-length", "content-encoding", "etag", "cache-control")
        }
        headers["cache-control"] = "no-store"
        route.fulfill(
            response=response,
            body=body.replace(anchor, probe + anchor, 1),
            headers=headers,
        )

    page.route("**/app.js", inject)
