//! Native WebAuthn adapter. Only the public options and an opaque, short-lived
//! ticket leave the server. The matching library state is kept in Hub storage.
use super::Shared;
use base64::{engine::general_purpose::URL_SAFE_NO_PAD as B64, Engine};
use rondclave::{Auth, Fault, Reply, Result, DB};
use serde_json::{json, Value as V};
use std::time::Duration;
use webauthn_rs::prelude::*;

const DENIED: Fault = Fault("UNAUTHORIZED", "Passkey verification failed");

fn verifier(origin: &str) -> Result<Webauthn> {
    let url = Url::parse(origin).map_err(|_| DB)?;
    WebauthnBuilder::new("localhost", &url)
        .map_err(|_| DB)?
        .rp_name("Rondclave")
        .timeout(Duration::from_secs(120))
        .build()
        .map_err(|_| DB)
}

fn options(webauthn: &Webauthn, context: &V) -> Result<(V, V)> {
    if context["user_id"].is_null() {
        let (request, state) = webauthn
            .start_discoverable_authentication()
            .map_err(|_| DB)?;
        return Ok((json!(request.public_key), json!(state)));
    }
    let uid = Uuid::parse_str(context["user_id"].as_str().ok_or(DB)?).map_err(|_| DB)?;
    let name = context["display_name"].as_str().ok_or(DB)?;
    let exclude = context["credentials"]
        .as_array()
        .ok_or(DB)?
        .iter()
        .map(|id| B64.decode(id.as_str().ok_or(DB)?).map_err(|_| DB))
        .collect::<Result<Vec<CredentialID>>>()?;
    let (request, state) = webauthn
        .start_passkey_registration(uid, name, name, Some(exclude))
        .map_err(|_| DB)?;
    // Passkey registration already requires UV. A username-less sign-in also
    // needs a discoverable credential, not just an opportunistically saved one.
    let mut options = json!(request.public_key);
    options["authenticatorSelection"]["residentKey"] = json!("required");
    options["authenticatorSelection"]["requireResidentKey"] = json!(true);
    Ok((options, json!(state)))
}

fn verify(webauthn: &Webauthn, context: &V, response: &V) -> Result<V> {
    let id = response["id"].as_str().ok_or(DENIED)?;
    if response["rawId"] != id || response["type"] != "public-key" {
        return Err(DENIED);
    }
    let key = if context["mode"] == "login" {
        let signed: PublicKeyCredential =
            serde_json::from_value(response.clone()).map_err(|_| DENIED)?;
        let (user_id, _) = webauthn
            .identify_discoverable_authentication(&signed)
            .map_err(|_| DENIED)?;
        if context["user_id"] != user_id.to_string() {
            return Err(DENIED);
        }
        let state: DiscoverableAuthentication =
            serde_json::from_value(context["state"].clone()).map_err(|_| DB)?;
        let mut key: Passkey =
            serde_json::from_value(context["credential"].clone()).map_err(|_| DB)?;
        let proof = webauthn
            .finish_discoverable_authentication_v2(&signed, state, &key)
            .map_err(|_| DENIED)?;
        if !proof.user_verified() || key.update_credential(&proof).is_none() {
            return Err(DENIED);
        }
        key
    } else {
        if response["clientExtensionResults"]["credProps"]["rk"] == false {
            return Err(DENIED);
        }
        let created: RegisterPublicKeyCredential =
            serde_json::from_value(response.clone()).map_err(|_| DENIED)?;
        let state: PasskeyRegistration =
            serde_json::from_value(context["state"].clone()).map_err(|_| DB)?;
        webauthn
            .finish_passkey_registration(&created, &state)
            .map_err(|_| DENIED)?
    };
    // The credential ID stored by the Hub must be the one in the verified
    // attestation/assertion, not a label chosen by the client.
    if B64.encode(key.cred_id()) != id {
        return Err(DENIED);
    }
    serde_json::to_value(key).map_err(|_| DB)
}

pub fn handle(
    shared: &Shared,
    session: Option<&str>,
    browser: Option<&str>,
    operation: &str,
    args: &V,
) -> Result<Reply> {
    let origin = &shared.origin;
    let webauthn = verifier(origin)?;
    let auth = Auth::Ceremony {
        bucket: "loopback",
        origin,
        setup_hash: None,
        setup_expires: 0,
        session,
        browser,
        owner_only: false,
    };
    // Never hold the in-process mutex or a database transaction during crypto.
    let step = |op, input: &V| {
        let mut hub = shared.hub.lock().map_err(|_| DB)?;
        let reply = hub.call(auth, op, input)?;
        shared.streams.publish(&hub, &reply);
        shared.browser_streams.publish(&hub, &reply);
        Ok::<_, Fault>(reply)
    };
    let prepare = |start: Reply, status: Option<&str>| {
        if start.status != 200 {
            return Ok(start);
        }
        let (options, state) = options(&webauthn, &start.data)?;
        let ticket = &start.data["ticket"];
        let mut reply = step("auth_stage", &json!({"ticket":ticket, "state":state}))?;
        if reply.status == 200 {
            reply.data = json!({"ticket":ticket,"options":options});
            if let Some(status) = status {
                reply.data["status"] = json!(status);
            }
        }
        Ok::<_, Fault>(reply)
    };
    match operation {
        "begin" => {
            let start = step(
                "auth_begin",
                &json!({
                    "mode":args["mode"], "method":args["method"], "token":args["token"],
                    "display_name":args["display_name"], "locale":args["locale"]
                }),
            )?;
            prepare(start, None)
        }
        "finish" => {
            let ticket = &args["ticket"];
            let response = &args["response"];
            let id = response["id"].as_str().ok_or(DENIED)?;
            let record = step("auth_lookup", &json!({"ticket":ticket, "id":id}))?;
            if record.status != 200 {
                return Ok(record);
            }
            let credential = verify(&webauthn, &record.data, response)?;
            let finished = step(
                "auth_finish",
                &json!({
                    "ticket":ticket, "id":id, "credential":credential, "stamp":record.data["stamp"],
                    "lock_on_return":args["lock_on_return"] == true
                }),
            )?;
            if finished.data["status"] == "add_ready" {
                prepare(finished, Some("add_ready"))
            } else {
                Ok(finished)
            }
        }
        _ => Err(DENIED),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_use_the_fixed_rp_and_require_uv() {
        let webauthn = verifier("http://localhost:4317").unwrap();
        let (login, _) = options(&webauthn, &json!({"user_id":null})).unwrap();
        assert_eq!(login["rpId"], "localhost");
        assert_eq!(login["userVerification"], "required");
        assert_eq!(login["allowCredentials"], json!([]));
        let (register, _) = options(
            &webauthn,
            &json!({
                "user_id":"bc0cdee3-b2bb-4020-83e1-a0a1a2a3a4a5",
                "display_name":"Owner", "credentials":["YWJj"]
            }),
        )
        .unwrap();
        assert_eq!(register["rp"]["id"], "localhost");
        assert_eq!(
            register["authenticatorSelection"]["userVerification"],
            "required"
        );
        assert_eq!(
            register["authenticatorSelection"]["residentKey"],
            "required"
        );
        assert_eq!(
            register["authenticatorSelection"]["requireResidentKey"],
            true
        );
        assert_eq!(register["excludeCredentials"][0]["id"], "YWJj");
        assert_ne!(register["challenge"], login["challenge"]);
    }
}
