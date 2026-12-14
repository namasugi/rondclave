//! Invitation-only OIDC proof. An identity from the provider cannot create a
//! session. Both acquisition of a passkey and owner approval remain mandatory.
use super::{native, Shared};
use openidconnect::{
    core::*, http, AdditionalClaims, AuthType, AuthUrl, AuthorizationCode, Client, ClientId,
    ClientSecret, CsrfToken, EmptyExtraTokenFields, HttpRequest, HttpResponse, IdTokenFields,
    IssuerUrl, Nonce, PkceCodeChallenge, PkceCodeVerifier, RedirectUrl, Scope,
    StandardErrorResponse, StandardTokenResponse, TokenResponse, TokenUrl,
};
use rondclave::{Auth, Fault, Reply, Result, DB};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value as V};
use std::{
    env,
    io::{self, Read},
    time::Duration,
};
use url::Url;

const UNAVAILABLE: Fault = Fault("UNAVAILABLE", "SSO unavailable");
const DENIED: Fault = Fault("UNAUTHORIZED", "SSO verification failed");
const LIMIT: u64 = 256 * 1024;
pub const CALLBACK: &str = "/auth/sso/callback";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Provider {
    id: String,
    label: String,
    issuer: String,
    authorization_endpoint: String,
    token_endpoint: String,
    jwks_uri: String,
    client_id: String,
    client_secret: String,
}

fn endpoint(s: &str) -> Option<Url> {
    let url = Url::parse(s).ok()?;
    let local = matches!(url.host_str()?, "127.0.0.1" | "localhost" | "[::1]");
    if s.len() > 2048
        || url.query().is_some()
        || url.fragment().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port() == Some(0)
        || (url.as_str() != s && url.origin().ascii_serialization() != s)
        || !(url.scheme() == "https" || (url.scheme() == "http" && local && url.port().is_some()))
    {
        return None;
    }
    Some(url)
}

fn parse_config(raw: &str) -> Result<Vec<Provider>> {
    let providers: Vec<Provider> = serde_json::from_str(raw).map_err(|_| UNAVAILABLE)?;
    if providers.len() > 8 {
        return Err(UNAVAILABLE);
    }
    for (i, p) in providers.iter().enumerate() {
        if p.id.is_empty()
            || p.id.len() > 32
            || !p.id.as_bytes()[0].is_ascii_lowercase()
            || !p
                .id
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"-_".contains(&b))
            || p.label.trim().is_empty()
            || p.label.chars().count() > 64
            || p.label.chars().any(|c| {
                c.is_control() || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
            })
            || [p.client_id.as_str(), p.client_secret.as_str()]
                .iter()
                .any(|s| s.trim().is_empty() || s.len() > 4096 || s.chars().any(char::is_control))
            || providers[..i]
                .iter()
                .any(|other| p.id == other.id || p.issuer == other.issuer)
            || [
                &p.issuer,
                &p.authorization_endpoint,
                &p.token_endpoint,
                &p.jwks_uri,
            ]
            .iter()
            .any(|s| endpoint(s).is_none())
        {
            return Err(UNAVAILABLE);
        }
    }
    Ok(providers)
}

fn providers() -> Result<Vec<Provider>> {
    match env::var("RCLV_OIDC_PROVIDERS") {
        Err(env::VarError::NotPresent) => Ok(Vec::new()),
        Ok(s) if s.is_empty() => Ok(Vec::new()),
        Ok(s) => parse_config(&s),
        _ => Err(UNAVAILABLE),
    }
}

// Presentation only, after the Hub has authorized an owner inbox read.
// Missing or invalid configuration must not block existing requests.
pub fn label_requests(data: &mut V) {
    let Some(invites) = data["invites"].as_array_mut() else {
        return;
    };
    if !invites.iter().any(|i| i["method"] == "sso") {
        return;
    }
    let Ok(list) = providers() else {
        return;
    };
    for invite in invites.iter_mut().filter(|i| i["method"] == "sso") {
        if let Some(p) = list.iter().find(|p| invite["sso"]["provider"] == p.id) {
            invite["sso"]["provider_label"] = json!(p.label.trim());
        }
    }
}

