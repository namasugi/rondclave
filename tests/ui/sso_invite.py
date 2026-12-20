#!/usr/bin/env python3
"""Disposable OIDC invitation tests: python3 tests/ui/sso_invite.py [--cloud].

Requires the auth_access.py prerequisites plus Python cryptography. The only
issuer is an in-memory test provider listening on loopback; no provider
account, external email, DNS registration or deployment is needed.
"""

from base64 import urlsafe_b64encode
from contextlib import contextmanager
import hashlib
from html import escape
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import re
import secrets
import sys
import threading
import time
from unittest.mock import patch
from urllib.parse import parse_qs, urlencode, urlsplit

from cryptography.hazmat.primitives import hashes
from cryptography.hazmat.primitives.asymmetric import padding, rsa
from playwright.sync_api import expect, sync_playwright

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import e2e  # noqa: E402
from ui.auth_access import authenticate, create_room, device, fits, post, signed_in, tap  # noqa: E402
from ui.passkey_fixture import chromium, setup_owner, sidebar_tap  # noqa: E402

ADDRESS = "shared@example.invalid"


def encoded(data):
    return urlsafe_b64encode(data).rstrip(b"=").decode("ascii")


def fields(body):
    values = parse_qs(body, strict_parsing=True)
    assert all(len(items) == 1 for items in values.values())
    return {name: values[0] for name, values in values.items()}


class LocalIssuer:
    def __init__(self, port):
        self.origin = f"http://127.0.0.1:{port}"
        self.key = rsa.generate_private_key(public_exponent=65537, key_size=2048)
        self.client_id = "test-client"
        self.secret = secrets.token_hex(32)
        self.grants = {}
        self.visits = self.exchanges = 0
        self.profile = {}

    def variables(self):
        config = {
            "id": "test", "label": "Sumire", "issuer": self.origin,
            "authorization_endpoint": self.origin + "/authorize",
            "token_endpoint": self.origin + "/token", "jwks_uri": self.origin + "/jwks",
            "client_id": self.client_id, "client_secret": self.secret,
        }
        return {"RCLV_OIDC_PROVIDERS": json.dumps([config], separators=(",", ":"))}

    def keys(self):
        public = self.key.public_key().public_numbers()
        return {"keys": [{
            "kty": "RSA", "alg": "RS256", "use": "sig", "kid": "local",
            "e": encoded(public.e.to_bytes(3, "big")), "n": encoded(public.n.to_bytes(256, "big")),
        }]}

    def authorize(self, args):
        # Only redirect to the disposable Hub. Do not accept account input.
        assert args["redirect_uri"] == e2e.origin + "/auth/sso/callback"
        assert args["client_id"] == self.client_id and args["response_type"] == "code"
        assert set(args["scope"].split()) == {"openid", "email"}
        assert args["state"] and args["nonce"] and args["code_challenge_method"] == "S256"
        assert "client_secret" not in args and "code_verifier" not in args
        self.visits += 1
        code = secrets.token_urlsafe(32)
        self.grants[code] = (args["nonce"], args["code_challenge"], self.profile.copy())

        def link(**result):
            query = urlencode({"iss": self.origin, "state": args["state"], **result})
            return escape(e2e.origin + "/auth/sso/callback?" + query)

        return (f'<!doctype html><title>Test provider</title>'
                f'<a id="continue" href="{link(code=code)}">Continue</a>'
                f'<p><a id="cancel" href="{link(error="access_denied")}">Cancel</a></p>')

    def exchange(self, form):
        assert form["client_id"] == self.client_id and form["client_secret"] == self.secret
        assert form["redirect_uri"] == e2e.origin + "/auth/sso/callback"
        assert form["grant_type"] == "authorization_code"
        nonce, challenge, profile = self.grants.pop(form["code"])
        assert encoded(hashlib.sha256(form["code_verifier"].encode()).digest()) == challenge
        self.exchanges += 1
        now = int(time.time())
        header = {"alg": "RS256", "typ": "JWT", "kid": "local"}
        claims = {"iss": self.origin, "aud": self.client_id, "nonce": nonce,
                  "iat": now, "exp": now + 120, **profile}
        message = ".".join(encoded(json.dumps(part).encode()) for part in (header, claims))
        signature = self.key.sign(message.encode(), padding.PKCS1v15(), hashes.SHA256())
        return {"id_token": message + "." + encoded(signature),
                "access_token": secrets.token_urlsafe(32), "token_type": "Bearer"}


