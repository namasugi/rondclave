#!/usr/bin/env python3
"""Actual local Workerd /ws/live with a fresh software WebAuthn fixture.

No browser/account state, product credentials, outside endpoints, or public ports.
The normal live HTTP and WebAuthn verifiers are unmodified.
"""
import base64
import contextlib
from http.cookies import SimpleCookie
import hashlib
import json
import os
from pathlib import Path
import secrets
import ssl
import sys
from urllib.parse import urlsplit

from cryptography.hazmat.primitives.asymmetric import ec
from websockets.sync.client import connect
from websockets.exceptions import InvalidStatus

sys.dont_write_bytecode = True
import e2e
from ui.browser_sync import instrument


def b64(data):
    return base64.urlsafe_b64encode(data).rstrip(b"=").decode()


def cbor(obj):
    """The small CBOR subset used by this fixed 'none' virtual authenticator."""
    def head(major, n):
        if n < 24:
            return bytes([(major << 5) | n])
        if n < 256:
            return bytes([(major << 5) | 24,n])
        return bytes([(major << 5) | 25]) + n.to_bytes(2,"big")
    if isinstance(obj,int):
        return head(0,obj) if obj>=0 else head(1,-1-obj)
    if isinstance(obj,str):
        txt=obj.encode()
        return head(3,len(txt))+txt
    if isinstance(obj,bytes):
        return head(2,len(obj))+obj
    if isinstance(obj,dict):
        return head(5,len(obj))+b"".join(cbor(k)+cbor(v) for k,v in obj.items())
    raise ValueError("unexpected fixture CBOR type")


def register(token):
    start=e2e.post("auth/begin",{"mode":"setup","token":token})
    assert urlsplit(e2e.origin).hostname=="localhost"
    assert start["options"]["rp"]["id"]=="localhost"
    numbers=ec.generate_private_key(ec.SECP256R1()).public_key().public_numbers()
    # EC2/ES256 P-256; presence, UV and attested-credential flags. Private key
    # is ephemeral; this fixture uses setup only, not future sign-in.
    cose=cbor({1:2,3:-7,-1:1,-2:numbers.x.to_bytes(32,"big"),-3:numbers.y.to_bytes(32,"big")})
    identity=secrets.token_bytes(32)
    signed=(hashlib.sha256(b"localhost").digest()+b"\x45"+bytes(20)
            +len(identity).to_bytes(2,"big")+identity+cose)
    client={"type":"webauthn.create","challenge":start["options"]["challenge"],
            "origin":e2e.origin,"crossOrigin":False}
    attestation=cbor({"fmt":"none","attStmt":{},"authData":signed})
    payload={"ticket":start["ticket"],"response":{"id":b64(identity),"rawId":b64(identity),"type":"public-key",
              "clientExtensionResults":{"credProps":{"rk":True}},"response":{
                  "clientDataJSON":b64(json.dumps(client).encode()),"attestationObject":b64(attestation)
              }}}
    with contextlib.closing(e2e.fixture_connection(8)) as http:
        http.request("POST","/auth/finish",json.dumps(payload),{
            "Content-Type":"application/json","Origin":e2e.origin})
        r=http.getresponse()
        assert r.status==200,("fixture WebAuthn",r.status)
        assert json.loads(r.read())["status"]=="signed_in"
        cookie=SimpleCookie(r.getheader("Set-Cookie"))["__Host-rondclave"]
        assert cookie["secure"] and cookie["httponly"]
        e2e.cookie=f"__Host-rondclave={cookie.value}"


def snapshot():
    with contextlib.closing(e2e.fixture_connection(8)) as http:
        http.request("POST","/api/browser_sync","{}",{
            "Content-Type":"application/json","Origin":e2e.origin,"Cookie":e2e.cookie})
        r=http.getresponse()
        assert r.status==200 and r.getheader("X-Rondclave-Live")=="3-ws"
        assert r.getheader("x-fixture-do-hops")=="1"
        return json.loads(r.read()),json.loads(r.getheader("X-Rondclave-Release"))


