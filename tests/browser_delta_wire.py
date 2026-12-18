#!/usr/bin/env python3
"""Native SSE wire test. Seeds only a disposable fixture session; no user data."""
import contextlib
import hashlib
import hmac
import json
import os
import secrets
import sqlite3
import time
from unittest.mock import patch

import e2e


def fixture_cookie():
    home=e2e.token_file.parent
    assert home.name.startswith("rondclave-test-") and (home/"rondclave.sqlite3").is_file()
    token=secrets.token_hex(32)
    owner_hash=hashlib.sha256((home/"owner.token").read_text().strip().encode()).hexdigest()
    payload=json.dumps(["browser-session",token],separators=(",",":"))
    digest=hmac.new(owner_hash.encode(),payload.encode(),hashlib.sha256).hexdigest()
    now=int(time.time())
    with sqlite3.connect(home/"rondclave.sqlite3") as db:
        db.execute("INSERT INTO passkeys(id,identity_id,user_id,credential,stamp,created_at) VALUES(?,?,?,?,?,?)",
                   ("synthetic-pk","boss","synthetic-user","{}","synthetic-test",now))
        db.execute("INSERT INTO browser_sessions(hash,passkey_id,created_at,expires) VALUES(?,?,?,?)",
                   (digest,"synthetic-pk",now,now+300))
    return f"rondclave={token}"


def stream(room):
    peer=e2e.fixture_connection(5)
    peer.request("POST","/events/live",json.dumps({"room":room}),
                 {"Content-Type":"application/json","Origin":e2e.origin,"Cookie":e2e.cookie})
    response=peer.getresponse()
    assert response.status==200 and response.getheader("Cache-Control")=="no-store"
    return peer,response


def read(response,index):
    line=response.readline()
    assert line.startswith(b"data: ")
    data=json.loads(line[6:])
    assert data["cursor"]==index
    assert response.readline()==b"\n"
    return data


def run():
    with patch.dict(os.environ,{"RCLV_BROWSER_DELTA":"1"}),e2e.server(False):
        e2e.cookie=fixture_cookie()
        with contextlib.closing(e2e.fixture_connection(5)) as bootstrap:
            bootstrap.request("POST","/api/browser_sync","{}",
                              {"Content-Type":"application/json","Origin":e2e.origin,"Cookie":e2e.cookie})
            reply=bootstrap.getresponse()
            assert reply.status==200 and reply.getheader("X-Rondclave-Live")=="3-sse"
            release=json.loads(reply.getheader("X-Rondclave-Release"))
            assert json.loads(reply.read())["person"]["id"]=="boss"
        a=e2e.post("chat_create_room",{"name":"wire active","client_room_id":"active"})["id"]
        b=e2e.post("chat_create_room",{"name":"wire inactive","client_room_id":"inactive"})["id"]
        def send(room,body):
            return e2e.post("chat_send",{"room_id":room,"body":body,"client_msg_id":body})
        send(a,"baseline body")
        peer,response=stream(a)
        try:
            first=read(response,1)
            assert first["type"]=="snapshot" and first["room"]==a and first["release"]==release
            assert first["value"]["page"]["messages"][0]["body"]=="baseline body"
            posted=send(a,"healthy actual stream")
            assert read(response,2)["value"]["message"]["body"]=="healthy actual stream"
            send(b,"inactive inaccessible on stream")
            metadata=read(response,3)
            assert metadata["value"]["room_updates"][0]["id"]==b
            assert "inactive inaccessible" not in json.dumps(metadata)
            e2e.post("chat_delete",{"seq":posted["seq"]})
            deleted=read(response,4)["value"]
            assert deleted["deleted_seq"]==posted["seq"] and deleted["message"]["body"]==""
        finally:
            peer.close()
        send(a,"gap committed while disconnected")
        peer,response=stream(a)
        try:
            observed=read(response,1)
            assert observed["value"]["page"]["messages"][-1]["body"]=="gap committed while disconnected"
            e2e.post("logout")
            assert read(response,2)["type"]=="session"
            assert response.readline()==b""
        finally:
            peer.close()
    print("PASS Native real authorized SSE: snapshot, active body, inactive metadata, delete, gap recovery, sign-out")


if __name__=="__main__":
    run()
