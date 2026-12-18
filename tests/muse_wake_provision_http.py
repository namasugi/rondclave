#!/usr/bin/env python3
"""Real local Hub and protected V2 HTTP proof. Fake SDK receipt, no vendor."""
from contextlib import closing
import json
from pathlib import Path
import re
import secrets
import tempfile
import time
from unittest.mock import patch
import uuid

from playwright.sync_api import sync_playwright

import e2e
from e2e import post
from muse_service_http import MUSE, call as v2, seen_counts
from muse_wake_product_http import BASE, REGULAR_API, inventory, notice, register_regular_ui, sha, socket, ui, wire
from muse_web_http import grant, mkroom, send
from ui.passkey_fixture import login_owner, owner_page, setup_owner


def api(key, op="jobs", data=None, want=200):
    h={"Authorization":"Bearer "+key}
    if data is not None:
        h["Content-Type"]="application/json"
    with closing(e2e.fixture_connection(7)) as c:
        c.request("GET" if data is None else "POST",BASE+"provision/"+op,
                  json.dumps(data) if data is not None else None,h)
        r=c.getresponse()
        raw=r.read()
        assert r.status==want,(op,r.status,want)
        assert r.getheader("Cache-Control")=="no-store"
        assert not r.getheader("X-Rondclave-Muse-Wake-ABI")
        return json.loads(raw)

def wait_job(key):
    deadline=time.monotonic()+5
    while True:
        rows=api(key)["jobs"]
        if rows:
            assert len(rows)==1 and set(rows[0])=={"invite_id"}
            return rows[0]["invite_id"]
        assert time.monotonic()<deadline,"No eligible post-consent provisioning job"
        time.sleep(.1)

def invite(page, name, existing=False):
    page.goto(e2e.origin+BASE+"settings")
    ui(page,name,"Museを招待" if existing else "Museを招待（閲覧）").click()

def confirm(key,claim,want=200,**changes):
    vals={f:claim[f] for f in ("invite_id","challenge")}
    vals.update(chat_id=claim["session_id"])
    vals.update(changes)
    return v2(REGULAR_API+"confirm-invitation",vals,key=key,want=want)

def request_product(op,key,data,want):
    from muse_wake_product_http import request
    return request(op,key=key,json_data=data,want=want)

