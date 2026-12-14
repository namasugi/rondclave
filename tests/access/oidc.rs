// The values below represent a trusted adapter's verified claims. Browser and
// provider protocol tests exercise the host separately with disposable keys.
use super::*;

const ISSUER: &str = "https://id.example.invalid";
const ADDRESS: &str = "invitee@example.invalid";

fn oidc(browser: &str) -> Auth<'_> {
    Auth::Sso {
        bucket: "local",
        origin: ORIGIN,
        browser,
        session: None,
    }
}
fn passkey(browser: &str) -> Auth<'_> {
    Auth::Ceremony {
        bucket: "local",
        origin: ORIGIN,
        setup_hash: None,
        setup_expires: 0,
        session: None,
        browser: Some(browser),
        owner_only: false,
    }
}
fn begin(h: &mut Hub, inv: &V, browser: &str) -> V {
    let fields = json!({"token":inv["token"],"provider":"example","issuer":ISSUER,
        "state":native::random().unwrap(),"pkce":native::random().unwrap(),"nonce":native::random().unwrap()});
    assert_eq!(
        ok(h, oidc(""), "sso_providers", json!({"token":inv["token"]})),
        json!({"ok":true})
    );
    assert_eq!(
        ok(h, oidc(browser), "sso_begin", fields.clone()),
        json!({"ok":true})
    );
    fields
}
fn lookup(h: &mut Hub, flow: &V, browser: &str) -> V {
    let args = json!({"state":flow["state"]});
    let context = ok(h, oidc(browser), "sso_lookup", args.clone());
    denied(h, oidc(browser), "sso_lookup", args, "UNAUTHORIZED");
    for k in ["provider", "issuer", "nonce", "pkce"] {
        assert_eq!(context[k], flow[k]);
    }
    json!({"state":flow["state"],"stamp":context["stamp"],"issuer":ISSUER,"subject":"oidc-principal",
        "email":ADDRESS,"email_verified":true})
}
fn finish(h: &mut Hub, browser: &str, claims: &V) -> V {
    let result = ok(h, oidc(browser), "sso_finish", claims.clone());
    assert_eq!(result.as_object().unwrap().len(), 1);
    assert_eq!(result["handoff"].as_str().unwrap().len(), 64);
    denied(
        h,
        oidc(browser),
        "sso_finish",
        claims.clone(),
        "UNAUTHORIZED",
    );
    json!({"mode":"invite","method":"sso","token":result["handoff"],"display_name":"Applicant"})
}
fn register(h: &mut Hub, browser: &str, inv: &V, cred: &str) -> V {
    let flow = begin(h, inv, browser);
    let claims = lookup(h, &flow, browser);
    let registration = finish(h, browser, &claims);
    proof(h, passkey(browser), registration, cred)
}
fn inbox(h: &mut Hub) -> V {
    ok(h, OWNER, "admin_access", json!({"pending_only":true}))["invites"].clone()
}
fn evidence(h: &Hub) -> (i64, i64) {
    h.conn
        .query_row(
            "SELECT (SELECT COUNT(*) FROM sso_flows),(SELECT COUNT(*) FROM sso_pending)",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap()
}

#[test]
fn sso_is_invite_only_pending_until_both_passkey_registration_and_explicit_approval() {
    let h = &mut hub(":memory:");
    let login = owner(h);
    let boss = Auth::Session(login["session"].as_str().unwrap());
    let (_, existing) = member(h, "other-member", "write");
    let bot = agent(h, "bot");
    let inv = invite(h, "read");
    let browser = native::random().unwrap();
    let pass = register(h, &browser, &inv, "new-key");
    let decision = json!({"id":inv["id"],"method":"sso"});
    denied(h, boss, "admin_approve", decision.clone(), "NOT_FOUND");
    assert_eq!(inbox(h), json!([]));
    assert_eq!(evidence(h), (1, 0));
    assert_eq!(
        ok(h, passkey(&browser), "auth_finish", pass.clone()),
        json!({"status":"pending","method":"sso"})
    );
    denied(h, passkey(&browser), "auth_finish", pass, "UNAUTHORIZED");
    denied(
        h,
        oidc(""),
        "sso_providers",
        json!({"token":inv["token"]}),
        "UNAUTHORIZED",
    );
    assert_eq!(evidence(h), (0, 1));
    let t = stage(h, trusted(None), json!({"mode":"login"}));
    denied(
        h,
        trusted(None),
        "auth_lookup",
        json!({"ticket":t,"id":"new-key"}),
        "UNAUTHORIZED",
    );
    assert_eq!(ok(h, boss, "chat_whoami", json!({}))["pending_count"], 1);
    let pending = ok(h, boss, "admin_access", json!({"pending_only":true}));
    let row = &pending["invites"][0];
    assert_eq!(row["method"], "sso");
    assert_eq!(row["sso"]["provider"], "example");
    assert_eq!(row["sso"]["email"], ADDRESS);
    assert_eq!(row["sso"]["email_verified"], true);
    assert_eq!(row["sso"]["reference"].as_str().unwrap().len(), 16);
    assert!(!pending.to_string().contains("oidc-principal"));
    for auth in [Auth::Session(&existing), Auth::Agent(&bot)] {
        denied(
            h,
            auth,
            "admin_access",
            json!({"pending_only":true}),
            "FORBIDDEN",
        );
        denied(h, auth, "admin_approve", decision.clone(), "FORBIDDEN");
    }
    for op in [
        "admin_access",
        "admin_export",
        "chat_whoami",
        "chat_participants",
    ] {
        let result = ok(h, boss, op, json!({})).to_string();
        assert!(!result.contains(ADDRESS) && !result.contains("oidc-principal"));
    }
    denied(
        h,
        boss,
        "admin_approve",
        json!({"id":inv["id"]}),
        "INVALID_INPUT",
    );
    denied(
        h,
        boss,
        "admin_approve",
        json!({"id":inv["id"],"confirmation":"123456","method":"sso"}),
        "INVALID_INPUT",
    );
    let accepted = ok(h, boss, "admin_approve", decision.clone());
    denied(h, boss, "admin_approve", decision, "NOT_FOUND");
    assert_eq!(accepted["permission"], "read");
    assert_eq!(evidence(h), (0, 0));
    let session = sign_in(h, "new-key");
    let who = ok(h, Auth::Session(&session), "chat_whoami", json!({}));
    assert_eq!(who["id"], accepted["id"]);
    assert_eq!(who["role"], "member");
    assert!(!who.to_string().contains(ADDRESS));
    assert!(!ok(h, boss, "admin_export", json!({}))
        .to_string()
        .contains(ADDRESS));
}

#[test]
fn sso_rechecks_browser_origin_issuer_state_and_invite_before_every_transition() {
    let h = &mut hub(":memory:");
    let login = owner(h);
    let browser = native::random().unwrap();
    let alternate = native::random().unwrap();
    let inv = invite(h, "read");
    let active = Auth::Sso {
        bucket: "local",
        origin: ORIGIN,
        browser: &browser,
        session: login["session"].as_str(),
    };
    denied(
        h,
        active,
        "sso_providers",
        json!({"token":inv["token"]}),
        "FORBIDDEN",
    );
    let flow = begin(h, &inv, &browser);
    let other = begin(h, &inv, &alternate);
    let args = json!({"state":flow["state"]});
    let elsewhere = Auth::Sso {
        bucket: "local",
        origin: "http://localhost:4318",
        browser: &browser,
        session: None,
    };
    denied(h, elsewhere, "sso_lookup", args.clone(), "UNAUTHORIZED");
    denied(h, oidc(&alternate), "sso_lookup", args, "UNAUTHORIZED");
    let claims = lookup(h, &flow, &browser);
    let other_claims = lookup(h, &other, &alternate);
    let mut mismatch = claims.clone();
    mismatch["stamp"] = other_claims["stamp"].clone();
    denied(h, oidc(&browser), "sso_finish", mismatch, "UNAUTHORIZED");
    let mut mismatch = claims.clone();
    mismatch["issuer"] = json!("https://another.example.invalid");
    denied(h, oidc(&browser), "sso_finish", mismatch, "UNAUTHORIZED");
    denied(
        h,
        oidc(&alternate),
        "sso_finish",
        claims.clone(),
        "UNAUTHORIZED",
    );
    let reg = finish(h, &browser, &claims);
    denied(
        h,
        passkey(&alternate),
        "auth_begin",
        reg.clone(),
        "UNAUTHORIZED",
    );
    denied(h, trusted(None), "auth_begin", reg.clone(), "UNAUTHORIZED");
    let mut wrong_method = reg.clone();
    wrong_method["method"] = json!("code");
    denied(
        h,
        passkey(&browser),
        "auth_begin",
        wrong_method,
        "UNAUTHORIZED",
    );
    let pass = proof(h, passkey(&browser), reg, "credential");
    denied(
        h,
        passkey(&alternate),
        "auth_finish",
        pass.clone(),
        "UNAUTHORIZED",
    );
    assert_eq!(
        call(h, oidc(&alternate), "sso_finish", other_claims, NOW + 600).status,
        401
    );
    ok(
        h,
        OWNER,
        "admin_cancel_invite",
        json!({"id":inv["id"],"status":"issued"}),
    );
    denied(h, passkey(&browser), "auth_finish", pass, "UNAUTHORIZED");
    assert_eq!(evidence(h), (0, 0));
}

#[test]
fn concurrent_code_and_sso_claims_do_not_share_evidence_or_replace_a_winner() {
    for sso_first in [true, false] {
        let h = &mut hub(":memory:");
        let inv = invite(h, "read");
        let browser = native::random().unwrap();
        let via_sso = register(h, &browser, &inv, "oidc");
        let via_code = proof(h, trusted(None), registration(&inv), "code");
        let decision = json!({"id":inv["id"],"method":"sso"});
        if sso_first {
            ok(h, passkey(&browser), "auth_finish", via_sso);
            denied(h, trusted(None), "auth_finish", via_code, "UNAUTHORIZED");
            assert_eq!(inbox(h)[0]["method"], "sso");
            ok(h, OWNER, "admin_approve", decision);
        } else {
            let code = ok(h, trusted(None), "auth_finish", via_code);
            denied(h, passkey(&browser), "auth_finish", via_sso, "UNAUTHORIZED");
            assert_eq!(inbox(h)[0]["method"], "code");
            assert!(inbox(h)[0].get("sso").is_none());
            denied(h, OWNER, "admin_approve", decision, "INVALID_INPUT");
            ok(
                h,
                OWNER,
                "admin_approve",
                json!({"id":inv["id"],"confirmation":code["confirmation"]}),
            );
        }
        assert_eq!(evidence(h), (0, 0));
    }
}

#[test]
fn sso_display_fields_are_temporary_and_never_used_as_account_keys() {
    let h = &mut hub(":memory:");
    let mut refs = vec![];
    let mut members = vec![];
    for (index, (sub, email, verified)) in [
        ("person-a", Some(ADDRESS), true),
        ("person-b", Some(ADDRESS), false),
        ("person-a", None, false),
    ]
    .into_iter()
    .enumerate()
    {
        let browser = native::random().unwrap();
        let inv = invite(h, "write");
        let flow = begin(h, &inv, &browser);
        let mut claims = lookup(h, &flow, &browser);
        claims["subject"] = json!(sub);
        claims["email"] = json!(email);
        claims["email_verified"] = json!(verified);
        let reg = finish(h, &browser, &claims);
        let proof = proof(h, passkey(&browser), reg, &format!("cred-{index}"));
        ok(h, passkey(&browser), "auth_finish", proof);
        let pending = inbox(h);
        let details = &pending[0]["sso"];
        refs.push(details["reference"].clone());
        assert_eq!(details["email"], json!(email));
        assert_eq!(details["email_verified"], json!(email.map(|_| verified)));
        let result = ok(
            h,
            OWNER,
            "admin_approve",
            json!({"id":inv["id"],"method":"sso"}),
        );
        members.push(result["id"].clone());
    }
    assert_ne!(refs[0], refs[1]);
    assert_eq!(refs[0], refs[2]);
    assert_ne!(members[0], members[1]);
    assert_ne!(members[0], members[2]);
    assert_eq!(evidence(h), (0, 0));
}

#[test]
fn sso_decline_expiry_and_abandoned_registration_purge_their_evidence() {
    let h = &mut hub(":memory:");
    let browser = native::random().unwrap();
    let reg = passkey(&browser);
    let declined = invite(h, "read");
    let pass = register(h, &browser, &declined, "declined");
    ok(h, reg, "auth_finish", pass);
    ok(
        h,
        OWNER,
        "admin_cancel_invite",
        json!({"id":declined["id"],"status":"pending"}),
    );
    assert_eq!(evidence(h), (0, 0));
    let expiring = invite(h, "read");
    let pass = register(h, &browser, &expiring, "expiring");
    ok(h, reg, "auth_finish", pass);
    let abandoned = invite(h, "write");
    let flow = begin(h, &abandoned, &browser);
    let claims = lookup(h, &flow, &browser);
    let reg_args = finish(h, &browser, &claims);
    assert_eq!(evidence(h), (1, 1));
    assert_eq!(call(h, reg, "auth_begin", reg_args, NOW + 600).status, 401);
    assert_eq!(
        call(h, OWNER, "chat_whoami", json!({}), NOW + 600).data["pending_count"],
        1
    );
    assert_eq!(evidence(h), (0, 1));
    assert_eq!(
        call(
            h,
            OWNER,
            "admin_access",
            json!({"pending_only":true}),
            NOW + 86400
        )
        .data,
        json!({"invites":[]})
    );
    assert_eq!(evidence(h), (0, 0));
}
