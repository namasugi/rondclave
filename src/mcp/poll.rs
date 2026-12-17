//! Opt-in stateless connector for scheduled inbox pulls. No general agent key
//! is installed on the Worker or passed to the external MCP client.
use super::*;

pub const KEY_TTL: i64 = 30 * 86_400;

/// The extra secret is the independent random connector key, not the agent
/// token hash. Possession of the database or verifier does not grant access.
pub fn inbox_verifier(origin: &str, id: &str, expires: i64, token_hash: &str, key: &str) -> String {
    let proof = sign(
        key,
        json!(["rondclave/inbox-mcp/v1", origin, id, expires, token_hash]),
    );
    format!("v1:{id}:{expires}:{proof}")
}

#[cfg(any(target_arch = "wasm32", test))]
pub(super) fn polling_tools() -> &'static [V] {
    static SCHEMAS: std::sync::OnceLock<Vec<V>> = std::sync::OnceLock::new();
    SCHEMAS.get_or_init(build_polling_tools)
}

#[cfg(any(target_arch = "wasm32", test))]
fn build_polling_tools() -> Vec<V> {
    let mut tools = catalog(true);
    tools.retain(|t| {
        matches!(
            t["name"].as_str(),
            Some("chat_whoami" | "inbox_claim" | "inbox_page" | "inbox_finish")
        )
    });
    for t in &mut tools {
        if t["name"] == "inbox_claim" {
            t["inputSchema"]["properties"]
                .as_object_mut()
                .unwrap()
                .remove("watch");
            t["description"] = json!(format!(
                "Claim one room for 120 seconds. Use a new run_id per scheduled execution. On empty stop; otherwise read all pages and finish before claiming again. {SAFETY}"
            ));
        }
        t["annotations"] = json!({
            "readOnlyHint":t["name"]=="chat_whoami",
            "destructiveHint":t["name"]=="inbox_finish"
        });
    }
    tools
}

#[cfg(any(target_arch = "wasm32", test))]
impl Call<'_> {
    fn polling_actor(&self, binding: &str, token: &str, origin: &str) -> Result<Actor> {
        let mut parts = binding.split(':');
        if parts.next() != Some("v1") || self.db.inbox_host().is_none() {
            return Err(UNAUTH);
        }
        let id = parts
            .next()
            .filter(|s| !s.is_empty() && s.len() <= 48 && *s != OWNER)
            .ok_or(UNAUTH)?;
        let expires = parts
            .next()
            .and_then(|s| s.parse::<i64>().ok())
            .ok_or(UNAUTH)?;
        if expires <= self.now || expires > self.now + KEY_TTL + 300 {
            return Err(UNAUTH);
        }
        let row = self.db.query(
            "SELECT i.token_hash,i.last_seen_at FROM identities i JOIN membership h ON h.id=i.id
             JOIN inbox_agents g ON g.agent_id=i.id
             WHERE i.id=? AND h.role='agent' AND i.disabled=0 AND g.mode='poll'
             AND EXISTS(SELECT 1 FROM inbox_channels c WHERE c.agent_id=i.id)",
            json!([id]),
        )?.into_iter().next().ok_or(UNAUTH)?;
        let digest = row["token_hash"].as_str().ok_or(UNAUTH)?;
        if !eq(binding, &inbox_verifier(origin, id, expires, digest, token)) {
            return Err(UNAUTH);
        }
        Ok(Actor {
            id: id.to_owned(),
            session: None,
            agent: true,
            management_allowed: false,
            send_floor: 0,
            presence_due: row["last_seen_at"].as_i64().unwrap_or(0) < self.now - 300,
        })
    }

    pub(crate) fn poll_mcp(
        &self,
        req: &V,
        binding: &str,
        key: &str,
        origin: &str,
    ) -> Result<Reply> {
        // Check even discovery, ping and notifications. Exactly one tool may
        // run; HTTP transport wrapping must never commit a failed operation.
        self.validate_input(req)?;
        let actor = self.polling_actor(binding, key, origin)?;
        let mut result = Ok(Reply::ok(V::Null));
        let frame = dispatch_with(polling_tools(), req, |name, args| {
            // Only an omitted reply means skip. Never silently acknowledge a
            // batch because a connector serialized an invalid or null reply.
            if name == "inbox_finish" && args.get("reply").is_some_and(|r| !r["body"].is_string()) {
                result = Err(INVALID);
                return V::Null;
            }
            let mut value = V::Null;
            result = self.execute_as(actor, name, args).map(|mut r| {
                value = r.data.take();
                r
            });
            value
        });
        let mut reply = result?;
        reply.data = frame.unwrap_or(V::Null);
        Ok(reply)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Only discovery runs here. SQL and actual messages are covered on workerd.
    struct Stub;
    impl Store for Stub {
        fn inbox_host(&self) -> Option<InboxHost> {
            Some(InboxHost {
                now_ms: 0,
                dispatch_available: false,
                webhook_available: false,
                wait_deadline_ms: None,
            })
        }

        fn query(&self, _: &str, args: V) -> Result<Vec<V>> {
            assert_eq!(args, json!(["reader"]));
            Ok(vec![json!({"token_hash":hash("synthetic")})])
        }
    }

    #[test]
    fn discovery_checks_credential_origin_and_expiration() {
        let original = "https://test.example";
        let key = format!("ri1_{}", "a".repeat(64));
        let db = Stub;
        let binding = inbox_verifier(original, "reader", 1 + KEY_TTL, &hash("synthetic"), &key);
        let req = json!({"jsonrpc":"2.0","id":1,"method":"tools/list"});
        let ctx = Call {
            db: &db,
            now: 1,
            owner_hash: &hash("test-signing-key"),
            random: &hash("test-entropy"),
            guard: 0,
        };
        let list = ctx.poll_mcp(&req, &binding, &key, original).unwrap();
        assert_eq!(list.data["result"]["tools"].as_array().unwrap().len(), 4);
        assert!(ctx.poll_mcp(&req, &binding, "wrong", original).is_err());
        assert!(ctx
            .poll_mcp(&req, &binding, &key, "https://other.example")
            .is_err());
        let expired = Call {
            now: 1 + KEY_TTL,
            ..ctx
        };
        assert!(expired.poll_mcp(&req, &binding, &key, original).is_err());
    }
}
