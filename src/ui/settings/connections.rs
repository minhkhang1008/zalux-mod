use super::*;
use window_state::{AiConnection, ConnectionChange};

#[derive(Default)]
pub(super) struct Editor {
    pub draft: AiConnection,
    pub open: bool,
    new: bool,
    deleting: bool,
    expanded: Option<usize>,
    catalog_revision: u64,
    key_typed: bool,
    generation: u64,
}

impl Editor {
    // Each probe belongs to the exact draft and credential revision it started with.
    fn ticket(&self) -> (u64, u64) {
        (self.generation, self.catalog_revision)
    }

    fn discard_catalog(&mut self) {
        self.catalog_revision = self.catalog_revision.wrapping_add(1);
        self.draft.models.clear();
    }
}

impl SettingsModalView {
    pub(super) fn key_input_changed(&mut self, cx: &mut Context<Self>) {
        let typed = !self.ai_key_input.read(cx).value().is_empty();
        if typed || self.editor.key_typed {
            self.invalidate_catalog(cx);
        }
        self.editor.key_typed = typed;
    }

    pub(super) fn invalidate_catalog(&mut self, cx: &mut Context<Self>) {
        self.editor.discard_catalog();
        self.pending_ai_model_sync = None;
        cx.notify();
    }

    fn api_busy(&self) -> bool {
        self.ai_testing_conn
            || self.ai_saving_cfg
            || self.ai_fetching_models
            || self.login.is_some()
    }

    pub(super) fn reset_connections(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let cfg = &self.store.read(cx).shell_settings;
        let open = !cfg.has_connection();
        let active = cfg.active_connection();
        self.start_connection(active, false, window, cx);
        self.editor.open = open;
    }

    fn start_connection(
        &mut self,
        draft: AiConnection,
        new: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.editor = Editor {
            draft,
            new,
            open: true,
            deleting: false,
            expanded: None,
            catalog_revision: 0,
            key_typed: false,
            generation: self.editor.generation.wrapping_add(1),
        };
        self.ai_search
            .update(cx, |i, cx| i.set_value("", window, cx));
        self.ai_status_msg = None;
        self.pending_ai_model_sync = None;
        let lang = self.store.read(cx).lang();
        let d = &self.editor.draft;
        self.ai_name_input
            .update(cx, |i, cx| i.set_value(d.name.clone(), window, cx));
        self.ai_url_input
            .update(cx, |i, cx| i.set_value(d.url.clone(), window, cx));
        self.ai_model_input
            .update(cx, |i, cx| i.set_value(d.model.clone(), window, cx));
        self.last_ai_has_key = !d.key.is_empty();
        self.ai_key_input.update(cx, |i, cx| {
            i.set_value("", window, cx);
            i.set_placeholder(ai_key_placeholder(lang, !d.key.is_empty()), window, cx);
        });
    }

    pub(super) fn select_ai_preset(
        &mut self,
        preset: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.api_busy() || self.editor.draft.preset == preset {
            return;
        }
        let url = window_state::ai_preset_base_url(preset).unwrap_or_default();
        let mut draft = AiConnection {
            preset: preset.into(),
            url: url.into(),
            ..Default::default()
        };
        if preset == "zai" {
            draft.model = ZAI_FLASH_MODELS[0].into();
            draft.models = ZAI_FLASH_MODELS.iter().map(|s| s.to_string()).collect();
        }
        // A different provider always starts with an empty credential.
        self.start_connection(draft, true, window, cx);
    }

    pub(super) fn clear_ai_api_key(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.api_busy() {
            return;
        }
        self.editor.draft.key.clear();
        self.invalidate_catalog(cx);
        self.ai_key_input
            .update(cx, |i, cx| i.set_value("", window, cx));
        self.ai_status_msg = Some((
            t(
                self.store.read(cx).lang(),
                "Lưu để xoá khoá khỏi kết nối này.",
                "Save to remove the key from this connection.",
            )
            .into(),
            false,
        ));
        cx.notify();
    }