def test():
    with (tempfile.TemporaryDirectory(prefix="muse-lazy-") as tmp, sync_playwright() as pw,
          owner_page(pw,True) as page, patch("muse_service_http.BASE",REGULAR_API)):
        state=Path(tmp)/"state"
        port=e2e.free_port()
        def same():
            return patch.object(e2e,"free_port",side_effect=[port,e2e.free_port()])
        wake="rmw2_"+secrets.token_hex(32)
        with same(),e2e.server(True,persist=state) as setup:
            e2e.use_session(setup_owner(page,e2e.origin,setup))
            old=mkroom("old-unmapped")
            post("admin_add",{"id":MUSE,"display_name":"Official Muse","kind":"muse"})
            grant(MUSE,old,"read")
            post("admin_inbox",{"id":MUSE,"enabled":True,"rooms":[old],"mode":"poll","batch_delay_s":1})
            api(wake,want=404)
        cfg={"RCLV_MUSE_REGULAR":"1","RCLV_MUSE_REGULAR_AGENT":MUSE,
             "RCLV_MUSE_WAKE_PRODUCT":"1","RCLV_MUSE_WAKE_LAZY":"1","RCLV_MUSE_WAKE_PRODUCT_SHA256":sha(wake)}
        with same(),e2e.server(True,persist=state,variables=cfg):
            e2e.use_session(login_owner(page,e2e.origin))
            vc=register_regular_ui(page,reused=False)
            assert v2("me",key=vc)=={"authenticated":True}
            time.sleep(1.15)  # Rooms must demonstrably be born after registration.
            fresh=mkroom("fresh-unmapped")
            abandoned=mkroom("later-abandoned")
            late=mkroom("late-proof")
            removed=mkroom("deleted-trigger")
            second=mkroom("receipt-first")
            api(wake,"claim",{"invite_id":"0"*64},401)
            invite(page,"old-unmapped",existing=True)
            send(old,"No proven history; an old room cannot auto-create")
            invite(page,"fresh-unmapped")
            assert api(wake)=={"jobs":[]} and inventory(wake)=={}
            first=send(fresh,"Normal first post from an authorized table")
            assert seen_counts(fresh,first["seq"])==[0]
            iid=wait_job(wake)
            claim=api(wake,"claim",{"invite_id":iid})
            assert set(claim)=={"invite_id","attempt_id","session_id","challenge","ticket"}
            assert claim["invite_id"]==iid and re.fullmatch(r"rmp2_[a-f0-9]{140}",claim["ticket"])
            assert str(uuid.UUID(claim["session_id"]))==claim["session_id"] and uuid.UUID(claim["session_id"]).version==4
            args={f:claim[f] for f in ("invite_id","attempt_id","session_id")}
            assert api(wake)=={"jobs":[]}  # no retry if the receiver died.
            api(wake,"claim",{"invite_id":iid},409)
            api(wake,"authorize",args,401)
            api(claim["ticket"],"receipt",args,409)
            api(claim["ticket"],"authorize",dict(args,session_id=str(uuid.uuid4())),401)
            api(claim["ticket"],"authorize",dict(args,invite_id="0"*64),401)
            fake=claim["ticket"][:-1]+("0" if claim["ticket"][-1]!="0" else "1")
            api(fake,"authorize",args,401)
            v2("me",{"chat_id":claim["session_id"]},key=vc,want=401)
            confirm(vc,claim,want=401)
            assert api(claim["ticket"],"authorize",args)=={"authorized":True}
            api(claim["ticket"],"authorize",args,409)
            confirm(vc,claim,want=401,challenge="0"*64)
            confirm(vc,claim,want=401,chat_id=str(uuid.uuid4()))
            assert confirm(vc,claim)=={"linked":False}
            v2("me",{"chat_id":claim["session_id"]},key=vc,want=401)
            assert inventory(wake)=={}
            # This endpoint models receipt of an official exact private SDK
            # ACK; it does not call the official provider in the local test.
            assert api(claim["ticket"],"receipt",args)=={"linked":True}
            assert confirm(vc,claim)=={"linked":True}
            assert api(claim["ticket"],"receipt",args)=={"linked":True}
            current=inventory(wake)
            r=current[sha(claim["session_id"])]
            assert r["invite_id"]==iid and set(current)=={sha(claim["session_id"])}
            v2("me",{"chat_id":claim["session_id"]},key=vc)
            with socket(wake,wire(r)) as ws:
                event=notice(ws,r)
                assert request_product("authorize",wake,event,200)=={"authorized":True,"side_chat_hash":sha(claim["session_id"])}
            assert seen_counts(fresh,first["seq"])==[0]
            grant(MUSE,fresh,"none")
            assert inventory(wake)=={}
            invite(page,"fresh-unmapped")
            send(fresh,"An assigned then removed room must never get a replacement ID")
            time.sleep(1.2)
            assert api(wake)=={"jobs":[]}
            confirm(vc,claim,want=401)
            api(claim["ticket"],"receipt",args,401)
            invite(page,"receipt-first")
            send(second,"The official acknowledgement can arrive before the connector proof")
            other=api(wake,"claim",{"invite_id":wait_job(wake)})
            oth={f:other[f] for f in ("invite_id","attempt_id","session_id")}
            assert api(other["ticket"],"authorize",oth)=={"authorized":True}
            assert api(other["ticket"],"receipt",oth)=={"linked":False}
            assert inventory(wake)=={}
            assert confirm(vc,other)=={"linked":True}
            grant(MUSE,second,"none")
            assert inventory(wake)=={}

            invite(page,"deleted-trigger")
            source=send(removed,"Remove this first trigger before completing the proofs")
            ephemeral=api(wake,"claim",{"invite_id":wait_job(wake)})
            sig={f:ephemeral[f] for f in ("invite_id","attempt_id","session_id")}
            assert api(ephemeral["ticket"],"authorize",sig)=={"authorized":True}
            post("chat_delete",{"seq":source["seq"]})
            send(removed,"A newer post cannot replace the consumed first trigger")
            api(ephemeral["ticket"],"receipt",sig,409)
            confirm(vc,ephemeral,want=409)
            assert api(wake)=={"jobs":[]} and inventory(wake)=={}

            invite(page,"later-abandoned")
            send(abandoned,"Another genuinely new room")
            doomed=api(wake,"claim",{"invite_id":wait_job(wake)})
            q={f:doomed[f] for f in ("invite_id","attempt_id","session_id")}
            # After authorizing once, a lost outcome is not safe to retry.
            assert api(doomed["ticket"],"authorize",q)=={"authorized":True}
            api(doomed["ticket"],"authorize",q,409)
            assert api(wake)=={"jobs":[]} and inventory(wake)=={}
            assert api(doomed["ticket"],"receipt",q)=={"linked":False}
            assert inventory(wake)=={}
            paused=post("admin_control",{"paused":True})
            post("admin_control",{"paused":False,"epoch":paused["epoch"]})
            confirm(vc,doomed,want=409)
            api(doomed["ticket"],"receipt",q,409)
            assert api(wake)=={"jobs":[]} and inventory(wake)=={}
            grant(MUSE,abandoned,"none")
            confirm(vc,doomed,want=401)
            assert inventory(wake)=={}
            invite(page,"late-proof")
            send(late,"Begin a fresh candidate solely to test config retirement")
            late_claim=api(wake,"claim",{"invite_id":wait_job(wake)})
            late_args={f:late_claim[f] for f in ("invite_id","attempt_id","session_id")}
            assert api(late_claim["ticket"],"authorize",late_args)=={"authorized":True}
            assert api(late_claim["ticket"],"receipt",late_args)=={"linked":False}

        # Keep the exact accepted provider receipt and unexpired V2 key.
        # Late V2 proof cannot manufacture authority from the old stored
        # wake digest after lazy mode is off or the active key is different.
        with same(),e2e.server(True,persist=state,variables=cfg|{"RCLV_MUSE_WAKE_LAZY":"0"}):
            assert v2("me",key=vc)=={"authenticated":True}
            confirm(vc,late_claim,want=404)
            v2("me",{"chat_id":late_claim["session_id"]},key=vc,want=401)
        with same(),e2e.server(True,persist=state,variables=cfg|{"RCLV_MUSE_WAKE_PRODUCT_SHA256":sha("rmw2_"+secrets.token_hex(32))}):
            assert v2("me",key=vc)=={"authenticated":True}
            confirm(vc,late_claim,want=401)
            v2("me",{"chat_id":late_claim["session_id"]},key=vc,want=401)
    print("PASS: lazy exact fresh candidate, scoped one-shot ticket, both protected proofs; ambiguous/deleted/old remain off (SDK ACK simulated)")

if __name__=="__main__":
    test()
