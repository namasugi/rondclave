//! Short-lived, invitation-scoped OIDC evidence. Only the trusted host exchanges
//! the code and verifies the ID token. No sign-in, account association, member
//! creation, or authorization decision ever depends on an email address.
use super::*;

const FLOW_SECONDS: i64 = 600;

fn secret(value: &str) -> Result<&str> {
    if value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit()) {
        Ok(value)
    } else {
        Err(UNAUTH)
    }
}

fn safe_label(value: &str) -> bool {
    !value
        .chars()
        .any(|c| c.is_control() || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
}

// Unavailable or unsuitable metadata is omitted, not an authentication failure.
fn display_email(claims: &V) -> (Option<&str>, Option<i64>) {
    let email = claims["email"].as_str().filter(|s| {
        s.len() <= 320 && s.contains('@') && !s.contains(char::is_whitespace) && safe_label(s)
    });
    (
        email,
        email.map(|_| i64::from(claims["email_verified"] == true)),
    )
}

impl Call<'_> {
    // On a dormant hub there is no timer. Queries also enforce their own
    // expiry predicates, independently of the next sweep.
    pub(super) fn expire_enrollments(&self) -> Result<()> {
        let due = self.db.one(
            "SELECT EXISTS(SELECT 1 FROM sso_flows WHERE expires<=?) AS flows,
                    EXISTS(SELECT 1 FROM invitations WHERE expires<=?) AS invites",
            json!([self.now, self.now]),
        )?;
        if due["invites"] == 1 {
            self.db.run(
                "DELETE FROM invitations WHERE expires<=?",
                json!([self.now]),
            )?;
        }
        if due["flows"] == 1 {
            self.db
                .run("DELETE FROM sso_flows WHERE expires<=?", json!([self.now]))?;
        }
        Ok(())
    }

    fn require_guest(&self, session: Option<&str>) -> Result<()> {
        if let Some(cookie) = session {
            match self.session(cookie, false) {
                Ok(_) => return Err(FORBIDDEN),
                Err(f) if f.0 == "UNAUTHORIZED" => {}
                Err(f) => return Err(f),
            }
        }
        Ok(())
    }

    pub(super) fn sso(
        &self,
        bucket: &str,
        origin: &str,
        browser: &str,
        session: Option<&str>,
        op: &str,
        a: &V,
    ) -> Result<Reply> {
        if bucket.is_empty() || origin.is_empty() || origin.len() > 512 {
            return Err(UNAUTH);
        }
        self.require_guest(session)?;
        self.expire_enrollments()?;
        if matches!(op, "sso_begin" | "sso_providers") {
            let invite = self.db.query(
                "SELECT id,expires FROM invitations WHERE token_hash=? AND credential_id IS NULL AND expires>?",
                json!([hash(secret(text(a,"token",64)?)?), self.now]),
            )?.into_iter().next().ok_or(UNAUTH)?;
            if op == "sso_providers" {
                return Ok(Reply::ok(json!({"ok":true})));
            }
            let browser_hash = hash(secret(browser)?);
            let state = hash(secret(text(a, "state", 64)?)?);
            let provider = text(a, "provider", 128)?;
            let issuer = text(a, "issuer", 2048)?;
            let pkce = secret(text(a, "pkce", 64)?)?;
            let nonce = secret(text(a, "nonce", 64)?)?;
            if !safe_label(provider) || !safe_label(issuer) {
                return Err(INVALID);
            }
            let bucket = hash(bucket);
            let count = self.db.one(
                "SELECT COUNT(*) AS total, COUNT(CASE WHEN bucket=? THEN 1 END) AS own FROM sso_flows",
                json!([bucket]),
            )?;
            if number(&count["own"])? >= 20 || number(&count["total"])? >= 128 {
                return Err(Fault("RATE_LIMITED", "Try again later"));
            }
            let expires = (self.now + FLOW_SECONDS).min(number(&invite["expires"])?);
            self.db.run(
                "INSERT INTO sso_flows(state_hash,invite_id,origin,browser_hash,bucket,provider,issuer,expires,pkce,nonce)
                 VALUES (?,?,?,?,?,?,?,?,?,?)",
                json!([state,invite["id"],origin,browser_hash,bucket,provider,issuer,expires,pkce,nonce]),
            )?;
            return Ok(Reply::ok(json!({"ok":true})));
        }
        let browser_hash = hash(secret(browser)?);
        let state = hash(secret(text(a, "state", 64)?)?);
        let flow = self
            .db
            .query(
                "SELECT f.provider,f.issuer,f.pkce,f.nonce,f.stamp_hash
             FROM sso_flows f JOIN invitations i ON i.id=f.invite_id
             WHERE f.state_hash=? AND f.origin=? AND f.browser_hash=? AND f.expires>?
                AND f.handoff_hash IS NULL AND i.expires>? AND i.credential_id IS NULL",
                json!([state, origin, browser_hash, self.now, self.now]),
            )?
            .into_iter()
            .next()
            .ok_or(UNAUTH)?;
        match op {
            "sso_lookup" if flow["stamp_hash"].is_null() && flow["pkce"].is_string() => {
                // Consume the state before the host makes its first network call.
                self.db.run(
                    "UPDATE sso_flows SET pkce=NULL,nonce=NULL,stamp_hash=? WHERE state_hash=?",
                    json!([hash(self.random), state]),
                )?;
                Ok(Reply::ok(json!({
                    "provider":flow["provider"],"issuer":flow["issuer"],
                    "pkce":flow["pkce"],"nonce":flow["nonce"],"stamp":self.random
                })))
            }
            "sso_finish" => {
                let stamp = flow["stamp_hash"].as_str().ok_or(UNAUTH)?;
                let issuer = text(a, "issuer", 2048)?;
                let subject = text(a, "subject", 255)?;
                if flow["issuer"] != issuer || !eq(stamp, &hash(secret(text(a, "stamp", 64)?)?)) {
                    return Err(UNAUTH);
                }
                let binding = sign(self.owner_hash, json!(["oidc", issuer, subject]));
                let (email, verified) = display_email(a);
                self.db.run(
                    "UPDATE sso_flows SET stamp_hash=NULL,handoff_hash=?,binding=?,email=?,email_verified=? WHERE state_hash=?",
                    json!([hash(self.random),binding,email,verified,state]),
                )?;
                Ok(Reply::ok(json!({"handoff":self.random})))
            }
            _ => Err(UNAUTH),
        }
    }

    // Recheck the cookie, invitation, origin and both expirations on every
    // WebAuthn step, including after the host's asynchronous verification.
    pub(super) fn handoff(&self, context: &ceremony::Context, digest: &str) -> Result<V> {
        self.require_guest(context.session)?;
        let browser = secret(context.browser.ok_or(UNAUTH)?)?;
        self.db
            .query(
                "SELECT i.id,f.state_hash AS sso_state
             FROM sso_flows f JOIN invitations i ON i.id=f.invite_id
             WHERE f.handoff_hash=? AND f.origin=? AND f.browser_hash=? AND f.expires>?
                AND f.binding IS NOT NULL AND i.expires>? AND i.credential_id IS NULL",
                json!([digest, context.origin, hash(browser), self.now, self.now]),
            )?
            .into_iter()
            .next()
            .ok_or(UNAUTH)
    }

    pub(super) fn pending_requests(&self) -> Result<Vec<V>> {
        let rows = self.db.query(
            "SELECT i.id,i.display_name,i.permission,i.expires,
                    (i.confirmation_hash IS NULL) AS no_code,
                    s.provider,substr(s.binding,1,16) AS reference,s.email,s.email_verified
             FROM invitations i LEFT JOIN sso_pending s
                ON i.id=s.invite_id AND i.credential_id=s.credential_id
             WHERE i.expires>? AND i.credential_id IS NOT NULL ORDER BY i.expires,i.id",
            json!([self.now]),
        )?;
        rows.into_iter().map(|r| {
            let mut invite = json!({"id":r["id"],"display_name":r["display_name"],"permission":r["permission"],
                                    "expires":r["expires"],"status":"pending","method":"code"});
            if r["no_code"] == 1 {
                let reference = r["reference"].as_str().ok_or(DB)?;
                let verified = r["email_verified"].as_i64().map(|n|n==1);
                invite["method"] = json!("sso");
                invite["sso"] = json!({"provider":r["provider"],"reference":reference,
                                      "email":r["email"],"email_verified":verified});
            }
            Ok(invite)
        }).collect()
    }
}
