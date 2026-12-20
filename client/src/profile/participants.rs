use crate::profile::{
    bump_global_counter, el, focus_no_scroll, is_hidden, is_strict_eq, js_f64_or_zero, query_all,
    set_hidden, set_ui_label, swallow_promise,
};
use crate::{dom, runtime};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;

const PROFILE_FIELDS: [&str; 3] = ["display_name", "handle", "avatar_version"];

struct PendingField {
    rev: u64,
    value: JsValue,
}

struct PendingProfilePatch {
    display_name: Option<PendingField>,
    handle: Option<PendingField>,
    avatar_version: Option<PendingField>,
}

struct PendingRosterPatches {
    room_id: String,
    by_id: HashMap<String, PendingProfilePatch>,
}

thread_local! {
    static IN_FLIGHT_PARTICIPANTS: Cell<u32> = const { Cell::new(0) };
    static PROFILE_PATCH_REV: Cell<u64> = const { Cell::new(0) };
    static PENDING_PROFILE_PATCHES: RefCell<Option<PendingRosterPatches>> =
        const { RefCell::new(None) };
}

struct InFlightGuard;

impl InFlightGuard {
    fn enter() -> Self {
        IN_FLIGHT_PARTICIPANTS.with(|c| c.set(c.get().saturating_add(1)));
        Self
    }
}

impl Drop for InFlightGuard {
    fn drop(&mut self) {
        IN_FLIGHT_PARTICIPANTS.with(|c| {
            let next = c.get().saturating_sub(1);
            c.set(next);
            if next == 0 {
                PENDING_PROFILE_PATCHES.with(|p| {
                    *p.borrow_mut() = None;
                });
            }
        });
    }
}

fn has_own_prop(obj: &JsValue, key: &str) -> bool {
    obj.is_object()
        && !obj.is_null()
        && js_sys::Object::has_own(
            obj.unchecked_ref::<js_sys::Object>(),
            &JsValue::from_str(key),
        )
}

fn next_profile_patch_rev() -> u64 {
    PROFILE_PATCH_REV.with(|r| {
        let next = r.get().saturating_add(1);
        r.set(next);
        next
    })
}

fn record_pending_profile_patches(room_id: &str, updates: &js_sys::Map) {
    if updates.size() == 0 {
        return;
    }
    let rev = next_profile_patch_rev();
    PENDING_PROFILE_PATCHES.with(|slot| {
        let mut guard = slot.borrow_mut();
        let entry = match guard.as_mut() {
            Some(existing) if existing.room_id == room_id => existing,
            _ => {
                *guard = Some(PendingRosterPatches {
                    room_id: room_id.to_owned(),
                    by_id: HashMap::new(),
                });
                guard.as_mut().unwrap()
            }
        };
        updates.for_each(&mut |patch, id| {
            let Some(id_str) = id.as_string() else {
                return;
            };
            if !patch.is_object() || patch.is_null() {
                return;
            }
            let target = entry.by_id.entry(id_str).or_insert(PendingProfilePatch {
                display_name: None,
                handle: None,
                avatar_version: None,
            });
            for field in PROFILE_FIELDS {
                if !has_own_prop(&patch, field) {
                    continue;
                }
                let val = dom::get(&patch, field);
                if val.is_undefined() {
                    continue;
                }
                let cell = match field {
                    "display_name" => &mut target.display_name,
                    "handle" => &mut target.handle,
                    _ => &mut target.avatar_version,
                };
                *cell = Some(PendingField { rev, value: val });
            }
        });
    });
}

fn collect_pending_profile_updates(room_id: &str, since_rev: u64) -> js_sys::Map {
    let out = js_sys::Map::new();
    PENDING_PROFILE_PATCHES.with(|slot| {
        let guard = slot.borrow();
        let Some(pending) = guard.as_ref() else {
            return;
        };
        if pending.room_id != room_id {
            return;
        }
        for (id, fields) in &pending.by_id {
            let patch = js_sys::Object::new();
            let mut has_any = false;
            if let Some(f) = &fields.display_name {
                if f.rev > since_rev {
                    dom::set(patch.as_ref(), "display_name", &f.value);
                    has_any = true;
                }
            }
            if let Some(f) = &fields.handle {
                if f.rev > since_rev {
                    dom::set(patch.as_ref(), "handle", &f.value);
                    has_any = true;
                }
            }
            if let Some(f) = &fields.avatar_version {
                if f.rev > since_rev {
                    dom::set(patch.as_ref(), "avatar_version", &f.value);
                    has_any = true;
                }
            }
            if has_any {
                out.set(&JsValue::from_str(id), patch.as_ref());
            }
        }
    });
    out
}