def read(wire, kind, seq, room, release):
    f=json.loads(wire.recv(timeout=6))
    assert f["type"]==kind and f["cursor"]==seq and f["room"]==room
    assert f["release"]==release
    return f["value"]


def run():
    log=Path(os.environ["RCLV_WIRE_LOG"]) if "RCLV_WIRE_LOG" in os.environ else None
    with instrument(True,e2e.ROOT) as cfg,e2e.server(True,variables={"RCLV_BROWSER_DELTA":"1"},
                                                       wrangler_config=cfg,log_path=log) as setup:
        register(setup)
        a=e2e.post("chat_create_room",{"name":"WS active fixture","client_room_id":"ws-active"})["id"]
        b=e2e.post("chat_create_room",{"name":"WS other fixture","client_room_id":"ws-other"})["id"]
        post=lambda room,text:e2e.post("chat_send",{"room_id":room,"body":text,"client_msg_id":text})
        boot,release=snapshot()
        assert boot["person"]["id"]=="boss"
        # This self-signed test TLS socket is fixed to localhost and never
        # accepts request-controlled addresses or real credentials.
        wsurl=f"wss://localhost:{e2e.port}/ws/live"
        ssl_test=ssl._create_unverified_context()
        def upgrade(protocols):
            return connect(wsurl,origin=e2e.origin,additional_headers={"Cookie":e2e.cookie},
                           ssl=ssl_test,proxy=None,open_timeout=10,close_timeout=2,compression=None,
                           subprotocols=protocols)
        try:
            with upgrade([]):
                raise AssertionError("delta upgrade requires the authenticated admission")
        except InvalidStatus as denied:
            assert denied.response.status_code==401
        def peer(init):
            return upgrade(["rclv-delta-v3",init["live_admission"]])
        with peer(boot) as wire:
            assert wire.subprotocol=="rclv-delta-v3"
            post(a,"between upgrade and scoped baseline")
            try:
                wire.recv(timeout=.3)
                raise AssertionError("no room data is emitted before a scope is selected")
            except TimeoutError:
                pass
            wire.send(json.dumps({"type":"scope","request":1,"room":a}))
            base=read(wire,"snapshot",1,a,release)
            assert base["generation"]==boot["person"]["generation"]
            assert base["page"]["messages"][-1]["body"]=="between upgrade and scoped baseline"
            evt=post(a,"actual authorized WebSocket body")
            assert read(wire,"delta",2,a,release)["message"]["body"]=="actual authorized WebSocket body"
            post(b,"inactive body not part of the stream")
            inactive=read(wire,"delta",3,a,release)
            assert inactive["room_updates"][0]["id"]==b and "message" not in inactive
            wire.send("rclv-delta-ping/v3")
            assert wire.recv(timeout=6)=="rclv-delta-pong/v3"
            e2e.post("chat_delete",{"seq":evt["seq"]})
            assert read(wire,"delta",4,a,release)["deleted_seq"]==evt["seq"]
            wire.send(json.dumps({"type":"scope","request":2,"room":b}))
            switched=read(wire,"scope",5,b,release)
            assert switched["request"]==2 and switched["page"]["messages"][-1]["body"]=="inactive body not part of the stream"
        post(a,"only send a missing message in the fresh baseline")
        reconnect,_=snapshot()
        with peer(reconnect) as wire:
            wire.send(json.dumps({"type":"scope","request":1,"room":a}))
            page=read(wire,"snapshot",1,a,release)["page"]
            assert page["messages"][-1]["body"]=="only send a missing message in the fresh baseline"
    print("PASS Workerd real WebAuthn + declared WebSocket, scoped data and delete, metadata-only inactive, ping, release witness, reconnect",flush=True)


if __name__=="__main__":
    run()
