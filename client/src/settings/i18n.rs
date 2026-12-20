use crate::dom::{document, t};
use wasm_bindgen::JsCast;
use web_sys::{Comment, Element, Node, Text};

pub const SVG_NS: &str = "http://www.w3.org/2000/svg";

pub const ATTR_BINDINGS: &[(&str, &str, &str)] = &[
    ("manage-back", "aria-label", "settings.back"),
    ("close-manage", "aria-label", "settings.close"),
    ("token", "aria-label", "participants.issuedToken"),
    ("invite-url", "aria-label", "participants.inviteLink"),
    ("agent-id", "title", "participants.agentIdHint"),
    ("agent-name", "placeholder", "participants.agentNameExample"),
    ("people-detail-nav", "aria-label", "settings.participants"),
    ("people-methods", "aria-label", "people.connect"),
    ("remote-mcp-agent", "aria-label", "common.agent"),
    ("remote-mcp-token", "aria-label", "remoteMcp.key"),
    ("grant-person", "aria-label", "participants.memberOrAi"),
    ("inbox-agent", "aria-label", "participants.inboxWhichAgent"),
    (
        "generic-webhook-secret",
        "aria-label",
        "webhook.signingSecret",
    ),
    ("edit-profile", "aria-label", "profile.edit"),
    ("avatar-preview", "alt", "profile.imagePreview"),
    ("archived-rooms", "aria-label", "archive.label"),
];

pub const INK_ACTION_BINDINGS: &[(&str, &str, &str)] = &[
    ("save-inbox", "confirm", "participants.inboxSave"),
    ("profile-cancel", "cancel", "common.cancel"),
    ("profile-save", "confirm", "common.save"),
    ("avatar-cancel", "cancel", "common.cancel"),
    ("avatar-save", "confirm", "common.save"),
    ("push-save", "confirm", "common.save"),
];

const CONFIRM_STROKES: &[&str] = &[
    "M3.3 11.5c.8-.8 1.8-.4 2.3.2 1.7 1.6 3.1 3.3 4.4 5 3.2-4.5 7-8.2 10.4-11.3.9-.7 2 .4 1.2 1.3-3.4 3.6-7.6 8.2-10.6 12.6-.4.6-1.1.8-1.7.2-2.1-2.2-3.6-4.6-5.9-6.4-.6-.5-.5-1.2-.1-1.6Z",
];

const PASSKEY_ADD_STROKES: &[&str] = &[
    "M10.2 3.2c3.4 0 6 2.4 5.8 5.8-.2 3.4-3 5.7-6.1 5.5l-1.2-.2-1 1.1.1 1.8-2.2.4.1 2.2-3 .8c-.7.2-1.3-.2-1.3-.9l.2-3.6L6 12c-1-1.1-1.5-2.3-1.4-3.8.1-2.9 2.5-4.9 5.6-5Zm-.2 1.9c-2 .1-3.5 1.4-3.5 3.2 0 1.4.5 2.4 1.5 3.4l-4.6 5.2-.1 1.4.7-.2-.1-1.9 2.2-.5v-1.3l2.1-2.3c.7.4 1.3.6 2 .6 2.1.1 3.7-1.5 3.8-3.7.2-2.2-1.5-4-4-3.9Z",
    "M11.1 6.8c.9.2 1.2 1.2.7 1.9-.5.7-1.8.6-2.1-.1-.4-.9.5-2 1.4-1.8Z",
    "M18.4 12.7c.6-.1 1 .3 1 .9l-.1 2.8 2.6-.1c.7 0 1 .4 1 .9s-.4.9-.9.9l-2.7.1v2.7c0 .6-.4 1-.9 1-.6 0-.9-.3-.9-.9l.1-2.7-2.5.1c-.7 0-1.1-.3-1.1-.9 0-.5.4-.9.9-.9l2.8-.1.1-2.8c0-.6.2-.9.6-1Z",
];

pub struct TextBinding {
    pub node: Text,
    pub key: String,
}

pub struct AttrBinding {
    pub element: Element,
    pub attr: &'static str,
    pub key: &'static str,
}

pub struct InkActionBinding {
    pub button: Element,
    pub label: Element,
    pub key: &'static str,
}

pub fn by_id(root: &Node, id: &str) -> Element {
    root.dyn_ref::<web_sys::DocumentFragment>()
        .and_then(|frag| frag.get_element_by_id(id))
        .or_else(|| {
            let selector = format!("#{id}");
            root.dyn_ref::<Element>()
                .and_then(|el| el.query_selector(&selector).ok().flatten())
        })
        .unwrap_or_else(|| panic!("settings element missing: #{id}"))
}

pub fn svg_icon(href: &str, class: &str, aria_hidden: bool) -> Element {
    let doc = document();
    let svg = doc
        .create_element_ns(Some(SVG_NS), "svg")
        .expect("create svg");
    svg.set_attribute("class", class).expect("svg class");
    if aria_hidden {
        svg.set_attribute("aria-hidden", "true")
            .expect("svg aria-hidden");
    }
    let use_el = doc
        .create_element_ns(Some(SVG_NS), "use")
        .expect("create use");
    use_el.set_attribute("href", href).expect("use href");
    svg.append_child(&use_el).expect("append use");
    svg
}