    fn read_connection(&self, save: bool, cx: &App) -> Result<AiConnection, &'static str> {
        let lang = self.store.read(cx).lang();
        let mut draft = self.editor.draft.clone();
        let url = self
            .ai_url_input
            .read(cx)
            .value()
            .trim()
            .trim_end_matches('/')
            .to_owned();
        if !ai_endpoint_accepts_saved_key(&draft, &url) {
            return Err(t(
                lang,
                "Xoá khoá cũ hoặc thêm kết nối trước khi đổi địa chỉ.",
                "Clear the saved key or add a connection before changing the URL.",
            ));
        }
        if draft.url != url {
            draft.models.clear();
        }
        draft.url = url;
        draft.preset = resolve_ai_preset_for_url(&draft.preset, &draft.url).into();
        draft.name = self.ai_name_input.read(cx).value().trim().to_owned();
        draft.model = self.ai_model_input.read(cx).value().trim().to_owned();
        if !draft.valid() {
            return Err(t(
                lang,
                "Kiểm tra URL, tên kết nối (tối đa 48 ký tự) và model.",
                "Check the base URL, connection name (up to 48 characters) and model.",
            ));
        }
        if save && draft.model.is_empty() {
            return Err(t(
                lang,
                "Nhập hoặc chọn một model.",
                "Enter or select a model.",
            ));
        }
        if draft.preset == "zai" && !ZAI_FLASH_MODELS.contains(&draft.model.as_str()) {
            return Err(t(
                lang,
                "Chọn glm-4.7-flash hoặc glm-4.5-flash.",
                "Choose glm-4.7-flash or glm-4.5-flash.",
            ));
        }
        if save {
            let cfg = &self.store.read(cx).shell_settings;
            let active = cfg.active_connection();
            if cfg
                .ai_saved
                .iter()
                .chain((self.editor.new && cfg.has_connection()).then_some(&active))
                .any(|c| c.label().eq_ignore_ascii_case(&draft.label()))
            {
                return Err(t(
                    lang,
                    "Đặt tên riêng cho khoá này, ví dụ Công việc.",
                    "Give this key a distinct name, such as Work.",
                ));
            }
            if !draft.models.contains(&draft.model) {
                draft.models.insert(0, draft.model.clone());
            }
            draft.models.truncate(151);
        }
        Ok(draft)
    }

    pub(super) fn save_ai_config(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.api_busy() || !self.editor.open {
            return;
        }
        let mut connection = match self.read_connection(true, cx) {
            Ok(d) => d,
            Err(e) => {
                self.ai_status_msg = Some((e.into(), true));
                cx.notify();
                return;
            }
        };
        let raw = self.ai_key_input.read(cx).value().trim().to_owned();
        let new = self.editor.new;
        let generation = self.editor.generation;
        self.ai_key_input
            .update(cx, |i, cx| i.set_value("", window, cx));
        self.ai_saving_cfg = true;
        cx.notify();
        cx.spawn(async move |this, cx: &mut AsyncApp| {
            let ok = raw.is_empty()
                || match crate::app::spawn_bg(async move {
                    tokio::task::spawn_blocking(move || crate::api::encrypt_ai_api_key(&raw)).await
                })
                .await
                {
                    Ok(Ok(Ok(key))) if key.starts_with("v1$") && key.len() <= 2048 => {
                        connection.key = key;
                        true
                    }
                    _ => false,
                };
            let _ = this.update(cx, |v, cx| {
                v.ai_saving_cfg = false;
                cx.notify();
                if generation != v.editor.generation {
                    return;
                }
                let lang = v.store.read(cx).lang();
                if !ok {
                    v.invalidate_catalog(cx);
                    v.ai_status_msg = Some((
                        t(
                            lang,
                            "Không lưu được khoá. Kiểm tra Keychain rồi nhập lại.",
                            "Key could not be saved. Check the system keyring and re-enter it.",
                        )
                        .into(),
                        true,
                    ));
                    return;
                }
                let action = ConnectionChange::Save { connection, new };
                apply_shell_patch(&v.store, json!({"ai_connection_change":action}), None, cx);
                v.editor.open = false;
                v.editor.deleting = false;
                v.ai_status_msg = None;
                v.store.update(cx, |s, cx| {
                    s.show_toast(
                        t(lang, "Đã lưu và chọn model.", "Saved and selected model."),
                        false,
                        cx,
                    )
                });
            });
        })
        .detach();
    }

    pub(super) fn probe_connection(&mut self, test: bool, cx: &mut Context<Self>) {
        if self.api_busy() {
            return;
        }
        let draft = match self.read_connection(false, cx) {
            Ok(d) => d,
            Err(e) => {
                self.ai_status_msg = Some((e.into(), true));
                cx.notify();
                return;
            }
        };
        let typed = self.ai_key_input.read(cx).value().trim().to_owned();
        let ticket = self.editor.ticket();
        let lang = self.store.read(cx).lang();
        self.ai_fetching_models = !test;
        self.ai_testing_conn = test;
        self.ai_status_msg = None;
        cx.notify();
        cx.spawn(async move |this, cx: &mut AsyncApp| {
            let url = draft.url.clone();
            let result = crate::app::spawn_bg(async move {
                let key = if typed.is_empty() && !draft.key.is_empty() {
                    tokio::task::spawn_blocking(move || crate::api::decrypt_ai_api_key(&draft.key))
                        .await
                        .map_err(|e| e.to_string())??
                } else {
                    typed
                };
                if test {
                    ai_agent::test_ai_connection(&url, &key, &draft.model, lang).await
                } else {
                    ai_agent::fetch_available_models(&url, &key)
                        .await
                        .map(|models| (String::new(), models))
                }
            })
            .await
            .unwrap_or_else(|e| Err(e.to_string()));
            let _ = this.update(cx, |v, cx| {
                v.ai_testing_conn = false;
                v.ai_fetching_models = false;
                cx.notify();
                if ticket != v.editor.ticket()
                    || v.ai_url_input.read(cx).value().trim().trim_end_matches('/') != draft.url
                {
                    return;
                }
                match result {
                    Ok((summary, mut models)) => {
                        models.retain(|m| {
                            m.len() <= 192
                                && !m.chars().any(char::is_control)
                                && (draft.preset != "zai" || ZAI_FLASH_MODELS.contains(&m.as_str()))
                        });
                        let msg = if test {
                            summary
                        } else if models.is_empty() {
                            t(
                                lang,
                                "Không tìm thấy model. Hãy nhập tên model.",
                                "No models found. Enter a model ID.",
                            )
                            .into()
                        } else {
                            t(
                                lang,
                                "Chọn model rồi lưu kết nối.",
                                "Select a model and save the connection.",
                            )
                            .into()
                        };
                        if !models.is_empty() {
                            if test && v.ai_model_input.read(cx).value().trim().is_empty() {
                                v.pending_ai_model_sync = models.first().cloned();
                            }
                            v.editor.draft.url = draft.url;
                            v.editor.draft.models = models;
                        }
                        v.ai_status_msg = Some((msg, false));
                    }
                    Err(e) => v.ai_status_msg = Some((e, true)),
                }
            });
        })
        .detach();
    }

    pub(super) fn connection_picker(
        &self,
        cfg: &window_state::ShellSettings,
        lang: Lang,
        pal: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let view = cx.entity();
        let mut panel = div().flex().flex_col().gap(px(8.)).w_full();
        if self.editor.open {
            let mut title = div()
                .flex()
                .items_center()
                .justify_between()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(pal.text)
                .child(if self.editor.new || !cfg.has_connection() {
                    t(lang, "Thêm kết nối", "Add connection")
                } else {
                    t(lang, "Sửa kết nối", "Edit connection")
                });
            if cfg.has_connection() {
                title = title.child(action_btn(
                    "cancel-api",
                    t(lang, "Huỷ", "Cancel"),
                    false,
                    false,
                    pal,
                    move |w, cx| {
                        view.update(cx, |v, cx| {
                            if !v.api_busy() {
                                v.reset_connections(w, cx);
                                cx.notify();
                            }
                        })
                    },
                ));
            }
            return panel.child(title).into_any_element();
        }
        let current = cfg.active_connection();
        let query = self.ai_search.read(cx).value().trim().to_lowercase();
        let mut list = div()
            .id("api-choices")
            .max_h(px(238.))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(6.));
        let mut found = false;
        for (index, c) in std::iter::once(&current).chain(&cfg.ai_saved).enumerate() {
            let label = c.label();
            let matches = label.to_lowercase().contains(&query);
            let mut group = div()
                .flex()
                .flex_col()
                .flex_shrink_0()
                .gap(px(5.))
                .rounded(px(10.))
                .p(px(10.))
                .bg(pal.surface)
                .border_1()
                .border_color(if index == 0 {
                    pal.accent_fg
                } else {
                    pal.border
                })
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_color(pal.text)
                                .text_size(px(13.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(label),
                        )
                        .when(index == 0, |r| {
                            r.child(pill_badge(
                                t(lang, "Đang chọn", "Selected"),
                                pal.accent_soft,
                                pal.accent_fg,
                            ))
                        }),
                );
            let expanded = self.editor.expanded == Some(index);
            let mut choices = div().flex().flex_wrap().gap(px(5.));
            let mut count = 0;
            for (n, model) in std::iter::once(&c.model)
                .chain(c.models.iter().filter(|m| *m != &c.model))
                .enumerate()
            {
                if query.is_empty() && !expanded && n >= 3 {
                    break;
                }
                if !matches && !model.to_lowercase().contains(&query) {
                    continue;
                }
                let selected = index == 0 && n == 0;
                let chosen = model.clone();
                let on_pick = cx.listener(move |v, _, w, cx| {
                    cx.stop_propagation();
                    if v.api_busy() {
                        return;
                    }
                    let change = ConnectionChange::Pick {
                        index,
                        model: chosen.clone(),
                    };
                    apply_shell_patch(
                        &v.store,
                        json!({"ai_connection_change":change}),
                        Some(w),
                        cx,
                    );
                    v.reset_connections(w, cx);
                    cx.notify();
                });
                let title = if model.is_empty() {
                    t(lang, "Chưa chọn model", "No model selected").to_owned()
                } else {
                    model.clone()
                };
                choices = choices.child(
                    div()
                        .id(ElementId::Name(format!("pick-api-{index}-{n}").into()))
                        .px(px(9.))
                        .py(px(5.))
                        .rounded(px(7.))
                        .cursor_pointer()
                        .text_size(px(12.))
                        .bg(if selected { pal.accent } else { pal.surface2 })
                        .text_color(if selected { pal.accent_ink } else { pal.text2 })
                        .hover(move |s| s.bg(pal.accent_soft).text_color(pal.accent_fg))
                        .on_click(on_pick)
                        .child(if selected {
                            format!("✓ {title}")
                        } else {
                            title
                        }),
                );
                count += 1;
            }
            let total = 1 + c.models.iter().filter(|m| *m != &c.model).count();
            if query.is_empty() && total > 3 {
                let more = if expanded {
                    t(lang, "Thu gọn", "Show less").to_owned()
                } else {
                    format!("+{}", total - 3)
                };
                let view = view.clone();
                choices = choices.child(action_btn(
                    ("api-expand", index),
                    more,
                    false,
                    false,
                    pal,
                    move |_, cx| {
                        view.update(cx, |v, cx| {
                            v.editor.expanded = (!expanded).then_some(index);
                            cx.notify();
                        })
                    },
                ));
            }
            if count > 0 {
                found = true;
                group = group.child(choices);
                list = list.child(group);
            }
        }
        if !found {
            list = list.child(t(lang, "Không tìm thấy model.", "No matching models."));
        }
        let mut actions = div().flex().flex_wrap().gap(px(6.));
        for (action, label) in [
            (0, t(lang, "+ Nhà cung cấp", "Add provider")),
            (1, t(lang, "+ Khoá API", "Add API key")),
            (2, t(lang, "Sửa", "Edit")),
            (
                3,
                if self.editor.deleting {
                    t(lang, "Xác nhận xoá", "Confirm delete")
                } else {
                    t(lang, "Xoá", "Delete")
                },
            ),
        ] {
            let view = view.clone();
            let on_action = move |w: &mut Window, cx: &mut App| {
                view.update(cx, |v, cx| {
                    if v.api_busy() {
                        return;
                    }
                    let mut draft = v.store.read(cx).shell_settings.active_connection();
                    match action {
                        0 => v.start_connection(
                            AiConnection {
                                preset: "custom".into(),
                                ..Default::default()
                            },
                            true,
                            w,
                            cx,
                        ),
                        1 => {
                            draft.key.clear();
                            draft.name.clear();
                            draft.models.clear();
                            v.start_connection(draft, true, w, cx);
                        }
                        2 => v.start_connection(draft, false, w, cx),
                        _ if !v.editor.deleting => v.editor.deleting = true,
                        _ => {
                            let change = ConnectionChange::Delete { index: 0 };
                            apply_shell_patch(
                                &v.store,
                                json!({"ai_connection_change":change}),
                                Some(w),
                                cx,
                            );
                            v.reset_connections(w, cx);
                        }
                    }
                    cx.notify();
                })
            };
            actions = actions.child(action_btn(
                ("manage-api", action as usize),
                label,
                action == 0,
                action == 3,
                pal,
                on_action,
            ));
        }
        panel = panel
            .child(Input::new(&self.ai_search).small().w_full())
            .child(list)
            .child(
                div()
                    .text_color(pal.text2)
                    .text_size(px(12.))
                    .truncate()
                    .child(format!("{} · {}", current.label(), current.model)),
            )
            .child(actions);
        if self.editor.deleting {
            panel = panel.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .text_size(px(12.))
                    .text_color(pal.danger)
                    .child(t(
                        lang,
                        "Xoá kết nối đang chọn và tắt @AI?",
                        "Delete the selected connection and turn off @AI?",
                    ))
                    .child(action_btn(
                        "cancel-delete-api",
                        t(lang, "Huỷ", "Cancel"),
                        false,
                        false,
                        pal,
                        move |_, cx| {
                            view.update(cx, |v, cx| {
                                v.editor.deleting = false;
                                cx.notify();
                            })
                        },
                    )),
            );
        }
        panel.into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::Editor;

    #[test]
    fn changing_credentials_invalidates_results_even_when_switching_back() {
        let mut editor = Editor::default();
        editor.draft.models.push("old".into());
        let original = editor.ticket();
        editor.discard_catalog();
        assert!(editor.draft.models.is_empty());
        let replacement = editor.ticket();
        editor.draft.models.push("replacement".into());
        editor.discard_catalog();
        assert!(editor.draft.models.is_empty());
        assert_ne!(editor.ticket(), original);
        assert_ne!(editor.ticket(), replacement);
        let before_reopen = editor.ticket();
        editor.generation += 1;
        assert_ne!(editor.ticket(), before_reopen);
    }
}
