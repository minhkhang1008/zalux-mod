//! Synced bank accounts and one-off QR sharing.
use crate::api::{SavedBankAccount, SupportedBankItem};
use crate::app::{bank_qr, chat_actions, AppStore};
use crate::i18n::{t, Lang};
use crate::ui::{
    bubbles::{
        bank_badge, request_bank_brand_for_store, request_bank_qr, BankCardInfo, BankCardTheme,
    },
    common::{modal_backdrop, modal_header, render_async_img},
    icons::{icon, IconKind},
    sidebar::fold_vi_search,
    theme::{palette, Palette},
    zoom::px,
};
use gpui::prelude::*;
use gpui::{div, App, Context, Div, Entity, FontWeight, Hsla, Stateful, Subscription, Window};
use gpui_component::{
    input::{Input, InputEvent, InputState},
    Sizable as _,
};

enum Mode {
    SavedList,
    Form { editing: Option<SavedBankAccount> },
}

pub struct SendBankModalView {
    store: Entity<AppStore>,
    mode: Mode,
    search: Entity<InputState>,
    picker: Entity<InputState>,
    number: Entity<InputState>,
    holder: Entity<InputState>,
    bank: Option<SupportedBankItem>,
    selected: Option<String>,
    confirming: Option<i64>,
    sync: bool,
    saving_form: bool,
    session: u64,
    open: bool,
    _subscriptions: Vec<Subscription>,
}

fn matches_bank(bank: &SupportedBankItem, query: &str) -> bool {
    query.is_empty()
        || bank.bin.to_string().contains(query)
        || [
            &bank.short_name,
            &bank.name,
            &bank.name_eng,
            &bank.search_keywords,
        ]
        .iter()
        .any(|s| fold_vi_search(s).contains(query))
}

fn account_row_key(a: &SavedBankAccount) -> String {
    if a.account_id > 0 {
        format!("id:{}", a.account_id)
    } else {
        format!("acc:{}:{}", a.bin, a.bank_number)
    }
}

fn matches_saved(account: &SavedBankAccount, query: &str) -> bool {
    query.is_empty()
        || [
            &account.bank_name,
            &account.short_name,
            &account.holder_name,
            &account.bank_number,
        ]
        .iter()
        .any(|s| fold_vi_search(s).contains(query))
}

fn row() -> Div {
    div().flex().items_center().gap(px(8.0))
}
fn column() -> Div {
    div().flex().flex_col().gap(px(4.0)).min_w(px(0.0))
}
fn footer(pal: Palette) -> Div {
    row()
        .justify_end()
        .pt(px(12.0))
        .border_t_1()
        .border_color(pal.border)
}

fn button(
    id: &'static str,
    label: &'static str,
    pal: Palette,
    enabled: bool,
    primary: Option<(Hsla, Hsla, Hsla)>,
) -> Stateful<Div> {
    let (bg, hover, ink) = primary.unwrap_or((pal.surface2, pal.accent_soft, pal.text));
    row()
        .id(id)
        .justify_center()
        .rounded(px(8.0))
        .h(px(32.0))
        .px(px(10.0))
        .bg(bg)
        .text_color(ink)
        .font_weight(FontWeight::MEDIUM)
        .when(enabled, |el| {
            el.cursor_pointer().hover(move |s| s.bg(hover))
        })
        .when(!enabled, |el| el.opacity(0.5))
        .child(label)
}

fn close(store: &Entity<AppStore>, cx: &mut App) {
    store.update(cx, |s, cx| {
        s.send_bank_open = false;
        cx.notify();
    });
}

