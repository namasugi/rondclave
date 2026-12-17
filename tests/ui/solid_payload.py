#!/usr/bin/env python3
"""Verify the checked-in Solid payload is byte-identical on both entrypoints."""
import hashlib
import json
import re
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import e2e  # noqa: E402


def served_app(cloud):
    with e2e.server(cloud):
        conn = e2e.fixture_connection(20)
        try:
            conn.request("GET", "/app.js")
            response = conn.getresponse()
            assert response.status == 200, response.status
            assert response.getheader("Content-Type").startswith("text/javascript")
            body = response.read()
        finally:
            conn.close()
        match = re.match(br"'use strict';\nconst runningAppRelease = (.+);\n", body)
        assert match, "the update controller's release stamp must be present"
        assert re.fullmatch("[0-9a-f]{64}", json.loads(match[1])["build"])
        return body[match.end():]


if __name__ == "__main__":
    expected = Path("web/solid-ui.js").read_bytes() + b"\n" + Path("web/app.js").read_bytes()
    assert served_app(False) == expected
    assert served_app(True) == expected
    print("native + Workerd: identical /app.js payload ·", hashlib.sha256(expected).hexdigest())