struct PatchResult {
    array: js_sys::Array,
    any_changed: bool,
    identity_changed: bool,
}

fn patch_roster_with_updates(roster: &js_sys::Array, updates: &js_sys::Map) -> PatchResult {
    let len = roster.length();
    let out = js_sys::Array::new_with_length(len);
    let mut any_changed = false;
    let mut identity_changed = false;

    for i in 0..len {
        let entry = roster.get(i);
        if !entry.is_object() || entry.is_null() {
            out.set(i, entry);
            continue;
        }
        let id = dom::get(&entry, "id");
        let patch = updates.get(&id);
        if !patch.is_object() || patch.is_null() {
            out.set(i, entry);
            continue;
        }
        let mut cloned: Option<js_sys::Object> = None;
        for field in PROFILE_FIELDS {
            if !has_own_prop(&patch, field) {
                continue;
            }
            let next_val = dom::get(&patch, field);
            if next_val.is_undefined() {
                continue;
            }
            let prev_has = has_own_prop(&entry, field);
            let prev_val = if prev_has {
                dom::get(&entry, field)
            } else {
                JsValue::UNDEFINED
            };
            if prev_has && is_strict_eq(&prev_val, &next_val) {
                continue;
            }
            let target = cloned.get_or_insert_with(|| {
                js_sys::Object::assign(
                    &js_sys::Object::new(),
                    entry.unchecked_ref::<js_sys::Object>(),
                )
            });
            dom::set(target.as_ref(), field, &next_val);
            if field != "avatar_version" {
                identity_changed = true;
            }
        }
        if let Some(target) = cloned {
            any_changed = true;
            out.set(i, target.into());
        } else {
            out.set(i, entry);
        }
    }

    PatchResult {
        array: out,
        any_changed,
        identity_changed,
    }
}

#[wasm_bindgen(js_name = clearRoomParticipants)]
pub fn clear_room_participants(state: JsValue) {
    dom::call(
        &runtime::read("roomInfoView"),
        "setParticipants",
        &[JsValue::UNDEFINED, JsValue::UNDEFINED, state],
    );
}

#[wasm_bindgen(js_name = loadRoomParticipants)]
pub fn load_room_participants() {
    let active = runtime::read("active");
    if !active.is_truthy() {
        return;
    }
    runtime::write("roster", &JsValue::NULL);
    if dom::get(&runtime::read("roomInfo"), "visible").is_truthy() {
        clear_room_participants(JsValue::from_str("loading"));
    }
    let room_id = dom::get(&active, "id");
    swallow_promise(participants(JsValue::TRUE, room_id));
}

#[wasm_bindgen(js_name = inviteePerson)]
pub fn invitee_person(person: JsValue, action: JsValue) -> JsValue {
    let row = el("div", "room-person");
    let who = el("span", "who");
    let meta = el("span", "participant-meta");
    let role = el("span", "participant-role");
    let person_role = dom::get(&person, "role").as_string().unwrap_or_default();
    let label_key = match person_role.as_str() {
        "owner" => Some("common.owner"),
        "member" => Some("common.member"),
        "agent" => Some("common.agent"),
        _ => None,
    };
    set_ui_label(&role, move || match label_key {
        Some(key) => dom::t(key),
        None => dom::t("undefined"),
    });
    let display_name = dom::get(&person, "display_name")
        .as_string()
        .unwrap_or_default();
    set_hidden(
        &role,
        person_role == "owner" && display_name == dom::t("common.owner"),
    );

    let handle_node = runtime::invoke("handle", std::slice::from_ref(&person));
    if let Some(n) = handle_node.dyn_ref::<web_sys::Node>() {
        let _ = meta.append_child(n);
    }
    let _ = meta.append_child(&role);

    let name_node = runtime::invoke("nameLabel", std::slice::from_ref(&person));
    if let Some(n) = name_node.dyn_ref::<web_sys::Node>() {
        let _ = who.append_child(n);
    }
    let _ = who.append_child(&meta);

    let portrait_node = runtime::invoke("portrait", &[dom::get(&person, "id")]);
    if let Some(n) = portrait_node.dyn_ref::<web_sys::Node>() {
        let _ = row.append_child(n);
    }
    let _ = row.append_child(&who);
    if let Some(n) = action.dyn_ref::<web_sys::Node>() {
        let _ = row.append_child(n);
    }
    row.into()
}

