#!/usr/bin/env python3
"""Native's advertised SSE wins behind a synthetic loopback-only HTTPS frontend."""
import contextlib
import http.client
import http.server
from pathlib import Path
import ssl
import subprocess
import sys
import tempfile
from threading import Thread
from urllib.parse import urlsplit

from playwright.sync_api import expect, sync_playwright

sys.dont_write_bytecode=True
sys.path.insert(0,str(Path(__file__).resolve().parents[1]))
import e2e
from ui.auth_access import device,post
from ui.browser_delta import enabled,room_id
from ui.passkey_fixture import chromium,setup_owner,sidebar_tap


@contextlib.contextmanager
def frontend(upstream):
    # Test-only TLS terminator translating ONLY its synthetic same-origin
    # requests into the core's pre-existing fixed HTTP loopback origin.
    # Never deploy this fixture or allow a non-loopback peer.
    class Handler(http.server.BaseHTTPRequestHandler):
        protocol_version="HTTP/1.1"
        def log_message(self,*_): pass
        def do_GET(self): self.forward()
        def do_POST(self): self.forward()
        def forward(self):
            facade=f"https://localhost:{self.server.server_port}"
            direct=f"http://localhost:{upstream}"
            if self.headers.get("Host")!=f"localhost:{self.server.server_port}" or self.headers.get("Origin") not in (None,facade):
                self.send_error(403)
                return
            body=self.rfile.read(int(self.headers.get("Content-Length","0")))
            safe={k:self.headers[k] for k in ("Content-Type","Cookie","X-Rondclave-Screen","Sec-Fetch-Site") if k in self.headers}
            safe["Host"]=f"localhost:{upstream}"
            if "Origin" in self.headers:
                safe["Origin"]=direct
            with contextlib.closing(http.client.HTTPConnection("localhost",upstream,timeout=24)) as conn:
                conn.request(self.command,self.path,body or None,safe)
                reply=conn.getresponse()
                self.send_response(reply.status)
                for k,v in reply.getheaders():
                    if k.lower() not in {"connection","transfer-encoding","content-length","date","server"}:
                        self.send_header(k,v)
                self.send_header("Connection","close")
                self.close_connection=True
                self.end_headers()
                try:
                    if reply.getheader("Content-Type")=="text/event-stream":
                        while chunk:=reply.read1(16384):
                            self.wfile.write(chunk)
                            self.wfile.flush()
                    else:
                        self.wfile.write(reply.read())
                except (BrokenPipeError,ConnectionResetError,http.client.IncompleteRead):
                    pass
    with tempfile.TemporaryDirectory(prefix="rclv-loopback-tls-") as tmp:
        pem=Path(tmp)/"fixture.pem"
        key=Path(tmp)/"fixture.key"
        subprocess.run(["openssl","req","-x509","-newkey","rsa:2048","-nodes","-subj","/CN=localhost",
                        "-days","1","-keyout",key,"-out",pem],check=True,
                       stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL)
        ctx=ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        ctx.load_cert_chain(pem,key)
        with http.server.ThreadingHTTPServer(("127.0.0.1",0),Handler) as server:
            server.socket=ctx.wrap_socket(server.socket,server_side=True)
            thread=Thread(target=server.serve_forever,daemon=True)
            thread.start()
            yield f"https://localhost:{server.server_port}"
            server.shutdown()
            thread.join()


def run():
    with enabled(False) as token,sync_playwright() as pw,chromium(pw) as browser:
        errors=[]
        owner=device(browser,errors)
        session=setup_owner(owner,e2e.origin,token)
        room=room_id(owner,"Native TLS fixture","native-tls")
        with frontend(e2e.port) as origin:
            ctx=browser.new_context(ignore_https_errors=True,has_touch=True)
            ctx.add_cookies([{"name":session["name"],"value":session["value"],"url":origin,"httpOnly":True,"secure":True}])
            page=ctx.new_page()
            requests=[]
            page.on("request",lambda r:requests.append(urlsplit(r.url).path))
            page.on("websocket",lambda s:requests.append(urlsplit(s.url).path))
            with page.expect_response("**/api/browser_sync") as boot:
                page.goto(origin+"/ui")
            assert boot.value.headers.get("x-rondclave-live")=="3-sse"
            expect(page.locator("#app")).to_be_visible()
            with page.expect_response("**/events/live") as new_scope:
                sidebar_tap(page,f'.room-tile[data-room-id="{room}"] button.room-link')
            assert new_scope.value.status==200
            post(owner,"chat_send",room_id=room,body="native HTTPS delta fixture",
                 client_msg_id="native-https-delta")
            expect(page.get_by_text("native HTTPS delta fixture",exact=True)).to_be_visible()
            assert requests.count("/api/browser_sync")==1 and "/ws/live" not in requests and "/api/chat_read" not in requests,requests
            ctx.close()
        assert not errors,errors
    print("PASS genuine TLS browser takes the authenticated Native SSE transport; one cold API and real delta",flush=True)


if __name__=="__main__":
    run()