impl SendBankModalView {
    pub fn new(store: Entity<AppStore>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let session = store.read(cx).session_gen;
        let search = cx.new(|cx| InputState::new(window, cx));
        let picker = cx.new(|cx| InputState::new(window, cx));
        let number = cx.new(|cx| InputState::new(window, cx));
        let holder = cx.new(|cx| InputState::new(window, cx));
        let mut subs = Vec::new();
        for input in [&search, &picker, &number, &holder] {
            subs.push(cx.subscribe_in(input, window, |_, _, _: &InputEvent, _, cx| cx.notify()));
        }
        subs.push(cx.observe_in(&store, window, |this, store, window, cx| {
            let s = store.read(cx);
            let (session, open, lang) = (s.session_gen, s.send_bank_open, s.lang());
            if session != this.session || open != this.open {
                this.session = session;
                this.open = open;
                this.mode = Mode::SavedList;
                this.bank = None;
                this.selected = None;
                this.confirming = None;
                this.saving_form = false;
                for (input, placeholder) in [
                    (&this.search, t(lang, "Tìm tài khoản", "Find account")),
                    (&this.picker, t(lang, "Tìm ngân hàng", "Find bank")),
                    (
                        &this.number,
                        t(
                            lang,
                            "Nhập số tài khoản ngân hàng",
                            "Enter bank account number",
                        ),
                    ),
                    (
                        &this.holder,
                        t(
                            lang,
                            "VD: NGUYEN VAN A (không bắt buộc)",
                            "e.g. NGUYEN VAN A (optional)",
                        ),
                    ),
                ] {
                    input.update(cx, |st, cx| {
                        st.set_value("", window, cx);
                        st.set_placeholder(placeholder, window, cx);
                    });
                }
            } else if !open {
                return;
            } else if this.saving_form && !s.saved_bank_accounts_saving {
                this.saving_form = false;
                // A successful write starts a refresh. Keep the draft on failure.
                if s.saved_bank_accounts_loading {
                    this.mode = Mode::SavedList;
                    this.search
                        .update(cx, |st, cx| st.set_value("", window, cx));
                }
            }
            cx.notify();
        }));
        Self {
            store,
            mode: Mode::SavedList,
            search,
            picker,
            number,
            holder,
            bank: None,
            selected: None,
            confirming: None,
            sync: true,
            saving_form: false,
            session,
            open: false,
            _subscriptions: subs,
        }
    }

    fn start_form(
        &mut self,
        editing: Option<SavedBankAccount>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.sync = true;
        self.confirming = None;
        self.bank = editing.as_ref().map(|a| SupportedBankItem {
            bin: a.bin,
            short_name: a.short_name.clone(),
            name: a.bank_name.clone(),
            logo: a.bank_logo.clone(),
            ..Default::default()
        });
        let number = editing
            .as_ref()
            .map(|a| a.bank_number.clone())
            .unwrap_or_default();
        let holder = editing
            .as_ref()
            .map(|a| a.holder_name.clone())
            .unwrap_or_default();
        self.number
            .update(cx, |st, cx| st.set_value(number, window, cx));
        self.holder
            .update(cx, |st, cx| st.set_value(holder, window, cx));
        self.picker
            .update(cx, |st, cx| st.set_value("", window, cx));
        self.mode = Mode::Form { editing };
        cx.notify();
    }

    fn submit(&mut self, send: bool, cx: &mut Context<Self>) {
        let Mode::Form { editing } = &self.mode else {
            return;
        };
        let Some(bank) = self.bank.clone() else {
            return;
        };
        let Some(number) =
            zalo_app::chat::sanitize_bank_account_number(&self.number.read(cx).value())
        else {
            return;
        };
        let holder = self.holder.read(cx).value().trim().to_string();
        let holder = (!holder.is_empty()).then_some(holder);
        if self.sync || editing.is_some() {
            self.saving_form = true;
            chat_actions::save_bank_account_now(
                self.store.clone(),
                editing.as_ref().map(|a| a.account_id),
                bank.bin,
                number,
                holder,
                bank.short_name,
                bank.name,
                bank.logo,
                send,
                cx,
            );
        } else {
            chat_actions::send_bank_card_now(
                self.store.clone(),
                bank.bin,
                number,
                holder,
                bank.short_name,
                bank.name,
                bank.logo,
                cx,
            );
        }
    }