#[wasm_bindgen(js_name = renderRoomParticipants)]
pub fn render_room_participants(people: JsValue) {
    let list = runtime::id("room-participants");
    let room_edit = runtime::read("roomEdit");
    let edit = if room_edit.is_truthy() && !dom::get(&room_edit, "invite").is_truthy() {
        Some(room_edit)
    } else {
        None
    };
    let focused = dom::document().active_element();
    let focus_id = focused
        .as_ref()
        .filter(|el| list.contains(Some(el.as_ref())))
        .and_then(|el| el.get_attribute("data-seat"))
        .filter(|s| !s.is_empty());

    let manager_id = if runtime::invoke("canManageRoom", &[]).is_truthy() {
        dom::get(&runtime::read("me"), "id")
    } else {
        JsValue::UNDEFINED
    };
    dom::call(
        &runtime::read("roomInfoView"),
        "setParticipants",
        &[people, manager_id],
    );

    let trigger = edit
        .as_ref()
        .map(|e| runtime::invoke("permissionButton", &[dom::get(e, "id")]));

    let active_after = dom::document().active_element();
    let focus_lost = match (&active_after, &focused) {
        (Some(a), Some(f)) => !is_strict_eq(a.as_ref(), f.as_ref()),
        (None, Some(_)) => true,
        _ => false,
    };

    if let (Some(edit), Some(trigger)) = (&edit, &trigger) {
        let edit_trigger = dom::get(edit, "trigger");
        let saving = dom::get(edit, "saving").is_truthy();
        if !is_strict_eq(trigger, &edit_trigger) && !saving {
            runtime::invoke("closeRoomEditor", &[JsValue::TRUE]);
            set_ui_label(&runtime::id("participant-change"), || {
                dom::t("room.membersChanged")
            });
            return;
        }
    }

    if let Some(seat) = focus_id {
        if focus_lost {
            let btn = runtime::invoke("permissionButton", &[JsValue::from_str(&seat)]);
            let target = if btn.is_truthy() {
                btn.dyn_into::<web_sys::Element>()
                    .unwrap_or_else(|_| runtime::id("room-invite"))
            } else {
                runtime::id("room-invite")
            };
            focus_no_scroll(&target);
            return;
        }
    }

    if let (Some(edit), Some(trigger), Some(focused)) = (&edit, &trigger, &focused) {
        if trigger.is_truthy() && focus_lost {
            let panel = dom::get(edit, "panel");
            if let Some(panel_node) = panel.dyn_ref::<web_sys::Node>() {
                if panel_node.contains(Some(focused.as_ref())) {
                    focus_no_scroll(focused);
                }
            }
        }
    }
}

