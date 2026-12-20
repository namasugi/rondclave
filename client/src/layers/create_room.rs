use super::{append, elem, glyph, set_attr, set_bool_attr, set_hidden, set_text, text_node};
use crate::dom::t;
use web_sys::{Element, Text};

pub(crate) struct CreateRoomView {
    hint_key: &'static str,
    submit_key: &'static str,
    title: Element,
    name_label: Text,
    topic_label: Text,
    visibility_label: Text,
    private_option: Element,
    open_option: Element,
    hint: Element,
    error: Element,
    cancel_btn: Element,
    cancel_label: Element,
    submit_btn: Element,
}

impl CreateRoomView {
    pub(crate) fn mount(host: &Element) -> Self {
        let shade = elem("div");
        set_attr(&shade, "class", "layer-shade");
        set_attr(&shade, "aria-hidden", "true");

        let form = elem("form");
        set_attr(&form, "id", "create");
        set_attr(&form, "class", "layer-card");
        set_attr(&form, "autocomplete", "off");
        set_hidden(&form, true);

        let grip = elem("div");
        set_attr(&grip, "class", "grip");
        set_attr(&grip, "id", "create-grip");

        let mark = glyph("plus", "icon surface-header-mark");
        set_attr(&mark, "id", "create-mark");

        let title = elem("h2");
        set_attr(&title, "id", "create-title");
        set_attr(&title, "tabindex", "-1");
        set_bool_attr(&title, "autofocus", true);
        title.set_text_content(Some(&t("room.createTitle")));

        let cancel_text = t("common.cancel");
        let cancel_btn = elem("button");
        set_attr(&cancel_btn, "id", "cancel-room");
        set_attr(&cancel_btn, "type", "button");
        set_attr(&cancel_btn, "class", "ink-action");
        set_attr(&cancel_btn, "data-form-ink", "cancel");
        set_attr(&cancel_btn, "aria-label", &cancel_text);
        set_attr(&cancel_btn, "title", &cancel_text);
        let cancel_glyph = glyph("close-icon", "icon ink-action-glyph");
        set_attr(&cancel_glyph, "viewBox", "0 0 24 24");
        let cancel_label = elem("span");
        set_attr(&cancel_label, "class", "ink-action-label");
        cancel_label.set_text_content(Some(&cancel_text));
        append(&cancel_btn, &cancel_glyph);
        append(&cancel_btn, &cancel_label);

        // Keep the name field next in the tab order after the focused title.
        append(&grip, &cancel_btn);
        append(&grip, &mark);
        append(&grip, &title);
        append(&form, &grip);

        let name_label_el = elem("label");
        let name_label = text_node(&t("room.name"));
        // Safari may offer contact AutoFill for a text input even with autocomplete off.
        let name_input = elem("textarea");
        set_attr(&name_input, "rows", "1");
        set_attr(&name_input, "wrap", "off");
        set_attr(&name_input, "enterkeyhint", "done");
        set_attr(&name_input, "aria-multiline", "false");
        set_attr(&name_input, "id", "room-name");
        set_attr(&name_input, "maxlength", "80");
        set_bool_attr(&name_input, "required", true);
        set_attr(&name_input, "autocomplete", "off");
        append(&name_label_el, &name_label);
        append(&name_label_el, &name_input);
        append(&form, &name_label_el);

        let topic_label_el = elem("label");
        let topic_label = text_node(&t("room.topicOptional"));
        let topic_input = elem("textarea");
        set_attr(&topic_input, "id", "topic");
        set_attr(&topic_input, "maxlength", "500");
        set_attr(&topic_input, "rows", "2");
        set_attr(&topic_input, "autocomplete", "off");
        append(&topic_label_el, &topic_label);
        append(&topic_label_el, &topic_input);
        append(&form, &topic_label_el);

        let visibility_label_el = elem("label");
        let visibility_label = text_node(&t("room.visibility"));
        let visibility_select = elem("select");
        set_attr(&visibility_select, "id", "room-visibility");

        let private_option = elem("option");
        set_attr(&private_option, "value", "private");
        private_option.set_text_content(Some(&t("room.privateTable")));
        let open_option = elem("option");
        set_attr(&open_option, "value", "open");
        open_option.set_text_content(Some(&t("room.openTable")));

        append(&visibility_select, &private_option);
        append(&visibility_select, &open_option);
        append(&visibility_label_el, &visibility_label);
        append(&visibility_label_el, &visibility_select);
        append(&form, &visibility_label_el);

        let hint_key = "room.privateHint";
        let hint = elem("p");
        set_attr(&hint, "id", "room-hint");
        hint.set_text_content(Some(&t(hint_key)));
        append(&form, &hint);

        let error = elem("p");
        set_attr(&error, "id", "create-error");
        set_attr(&error, "class", "danger");
        set_attr(&error, "role", "alert");
        set_hidden(&error, true);
        error.set_text_content(Some(&t("room.createUnknown")));
        append(&form, &error);

        let submit_key = "common.create";
        let submit_btn = elem("button");
        set_attr(&submit_btn, "id", "submit-room");
        set_attr(&submit_btn, "class", "primary");
        submit_btn.set_text_content(Some(&t(submit_key)));

        append(&form, &submit_btn);

        append(host, &shade);
        append(host, &form);

        Self {
            hint_key,
            submit_key,
            title,
            name_label,
            topic_label,
            visibility_label,
            private_option,
            open_option,
            hint,
            error,
            cancel_btn,
            cancel_label,
            submit_btn,
        }
    }

    pub(crate) fn set_hint(&mut self, value: &str) {
        self.hint_key = if value == "private" {
            "room.privateHint"
        } else {
            "room.openHint"
        };
        self.hint.set_text_content(Some(&t(self.hint_key)));
    }

    pub(crate) fn set_submit(&mut self, state: &str) {
        self.submit_key = match state {
            "creating" => "room.creating",
            "retry" => "common.retry",
            _ => "common.create",
        };
        self.submit_btn.set_text_content(Some(&t(self.submit_key)));
    }

    pub(crate) fn apply_locale(&self) {
        self.title.set_text_content(Some(&t("room.createTitle")));
        set_text(&self.name_label, &t("room.name"));
        set_text(&self.topic_label, &t("room.topicOptional"));
        set_text(&self.visibility_label, &t("room.visibility"));
        self.private_option
            .set_text_content(Some(&t("room.privateTable")));
        self.open_option
            .set_text_content(Some(&t("room.openTable")));
        self.hint.set_text_content(Some(&t(self.hint_key)));
        self.error.set_text_content(Some(&t("room.createUnknown")));
        let cancel_text = t("common.cancel");
        set_attr(&self.cancel_btn, "aria-label", &cancel_text);
        set_attr(&self.cancel_btn, "title", &cancel_text);
        self.cancel_label.set_text_content(Some(&cancel_text));
        self.submit_btn.set_text_content(Some(&t(self.submit_key)));
    }
}