class ProviderHandler(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass  # Never log authorization URLs.

    def respond(self, value):
        html = isinstance(value, str)
        body = (value if html else json.dumps(value)).encode()
        self.send_response(200)
        self.send_header("Content-Type", "text/html" if html else "application/json")
        self.send_header("Cache-Control", "no-store")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        route = urlsplit(self.path)
        if route.path == "/authorize":
            self.respond(self.server.issuer.authorize(fields(route.query)))
        elif route.path == "/jwks":
            self.respond(self.server.issuer.keys())
        else:
            self.send_error(404)

    def do_POST(self):
        length = int(self.headers.get("Content-Length", "0"))
        if self.path != "/token" or not 0 < length < 8192:
            return self.send_error(400)
        assert self.headers.get_content_type() == "application/x-www-form-urlencoded"
        self.respond(self.server.issuer.exchange(fields(self.rfile.read(length).decode())))


@contextmanager
def hub_with_issuer(cloud, provider_count=1):
    with ThreadingHTTPServer(("127.0.0.1", 0), ProviderHandler) as server:
        issuer = server.issuer = LocalIssuer(server.server_port)
        worker = threading.Thread(target=server.serve_forever, daemon=True)
        worker.start()
        try:
            config = issuer.variables()
            if provider_count != 1:
                first, = json.loads(config["RCLV_OIDC_PROVIDERS"])
                second = dict(first, id="other", label="Tea <Studio>", issuer=issuer.origin + "/other")
                config["RCLV_OIDC_PROVIDERS"] = json.dumps([first, second][:provider_count], separators=(",", ":"))
            with patch.dict(os.environ, {} if cloud else config), \
                    e2e.server(cloud, variables=config if cloud else None) as setup:
                yield issuer, setup
        finally:
            server.shutdown()
            worker.join()


PROVIDER = '.sso-provider[data-provider="test"]'


def picker(guest, names):
    expect(guest.locator("#entry-method h1")).to_have_text("本人確認の方法")
    expect(guest.locator("#choose-code")).to_have_text("6桁の確認番号を使う")
    expect(guest.locator("#choose-connected")).to_have_text("連携アカウントを使う")
    expect(guest.locator("#choose-connected")).to_be_visible()
    expect(guest.locator("#entry-providers")).to_be_hidden()
    expect(guest.locator("#join-name")).to_be_hidden()
    guest.tap("#choose-connected")
    expect(guest.locator("#entry-providers h1")).to_have_text("連携先を選ぶ")
    expect(guest.locator("#entry-method")).to_be_hidden()
    expect(guest.locator(".sso-provider")).to_have_text(names)
    assert "SSO" not in guest.locator("#login").text_content()
    fits(guest)
    guest.tap("#back-login")
    expect(guest.locator("#choose-connected")).to_be_visible()
    expect(guest.locator("#entry-providers")).to_be_hidden()


def provider_variants(cloud):
    errors = []
    with sync_playwright() as pw, chromium(pw) as browser:
        for count in (0, 2):
            with hub_with_issuer(cloud, count) as (issuer, setup):
                owner = device(browser, errors)
                setup_owner(owner, e2e.origin, setup)
                invite = post(owner, "admin_invite", permission="read")
                guest = device(browser, errors)
                requests = []
                guest.on("request", lambda r: requests.append(urlsplit(r.url).path))
                guest.goto(e2e.origin + "/invite#" + invite["token"])
                if count == 0:
                    expect(guest.locator("#join-name")).to_be_visible()
                    expect(guest.locator("#choose-connected")).to_be_hidden()
                    expect(guest.locator(".sso-provider")).to_have_count(0)
                else:
                    picker(guest, ["Sumire", "Tea <Studio>"])
                assert "/auth/sso/start" not in requests and issuer.visits == 0
                guest.context.close()
                owner.context.close()
    assert not errors, errors


def choose(guest, invite, issuer):
    visits = issuer.visits
    with guest.expect_response("**/auth/sso/providers") as response:
        guest.goto(e2e.origin + "/invite#" + invite["token"])
    assert response.value.status == 200
    public = response.value.json()
    assert issuer.secret not in str(public)
    assert set(public["providers"][0]) == {"id", "label", "authorization_origin"}
    assert [entry["id"] for entry in public["providers"]] == ["test"]
    assert guest.url == e2e.origin + "/ui"
    picker(guest, ["Sumire"])
    fits(guest)
    assert issuer.visits == visits


def inbox(owner):
    owner.bring_to_front()
    owner.reload()
    signed_in(owner, "owner")
    expect(owner.locator("#pending-count")).to_have_text("1")
    assert ADDRESS not in owner.locator("body").text_content()
    inbox = tap(owner, "#bell", "admin_access", sidebar=True)
    expect(owner.locator("#pending-invites article")).to_have_count(1)
    fits(owner)
    assert len(inbox["invites"]) == 1
    return inbox["invites"][0]


def cancel_then_code(owner, guest, issuer):
    invite = post(owner, "admin_invite", permission="read")
    choose(guest, invite, issuer)
    guest.tap("#choose-connected")
    guest.tap(PROVIDER)
    with guest.expect_response(lambda res: res.url.startswith(e2e.origin + "/auth/sso/callback?")) as result:
        guest.tap("#cancel")
    assert result.value.status == 303
    expect(guest.locator("#login-message")).to_contain_text("確認方法を選び直せます")
    post(guest, "chat_list_rooms", status=401)
    assert not post(owner, "admin_access", pending_only=True)["invites"]
    assert issuer.exchanges == 0

    # A declined provider request does not enroll anyone or force a specific method.
    choose(guest, invite, issuer)
    guest.tap("#choose-code")
    guest.fill("#join-name", "番号申請")
    authenticate(guest, "#passkey-join", "invite")
    expect(guest.locator("#verification-number")).to_have_text(re.compile(r"\d{6}"))
    assert issuer.visits == 1 and issuer.exchanges == 0
    info = inbox(owner)
    assert info["method"] == "code" and "sso" not in info
    expect(owner.locator(".approval-number")).to_be_visible()
    tap(owner, ".reject-member", "admin_cancel_invite")
    expect(owner.locator("#pending-invites article")).to_have_count(0)


def apply(owner, guest, issuer, profile, name):
    issuer.profile = profile
    invite = post(owner, "admin_invite", permission="read")
    visits, exchanges = issuer.visits, issuer.exchanges
    choose(guest, invite, issuer)
    # Backing out of a mistaken choice must not initiate either ceremony.
    guest.tap("#choose-code")
    expect(guest.locator("#join-name")).to_be_visible()
    guest.tap("#back-login")
    expect(guest.locator("#choose-connected")).to_be_visible()
    guest.tap("#choose-connected")
    assert (issuer.visits, issuer.exchanges) == (visits, exchanges)

    guest.tap(PROVIDER)
    expect(guest.locator("#continue")).to_be_visible()
    assert invite["token"] not in guest.url
    with guest.expect_response(lambda res: res.url.startswith(e2e.origin + "/auth/sso/callback?")) as result:
        guest.tap("#continue")
    assert result.value.status == 303
    expect(guest.locator("#join-name")).to_be_visible()
    assert guest.url == e2e.origin + "/ui" and issuer.exchanges == exchanges + 1
    post(guest, "chat_list_rooms", status=401)
    assert not post(owner, "admin_access", pending_only=True)["invites"]
    guest.fill("#join-name", name)
    with guest.expect_response("**/auth/finish") as finish:
        authenticate(guest, "#passkey-join", "invite")
    assert finish.value.json() == {"status": "pending", "method": "sso"}
    expect(guest.locator("#pending-login")).to_be_visible()
    expect(guest.locator("#verification-number")).to_be_hidden()
    assert not guest.locator("#verification-number").text_content()
    assert ADDRESS not in guest.locator("body").text_content()
    post(guest, "chat_list_rooms", status=401)
    authenticate(guest, "#pending-login", "login", status=401)
    expect(guest.locator("#app")).to_be_hidden()

    # Provider data belongs to the owner's approval card, not the directory.
    for operation in ("admin_access", "chat_whoami", "admin_export", "chat_participants"):
        ordinary = str(post(owner, operation))
        assert ADDRESS not in ordinary and "provider_label" not in ordinary
    info = inbox(owner)
    assert info["id"] == invite["id"] and info["method"] == "sso"
    assert "confirmation" not in info and profile["sub"] not in str(info)
    details = info["sso"]
    assert set(details) == {"provider", "provider_label", "reference", "email", "email_verified"}
    assert details["provider"] and details["reference"]
    assert details["provider_label"] == "Sumire"
    expect(owner.locator(".sso-verification")).to_contain_text("連携先：Sumire")
    assert details["email"] == profile.get("email")
    assert details["email_verified"] == profile.get("email_verified")
    expect(owner.locator(".approval-number")).to_have_count(0)
    expect(owner.locator(".sso-email")).to_have_text(profile.get("email", "メールアドレスの共有なし"))
    if "email" in profile:
        status = "メール確認済み" if profile["email_verified"] else "メール未確認"
        expect(owner.locator(".sso-verification")).to_contain_text(status)
    return info


def cancel_approval(owner):
    # A second tab in the owner's session can review and back out without
    # sending an approval. Leaving the panel must clear the email from the DOM.
    review = owner.context.new_page()
    review.set_default_timeout(9000)
    review.goto(e2e.origin + "/ui")
    signed_in(review, "owner")
    tap(review, "#bell", "admin_access", sidebar=True)
    expect(review.locator(".sso-email")).to_have_text(ADDRESS)
    decisions = []

    def decline(dialog):
        decisions.append(dialog.type)
        dialog.dismiss()

    review.once("dialog", decline)
    review.tap(".approve-member")
    assert decisions == ["confirm"]
    review.tap("#close-inbox")
    expect(review.locator("#pending-invites article")).to_have_count(0)
    assert ADDRESS not in review.locator("body").text_content()
    assert not post(review, "admin_access")["members"]
    review.close()
    owner.bring_to_front()


def withdraw(owner, guest, issuer):
    # Finishing at the provider does not reserve the right to join.
    issuer.profile = {"sub": "withdrawn"}
    invite = post(owner, "admin_invite", permission="read")
    choose(guest, invite, issuer)
    guest.tap("#choose-connected")
    guest.tap(PROVIDER)
    guest.tap("#continue")
    expect(guest.locator("#join-name")).to_be_visible()
    owner.bring_to_front()
    owner.reload()
    signed_in(owner, "owner")
    sidebar_tap(owner, "#sidebar-manage")
    tap(owner, "#manage-people", "admin_access")
    owner.tap("#people-invite-open")
    tap(owner, ".cancel-invite", "admin_cancel_invite", participant_confirm=True)
    guest.fill("#join-name", "取り消し後")
    with guest.expect_response("**/auth/begin") as attempted:
        guest.tap("#passkey-join")
    assert attempted.value.status == 401
    post(guest, "chat_list_rooms", status=401)
    assert not post(owner, "admin_access", pending_only=True)["invites"]


def approve(owner, guest, issuer, info, lobby, private):
    traffic = issuer.visits, issuer.exchanges
    with owner.expect_response("**/api/admin_approve") as approved:
        owner.tap(".approve-member")
    assert approved.value.status == 200
    assert approved.value.request.post_data_json == {"id": info["id"], "method": "sso"}
    expect(owner.locator("#pending-invites article")).to_have_count(0)
    assert ADDRESS not in owner.locator("body").text_content()
    post(guest, "chat_list_rooms", status=401)
    authenticate(guest, "#pending-login", "login")
    signed_in(guest, "member")
    member = post(guest, "chat_whoami")
    assert member["id"] == approved.value.json()["id"] and member["permission"] == "read"
    assert ADDRESS not in str(member) + str(post(guest, "chat_participants"))
    post(guest, "admin_access", pending_only=True, status=403)
    assert [r["id"] for r in post(guest, "chat_list_rooms")] == [lobby]
    assert not post(guest, "chat_read", room_id=lobby)["messages"]
    post(guest, "chat_read", room_id=private, status=404)

    sidebar_tap(guest, '[data-open="settings"]')
    tap(guest, "#logout", "logout")
    expect(guest.locator("#passkey-login")).to_be_visible()
    expect(guest.locator("#entry-method")).to_be_hidden()
    authenticate(guest, "#passkey-login", "login")
    signed_in(guest, "member")
    assert post(guest, "chat_whoami")["id"] == member["id"]
    assert (issuer.visits, issuer.exchanges) == traffic
    return member["id"]


def run(cloud):
    errors = []
    provider_variants(cloud)
    with hub_with_issuer(cloud) as (issuer, setup), sync_playwright() as pw, chromium(pw) as browser:
        def participant():
            page = device(browser, errors)

            def loopback(route):
                if route.request.url.startswith((e2e.origin + "/", issuer.origin + "/")):
                    route.continue_()
                else:
                    errors.append("Unexpected off-site request")
                    route.abort()

            page.context.route("**/*", loopback)
            return page

        owner = participant()
        setup_owner(owner, e2e.origin, setup)
        private = create_room(owner, "個別", "private")
        lobby = create_room(owner, "談話室", "open")
        assert issuer.visits == 0
        cancel_then_code(owner, participant(), issuer)

        # The same mailbox on two independent subjects must not link them,
        # approve them, or let one sign in to the other's account.
        identities, references = set(), set()
        prior = None
        for index, verified in enumerate((True, False)):
            guest = participant()
            profile = {"sub": f"fixture-subject-{index}", "email": ADDRESS, "email_verified": verified}
            info = apply(owner, guest, issuer, profile, f"参加者{index}")
            if prior is None:
                cancel_approval(owner)
            else:
                post(prior, "admin_access", pending_only=True, status=403)
                assert ADDRESS not in str(post(prior, "chat_participants"))
            assert len(post(owner, "admin_access")["members"]) == index
            post(owner, "chat_send", room_id=lobby, client_msg_id=f"before-{index}", body=f"承認前{index}")
            references.add(info["sso"]["reference"])
            identities.add(approve(owner, guest, issuer, info, lobby, private))
            prior = guest
        assert len(identities) == len(references) == 2

        absent = participant()
        apply(owner, absent, issuer, {"sub": "fixture-no-address"}, "メール共有なし")
        tap(owner, ".reject-member", "admin_cancel_invite")
        expect(owner.locator("#pending-invites article")).to_have_count(0)
        authenticate(absent, "#pending-login", "login", status=401)
        withdraw(owner, participant(), issuer)
        assert ADDRESS not in str(post(owner, "admin_export"))
        assert issuer.visits == 5 and issuer.exchanges == 4
        assert not errors, errors
        print(("workerd" if cloud else "native") + ": local OIDC invitations PASS · Chromium", browser.version)


if __name__ == "__main__":
    run("--cloud" in sys.argv)
