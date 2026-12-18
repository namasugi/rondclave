#!/usr/bin/env python3
"""Exact legacy cap and new regular registration share one real local Hub."""
from contextlib import closing
from pathlib import Path
import secrets
import sqlite3
import tempfile
from unittest.mock import patch
import uuid

from playwright.sync_api import expect, sync_playwright

import e2e
from e2e import post
import muse_service_http as legacy
from muse_wake_product_http import BASE, REGULAR, REGULAR_API, inventory, register_regular_ui, request, sha, ui
from muse_web_http import grant, mkroom, send
from ui.passkey_fixture import login_owner, owner_page, setup_owner

PILOT = "old-muse-capped"
MUSE = legacy.MUSE
OLD = legacy.BASE

def change_regular(state, field, value):
    """Mutate only a known synthetic fixture after local Workerd has stopped."""
    assert field in {"kind","expires"}
    used = 0
    for path in state.rglob("*.sqlite"):
        with closing(sqlite3.connect(path)) as db:
            table = db.execute("SELECT 1 FROM sqlite_master WHERE type='table' AND name='muse_services'").fetchone()
            if table is None:
                continue
            assert {row[0] for row in db.execute("SELECT agent_id FROM muse_services")} == {PILOT, MUSE}
            result = db.execute("UPDATE identities SET kind=? WHERE id=?" if field=="kind"
                                else "UPDATE muse_services SET expires=? WHERE agent_id=?", (value,MUSE))
            used += result.rowcount
            db.commit()
    assert used == 1

def plain_status(path, want):
    with closing(e2e.fixture_connection(5)) as conn:
        conn.request("GET", path)
        r=conn.getresponse()
        assert r.status == want
        r.read()

