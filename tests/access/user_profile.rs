use super::*;

const OP: &str = "my_profile";

fn profile(who: &V, name: &str, handle: &str) -> V {
    json!({
        "viewer":{"id":who["id"],"role":who["role"],"generation":who["generation"]},
        "display_name":name,"handle":handle,
        "expected_display_name":who["display_name"],"expected_handle":who["handle"]
    })
}

#[test]
fn rename_keeps_keys_history_grants_roles_and_mention_target() {
    let h = &mut hub(":memory:");
    let setup = owner(h);
    let owner = Auth::Session(setup["session"].as_str().unwrap());
    let (id, session) = member(h, "guest", "read");
    let guest = Auth::Session(&session);
    let hidden = room(h, "hidden", false);
    let r = room(h, "shared", false);
    ok(h, owner, "chat_send", post(&r, "before invitation"));
    grant(h, &r, &id, "read");
    let before = ok(h, guest, "chat_whoami", json!({}));
    assert_eq!(before["handle"], id);
    let mut first = post(&r, &format!("@{id}"));
    first["mentions"] = json!([id]);
    let old = ok(h, owner, "chat_send", first.clone());
    let saved = ok(h, guest, "chat_read", json!({"room_id":r,"cache":before}));
    let keys = ok(h, guest, "my_passkeys", json!({}));
    let owner_info = ok(h, owner, "chat_whoami", json!({}));
    assert_eq!(owner_info["handle"], "owner");
    ok(h, owner, OP, profile(&owner_info, " 環 ", "HOST"));
    let edit = profile(&before, "  夏 🌿  ", "Natsu-_1");
    let change = call(h, guest, OP, edit.clone(), NOW);
    assert_eq!(
        change.data,
        json!({"id":id,"display_name":"夏 🌿","handle":"natsu-_1"})
    );
    assert_eq!(json!(change.change.unwrap()), json!({"Profile":id}));
    assert!(!change.wake);
    let writes = h.conn.total_changes();
    assert_eq!(ok(h, guest, OP, edit), change.data);
    assert_eq!(h.conn.total_changes(), writes);
    assert_eq!(keys, ok(h, guest, "my_passkeys", json!({})));
    let mut stale = before.clone();
    stale["revision"] = saved["revision"].clone();
    let page = ok(h, guest, "chat_read", json!({"room_id":r,"cache":stale}));
    assert_ne!(page["revision"], saved["revision"]);
    assert_eq!(page["messages"].as_array().unwrap().len(), 1);
    let current = &page["messages"][0];
    assert_eq!(current["author"]["id"], "boss");
    assert_eq!(current["author"]["handle"], "host");
    assert_eq!(current["author"]["display_name"], "環");
    assert_eq!(current["mentions"], json!([id]));
    assert_eq!(current["body"], old["body"]);
    assert!(current.get("mention_handles").is_none());
    assert_eq!(ok(h, owner, "chat_send", first)["seq"], old["seq"]);
    let mut second = post(&r, "@natsu-_1");
    second["mentions"] = json!([id]);
    let tagged = ok(h, owner, "chat_send", second.clone());
    assert_eq!(tagged["mention_handles"][&id], "natsu-_1");
    let info = ok(h, guest, "chat_whoami", json!({}));
    ok(h, guest, OP, profile(&info, "夏", "summer"));
    assert_eq!(ok(h, owner, "chat_send", second), tagged);
    let access = ok(h, owner, "admin_access", json!({}));
    assert_eq!(access["members"][0]["handle"], "summer");
    assert_eq!(access["members"][0]["id"], id);
    assert_eq!(access["grants"][0]["id"], id);
    ok(h, guest, "logout", json!({}));
    let session = sign_in(h, "guest");
    let guest = Auth::Session(&session);
    let auth = ok(h, guest, "chat_whoami", json!({}));
    for k in ["id", "role", "generation", "permission", "epoch"] {
        assert_eq!(auth[k], before[k], "{k}");
    }
    assert_eq!(auth["handle"], "summer");
    denied(h, guest, "chat_send", post(&r, "deny"), "FORBIDDEN");
    denied(
        h,
        guest,
        "chat_read",
        json!({"room_id":hidden}),
        "NOT_FOUND",
    );
    let page = ok(h, guest, "chat_read", json!({"room_id":r}));
    assert_eq!(page["messages"][1], tagged);
    ok(h, owner, "chat_delete", json!({"seq":tagged["seq"]}));
    let count: i64 = h
        .conn
        .query_row("SELECT count(*) FROM message_handles", [], |r| r.get(0))
        .unwrap();
    assert_eq!(count, 0);
}