fn redirect(origin: &str) -> Result<RedirectUrl> {
    RedirectUrl::new(format!("{origin}{CALLBACK}")).map_err(|_| UNAVAILABLE)
}

fn authorization(origin: &str, p: &Provider, state: &str, nonce: &str, pkce: &str) -> Result<Url> {
    let client = CoreClient::new(
        ClientId::new(p.client_id.clone()),
        IssuerUrl::new(p.issuer.clone()).map_err(|_| UNAVAILABLE)?,
        CoreJsonWebKeySet::new(vec![]),
    )
    .set_auth_uri(AuthUrl::new(p.authorization_endpoint.clone()).map_err(|_| UNAVAILABLE)?)
    .set_redirect_uri(redirect(origin)?);
    let state = CsrfToken::new(state.to_owned());
    let nonce = Nonce::new(nonce.to_owned());
    let (url, _, _) = client
        .authorize_url(
            CoreAuthenticationFlow::AuthorizationCode,
            move || state,
            move || nonce,
        )
        .add_scope(Scope::new("email".into()))
        .set_pkce_challenge(PkceCodeChallenge::from_code_verifier_sha256(
            &PkceCodeVerifier::new(pkce.to_owned()),
        ))
        .url();
    Ok(url)
}

pub fn start(
    shared: &Shared,
    session: Option<&str>,
    operation: &str,
    args: &V,
) -> Result<(Reply, Option<String>)> {
    let listing = operation == "providers";
    let browser = if listing {
        String::new()
    } else {
        native::random()?
    };
    let auth = Auth::Sso {
        bucket: "loopback",
        origin: &shared.origin,
        browser: &browser,
        session,
    };
    let step = |op, values: &V| shared.hub.lock().map_err(|_| DB)?.call(auth, op, values);
    let token = &args["token"];
    if listing {
        let mut reply = step("sso_providers", &json!({"token":token}))?;
        if reply.status == 200 {
            let mut list = Vec::new();
            for p in providers()? {
                let origin = endpoint(&p.authorization_endpoint)
                    .ok_or(UNAVAILABLE)?
                    .origin()
                    .ascii_serialization();
                list.push(json!({"id":p.id,"label":p.label,"authorization_origin":origin}));
            }
            reply.data = json!({"providers":list});
        }
        return Ok((reply, None));
    }
    let p = providers()?
        .into_iter()
        .find(|p| args["provider"] == p.id)
        .ok_or(DENIED)?;
    let state = native::random()?;
    let nonce = native::random()?;
    let pkce = native::random()?;
    let url = authorization(&shared.origin, &p, &state, &nonce, &pkce)?;
    let mut reply = step(
        "sso_begin",
        &json!({
            "token":token,"provider":p.id,"issuer":p.issuer,"state":state,"nonce":nonce,"pkce":pkce,
        }),
    )?;
    if reply.status != 200 {
        return Ok((reply, None));
    }
    reply.data = json!({"url":url.as_str()});
    Ok((
        reply,
        Some(format!(
            "rondclave_sso={browser}; Path=/auth; Max-Age=600; HttpOnly; SameSite=Lax"
        )),
    ))
}

#[derive(Clone, Debug, Deserialize, Serialize)]
struct Timing {
    nbf: Option<i64>,
}
impl AdditionalClaims for Timing {}

// Retain the optional JWT not-before claim for the same time checks as the Worker.
type Extra = IdTokenFields<
    Timing,
    EmptyExtraTokenFields,
    CoreGenderClaim,
    CoreJweContentEncryptionAlgorithm,
    CoreJwsSigningAlgorithm,
