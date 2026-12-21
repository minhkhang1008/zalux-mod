use super::*;
use crate::app::account_ai::{self, browser, Account};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

impl SettingsModalView {
    pub(super) fn refresh_codex_status(&mut self, active: Option<Account>, cx: &mut Context<Self>) {
        self.account_error = None;
        self.ai_switching = false;
        self.refresh_profiles(cx);
        self.codex_verified = None;
        if active != Some(Account::ChatGPT) || self.login.is_some() {
            return;
        }
        cx.spawn(async move |this, cx: &mut AsyncApp| {
            let status = crate::app::spawn_bg(account_ai::codex_signed_in()).await;
            let _ = this.update(cx, |view, cx| {
                if view.login.is_none() && view.codex_verified.is_none() {
                    view.codex_verified = Some(matches!(status, Ok(Ok(()))));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn refresh_profiles(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx: &mut AsyncApp| {
            if let Ok(Ok(profiles)) = crate::app::spawn_bg(browser::profiles()).await {
                let _ = this.update(cx, |view, cx| {
                    view.chatgpt_profiles = profiles;
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn change_connection(
        &mut self,
        account: Account,
        logout: bool,
        profile: Option<String>,
        lang: Lang,
        cx: &mut Context<Self>,
    ) {
        if self.login.is_some()
            || self.ai_testing_conn
            || self.ai_fetching_models
            || self.ai_saving_cfg
        {
            return;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        self.login = Some(cancel.clone());
        self.account_error = None;
        self.signing_out = logout;
        cx.notify();
        cx.spawn(async move |this, cx: &mut AsyncApp| {
            let worker = cancel.clone();
            let result = crate::app::spawn_bg(async move {
                if logout {
                    browser::logout(account).await
                } else {
                    account_ai::run_with_profile(account, None, profile, &worker)
                        .await
                        .map(|_| true)
                }
            })
            .await;
            let _ = this.update(cx, |view, cx| {
                if cancel.load(Ordering::Relaxed) {
                    return;
                }
                view.login = None;
                view.signing_out = false;
                let success = matches!(result, Ok(Ok(_)));
                let unconfirmed = matches!(result, Ok(Ok(false)));
                if account == Account::ChatGPT {
                    view.codex_verified = Some(success);
                }
                if success {
                    view.ai_switching = false;
                    view.refresh_profiles(cx);
                    let next = (!logout).then_some(account);
                    apply_shell_patch(&view.store, json!({"ai_account":next}), None, cx);
                }
                let message = if unconfirmed {
                    t(
                        lang,
                        "Đã đăng xuất trên máy. Kiểm tra quyền truy cập trong tài khoản của bạn.",
                        "Signed out locally. Check app access in your provider settings.",
                    )
                } else if logout && success {
                    t(lang, "Đã đăng xuất", "Signed out")
                } else if success {
                    t(
                        lang,
                        "Đã kết nối tài khoản với @AI",
                        "Account connected to @AI",
                    )
                } else if logout {
                    t(
                        lang,
                        "Chưa thu hồi được quyền truy cập. Vui lòng thử lại.",
                        "Could not revoke access. Please retry.",
                    )
                } else if !account.browser() {
                    t(
                        lang,
                        "Kiểm tra cài đặt CLI và kho khoá hệ thống.",
                        "Check the CLI installation and system keyring.",
                    )
                } else {
                    t(
                        lang,
                        "Đăng nhập thất bại. Kiểm tra quyền sử dụng AI và kho khoá hệ thống.",
                        "Sign-in failed. Check account permissions and the system keyring.",
                    )
                };
                let message = match &result {
                    Ok(Err(err)) if !logout && account.browser() => {
                        browser::login_error(err, lang.is_en())
                    }
                    _ => message.to_owned(),
                };
                view.account_error = (!success).then(|| message.clone());
                view.store.update(cx, |s, cx| {
                    s.show_toast(message, !success || unconfirmed, cx)
                });
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn cancel_login(&mut self) {
        if self.signing_out {
            return;
        }
        if let Some(cancel) = self.login.take() {
            cancel.store(true, Ordering::Relaxed)
        }
    }

    pub(super) fn account_card(
        &self,
        selected: Option<Account>,
        lang: Lang,
        pal: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let row = || div().flex().flex_wrap().items_center().gap(px(6.));
        let mut card = div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .rounded(px(12.))
            .p(px(12.))
            .bg(pal.surface)
            .text_size(px(13.))
            .text_color(pal.text2);
        if self.signing_out {
            return card
                .child(t(lang, "Đang đăng xuất…", "Signing out…"))
                .into_any_element();
        }
        if self.login.is_some() {
            let view = cx.entity();
            return card
                .child(
                    row()
                        .child(t(
                            lang,
                            "Đang kết nối… Kiểm tra trình duyệt.",
                            "Connecting… Check your browser.",
                        ))
                        .child(action_btn(
                            "account-cancel",
                            t(lang, "Huỷ", "Cancel"),
                            false,
                            false,
                            pal,
                            move |_, cx| {
                                view.update(cx, |v, cx| {
                                    v.cancel_login();
                                    cx.notify()
                                })
                            },
                        )),
                )
                .into_any_element();
        }
        let view = cx.entity();
        let button = |account: Account, label: &'static str, primary: bool, logout: bool| {
            let view = view.clone();
            action_btn(label, label, primary, logout, pal, move |_, cx| {
                view.update(cx, |v, cx| {
                    v.change_connection(account, logout, None, lang, cx)
                })
            })
        };
        let heading = |label: String| {
            div()
                .text_size(px(16.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(pal.text)
                .child(label)
        };
        if let Some(error) = self.account_error.clone() {
            card = card.child(div().text_color(pal.danger).child(error));
        }
        if let Some(active) = selected {
            let cli = active == Account::ChatGPT;
            let status = match (cli, self.codex_verified) {
                (true, None) => t(lang, "Đang kiểm tra…", "Checking…"),
                (true, Some(false)) => t(lang, "Cần đăng nhập", "Sign in required"),
                (true, Some(true)) => t(lang, "Đã kết nối", "Connected"),
                _ => t(lang, "Đang dùng", "Selected"),
            };
            let name = if cli {
                "ChatGPT · Codex CLI"
            } else {
                active.label()
            };
            let title = row()
                .justify_between()
                .child(heading(name.to_owned()))
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(match (cli, self.codex_verified) {
                            (true, Some(false)) => pal.danger,
                            (true, None) => pal.text2,
                            _ => pal.green,
                        })
                        .child(status),
                );
            card = card.child(title);
            if active == Account::ChatGptBrowser {
                if let Some((_, email, number)) = self.chatgpt_profiles.first() {
                    card = card.child(format!(
                        "#{number} {}",
                        email.chars().take(48).collect::<String>()
                    ));
                }
            }
            if cli {
                let store = self.store.clone();
                card = card.child(grouped_toggle_row(
                    "ai-codex-recent", IconKind::Shield,
                    t(lang, "Gửi 20 tin nhắn gần nhất", "Share the last 20 messages"),
                    t(lang, "Mỗi lần hỏi @AI, Codex nhận tối đa 20 tin từ cuộc trò chuyện đang mở. Tắt để chỉ gửi câu hỏi và tin trích dẫn.",
                        "Each @AI request shares up to 20 messages from the open chat with Codex. Turn off to send only your question and quote."),
                    self.store.read(cx).shell_settings.ai_codex_recent, false, true, pal,
                    move |v, window, cx| apply_shell_patch(&store, json!({"ai_codex_recent": v}), Some(window), cx),
                ));
            } else if active == Account::GeminiBrowser {
                card = card.child(t(
                    lang,
                    "Chỉ gửi câu hỏi và tin trích dẫn.",
                    "Shares only your question and quoted text.",
                ));
            } else {
                card = card.child(t(lang, "ChatGPT có thể nhận tệp, ảnh và kết quả tra cứu theo quyền bên dưới.", "ChatGPT can receive attachments, images and search results with the permissions below."));
            }
            let switch = view.clone();
            let mut actions = row();
            if cli && self.codex_verified == Some(false) {
                actions = actions.child(button(
                    active,
                    t(lang, "Đăng nhập lại", "Sign in again"),
                    true,
                    false,
                ));
            }
            actions = actions.child(action_btn(
                "ai-switch",
                if self.ai_switching {
                    t(lang, "Đóng", "Close")
                } else {
                    t(lang, "Đổi kết nối", "Change connection")
                },
                false,
                false,
                pal,
                move |_, cx| {
                    switch.update(cx, |v, cx| {
                        v.ai_switching = !v.ai_switching;
                        cx.notify();
                    })
                },
            ));
            if active.browser() {
                actions = actions.child(button(
                    active,
                    t(lang, "Đăng xuất", "Sign out"),
                    false,
                    true,
                ));
            }
            card = card.child(actions);
            if !self.ai_switching {
                return card.into_any_element();
            }
        }
        if selected.is_none() && self.store.read(cx).shell_settings.has_connection() {
            let switch = view.clone();
            card = card.child(row().child(action_btn(
                "api-account-options",
                if self.ai_switching {
                    t(lang, "Đóng", "Close")
                } else {
                    t(
                        lang,
                        "Đổi sang ChatGPT hoặc CLI",
                        "Switch to account sign-in",
                    )
                },
                false,
                false,
                pal,
                move |_, cx| {
                    switch.update(cx, |v, cx| {
                        v.ai_switching = !v.ai_switching;
                        cx.notify();
                    })
                },
            )));
            if !self.ai_switching {
                return card.into_any_element();
            }
        } else {
            card = card.child(heading(
                t(lang, "Đăng nhập tài khoản", "Account sign-in").to_owned(),
            ));
        }
        let mut choices = row();
        if self.chatgpt_profiles.is_empty() {
            choices = choices.child(button(
                Account::ChatGptBrowser,
                t(lang, "Tiếp tục với ChatGPT", "Continue with ChatGPT"),
                true,
                false,
            ));
        } else {
            for (index, (id, email, number)) in self.chatgpt_profiles.iter().enumerate() {
                let label = if email.is_empty() {
                    format!("ChatGPT #{number}")
                } else {
                    format!(
                        "ChatGPT #{number} · {}",
                        email.chars().take(36).collect::<String>()
                    )
                };
                let profile = id.clone();
                let pick = view.clone();
                choices = choices.child(action_btn(
                    ("ai-profile", index),
                    label,
                    index == 0,
                    false,
                    pal,
                    move |_, cx| {
                        pick.update(cx, |v, cx| {
                            v.change_connection(
                                Account::ChatGptBrowser,
                                false,
                                Some(profile.clone()),
                                lang,
                                cx,
                            )
                        })
                    },
                ));
            }
            let pick = view.clone();
            choices = choices.child(action_btn(
                "ai-new-profile",
                t(lang, "Tài khoản ChatGPT khác", "Different ChatGPT account"),
                false,
                false,
                pal,
                move |_, cx| {
                    pick.update(cx, |v, cx| {
                        v.change_connection(
                            Account::ChatGptBrowser,
                            false,
                            Some(browser::DYNAMIC.into()),
                            lang,
                            cx,
                        )
                    })
                },
            ));
            card = card.child(t(
                lang,
                "Bị từ chối quyền vào không gian làm việc? Chọn tài khoản ChatGPT khác.",
                "Workspace access denied? Choose a different ChatGPT account.",
            ));
        }
        card = card.child(choices);
        let mut alternatives = row();
        if browser::google_id().is_some() {
            alternatives = alternatives.child(button(
                Account::GeminiBrowser,
                "Google Gemini",
                false,
                false,
            ));
        }
        if selected != Some(Account::ChatGPT) || self.codex_verified != Some(false) {
            alternatives = alternatives.child(button(
                Account::ChatGPT,
                if selected == Some(Account::ChatGPT) {
                    t(
                        lang,
                        "Đăng nhập lại Codex CLI",
                        "Sign in again with Codex CLI",
                    )
                } else {
                    "Codex CLI"
                },
                false,
                false,
            ));
        }
        if selected.is_some() {
            let view = view.clone();
            let store = self.store.clone();
            alternatives = alternatives.child(action_btn(
                "account-api",
                "API / Local",
                false,
                false,
                pal,
                move |window, cx| {
                    view.update(cx, |v, _| {
                        v.ai_switching = false;
                        v.account_error = None;
                        v.codex_verified = None;
                    });
                    apply_shell_patch(&store, json!({"ai_account":null}), Some(window), cx);
                    view.update(cx, |v, cx| v.reset_connections(window, cx));
                },
            ));
        }
        card.child(alternatives)
            .child(t(
                lang,
                "Codex CLI cần được cài trên máy và có thể lưu lịch sử riêng.",
                "Codex CLI requires a local installation and may retain its own history.",
            ))
            .into_any_element()
    }
}