    fn saved_list(&self, lang: Lang, pal: Palette, busy: bool, cx: &mut Context<Self>) -> Div {
        let s = self.store.read(cx);
        let loading = s.saved_bank_accounts_loading;
        let empty = s.saved_bank_accounts.is_empty();
        let q = fold_vi_search(self.search.read(cx).value().trim());
        let accounts: Vec<_> = s
            .saved_bank_accounts
            .iter()
            .filter(|a| matches_saved(a, &q))
            .cloned()
            .collect();
        let selected = accounts
            .iter()
            .find(|a| {
                self.selected
                    .as_ref()
                    .is_some_and(|key| *key == account_row_key(a))
            })
            .or_else(|| accounts.iter().find(|a| a.is_default))
            .or_else(|| accounts.first())
            .cloned();
        let selected_key = selected.as_ref().map(account_row_key);
        let confirming = self
            .confirming
            .filter(|id| *id > 0 && accounts.iter().any(|a| a.account_id == *id));
        let toolbar = row()
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .child(Input::new(&self.search).small().cleanable(true)),
            )
            .child(
                button("bank-sync", t(lang, "Đồng bộ", "Sync"), pal, !busy, None)
                    .child(icon(IconKind::Refresh, 14.0, pal.text))
                    .when(!busy, |el| {
                        el.on_click(cx.listener(|this, _, _, cx| {
                            chat_actions::sync_saved_bank_accounts_now(this.store.clone(), cx)
                        }))
                    }),
            )
            .child(
                button("bank-add", t(lang, "Thêm STK", "Add"), pal, true, None)
                    .child(icon(IconKind::Plus, 14.0, pal.text))
                    .on_click(cx.listener(|this, _, w, cx| this.start_form(None, w, cx))),
            );
        let mut list = div().id("saved-bank-list").h(px(232.0)).overflow_y_scroll();
        if accounts.is_empty() {
            let label = if loading {
                t(lang, "Đang đồng bộ…", "Syncing…")
            } else if empty {
                t(
                    lang,
                    "Bạn chưa lưu số tài khoản nào.",
                    "You have no saved accounts yet.",
                )
            } else {
                t(lang, "Không tìm thấy tài khoản", "No matching accounts")
            };
            list = list.child(
                column()
                    .h_full()
                    .items_center()
                    .justify_center()
                    .gap(px(14.0))
                    .text_color(pal.muted)
                    .child(label)
                    .when(empty && !loading, |el| {
                        el.child(
                            button(
                                "bank-first",
                                t(lang, "+ Thêm số tài khoản", "+ Add bank account"),
                                pal,
                                true,
                                Some((pal.accent, pal.accent2, pal.accent_ink)),
                            )
                            .on_click(cx.listener(|this, _, w, cx| this.start_form(None, w, cx))),
                        )
                    }),
            );
        }
        for account in accounts {
            let id = account.account_id;
            let default = account.is_default;
            let key = account_row_key(&account);
            let checked = selected_key.as_ref() == Some(&key);
            let snap = request_bank_brand_for_store(&self.store, &account.bin.to_string(), cx);
            let badge = bank_badge(&self.store, &snap, &account.short_name, pal, cx);
            let radio = row()
                .size(px(16.0))
                .flex_shrink_0()
                .justify_center()
                .rounded_full()
                .border_1()
                .border_color(if checked {
                    pal.accent
                } else {
                    pal.border_strong
                })
                .when(checked, |el| {
                    el.child(div().size(px(9.0)).rounded_full().bg(pal.accent))
                });
            let details = column()
                .flex_1()
                .child(
                    row()
                        .child(div().truncate().child(account.bank_name.clone()))
                        .when(default, |el| {
                            el.child(
                                div()
                                    .flex_shrink_0()
                                    .text_size(px(10.0))
                                    .rounded(px(5.0))
                                    .px(px(5.0))
                                    .bg(pal.accent_soft)
                                    .text_color(pal.accent)
                                    .child(t(lang, "Mặc định", "Default")),
                            )
                        }),
                )
                .child(
                    div()
                        .truncate()
                        .font_weight(FontWeight::BOLD)
                        .child(account.bank_number.clone()),
                )
                .child(
                    div()
                        .truncate()
                        .text_color(pal.muted)
                        .child(account.holder_name.clone()),
                );
            let select = row()
                .id(gpui::SharedString::from(format!("select-account-{key}")))
                .min_w(px(0.0))
                .flex_1()
                .cursor_pointer()
                .child(radio)
                .child(badge)
                .child(details)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.selected = Some(key.clone());
                    this.confirming = None;
                    cx.notify();
                }));
            let mut item = row()
                .p(px(8.0))
                .rounded(px(9.0))
                .when(checked, |el| el.bg(pal.accent_soft))
                .hover(move |s| s.bg(pal.surface2))
                .child(select);
            if confirming == Some(id) {
                item = item
                    .child(
                        button("bank-keep", t(lang, "Hủy", "Cancel"), pal, true, None).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.confirming = None;
                                cx.notify();
                            }),
                        ),
                    )
                    .child(
                        button("bank-remove", t(lang, "Xóa?", "Delete?"), pal, !busy, None)
                            .text_color(pal.danger)
                            .when(!busy, |el| {
                                el.on_click(cx.listener(move |this, _, _, cx| {
                                    this.confirming = None;
                                    chat_actions::delete_bank_account_now(
                                        this.store.clone(),
                                        id,
                                        default,
                                        cx,
                                    );
                                }))
                            }),
                    );
            } else if id > 0 {
                item = item
                    .child(
                        row()
                            .id(("edit-bank", id as u64))
                            .p(px(6.0))
                            .cursor_pointer()
                            .child(icon(IconKind::Edit, 16.0, pal.text2))
                            .on_click(cx.listener(move |this, _, w, cx| {
                                this.start_form(Some(account.clone()), w, cx)
                            })),
                    )
                    .child(
                        row()
                            .id(("delete-bank", id as u64))
                            .p(px(6.0))
                            .cursor_pointer()
                            .child(icon(IconKind::Trash, 16.0, pal.danger))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.confirming = Some(id);
                                cx.notify();
                            })),
                    );
            }
            list = list.child(item);
        }
        let mut body = column().gap(px(12.0)).child(toolbar).child(list);
        let mut colors = (pal.accent, pal.accent2, pal.accent_ink);
        if let Some(a) = &selected {
            let bin = a.bin.to_string();
            let snap = bank_qr::bank_brand_snapshot(&bin);
            let theme = BankCardTheme::from_brand_rgb(snap.brand_rgb, pal.is_dark);
            colors = (theme.primary_bg, theme.primary_hover, theme.primary_ink);
            let qr = request_bank_qr(
                &self.store,
                &BankCardInfo {
                    bin,
                    account_no: a.bank_number.clone(),
                    ..Default::default()
                },
                snap.has_logo,
                cx,
            );
            body = body.child(
                row()
                    .rounded(px(10.0))
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.start)
                    .p(px(9.0))
                    .child(
                        column()
                            .flex_1()
                            .child(
                                div()
                                    .truncate()
                                    .font_weight(FontWeight::BOLD)
                                    .child(format!("{}   {}", a.short_name, a.bank_number)),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_color(pal.text2)
                                    .child(a.holder_name.clone()),
                            ),
                    )
                    .child(render_async_img(
                        &self.store,
                        &qr,
                        160,
                        0,
                        56.0,
                        56.0,
                        5.0,
                        pal,
                        cx,
                    )),
            );
        }
        let enabled = selected.is_some() && !busy && confirming.is_none();
        body.child(
            footer(pal)
                .child(
                    button("bank-cancel", t(lang, "Hủy", "Cancel"), pal, true, None)
                        .on_click(cx.listener(|this, _, _, cx| close(&this.store, cx))),
                )
                .child(
                    button(
                        "bank-send",
                        t(lang, "Gửi mã QR", "Send QR"),
                        pal,
                        enabled,
                        Some(colors),
                    )
                    .when(enabled, |el| {
                        el.on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(a) = selected.clone() {
                                chat_actions::send_bank_card_now(
                                    this.store.clone(),
                                    a.bin,
                                    a.bank_number,
                                    (!a.holder_name.is_empty()).then_some(a.holder_name),
                                    a.short_name,
                                    a.bank_name,
                                    a.bank_logo,
                                    cx,
                                );
                            }
                        }))
                    }),
                ),
        )
    }

    fn form(
        &self,
        editing: bool,
        lang: Lang,
        pal: Palette,
        busy: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let mut body = column().gap(px(12.0));
        if let Some(bank) = &self.bank {
            let snap =
                request_bank_brand_for_store(&self.store, &bank.bin.to_string(), cx);
            body = body.child(
                row()
                    .child(bank_badge(&self.store, &snap, &bank.short_name, pal, cx))
                    .child(
                        div()
                            .flex_1()
                            .truncate()
                            .child(format!("{} — {}", bank.short_name, bank.name)),
                    )
                    .child(
                        button("bank-change", t(lang, "Đổi", "Change"), pal, true, None).on_click(
                            cx.listener(|this, _, w, cx| {
                                this.bank = None;
                                this.picker.update(cx, |st, cx| st.set_value("", w, cx));
                                cx.notify();
                            }),
                        ),
                    ),
            );
        } else {
            let q = fold_vi_search(self.picker.read(cx).value().trim());
            let mut list = div()
                .id("bank-picker-list")
                .h(px(150.0))
                .overflow_y_scroll();
            let mut found = false;
            for bank in bank_qr::merged_supported_banks()
                .into_iter()
                .filter(|b| matches_bank(b, &q))
            {
                found = true;
                list = list.child(
                    row()
                        .id(("pick-bank", bank.bin as u64))
                        .p(px(7.0))
                        .rounded(px(6.0))
                        .cursor_pointer()
                        .hover(move |s| s.bg(pal.accent_soft))
                        .child(
                            div()
                                .font_weight(FontWeight::BOLD)
                                .child(bank.short_name.clone()),
                        )
                        .child(
                            div()
                                .truncate()
                                .text_color(pal.text2)
                                .child(bank.name.clone()),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.bank = Some(bank.clone());
                            cx.notify();
                        })),
                );
            }
            if !found {
                list = list.child(t(lang, "Không tìm thấy ngân hàng", "No matching banks"));
            }
            body = body
                .child(Input::new(&self.picker).small().cleanable(true))
                .child(list);
        }
        body = body
            .child(Input::new(&self.number))
            .child(Input::new(&self.holder));
        if !editing {
            body = body.child(
                row()
                    .id("bank-save-toggle")
                    .cursor_pointer()
                    .child(
                        row()
                            .size(px(16.0))
                            .justify_center()
                            .rounded(px(4.0))
                            .border_1()
                            .border_color(pal.border_strong)
                            .when(self.sync, |el| {
                                el.bg(pal.accent)
                                    .child(icon(IconKind::Check, 12.0, pal.accent_ink))
                            }),
                    )
                    .child(t(
                        lang,
                        "Lưu và đồng bộ với Zalo điện thoại",
                        "Save and sync with Zalo mobile",
                    ))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.sync = !this.sync;
                        cx.notify();
                    })),
            );
        }
        let number = self.number.read(cx).value();
        let valid = zalo_app::chat::sanitize_bank_account_number(&number).is_some();
        if !valid && !number.is_empty() {
            body = body.child(div().text_color(pal.danger).child(t(
                lang,
                "Dùng 1–32 chữ cái Latin không dấu hoặc chữ số.",
                "Use 1–32 English letters or digits.",
            )));
        }
        let enabled = !busy && valid && self.bank.is_some();
        let label = if editing {
            t(lang, "Lưu đồng bộ", "Save and sync")
        } else if self.sync {
            t(lang, "Lưu & Gửi QR", "Save & send QR")
        } else {
            t(lang, "Gửi QR ngay", "Send QR now")
        };
        body.child(
            footer(pal)
                .child(
                    button("bank-back", t(lang, "Quay lại", "Back"), pal, true, None).on_click(
                        cx.listener(|this, _, _, cx| {
                            this.mode = Mode::SavedList;
                            cx.notify();
                        }),
                    ),
                )
                .when(!editing && self.sync, |el| {
                    el.child(
                        button(
                            "bank-save-only",
                            t(lang, "Chỉ lưu", "Save only"),
                            pal,
                            enabled,
                            None,
                        )
                        .when(enabled, |el| {
                            el.on_click(cx.listener(|this, _, _, cx| this.submit(false, cx)))
                        }),
                    )
                })
                .child(
                    button(
                        "bank-submit",
                        label,
                        pal,
                        enabled,
                        Some((pal.accent, pal.accent2, pal.accent_ink)),
                    )
                    .when(enabled, |el| {
                        el.on_click(cx.listener(move |this, _, _, cx| this.submit(!editing, cx)))
                    }),
                ),
        )
    }
}