def run():
    with (tempfile.TemporaryDirectory(prefix="muse-coexistence-") as tmp,
          sync_playwright() as pw, owner_page(pw,True) as page):
        port=e2e.free_port()
        state=Path(tmp)/"state"
        same=lambda: patch.object(e2e,"free_port",side_effect=[port,e2e.free_port()])
        legacy_chat,normal_chat=(str(uuid.uuid4()) for _ in range(2))
        wake="rmw2_"+secrets.token_hex(32)
        with same(), e2e.server(True,persist=state) as setup:
            e2e.use_session(setup_owner(page,e2e.origin,setup))
            pilot=mkroom("capped-unchanged")
            normal=mkroom("ordinary")
            for agent in (PILOT,MUSE):
                post("admin_add",{"id":agent,"display_name":agent,"kind":"muse"})
            grant(PILOT,pilot,"write")
            grant(MUSE,normal,"write")
            # The old identity is deliberately also granted this different
            # room in the fixture. Its provider credential remains capped.
            grant(PILOT,normal,"write")
        legacy_cfg={"RCLV_MUSE_WEB":"1","RCLV_MUSE_WEB_AGENT":PILOT,
                    "RCLV_MUSE_WEB_ROOM":pilot,"RCLV_MUSE_SERVICE":"1"}
        with same(), e2e.server(True,persist=state,variables=legacy_cfg), patch.object(legacy,"MUSE",PILOT):
            e2e.use_session(login_owner(page,e2e.origin))
            legacy_key=legacy.register()
            legacy.bind(pilot,legacy_chat,reply=True)
            assert legacy.call("me",{"chat_id":legacy_chat},key=legacy_key)["room_id"]==pilot
            plain_status(REGULAR+"service",404)
            request("routes",key=wake,want=404)
        both=legacy_cfg|{"RCLV_MUSE_REGULAR":"1","RCLV_MUSE_REGULAR_AGENT":MUSE,
                         "RCLV_MUSE_WAKE_PRODUCT":"1","RCLV_MUSE_WAKE_PRODUCT_SHA256":sha(wake)}
        with same(), e2e.server(True,persist=state,variables=both):
            e2e.use_session(login_owner(page,e2e.origin))
            request("routes",key=wake,want=401)
            assert page.goto(e2e.origin+BASE+"settings").status==200
            expect(page.get_by_role("link",name="最初のMuse登録を続ける")).to_be_visible()
            assert not page.get_by_role("button",name="Museを招待").count()
            normal_key=register_regular_ui(page,reused=False)
            assert legacy.KEY.fullmatch(normal_key)
            with patch.object(legacy,"BASE",REGULAR_API):
                assert legacy.call("me",key=normal_key)=={"authenticated":True}
                legacy.call("me",key=legacy_key,want=401)
                legacy.call("me",{"chat_id":legacy_chat},key=normal_key,want=401)
                legacy.bind(normal,normal_chat,reply=True)
                assert legacy.call("me",{"chat_id":normal_chat},key=normal_key)["room_id"]==normal
            assert inventory(wake)=={}
            assert page.goto(e2e.origin+BASE+"settings").status==200
            ui(page,"ordinary","Museを招待").click()
            assert set(inventory(wake))=={sha(normal_chat)}
            with patch.object(legacy,"MUSE",PILOT):
                assert legacy.call("me",{"chat_id":legacy_chat},key=legacy_key)["room_id"]==pilot
                assert legacy.call("me",key=legacy_key)=={"authenticated":True}
                assert [row["room_id"] for row in legacy.status()["rows"]]==[pilot]
                legacy.call("me",key=normal_key,want=401)
                legacy.call("me",{"chat_id":normal_chat},key=legacy_key,want=401)
                legacy.call(OLD+"confirm-invitation",{"chat_id":legacy_chat},key=legacy_key,want=404)
            event=send(pilot,"Within the original synthetic cap")
            assert event["seq"] > 0
            assert all(row["side_chat_hash"] != sha(legacy_chat) for row in inventory(wake).values())
            paused=post("admin_control",{"paused":True})
            assert page.goto(e2e.origin+BASE+"settings").status==200
            expect(page.get_by_text("Rondclaveが一時停止中です。自動起動の登録は残っています。")).to_be_visible()
            assert not page.get_by_role("button",name="Museを招待").count()
            post("admin_control",{"paused":False,"epoch":paused["epoch"]})
            assert set(inventory(wake))=={sha(normal_chat)}
        change_regular(state,"kind","codex")
        with same(), e2e.server(True,persist=state,variables=both):
            e2e.use_session(login_owner(page,e2e.origin))
            with patch.object(legacy,"BASE",REGULAR_API):
                assert legacy.call("owner/status",{},want=401)["error"]["code"]=="UNAUTHORIZED"
                denied=legacy.call("owner/issue",{"expected_version":"1"*64,"ttl_s":3600},want=401)
                assert "key" not in denied
                legacy.call("owner/bind",{"expected_version":"1"*64,"room_id":normal,
                                            "chat_id":normal_chat,"subscribe":True},want=401)
                legacy.call("me",key=normal_key,want=401)
                legacy.call("me",{"chat_id":normal_chat},key=normal_key,want=401)
            request("routes",key=wake,want=401)
            assert legacy.call("me",{"chat_id":legacy_chat},key=legacy_key)["room_id"]==pilot
        change_regular(state,"kind","muse")
        change_regular(state,"expires",1)
        with same(), e2e.server(True,persist=state,variables=both):
            e2e.use_session(login_owner(page,e2e.origin))
            assert page.goto(e2e.origin+BASE+"settings").status==200
            expect(page.get_by_text("自動起動は停止中です。登録は残っています。連携キーの期限と接続を確認してください。")).to_be_visible()
            assert not page.get_by_role("button",name="Museを招待").count()
            request("routes",key=wake,want=401)
            with patch.object(legacy,"MUSE",PILOT):
                assert legacy.call("me",{"chat_id":legacy_chat},key=legacy_key)["room_id"]==pilot
            assert legacy.call(REGULAR_API+"me",key=normal_key,want=401) is not None
            renewed=register_regular_ui(page,reused=False)
            assert renewed != normal_key
            with patch.object(legacy,"BASE",REGULAR_API):
                assert legacy.call("me",{"chat_id":normal_chat},key=renewed)["room_id"]==normal
            assert set(inventory(wake))=={sha(normal_chat)}
            assert page.goto(e2e.origin+BASE+"settings").status==200
            page.get_by_role("button",name="Museの自動起動を停止").click()
            request("routes",key=wake,want=401)
            with patch.object(legacy,"BASE",REGULAR_API):
                assert legacy.call("me",{"chat_id":normal_chat},key=renewed)["room_id"]==normal
        with same(), e2e.server(True,persist=state,variables=legacy_cfg):
            with patch.object(legacy,"MUSE",PILOT):
                assert legacy.call("me",{"chat_id":legacy_chat},key=legacy_key)["room_id"]==pilot
            plain_status(REGULAR+"service",404)
            request("routes",key=wake,want=404)
    print("PASS: side-by-side capped/regular; no inherited room; one owner action; expiry/renew preserves invite; stop leaves connector; rollback")
if __name__=="__main__":
    run()