pub fn form_action_glyph(mark: &str) -> Element {
    let doc = document();
    let svg = doc
        .create_element_ns(Some(SVG_NS), "svg")
        .expect("create glyph svg");
    svg.set_attribute("class", "icon ink-action-glyph")
        .expect("glyph class");
    svg.set_attribute("viewBox", "0 0 24 24")
        .expect("glyph viewBox");
    svg.set_attribute("aria-hidden", "true")
        .expect("glyph aria-hidden");
    if mark == "cancel" {
        let use_el = doc
            .create_element_ns(Some(SVG_NS), "use")
            .expect("create use");
        use_el
            .set_attribute("href", "#close-icon")
            .expect("use href");
        svg.append_child(&use_el).expect("append use");
    } else {
        svg.set_attribute("fill", "currentColor")
            .expect("glyph fill");
        let strokes = match mark {
            "confirm" => CONFIRM_STROKES,
            "passkey-add" => PASSKEY_ADD_STROKES,
            _ => &[],
        };
        for d in strokes {
            let path = doc
                .create_element_ns(Some(SVG_NS), "path")
                .expect("create path");
            path.set_attribute("fill-rule", "evenodd")
                .expect("path fill-rule");
            path.set_attribute("d", d).expect("path d");
            svg.append_child(&path).expect("append path");
        }
    }
    svg
}

/// Replaces every `<!--t:key-->` comment under `root` with a live `Text` node
/// bound to `key`. Leaves zero comment markers or wrapper elements behind.
pub fn bind_template_texts(root: &Node) -> Vec<TextBinding> {
    let mut found: Vec<(Comment, String)> = Vec::new();
    collect_markers(root, &mut found);
    let doc = document();
    let mut bindings = Vec::with_capacity(found.len());
    for (comment, key) in found {
        let text = doc.create_text_node(&t(&key));
        if let Some(parent) = comment.parent_node() {
            parent
                .replace_child(&text, &comment)
                .expect("replace comment marker");
            bindings.push(TextBinding { node: text, key });
        }
    }
    bindings
}

fn collect_markers(node: &Node, out: &mut Vec<(Comment, String)>) {
    let children = node.child_nodes();
    for i in 0..children.length() {
        let Some(child) = children.item(i) else {
            continue;
        };
        if child.node_type() == Node::COMMENT_NODE {
            if let Ok(comment) = child.dyn_into::<Comment>() {
                let data = comment.data();
                if let Some(key) = data.strip_prefix("t:") {
                    out.push((comment, key.trim().to_string()));
                }
            }
        } else {
            collect_markers(&child, out);
        }
    }
}

pub fn bind_static_attrs(root: &Node) -> Vec<AttrBinding> {
    let mut bindings = Vec::with_capacity(ATTR_BINDINGS.len() + 1);
    for &(id, attr, key) in ATTR_BINDINGS {
        let element = by_id(root, id);
        element.set_attribute(attr, &t(key)).expect("set attr");
        bindings.push(AttrBinding { element, attr, key });
    }
    if let Some(nav) = root
        .dyn_ref::<web_sys::DocumentFragment>()
        .and_then(|frag| frag.query_selector(".settings-nav").ok().flatten())
    {
        nav.set_attribute("aria-label", &t("settings.navigation"))
            .expect("nav aria-label");
        bindings.push(AttrBinding {
            element: nav,
            attr: "aria-label",
            key: "settings.navigation",
        });
    }
    bindings
}

pub fn bind_ink_actions(root: &Node) -> Vec<InkActionBinding> {
    let doc = document();
    let mut bindings = Vec::with_capacity(INK_ACTION_BINDINGS.len());
    for &(id, mark, key) in INK_ACTION_BINDINGS {
        let button = by_id(root, id);
        let class = if mark == "confirm" {
            "ink-action primary"
        } else {
            "ink-action"
        };
        let label_text = t(key);
        button.set_attribute("class", class).expect("ink class");
        button
            .set_attribute("data-form-ink", mark)
            .expect("ink mark");
        button
            .set_attribute("aria-label", &label_text)
            .expect("ink aria-label");
        button
            .set_attribute("title", &label_text)
            .expect("ink title");
        button
            .append_child(&form_action_glyph(mark))
            .expect("glyph");
        let label = doc.create_element("span").expect("create span");
        label
            .set_attribute("class", "ink-action-label")
            .expect("span class");
        label.set_text_content(Some(&label_text));
        button.append_child(&label).expect("append span");
        bindings.push(InkActionBinding { button, label, key });
    }
    bindings
}

pub fn refresh_static_i18n(
    texts: &[TextBinding],
    attrs: &[AttrBinding],
    inks: &[InkActionBinding],
) {
    for binding in texts {
        binding.node.set_text_content(Some(&t(&binding.key)));
    }
    for binding in attrs {
        binding
            .element
            .set_attribute(binding.attr, &t(binding.key))
            .expect("update attr");
    }
    for binding in inks {
        let label_text = t(binding.key);
        binding
            .button
            .set_attribute("aria-label", &label_text)
            .expect("update ink aria-label");
        binding
            .button
            .set_attribute("title", &label_text)
            .expect("update ink title");
        binding.label.set_text_content(Some(&label_text));
    }
}
