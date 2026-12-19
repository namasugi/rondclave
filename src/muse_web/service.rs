//! One dedicated service principal, no room discovery API. The supplied Muse
//! chat UUID is a routing assertion, not proof of which provider thread ran.
//! The owner must create a new route for every uninterrupted grant.
use super::*;

mod actions;
use actions::Paired;

const SERVICE_PREFIX: &str = "rms1_";

fn restricted_page(page: &mut V, after: i64) -> Result<()> {
    let rows = page["messages"].as_array_mut().ok_or(DB)?;
    for msg in rows {
        if number(&msg["seq"])? <= after {
            return Err(CONFLICT);
        }
        // The shared room ACL may predate this connector's later approval.
        if msg["reference"]["seq"]
            .as_i64()
            .is_some_and(|seq| seq <= after)
        {
            msg["reference"] = V::Null;
            msg["reply_to"] = V::Null;
            msg["quote_of"] = V::Null;
        }
    }
    Ok(())
}

impl Call<'_> {
    // Owner only. Never serialize a credential digest, chat ID or internal
    // channel ID in a status payload. Version binds settings, not new posts.
    fn service_status(&self, target: Target<'_>, origin: &str, epoch: &V) -> Result<V> {
        let account = self
            .db
            .query(
                "SELECT i.display_name,i.token_hash,h.generation,g.revision,g.mode,
                    s.revision AS registration,s.expires,s.room_cap,s.origin,s.identity_key,
                    EXISTS(SELECT 1 FROM muse_web_bindings k JOIN inbox_channels c USING(channel_id)
                        WHERE c.agent_id=i.id AND k.key_hash IS NOT NULL AND k.expires>?2) AS legacy
             FROM identities i JOIN membership h ON h.id=i.id
             LEFT JOIN inbox_agents g ON g.agent_id=i.id
             LEFT JOIN muse_services s ON s.agent_id=i.id
             WHERE i.id=?1 AND i.disabled=0 AND i.token_hash IS NOT NULL AND h.role='agent'",
                json!([target.agent, self.now]),
            )?
            .into_iter()
            .next()
            .unwrap_or(V::Null);
        let registered = !account["registration"].is_null();
        let changed = registered
            && (account["room_cap"] != json!(target.room)
                || account["origin"] != origin
                || account["identity_key"] != account["token_hash"]);
        let rows=self.db.query(
            "SELECT a.room_id,r.name AS room_name,a.permission,c.channel_id,m.approval,m.permission AS route_permission,
                EXISTS(SELECT 1 FROM muse_service_actions act WHERE act.channel_id=m.channel_id AND act.approval=m.approval) AS actions
             FROM room_grants p JOIN room_access a ON a.room_id=p.room_id AND a.viewer=p.id
             JOIN rooms r ON r.id=a.room_id
             LEFT JOIN inbox_channels c ON c.agent_id=a.viewer AND c.room_id=a.room_id
             LEFT JOIN muse_service_routes m ON m.channel_id=c.channel_id AND m.agent_id=c.agent_id
             WHERE p.id=?1 AND p.permission IN ('read','write') AND a.role='agent'
               AND (?2 IS NULL OR (a.room_id=?2 AND a.visibility='private'))
             ORDER BY m.channel_id IS NULL,r.name,r.id LIMIT 129",
            json!([target.agent,target.room]),
        )?;
        let readiness = if account.is_null() {
            "agent_unavailable"
        } else if changed {
            "scope_changed"
        } else if account["mode"] == "notify" {
            "notify_mode"
        } else if account["legacy"] == 1 {
            "legacy_active"
        } else if rows.is_empty() {
            "grant_missing"
        } else {
            "ready"
        };
        let active = registered
            && matches!(readiness, "ready" | "grant_missing")
            && account["expires"]
                .as_i64()
                .is_some_and(|expires| expires > self.now);
        let revision = sign(
            self.owner_hash,
            json!([
                "muse-owner/v2",
                origin,
                target.agent,
                target.room,
                epoch,
                account,
                active,
                rows
            ]),
        );
        let visible:Vec<_>=rows.iter().take(128).map(|row|json!({
            "room_id":row["room_id"],"room_name":row["room_name"],"permission":row["permission"],
            "subscribed":!row["channel_id"].is_null(),"bound":!row["approval"].is_null(),
            "allow_reply":row["permission"]=="write" && row["route_permission"]=="write",
            "allow_actions":row["permission"]=="write" && row["route_permission"]=="write" && row["actions"]==1,
        })).collect();
        Ok(
            json!({"agent_id":target.agent,"agent_name":account["display_name"].as_str().unwrap_or(target.agent),
            "active":active,"registered":registered,"expires":expiry_json(&account["expires"]),
            "version":revision,"readiness":readiness,"rows":visible,"has_more":rows.len()>128}),
        )
    }

    pub(crate) fn muse_service_admin(
        &self,
        target: Option<Target<'_>>,
        origin: &str,
        token: &str,
        op: &str,
        a: &V,
    ) -> Result<Reply> {
        self.validate_input(a)?;
        self.db.inbox_host().ok_or(NOT_FOUND)?;
        if op == "shell" {
            return self.muse_admin(target, origin, token, op, a);
        }
        self.muse_owner_session(token, op == "issue")?;
        let target = target.ok_or(ROLLOUT)?;
        strict(
            a,
            match op {
                "status" => &[],
                "issue" => &["expected_version", "ttl_s"],
                "revoke" => &["expected_version"],
                "bind" => &[
                    "expected_version",
                    "room_id",
                    "chat_id",
                    "allow_reply",
                    "allow_actions",
                    "subscribe",
                ],
                "unbind" => &["expected_version", "room_id"],
                _ => return Err(NOT_FOUND),
            },
        )?;
        let state = self.state()?;
        let current = self.service_status(target, origin, &state["epoch"])?;
        if op == "status" {
            return Ok(Reply::ok(current));
        }
        if a["expected_version"] != current["version"] {
            return Err(CONFLICT);
        }
        let agent = target.agent;
        let revision = sign(self.random, json!(["service-settings", agent]));
        let mut cost = 0;
        let out = match op {
            "revoke" => {
                // Discard all room consents, not the AI's underlying grants
                // or the owner-configured Inbox. Retired UUIDs stay retired.
                self.db
                    .run("DELETE FROM muse_services WHERE agent_id=?", json!([agent]))?;
                self.db.run(
                    "UPDATE inbox_agents SET revision=? WHERE agent_id=?",
                    json!([revision, agent]),
                )?;
                json!({"active":false})
            }
            "issue" => {
                match current["readiness"].as_str() {
                    Some("ready" | "grant_missing") => {}
                    Some("agent_unavailable") => return Err(NOT_FOUND),
                    _ => return Err(CONFLICT),
                }
                self.check_write(agent, &json!({"epoch":state["epoch"]}), &state)?;
                let expires = parse_expiry(self.now, a)?;
                let key = format!(
                    "{SERVICE_PREFIX}{}",
                    sign(self.random, json!(["muse-service-key/v2", origin, agent]))
                );
                self.db.run("INSERT OR IGNORE INTO inbox_agents(agent_id,revision,ai_mentions,mode,max_per_minute)
                    VALUES(?,?,0,'poll',3)",json!([agent,revision]))?;
                self.db.run("INSERT INTO muse_services(agent_id,key_hash,identity_key,origin,room_cap,expires,revision)
                    VALUES(?1,?2,(SELECT token_hash FROM identities WHERE id=?1),?3,?4,?5,?6)
                    ON CONFLICT(agent_id) DO UPDATE SET key_hash=excluded.key_hash,expires=excluded.expires,
                    revision=excluded.revision",json!([agent,hash(&key),origin,target.room,expires,revision]))?;
                cost = 6;
                let fresh = self.service_status(target, origin, &state["epoch"])?;
                json!({"key":key,"expires":expiry_json(&json!(expires)),"version":fresh["version"]})
            }
            "bind" | "unbind" => {
                if current["registered"] != true || current["readiness"] == "scope_changed" {
                    return Err(CONFLICT);
                }
                let room = text(a, "room_id", 64)?;
                let row = current["rows"]
                    .as_array()
                    .ok_or(DB)?
                    .iter()
                    .find(|r| r["room_id"] == room)
                    .ok_or(NOT_FOUND)?;
                if op == "unbind" {
                    if row["bound"] != true {
                        return Err(NOT_FOUND);
                    }
                    self.db.run(
                        "DELETE FROM muse_service_routes WHERE agent_id=?1 AND channel_id IN
                        (SELECT channel_id FROM inbox_channels WHERE agent_id=?1 AND room_id=?2)",
                        json!([agent, room]),
                    )?;
                } else {
                    if current["active"] != true {
                        return Err(CONFLICT);
                    }
                    self.check_write(agent, &json!({"epoch":state["epoch"]}), &state)?;
                    let chat = text(a, "chat_id", 36)?;
                    if !valid_chat(chat) || a["subscribe"] != true {
                        return Err(INVALID);
                    }
                    let write = a
                        .get("allow_reply")
                        .map_or(Ok(false), |v| v.as_bool().ok_or(INVALID))?;
                    let actions = a
                        .get("allow_actions")
                        .map_or(Ok(row["allow_actions"] == true && write), |v| {
                            v.as_bool().ok_or(INVALID)
                        })?;
                    if (actions && !write) || (write && row["permission"] != "write") {
                        return Err(FORBIDDEN);
                    }
                    if row["subscribed"] != true {
                        let mut inbox =
                            self.admin_inbox(&json!({"id":agent}), &state["epoch"], &mut cost)?;
                        if inbox["mode"] != "poll" {
                            return Err(CONFLICT);
                        }
                        inbox["rooms"].as_array_mut().ok_or(DB)?.push(json!(room));
                        self.admin_inbox(
                            &json!({"id":agent,"enabled":true,"version":inbox["version"],
                            "rooms":inbox["rooms"],"ai_mentions":inbox["ai_mentions"],"mode":"poll",
                            "max_per_minute":inbox["max_per_minute"]}),
                            &state["epoch"],
                            &mut cost,
                        )?;
                    }
                    let scope = self.db.one(
                        &format!("{SCOPE} AND c.room_id=?3"),
                        json!([agent, target.room, room]),
                    )?;
                    let channel = &scope["channel_id"];
                    let cid = hash(chat);
                    let permission = if write { "write" } else { "read" };
                    let previous = self.db.query(
                        "SELECT chat_hash FROM muse_service_routes WHERE channel_id=?",
                        json!([channel]),
                    )?;
                    if let Some(old) = previous.first() {
                        if old["chat_hash"] != cid {
                            return Err(CONFLICT);
                        }
                        self.db.run("UPDATE muse_service_routes SET permission=?,approval=? WHERE channel_id=?",
                            json!([permission,revision,channel]))?;
                    } else {
                        if !self
                            .db
                            .query(
                                "SELECT 1 FROM muse_web_used_chats WHERE chat_hash=?",
                                json!([cid]),
                            )?
                            .is_empty()
                        {
                            return Err(CONFLICT);
                        }
                        // Do not re-use a v1 thread or reopen a removed route.
                        // Reserve a distinct opaque tombstone in the shared registry.
                        self.db.run(
                            "INSERT INTO muse_web_used_chats VALUES(?,?)",
                            json!([cid, format!("service:{revision}")]),
                        )?;
                        // Preserve earlier pending work for other authorized consumers.
                        // A new post must start a new tail above this consent boundary.
                        self.db.run("UPDATE inbox_batches SET open=0 WHERE channel_id=? AND epoch=? AND open=1",
                            json!([channel,state["epoch"]]))?;
                        self.db.run("INSERT INTO muse_service_routes(channel_id,agent_id,chat_hash,approval,permission,after_seq)
                            VALUES(?,?,?,?,?,?)",json!([channel,agent,cid,revision,permission,self.head()?]))?;
                    }
                    // A later explicit V2 bind can resolve a real product
                    // Muse invitation already pending for exactly this room.
                    // V2 bind alone never creates wake consent or any new
                    // invite. The sender still has to prove exact pairing.
                    if target.room.is_none() {
                        let activated = self.db.query(
                            "UPDATE muse_wake_room_invites SET channel_id=?1,approval=?2,chat_hash=?3
                             WHERE agent_id=?4 AND room_id=?5 AND channel_id IS NULL
                               AND EXISTS (SELECT 1 FROM muse_wake_installs i
                                 WHERE i.agent_id=?4 AND i.origin=?6)
                             RETURNING 1 AS changed",
                            json!([channel,revision,cid,agent,room,origin]),
                        )?;
                        cost += 2 * activated.len() as i64;
                    }
                    if actions {
                        self.db.run(
                            "INSERT INTO muse_service_actions(channel_id,approval) VALUES(?,?)
                             ON CONFLICT(channel_id) DO UPDATE SET approval=excluded.approval",
                            json!([channel, revision]),
                        )?;
                    } else {
                        self.db.run(
                            "DELETE FROM muse_service_actions WHERE channel_id=?",
                            json!([channel]),
                        )?;
                    }
                    cost += 11;
                }
                self.db.run(
                    "UPDATE muse_services SET revision=? WHERE agent_id=?",
                    json!([revision, agent]),
                )?;
                json!({"bound":op=="bind"})
            }
            _ => return Err(NOT_FOUND),
        };
        // Revocation must stay available even if the Hub is paused.
        let mut reply = Reply::ok(out);
        reply.wake = true;
        reply.change = Some(if cost > 0 && self.guard > 0 && self.meter(cost + 1)? {
            live::Change::Control
        } else {
            live::Change::Owner
        });
        Ok(reply)
    }

    fn authenticate_muse_service(
        &self,
        target: Target<'_>,
        origin: &str,
        token: &str,
    ) -> Result<String> {
        if !token
            .strip_prefix(SERVICE_PREFIX)
            .is_some_and(|s| s.len() == 64 && s.bytes().all(lower_hex))
        {
            return Err(UNAUTH);
        }
        let digest = hash(token);
        // Registration proves only the dedicated service identity. In
        // particular a successful probe conveys no list, name or permission.
        // A previously deployed Hub may have issued a legacy key during
        // rollback. Enforce exclusivity here too, not only at issuance.
        let service = self.db.query(
            "SELECT 1 FROM muse_services s JOIN inbox_agents g ON g.agent_id=s.agent_id
             JOIN identities i ON i.id=s.agent_id JOIN membership h ON h.id=i.id
             WHERE s.agent_id=?1 AND s.key_hash=?2 AND s.origin=?3 AND s.room_cap IS ?4 AND s.expires>?5
               AND i.token_hash=s.identity_key AND i.disabled=0 AND h.role='agent' AND g.mode='poll'
               AND NOT EXISTS (
                 SELECT 1 FROM inbox_channels c JOIN muse_web_bindings k USING(channel_id)
                 WHERE c.agent_id=s.agent_id AND k.key_hash IS NOT NULL AND k.expires>?5)",
            json!([target.agent, digest, origin, target.room, self.now]),
        )?;
        if service.is_empty() {
            return Err(UNAUTH);
        }

        Ok(digest)
    }

    #[cfg(target_arch = "wasm32")]
    pub(crate) fn muse_regular_kind(&self, agent: &str) -> Result<bool> {
        Ok(!self
            .db
            .query(
                "SELECT 1 FROM identities i JOIN membership m ON m.id=i.id
             WHERE i.id=? AND i.kind='muse' AND i.disabled=0
               AND i.token_hash IS NOT NULL AND m.role='agent'",
                json!([agent]),
            )?
            .is_empty())
    }

    #[cfg(target_arch = "wasm32")]
    pub(crate) fn muse_regular_register_connection(
        &self,
        target: Target<'_>,
        scope: &super::InstallScope<'_>,
        session: &str,
        a: &V,
    ) -> Result<Reply> {
        self.validate_input(a)?;
        strict(a, &["expected_version", "ttl_s"])?;
        self.muse_owner_session(session, true)?;
        if target.room.is_some() || target.agent != scope.agent {
            return Err(UNAUTH);
        }
        let state = self.state()?;
        let previous = self.service_status(target, scope.origin, &state["epoch"])?;
        if previous["version"] != a["expected_version"] {
            return Err(CONFLICT);
        }
        let expires = parse_expiry(self.now, a)?;
        if previous["active"] == true {
            let has_ttl = a.get("ttl_s").is_some();
            if has_ttl {
                let revision = sign(self.random, json!(["service-settings", target.agent]));
                self.db.run(
                    "UPDATE muse_services SET expires=?,revision=? WHERE agent_id=?",
                    json!([expires, revision, target.agent]),
                )?;
            }
            self.product_muse_install(scope, session)?;
            let out_expires = if has_ttl {
                expiry_json(&json!(expires))
            } else {
                expiry_json(&previous["expires"])
            };
            return Ok(Reply::ok(
                json!({"wake_registered":true,"reused":true,"expires":out_expires}),
            ));
        }
        // The existing protected key issue and wake registration share the
        // same freshly verified owner transaction. The launcher key is not
        // returned; an already active connector key is never shown again.
        let mut reply = self.muse_service_admin(Some(target), scope.origin, session, "issue", a)?;
        self.product_muse_install(scope, session)?;
        reply.data["wake_registered"] = json!(true);
        reply.data["reused"] = json!(false);
        Ok(reply)
    }

    #[cfg(target_arch = "wasm32")]
    pub(crate) fn muse_service_provision_confirm(
        &self,
        target: Target<'_>,
        scope: &super::InstallScope<'_>,
        token: &str,
        chat: &str,
        a: &V,
    ) -> Result<Reply> {
        self.validate_input(a)?;
        self.db.inbox_host().ok_or(NOT_FOUND)?;
        if target.room.is_some() || target.agent != scope.agent || !scope.provision_enabled {
            return Err(UNAUTH);
        }
        self.authenticate_muse_service(target, scope.origin, token)?;
        self.product_provision_confirm(scope, chat, a)
    }

    pub(crate) fn muse_service_client(
        &self,
        target: Target<'_>,
        origin: &str,
        token: &str,
        chat: Option<&str>,
        op: &str,
        a: &V,
    ) -> Result<Reply> {
        self.validate_input(a)?;
        self.db.inbox_host().ok_or(NOT_FOUND)?;
        let digest = self.authenticate_muse_service(target, origin, token)?;
        let Some(chat) = chat else {
            if op != "me" {
                return Err(UNAUTH);
            }
            strict(a, &[])?;
            return Ok(Reply::ok(json!({"authenticated":true})));
        };
        if !valid_chat(chat) {
            return Err(UNAUTH);
        }
        let chat_hash = hash(chat);
        let sql = format!(
            "{SCOPE} AND EXISTS(SELECT 1 FROM muse_service_routes m
               WHERE m.channel_id=c.channel_id AND m.agent_id=c.agent_id AND m.chat_hash=?3)"
        );
        let scope = self
            .db
            .query(&sql, json!([target.agent, target.room, chat_hash]))?
            .into_iter()
            .next()
            .ok_or(UNAUTH)?;
        let route = self.db.one(
            "SELECT m.after_seq,m.permission,m.approval,
                EXISTS(SELECT 1 FROM muse_service_actions act WHERE act.channel_id=m.channel_id AND act.approval=m.approval) AS actions
            FROM muse_service_routes m WHERE agent_id=? AND channel_id=?",
            json!([target.agent, scope["channel_id"]]),
        )?;
        let write = route["permission"] == "write" && scope["permission"] == "write";
        let actions = write && route["actions"] == 1;
        let state = self.state()?;
        let route_id = sign(
            self.owner_hash,
            json!([
                "muse-route/v2",
                origin,
                digest,
                scope["channel_id"],
                route["approval"],
                state["epoch"],
                write
            ]),
        );
        if op == "me" {
            strict(a, &[])?;
            return Ok(Reply::ok(
                json!({"route_id":route_id,"allow_reply":write,"allow_actions":actions,
                    "paused":state["paused"],"epoch":state["epoch"],"room_id":scope["room_id"],
                    "self":{"id":target.agent,"display_name":scope["agent_name"]}}),
            ));
        }
        if !a["route_id"]
            .as_str()
            .is_some_and(|value| eq(&route_id, value))
        {
            return Err(UNAUTH);
        }
        let mut args = a.clone();
        args.as_object_mut().ok_or(INVALID)?.remove("route_id");
        let after = number(&route["after_seq"])?;
        if actions::is_room_op(op) {
            let paired = Paired {
                agent: target.agent,
                room: text(&scope, "room_id", 64)?,
                chat_hash: &chat_hash,
                after,
                actions,
            };
            return self.muse_room_action(paired, op, &args, &state);
        }
        let actor = json!({"id":target.agent,"room_id":scope["room_id"],
            "channel_id":scope["channel_id"],"allow_reply":write});
        let mut result = self.muse_work(actor, &route_id, op, &args, Some(after))?;
        match op {
            "pull" if result.data["status"] == "claimed" => {
                restricted_page(&mut result.data["page"], after)?
            }
            "page" => restricted_page(&mut result.data, after)?,
            _ => {}
        }
        Ok(result)
    }
}