#[wasm_bindgen(js_name = participants)]
pub fn participants(force_val: JsValue, room_id_val: JsValue) -> js_sys::Promise {
    let force = force_val.is_truthy();
    let active_now = runtime::read("active");
    let room_id = if room_id_val.is_undefined() {
        if active_now.is_truthy() {
            dom::get(&active_now, "id")
        } else {
            JsValue::UNDEFINED
        }
    } else {
        room_id_val
    };

    wasm_bindgen_futures::future_to_promise(async move {
        let active = runtime::read("active");
        if active.is_truthy()
            && dom::get(&active, "archive").is_truthy()
            && is_strict_eq(&room_id, &dom::get(&active, "id"))
        {
            return Ok(js_sys::Array::new().into());
        }

        let roster = runtime::read("roster");
        let roster_room = runtime::read("rosterRoom");
        let roster_at = js_f64_or_zero(&runtime::read("rosterAt"));
        if !force
            && roster.is_truthy()
            && is_strict_eq(&roster_room, &room_id)
            && js_sys::Date::now() - roster_at < 30000.0
        {
            return Ok(roster);
        }

        let version = bump_global_counter("rosterGeneration");
        let start_profile_rev = PROFILE_PATCH_REV.with(|r| r.get());
        let _in_flight = InFlightGuard::enter();
        let view = active;
        let is_current = |view: &JsValue, room_id: &JsValue| -> bool {
            let cur_active = runtime::read("active");
            js_f64_or_zero(&runtime::read("rosterGeneration")) == version
                && is_strict_eq(view, &cur_active)
                && is_strict_eq(&dom::get(view, "id"), room_id)
        };

        let payload = runtime::obj(&[("room_id", room_id.clone())]);
        let res = runtime::request("api", &[JsValue::from_str("chat_participants"), payload]).await;
        let people = match res.and_then(|people| {
            let me = runtime::read("me");
            let valid = js_sys::Array::is_array(&people)
                && me.is_truthy()
                && (!room_id.is_truthy() || {
                    let me_id = dom::get(&me, "id");
                    let arr: &js_sys::Array = people.unchecked_ref();
                    (0..arr.length()).any(|i| is_strict_eq(&dom::get(&arr.get(i), "id"), &me_id))
                });
            if valid {
                Ok(people)
            } else {
                Err(js_sys::Error::new("participants").into())
            }
        }) {
            Ok(people) => people,
            Err(error) => {
                if is_current(&view, &room_id) && room_id.is_truthy() {
                    runtime::write("roster", &JsValue::NULL);
                    let room_edit = runtime::read("roomEdit");
                    if room_edit.is_truthy()
                        && !dom::get(&room_edit, "invite").is_truthy()
                        && !dom::get(&room_edit, "saving").is_truthy()
                    {
                        runtime::invoke("closeRoomEditor", &[JsValue::TRUE]);
                    }
                    let state = if dom::get(&runtime::read("roomInfo"), "visible").is_truthy() {
                        "error"
                    } else {
                        "idle"
                    };
                    clear_room_participants(JsValue::from_str(state));
                }
                return Err(error);
            }
        };

        if is_current(&view, &room_id) {
            let merged = if let Some(room_str) = room_id.as_string() {
                let pending_updates = collect_pending_profile_updates(&room_str, start_profile_rev);
                if pending_updates.size() > 0 {
                    patch_roster_with_updates(people.unchecked_ref(), &pending_updates)
                        .array
                        .into()
                } else {
                    people
                }
            } else {
                people
            };
            accept_participants(merged.clone(), room_id);
            return Ok(merged);
        }
        Ok(people)
    })
}

fn json_eq(a: &JsValue, b: &JsValue) -> bool {
    let sa = js_sys::JSON::stringify(a).ok().map(String::from);
    let sb = js_sys::JSON::stringify(b).ok().map(String::from);
    sa == sb
}

#[wasm_bindgen(js_name = acceptParticipants)]
pub fn accept_participants(people: JsValue, room_id: JsValue) {
    let room_info = runtime::id("room-info");
    let room_participants = runtime::id("room-participants");
    let roster_room = runtime::read("rosterRoom");
    let roster = runtime::read("roster");
    if room_id.is_truthy()
        && !is_hidden(&room_info)
        && (room_participants.child_element_count() == 0
            || !is_strict_eq(&roster_room, &room_id)
            || !json_eq(&people, &roster))
    {
        render_room_participants(people.clone());
    }
    runtime::write("roster", &people);
    runtime::write("rosterRoom", &room_id);
    runtime::write("rosterAt", &JsValue::from_f64(js_sys::Date::now()));
    crate::profile::sync_profiles(people.clone());
    let active = runtime::read("active");
    if active.is_truthy() {
        sync_display_names(active, people, JsValue::UNDEFINED);
    }
}

fn clone_map(src: &JsValue) -> js_sys::Map {
    let out = js_sys::Map::new();
    if let Some(map) = src.dyn_ref::<js_sys::Map>() {
        let mut pairs = Vec::with_capacity(map.size() as usize);
        map.for_each(&mut |val, key| {
            pairs.push((key, val));
        });
        for (k, v) in pairs {
            out.set(&k, &v);
        }
    }
    out
}

fn opt_map_get(map: &Option<js_sys::Map>, key: &JsValue) -> JsValue {
    match map {
        Some(m) => m.get(key),
        None => JsValue::UNDEFINED,
    }
}