>;
type VerifierClient = Client<
    Timing,
    CoreAuthDisplay,
    CoreGenderClaim,
    CoreJweContentEncryptionAlgorithm,
    CoreJsonWebKey,
    CoreAuthPrompt,
    StandardErrorResponse<CoreErrorResponseType>,
    StandardTokenResponse<Extra, CoreTokenType>,
    CoreTokenIntrospectionResponse,
    CoreRevocableToken,
    CoreRevocationErrorResponse,
    openidconnect::EndpointNotSet,
    openidconnect::EndpointNotSet,
    openidconnect::EndpointNotSet,
    openidconnect::EndpointNotSet,
    openidconnect::EndpointNotSet,
    openidconnect::EndpointNotSet,
>;

fn read_json(response: ureq::Response) -> Option<Vec<u8>> {
    if response.status() != 200
        || !matches!(
            response.content_type(),
            "application/json" | "application/jwk-set+json"
        )
    {
        return None;
    }
    let mut body = Vec::new();
    response
        .into_reader()
        .take(LIMIT + 1)
        .read_to_end(&mut body)
        .ok()?;
    (body.len() <= LIMIT as usize).then_some(body)
}

fn exchange(origin: &str, p: &Provider, record: &V, code: &str) -> Option<V> {
    let http_client = ureq::AgentBuilder::new()
        .redirects(0)
        .timeout(Duration::from_secs(8))
        .build();
    let jwks: CoreJsonWebKeySet =
        serde_json::from_slice(&read_json(http_client.get(&p.jwks_uri).call().ok()?)?).ok()?;
    let client = VerifierClient::new(
        ClientId::new(p.client_id.clone()),
        IssuerUrl::new(p.issuer.clone()).ok()?,
        jwks,
    )
    .set_client_secret(ClientSecret::new(p.client_secret.clone()))
    .set_auth_type(AuthType::RequestBody)
    .set_redirect_uri(redirect(origin).ok()?)
    .set_token_uri(TokenUrl::new(p.token_endpoint.clone()).ok()?);
    // The destination is fixed by the operator. No redirects, no credential
    // forwarding, no userinfo fetch and no provider errors in logs.
    let send = |r: HttpRequest| -> io::Result<HttpResponse> {
        let failed = || io::Error::other("Token exchange unavailable");
        let response = http_client
            .post(&p.token_endpoint)
            .set("Content-Type", "application/x-www-form-urlencoded")
            .set("Accept", "application/json")
            .send_bytes(r.body())
            .map_err(|_| failed())?;
        http::Response::builder()
            .status(200)
            .header("Content-Type", "application/json")
            .body(read_json(response).ok_or_else(failed)?)
            .map_err(|_| failed())
    };
    let tokens = client
        .exchange_code(AuthorizationCode::new(code.to_owned()))
        .set_pkce_verifier(PkceCodeVerifier::new(record["pkce"].as_str()?.to_owned()))
        .request(&send)
        .ok()?;
    let verifier = client
        .id_token_verifier()
        .set_allowed_algs([CoreJwsSigningAlgorithm::RsaSsaPkcs1V15Sha256]);
    let nonce = Nonce::new(record["nonce"].as_str()?.to_owned());
    let claims = tokens.id_token()?.claims(&verifier, &nonce).ok()?;
    let now = native::now().ok()?;
    if claims.audiences().len() != 1
        || claims
            .authorized_party()
            .is_some_and(|a| a.as_str() != p.client_id)
        || !(now - 600..=now + 60).contains(&claims.issue_time().timestamp())
        || claims.additional_claims().nbf.is_some_and(|nbf| nbf > now)
        || claims.expiration() <= claims.issue_time()
    {
        return None;
    }
    Some(json!({
        "subject":claims.subject().as_str(),"issuer":p.issuer,
        "email":claims.email().map(|s|s.as_str()),"email_verified":claims.email_verified().unwrap_or(false)
    }))
}

// Google advertises RFC 9207. A shared callback for multiple providers must
// also disambiguate the issuer before an authorization code is exchanged.
fn valid_response_issuer(expected: &str, received: Option<&str>, providers: usize) -> bool {
    match received {
        Some(iss) => iss == expected,
        None => providers == 1 && expected != "https://accounts.google.com",
    }
}