impl Render for SendBankModalView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let s = self.store.read(cx);
        if !s.send_bank_open {
            return div().into_any_element();
        }
        let lang = s.lang();
        let pal = palette(&s.shell_settings.theme);
        let busy = s.saved_bank_accounts_loading || s.saved_bank_accounts_saving;
        let (title, body) = match &self.mode {
            Mode::SavedList => (
                t(lang, "Gửi mã QR ngân hàng", "Send bank QR"),
                self.saved_list(lang, pal, busy, cx),
            ),
            Mode::Form { editing } => (
                if editing.is_some() {
                    t(lang, "Sửa số tài khoản", "Edit bank account")
                } else {
                    t(lang, "Thêm số tài khoản", "Add bank account")
                },
                self.form(editing.is_some(), lang, pal, busy, cx),
            ),
        };
        let header = self.store.clone();
        let backdrop = self.store.clone();
        let dialog = column()
            .w(px(480.0))
            .max_w_full()
            .rounded(px(16.0))
            .bg(pal.surface)
            .text_color(pal.text)
            .text_size(px(13.0))
            .border_1()
            .border_color(pal.border_strong)
            .shadow_lg()
            .child(modal_header(title, pal, move |_, cx| close(&header, cx)))
            .child(body.p(px(16.0)));
        modal_backdrop(
            "send-bank-backdrop",
            pal,
            move |_, cx| close(&backdrop, cx),
            dialog,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bank_search_folds_vietnamese_and_aliases() {
        let bank = SupportedBankItem {
            name: "Ngân hàng Đầu tư".into(),
            search_keywords: "BIDV".into(),
            ..Default::default()
        };
        assert!(matches_bank(&bank, "dau tu"));
        assert!(matches_bank(&bank, "bidv"));
        assert!(!matches_bank(&bank, "acb"));
    }
    #[test]
    fn accounts_without_ids_use_bin_and_number() {
        let mut a = SavedBankAccount {
            bin: 970436,
            bank_number: "001".into(),
            ..Default::default()
        };
        let first = account_row_key(&a);
        a.bank_number = "002".into();
        assert_ne!(first, account_row_key(&a));
        a.bank_number = "001".into();
        a.bin = 970437;
        assert_ne!(first, account_row_key(&a));
        a.account_id = 7;
        assert_eq!(account_row_key(&a), "id:7");
    }

    #[test]
    fn saved_filter_matches_holder_number_and_bank() {
        let a = SavedBankAccount {
            holder_name: "Đỗ Minh".into(),
            bank_number: "001234".into(),
            short_name: "VCB".into(),
            ..Default::default()
        };
        for q in ["do minh", "001", "vcb", ""] {
            assert!(matches_saved(&a, q));
        }
        assert!(!matches_saved(&a, "1235"));
    }
}