#[wasm_bindgen(js_name = syncDisplayNames)]
pub fn sync_display_names(view: JsValue, people: JsValue, subset: JsValue) {
    let old_val = dom::get(&view, "names");
    let prev_val = dom::get(&view, "handles");
    let old = old_val.dyn_ref::<js_sys::Map>().cloned();
    let previous = prev_val.dyn_ref::<js_sys::Map>().cloned();

    let has_subset = subset.is_truthy();
    let names = if has_subset {
        clone_map(&old_val)
    } else {
        js_sys::Map::new()
    };
    let handles = if has_subset {
        clone_map(&prev_val)
    } else {
        js_sys::Map::new()
    };

    if has_subset {
        if let Ok(Some(iter)) = js_sys::try_iter(&subset) {
            for item in iter.flatten() {
                names.delete(&item);
                handles.delete(&item);
            }
        }
    }

    let profile_updates = if has_subset {
        Some(js_sys::Map::new())
    } else {
        None
    };

    if let Ok(Some(iter)) = js_sys::try_iter(&people) {
        for p in iter.flatten() {
            if !p.is_object() || p.is_null() {
                continue;
            }
            let id = dom::get(&p, "id");
            if let Some(updates) = &profile_updates {
                updates.set(&id, &p);
            }
            let has_display = has_own_prop(&p, "display_name");
            let raw_display = if has_display {
                dom::get(&p, "display_name")
            } else {
                JsValue::UNDEFINED
            };
            if has_display && !raw_display.is_undefined() {
                names.set(&id, &raw_display);
            } else if has_subset {
                if let Some(old_map) = old.as_ref() {
                    if old_map.has(&id) {
                        names.set(&id, &old_map.get(&id));
                    }
                }
            } else {
                names.set(&id, &raw_display);
            }

            let has_handle = has_own_prop(&p, "handle");
            let raw_handle = if has_handle {
                dom::get(&p, "handle")
            } else {
                JsValue::UNDEFINED
            };
            if has_handle && !raw_handle.is_undefined() {
                let public_id = runtime::invoke("publicID", &[p]);
                handles.set(&id, &public_id);
            } else if has_subset {
                if let Some(prev_map) = previous.as_ref() {
                    if prev_map.has(&id) {
                        handles.set(&id, &prev_map.get(&id));
                    }
                }
            } else {
                let public_id = runtime::invoke("publicID", &[p]);
                handles.set(&id, &public_id);
            }
        }
    }

    let unchanged = if let Some(ref old_map) = old {
        if old_map.size() == names.size() {
            let mut same = true;
            names.for_each(&mut |name, id| {
                if !same {
                    return;
                }
                let old_name = old_map.get(&id);
                let prev_handle = opt_map_get(&previous, &id);
                let new_handle = handles.get(&id);
                if !is_strict_eq(&old_name, &name) || !is_strict_eq(&prev_handle, &new_handle) {
                    same = false;
                }
            });
            same
        } else {
            false
        }
    } else {
        false
    };

    let mut rerender_roster: Option<js_sys::Array> = None;
    if let Some(updates) = &profile_updates {
        let active = runtime::read("active");
        let view_id = dom::get(&view, "id");
        if view.is_truthy() && is_strict_eq(&view, &active) && view_id.is_truthy() {
            let roster_room = runtime::read("rosterRoom");
            let roster = runtime::read("roster");
            let in_flight = IN_FLIGHT_PARTICIPANTS.with(|c| c.get() > 0);
            if is_strict_eq(&roster_room, &view_id) && js_sys::Array::is_array(&roster) {
                let patched = patch_roster_with_updates(roster.unchecked_ref(), updates);
                if patched.any_changed {
                    runtime::write("roster", patched.array.as_ref());
                    if in_flight {
                        if let Some(room_str) = view_id.as_string() {
                            record_pending_profile_patches(&room_str, updates);
                        }
                    }
                    if patched.identity_changed {
                        let room_info = runtime::id("room-info");
                        let room_participants = runtime::id("room-participants");
                        if !is_hidden(&room_info) && room_participants.child_element_count() > 0 {
                            rerender_roster = Some(patched.array);
                        }
                    }
                } else if in_flight && !unchanged {
                    if let Some(room_str) = view_id.as_string() {
                        record_pending_profile_patches(&room_str, updates);
                    }
                }
            } else if in_flight {
                if let Some(room_str) = view_id.as_string() {
                    record_pending_profile_patches(&room_str, updates);
                }
            }
        }
    }

    if unchanged {
        if let Some(patched_roster) = rerender_roster {
            render_room_participants(patched_roster.into());
        }
        return;
    }

    dom::set(&view, "names", names.as_ref());
    dom::set(&view, "handles", handles.as_ref());

    if let Some(patched_roster) = rerender_roster {
        render_room_participants(patched_roster.into());
    }

    for label in query_all("[data-handle-id]") {
        let Some(hid) = label.get_attribute("data-handle-id") else {
            continue;
        };
        let value = handles.get(&JsValue::from_str(&hid));
        if value.is_truthy() {
            if let Some(s) = value.as_string() {
                let expected = format!("@{s}");
                if label.text_content().as_deref() != Some(expected.as_str()) {
                    runtime::invoke("drawHandle", &[label.into(), value]);
                }
            }
        }
    }

    let created_by = dom::get(&dom::get(&view, "room"), "created_by");
    let resolved_author = handles.get(&created_by);
    let author_str = if resolved_author.is_truthy() {
        resolved_author
    } else {
        created_by
    };
    let author_label = format!("@{}", js_value_to_display(&author_str));
    dom::call(
        &runtime::read("roomInfoView"),
        "setAuthor",
        &[JsValue::from_str(&author_label)],
    );

    for label in query_all("[data-display-id]") {
        let Some(did) = label.get_attribute("data-display-id") else {
            continue;
        };
        let name = names.get(&JsValue::from_str(&did));
        if name.is_truthy() {
            if let Some(s) = name.as_string() {
                if label.text_content().as_deref() != Some(s.as_str()) {
                    label.set_text_content(Some(&s));
                }
            }
        }
    }

    let entries_val = dom::get(&view, "entries");
    if let Some(entries) = entries_val.dyn_ref::<js_sys::Map>() {
        let mut msgs = Vec::with_capacity(entries.size() as usize);
        entries.for_each(&mut |msg, _| msgs.push(msg));

        for msg in msgs {
            let reply_to = dom::get(&msg, "reply_to");
            let ref_key = if reply_to.is_truthy() {
                reply_to
            } else {
                dom::get(&msg, "quote_of")
            };
            let ref_msg = entries.get(&ref_key);
            let reference = if ref_msg.is_truthy() {
                ref_msg
            } else {
                dom::get(&msg, "reference")
            };
            let ref_author = dom::get(&reference, "author");
            if ref_author.is_truthy() {
                let ref_author_id = dom::get(&ref_author, "id");
                if names.has(&ref_author_id)
                    && !is_strict_eq(
                        &names.get(&ref_author_id),
                        &opt_map_get(&old, &ref_author_id),
                    )
                {
                    let seq = js_value_to_display(&dom::get(&msg, "seq"));
                    if let Some(msg_el) = runtime::find(&format!("msg-{seq}")) {
                        if let Ok(Some(quote)) = msg_el.query_selector(".quote") {
                            let text =
                                runtime::invoke("referenceLabel", &[view.clone(), msg.clone()]);
                            quote.set_text_content(text.as_string().as_deref());
                        }
                    }
                }
            }

            let reactions = dom::get(&msg, "reactions");
            if let Some(arr) = reactions.dyn_ref::<js_sys::Array>() {
                let mut changed = false;
                for i in 0..arr.length() {
                    let r = arr.get(i);
                    let users = dom::get(&r, "users");
                    if let Some(uarr) = users.dyn_ref::<js_sys::Array>() {
                        for j in 0..uarr.length() {
                            let u = uarr.get(j);
                            let uid = dom::get(&u, "id");
                            if !is_strict_eq(&opt_map_get(&old, &uid), &names.get(&uid))
                                || !is_strict_eq(&opt_map_get(&previous, &uid), &handles.get(&uid))
                            {
                                changed = true;
                                break;
                            }
                        }
                    }
                    if changed {
                        break;
                    }
                }
                if changed {
                    runtime::invoke("updateReactions", &[view.clone(), msg]);
                }
            }
        }
    }

    let draft = dom::get(&view, "draft");
    if dom::get(&draft, "quote").is_truthy() || dom::get(&draft, "reply").is_truthy() {
        runtime::invoke("updateComposer", &[]);
    }
}

fn js_value_to_display(val: &JsValue) -> String {
    match crate::shell::js_string(val) {
        Ok(s) => s,
        Err(err) => wasm_bindgen::throw_val(err),
    }
}
