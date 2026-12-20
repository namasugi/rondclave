use super::{append, elem, glyph, set_attr, set_hidden, set_text, text_node};
use crate::dom::t;
use web_sys::{Element, Text};

pub(crate) struct AvatarMenuView {
    resetting: bool,
    title: Element,
    sources: Element,
    photo_label: Text,
    camera_label: Text,
    file_label: Text,
    reset_section: Element,
    reset_heading: Element,
    reset_cancel_label: Text,
    reset_ok_label: Text,
}

impl AvatarMenuView {
    pub(crate) fn mount(host: &Element) -> Self {
        let title = elem("span");
        set_attr(&title, "id", "avatar-menu-title");
        set_hidden(&title, true);
        title.set_text_content(Some(&t("profile.avatarMenu")));

        let surface = elem("div");
        set_attr(&surface, "id", "avatar-menu-surface");
        set_attr(&surface, "class", "attachment-menu-surface");

        let sources = elem("div");
        set_attr(&sources, "id", "avatar-sources");
        set_attr(&sources, "role", "menu");
        set_attr(&sources, "aria-label", &t("profile.imageSources"));

        let (photo_btn, photo_label) = icon_button(
            "avatar-use-photo",
            "photo-icon",
            &t("common.choosePhotos"),
            Some("menuitem"),
            None,
        );
        let (camera_btn, camera_label) = icon_button(
            "avatar-use-camera",
            "camera-icon",
            &t("common.camera"),
            Some("menuitem"),
            Some("-1"),
        );
        let (file_btn, file_label) = icon_button(
            "avatar-use-file",
            "file-icon",
            &t("common.file"),
            Some("menuitem"),
            Some("-1"),
        );

        append(&sources, &photo_btn);
        append(&sources, &camera_btn);
        append(&sources, &file_btn);

        let reset_section = elem("section");
        set_attr(&reset_section, "id", "avatar-reset");
        set_hidden(&reset_section, true);

        let reset_heading = elem("h2");
        reset_heading.set_text_content(Some(&t("profile.avatarRemovePrompt")));

        let reset_actions = elem("div");
        set_attr(&reset_actions, "class", "avatar-reset-actions");

        let (reset_cancel_btn, reset_cancel_label) = icon_button(
            "avatar-reset-cancel",
            "close-icon",
            &t("common.cancel"),
            None,
            None,
        );
        let (reset_ok_btn, reset_ok_label) = icon_button(
            "avatar-reset-ok",
            "restore-icon",
            &t("common.remove"),
            None,
            None,
        );

        append(&reset_actions, &reset_cancel_btn);
        append(&reset_actions, &reset_ok_btn);
        append(&reset_section, &reset_heading);
        append(&reset_section, &reset_actions);

        append(&surface, &sources);
        append(&surface, &reset_section);
        append(host, &title);
        append(host, &surface);

        Self {
            resetting: false,
            title,
            sources,
            photo_label,
            camera_label,
            file_label,
            reset_section,
            reset_heading,
            reset_cancel_label,
            reset_ok_label,
        }
    }

    pub(crate) fn set_reset(&mut self, reset: bool) {
        self.resetting = reset;
        self.title.set_text_content(Some(&t(if reset {
            "profile.avatarRemove"
        } else {
            "profile.avatarMenu"
        })));
        set_hidden(&self.sources, reset);
        set_hidden(&self.reset_section, !reset);
    }

    pub(crate) fn apply_locale(&self) {
        self.title.set_text_content(Some(&t(if self.resetting {
            "profile.avatarRemove"
        } else {
            "profile.avatarMenu"
        })));
        set_attr(&self.sources, "aria-label", &t("profile.imageSources"));
        set_text(&self.photo_label, &t("common.choosePhotos"));
        set_text(&self.camera_label, &t("common.camera"));
        set_text(&self.file_label, &t("common.file"));
        self.reset_heading
            .set_text_content(Some(&t("profile.avatarRemovePrompt")));
        set_text(&self.reset_cancel_label, &t("common.cancel"));
        set_text(&self.reset_ok_label, &t("common.remove"));
    }
}

fn icon_button(
    id: &str,
    icon: &str,
    label: &str,
    role: Option<&str>,
    tabindex: Option<&str>,
) -> (Element, Text) {
    let btn = elem("button");
    set_attr(&btn, "id", id);
    set_attr(&btn, "type", "button");
    if let Some(role) = role {
        set_attr(&btn, "role", role);
    }
    if let Some(tabindex) = tabindex {
        set_attr(&btn, "tabindex", tabindex);
    }
    let svg = glyph(icon, "icon");
    let text = text_node(label);
    append(&btn, &svg);
    append(&btn, &text);
    (btn, text)
}