#[test]
fn collisions_retirement_and_compare_and_swap_do_not_mutate_other_accounts() {
    let h = &mut hub(":memory:");
    let setup = owner(h);
    let owner = Auth::Session(setup["session"].as_str().unwrap());
    let (id, session) = member(h, "guest", "write");
    let guest = Auth::Session(&session);
    let bot = agent(h, "pilot");
    let h1 = ok(h, owner, "chat_whoami", json!({}));
    let g1 = ok(h, guest, "chat_whoami", json!({}));
    ok(h, owner, OP, profile(&h1, "円卓", "Round"));
    denied(h, owner, OP, profile(&h1, "別端末", "round2"), "CONFLICT");
    let h2 = ok(h, owner, "chat_whoami", json!({}));
    for reserved in ["BoSs", "ROUND", "pilot"] {
        denied(
            h,
            guest,
            OP,
            profile(&g1, "リネーム", reserved),
            "HANDLE_TAKEN",
        );
    }
    ok(h, owner, OP, profile(&h2, "円卓", "circle"));
    denied(
        h,
        guest,
        OP,
        profile(&g1, "リネーム", "Round"),
        "HANDLE_TAKEN",
    );
    for taken in ["round", "circle"] {
        denied(
            h,
            owner,
            "admin_add",
            json!({"id":taken,"display_name":"ai"}),
            "CONFLICT",
        );
    }
    let h3 = ok(h, owner, "chat_whoami", json!({}));
    ok(h, owner, OP, profile(&h3, "円卓", "ROUND"));
    ok(h, owner, OP, profile(&h2, "元に戻す", "boss"));
    denied(h, owner, OP, profile(&h2, "別人", &id), "INVALID_INPUT");
    let edit = profile(&g1, "花", "flower");
    denied(h, owner, OP, edit.clone(), "UNAUTHORIZED");
    denied(h, Auth::Agent(&bot), OP, edit.clone(), "FORBIDDEN");
    for k in [
        "id",
        "role",
        "token",
        "permission",
        "generation",
        "viewer_id",
    ] {
        let mut changed = edit.clone();
        changed[k] = json!("boss");
        denied(h, guest, OP, changed, "INVALID_INPUT");
    }
    let mut changed = edit;
    changed["viewer"]["generation"] = json!(81234);
    denied(h, guest, OP, changed, "ACCESS_CHANGED");
    for handle in [
        "",
        "  ",
        "@guest",
        "a.b",
        "-bad",
        "han a",
        "Kelvin",
        "ＨＡＮＡ",
        "a\u{200b}",
        "m_0123456789abcdef01234567",
    ] {
        denied(h, guest, OP, profile(&g1, "花", handle), "INVALID_INPUT");
    }
    for name in ["", "\u{200b}", "\u{202e}bad", "line\nbreak"] {
        denied(h, guest, OP, profile(&g1, name, "flower"), "INVALID_INPUT");
    }
    denied(
        h,
        guest,
        OP,
        profile(&g1, &"花".repeat(81), "flower"),
        "TOO_LONG",
    );
    denied(
        h,
        guest,
        OP,
        profile(&g1, "花", &"a".repeat(49)),
        "TOO_LONG",
    );
    assert_eq!(ok(h, guest, "chat_whoami", json!({})), g1);
    assert_eq!(
        ok(h, Auth::Agent(&bot), "chat_whoami", json!({}))["id"],
        "pilot"
    );
    ok(
        h,
        guest,
        OP,
        profile(&g1, &"花".repeat(80), &"a".repeat(48)),
    );
}