pub fn callback(
    shared: &Shared,
    browser: Option<&str>,
    session: Option<&str>,
    query: &str,
) -> Option<String> {
    if query.len() > 16384 {
        return None;
    }
    let auth = Auth::Sso {
        bucket: "loopback",
        origin: &shared.origin,
        browser: browser?,
        session,
    };
    let step = |op, values: &V| shared.hub.lock().ok()?.call(auth, op, values).ok();
    let mut params = std::collections::BTreeMap::new();
    for (k, v) in url::form_urlencoded::parse(query.as_bytes()) {
        if matches!(
            k.as_ref(),
            "error" | "access_token" | "id_token" | "response"
        ) || params.insert(k, v).is_some()
        {
            return None;
        }
    }
    let code = params.get("code")?.as_ref();
    let state = params.get("state")?.as_ref();
    if code.is_empty() || code.len() > 8192 {
        return None;
    }
    let record = step("sso_lookup", &json!({"state":state}))?;
    if record.status != 200 {
        return None;
    }
    let list = providers().ok()?;
    let p = list
        .iter()
        .find(|p| record.data["provider"] == p.id && record.data["issuer"] == p.issuer)?;
    if !valid_response_issuer(&p.issuer, params.get("iss").map(|s| s.as_ref()), list.len()) {
        return None;
    }
    let mut verified = exchange(&shared.origin, p, &record.data, code)?;
    verified["state"] = json!(state);
    verified["stamp"] = record.data["stamp"].clone();
    let out = step("sso_finish", &verified)?;
    let token = out.data["handoff"].as_str()?;
    (out.status == 200 && token.len() == 64 && token.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| format!("/invite#handoff={token}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn google_authorization_only_sends_the_required_inputs() {
        let config = json!([{
            "id": "google", "label": "Google", "issuer": "https://accounts.google.com",
            "authorization_endpoint": "https://accounts.google.com/o/oauth2/v2/auth",
            "token_endpoint": "https://oauth2.googleapis.com/token",
            "jwks_uri": "https://www.googleapis.com/oauth2/v3/certs",
            "client_id": "client-id", "client_secret": "placeholder"
        }]);
        let p = parse_config(&config.to_string()).unwrap().remove(0);
        let verifier = "f".repeat(64);
        let url = authorization("http://localhost:4317", &p, "state", "nonce", &verifier).unwrap();
        assert_eq!(url.origin().ascii_serialization(), p.issuer);
        assert_eq!(url.path(), "/o/oauth2/v2/auth");
        let args: std::collections::BTreeMap<_, _> = url.query_pairs().into_owned().collect();
        assert_eq!(
            args["redirect_uri"],
            "http://localhost:4317/auth/sso/callback"
        );
        assert_eq!(args["scope"], "openid email");
        assert_eq!(args["response_type"], "code");
        assert_eq!(args["code_challenge_method"], "S256");
        assert_eq!(args["code_challenge"].len(), 43);
        assert_eq!(args["state"], "state");
        assert_eq!(args["nonce"], "nonce");
        assert_eq!(args["client_id"], p.client_id);
        assert_eq!(args.len(), 8);
        assert!(!url.as_str().contains(&p.client_secret));
        assert!(!url.as_str().contains(&verifier));
    }

    #[test]
    fn callback_issuer_is_bound_to_config() {
        let google = "https://accounts.google.com";
        assert!(valid_response_issuer(google, Some(google), 1));
        assert!(!valid_response_issuer(google, None, 1));
        assert!(!valid_response_issuer(
            google,
            Some("accounts.google.com"),
            1
        ));
        let local = "http://127.0.0.1:4545";
        assert!(valid_response_issuer(local, None, 1));
        assert!(!valid_response_issuer(local, None, 2));
        assert!(!valid_response_issuer(local, Some(google), 1));
        assert!(endpoint(local).is_some());
        assert!(endpoint("http://accounts.google.com").is_none());
        assert!(endpoint("https://accounts.google.com?hint=value").is_none());
    }
}
