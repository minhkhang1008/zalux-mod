use super::*;
use crate::{
    app::tokio_rt,
    system::data_location as location,
    ui::common::{fmt_size, full_datetime},
};

#[derive(Default)]
pub(super) struct State {
    pub(super) loaded: Option<(u64, bool)>,
    last: Option<i64>,
    usage: String,
    pending: Option<PathBuf>,
    previous: Option<PathBuf>,
    busy: bool,
    cancel: Option<Cancel>,
    owner: u64,
    status: String,
}

pub(super) async fn confirm(title: &str, description: &str) -> bool {
    rfd::AsyncMessageDialog::new()
        .set_title(title)
        .set_description(description)
        .set_buttons(rfd::MessageButtons::OkCancel)
        .show()
        .await
        == rfd::MessageDialogResult::Ok
}

#[derive(Clone, Copy)]
enum Action {
    Choose,
    Default,
    Cancel,
    ImportFolder,
    ImportFile,
}

impl SettingsModalView {
    fn refresh_data(&mut self, cx: &mut Context<Self>) {
        let s = self.store.read(cx);
        let key = (s.session_gen, s.sync_progress.running);
        if self.data.owner != key.0 {
            self.data.owner = key.0;
            self.data.status.clear();
            if let Some(c) = self.data.cancel.take() {
                c.store(true, Ordering::Release)
            }
        }
        if self.data.loaded == Some(key) {
            return;
        }
        self.data.loaded = Some(key);
        self.data.last = None;
        cx.spawn(async move |this, cx: &mut AsyncApp| {
            let result = tokio_rt()
                .spawn_blocking(|| (crate::api::last_sync_ms(), location::info()))
                .await;
            let _ = this.update(cx, |view, cx| {
                if view.data.loaded != Some(key) || view.store.read(cx).session_gen != key.0 {
                    return;
                }
                if let Ok((last, info)) = result {
                    view.data.last = last;
                    match info {
                        Ok((bytes, pending, previous)) => {
                            view.data.usage = fmt_size(bytes as i64);
                            view.data.pending = pending;
                            view.data.previous = previous;
                        }
                        Err(e) => view.data.usage = e.to_string(),
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn data_action(&mut self, action: Action, cx: &mut Context<Self>) {
        let s = self.store.read(cx);
        if self.data.busy || s.sync_progress.running {
            return;
        }
        let lang = s.lang();
        let session = s.session_gen;
        let uid = s.my_uid.clone();
        let usage = self.data.usage.clone();
        let importing = matches!(action, Action::ImportFolder | Action::ImportFile);
        let cancel = Cancel::default();
        self.data.cancel = importing.then(|| cancel.clone());
        let progress = Progress::default();
        if importing {
            let token = cancel.clone();
            let value = progress.clone();
            cx.spawn(async move |this, cx: &mut AsyncApp| loop {
                cx.background_executor()
                    .timer(Duration::from_millis(300))
                    .await;
                let running = this.update(cx, |view, cx| {
                    if !view
                        .data
                        .cancel
                        .as_ref()
                        .is_some_and(|c| std::sync::Arc::ptr_eq(c, &token))
                    {
                        return false;
                    }
                    let count = value.load(Ordering::Acquire);
                    view.data.status = if count == 0 {
                        t(lang, "Đang kiểm tra dữ liệu…", "Checking source…").into()
                    } else {
                        format!("{} {}%", t(lang, "Đang nhập", "Importing"), count - 1)
                    };
                    cx.notify();
                    true
                });
                if !matches!(running, Ok(true)) {
                    break;
                }
            })
            .detach();
        }
        self.data.busy = true;
        self.data.status = t(lang, "Đang chuẩn bị…", "Preparing…").into();
        cx.notify();
        cx.spawn(async move |this, cx: &mut AsyncApp| {
            let result = run_action(action, lang, uid, usage, cancel, progress).await;
            let _ = this.update(cx, |view, cx| {
                view.data.busy = false;
                view.data.cancel = None;
                if importing && view.store.read(cx).session_gen == session {
                    crate::api::invalidate_all_msg_caches();
                    crate::app::chat_actions::load_threads(view.store.clone(), cx);
                    if let Some(tid) = view.store.read(cx).active.clone() {
                        crate::app::chat_actions::reload_chat(view.store.clone(), tid, cx);
                    }
                }
                view.data.loaded = None;
                view.data.status = if view.store.read(cx).session_gen == session {
                    result.unwrap_or_else(|e| format!("{e:#}"))
                } else {
                    String::new()
                };
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn render_data(
        &mut self,
        lang: Lang,
        cfg: &window_state::ShellSettings,
        pal: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.refresh_data(cx);
        let store = self.store.clone();
        let prog = store.read(cx).sync_progress.clone();
        let active = zalo_app::root_data_dir().unwrap_or_else(|_| window_state::shell_data_dir());
        let root = active.clone();
        let busy = self.data.busy || prog.running;
        let weak = cx.weak_entity();
        let button = |id: &'static str, label: &'static str, action| {
            let weak = weak.clone();
            action_btn(id, label, false, false, pal, move |_, cx| {
                let _ = weak.update(cx, |view, cx| view.data_action(action, cx));
            })
        };
        let card = || {
            div()
                .w_full()
                .p(px(11.))
                .rounded(px(11.))
                .bg(pal.surface2)
                .border_1()
                .border_color(pal.border)
                .flex()
                .flex_col()
                .gap(px(7.))
                .text_size(px(12.))
                .text_color(pal.muted)
        };
        let row = || div().flex().items_center().flex_wrap().gap(px(7.));
        let mut storage = card()
            .child(format!(
                "{}  ·  {}",
                t(lang, "Tất cả tài khoản", "All accounts"),
                self.data.usage
            ))
            .child(active.display().to_string());
        let mut controls = row().child(action_btn(
            "data-open",
            t(lang, "Mở thư mục", "Open folder"),
            false,
            false,
            pal,
            move |_, _| {
                let _task = tokio_rt().spawn_blocking({
                    let path = root.clone();
                    move || open::that(path)
                });
            },
        ));
        if let Some(p) = &self.data.pending {
            storage = storage.child(format!(
                "{} {}",
                t(lang, "Khi mở lại ứng dụng →", "On next launch →"),
                p.display()
            ));
            if !busy {
                controls = controls
                    .child(button(
                        "data-cancel",
                        t(lang, "Huỷ di chuyển", "Cancel move"),
                        Action::Cancel,
                    ))
                    .child(action_btn(
                        "data-restart",
                        t(lang, "Khởi động lại", "Restart now"),
                        true,
                        false,
                        pal,
                        {
                            let restart_store = store.clone();
                            move |_, cx| match location::spawn_relaunch_after_exit() {
                                Ok(()) => {
                                    crate::system::mark_quitting();
                                    restart_store
                                        .update(cx, |_, cx| cx.emit(crate::app::AppEvent::QuitApp));
                                }
                                Err(e) => {
                                    let msg = format!("{e:#}");
                                    restart_store
                                        .update(cx, |s, cx| s.show_toast(msg, true, cx));
                                }
                            }
                        },
                    ));
            }
        } else if !busy {
            controls = controls.child(button(
                "data-change",
                t(lang, "Đổi vị trí", "Change location"),
                Action::Choose,
            ));
            if zalo_app::core::bootstrap_dir().is_ok_and(|b| !active.starts_with(b)) {
                controls = controls.child(button(
                    "data-restore",
                    t(lang, "Về mặc định", "Restore default"),
                    Action::Default,
                ));
            }
        }
        if let Some(p) = &self.data.previous {
            let old = p.clone();
            controls = controls.child(action_btn(
                "data-review",
                t(lang, "Xem bản cũ", "Review old copy"),
                false,
                false,
                pal,
                move |_, _| {
                    let path = old.clone();
                    let _task = tokio_rt().spawn_blocking(move || open::that(path));
                },
            ));
            storage = storage.child(format!(
                "{} {}",
                t(lang, "Bản cũ được giữ tại", "Previous copy retained at"),
                p.display()
            ));
        }
        let last = self
            .data
            .last
            .map(full_datetime)
            .unwrap_or_else(|| t(lang, "Chưa ghi nhận", "No record yet").into());
        let summary = if prog.running {
            format!("{}%  {}", prog.percent, prog.status)
        } else {
            format!(
                "{}  {last}",
                t(lang, "Lần đồng bộ cuối", "Last successful sync")
            )
        };
        let mut body = div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(section_title(
                t(lang, "Đồng bộ từ điện thoại", "Sync from phone"),
                pal,
            ))
            .child(
                card().child(row().child(div().flex_1().child(summary)).child(action_btn(
                    "data-sync",
                    if prog.running {
                        t(lang, "Tiến trình", "View progress")
                    } else {
                        t(lang, "Đồng bộ ngay", "Sync now")
                    },
                    true,
                    false,
                    pal,
                    move |_, cx| {
                        store.update(cx, |s, cx| {
                            s.settings_open = false;
                            s.sync_open = true;
                            cx.notify();
                        });
                        call_actions::sync_check(store.clone(), cx);
                    },
                ))),
            )
            .child(section_title(
                t(lang, "Dữ liệu ứng dụng", "Application data"),
                pal,
            ))
            .child(storage.child(controls))
            .child(self.render_downloads(lang, cfg, pal))
            .child(section_title(
                t(lang, "Nhập từ Zalo PC", "Import from Zalo PC"),
                pal,
            ));
        let mut import = card().child(t(
            lang,
            "Chọn transcript.jsonl, ZIP chứa bản ghi hoặc tệp đã tải. Chưa hỗ trợ bản sao lưu PC được bảo vệ.",
            "Choose a readable transcript.jsonl, a ZIP containing transcripts, or downloaded files. Protected PC backups are unsupported.",
        ));
        if !busy {
            import = import.child(
                row()
                    .child(button(
                        "data-import-file",
                        t(lang, "Chọn bản xuất", "Select export"),
                        Action::ImportFile,
                    ))
                    .child(button(
                        "data-import-dir",
                        t(lang, "Chọn thư mục", "Select folder"),
                        Action::ImportFolder,
                    )),
            );
        }
        if let Some(token) = self.data.cancel.clone() {
            import = import.child(row().child(action_btn(
                "data-stop",
                t(lang, "Huỷ nhập", "Cancel import"),
                false,
                true,
                pal,
                move |_, _| token.store(true, Ordering::Release),
            )));
        }
        body = body.child(import);
        if !self.data.status.is_empty() {
            body = body.child(card().child(self.data.status.clone()))
        }
        body.into_any_element()
    }
}

async fn run_action(
    action: Action,
    lang: Lang,
    uid: String,
    usage: String,
    cancel: Cancel,
    progress: Progress,
) -> anyhow::Result<String> {
    match action {
        Action::Cancel => {
            tokio_rt()
                .spawn_blocking(|| location::schedule(None))
                .await??
        }
        Action::Choose | Action::Default => {
            let title = t(lang, "Di chuyển dữ liệu", "Move data");
            let parent = if matches!(action, Action::Choose) {
                let Some(p) = rfd::AsyncFileDialog::new()
                    .set_title(title)
                    .pick_folder()
                    .await
                else {
                    return Ok(String::new());
                };
                Some(p.path().to_owned())
            } else {
                None
            };
            let target = tokio_rt()
                .spawn_blocking(move || location::destination(parent))
                .await??;
            let desc=format!("{}\n\n{}\n→ {}\n{}",t(lang,
                "Di chuyển tất cả tài khoản, tin nhắn, tệp và cài đặt vào lần mở tiếp theo? Hãy thoát các hồ sơ khác trước khi khởi động lại. Thư mục tải xuống không đổi. Bản cũ được giữ lại.",
                "Move all accounts, history, media and settings on next launch? Quit other profiles before restarting. Downloads stay in place. The old copy will be retained."),
                zalo_app::root_data_dir().map_err(anyhow::Error::msg)?.display(),target.display(),usage);
            if !confirm(title, &desc).await {
                return Ok(String::new());
            }
            tokio_rt()
                .spawn_blocking(move || location::schedule(Some(target)))
                .await??;
        }
        Action::ImportFolder | Action::ImportFile => {
            return import_source(
                lang,
                uid,
                matches!(action, Action::ImportFile),
                cancel,
                progress,
            )
            .await
        }
    }
    Ok(String::new())
}

type Progress = std::sync::Arc<std::sync::atomic::AtomicUsize>;
type Cancel = std::sync::Arc<std::sync::atomic::AtomicBool>;
use std::sync::atomic::Ordering;

fn suggested_folder() -> Option<PathBuf> {
    let home =
        std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from)?;
    let mut candidates = vec![
        home.join("Documents/Zalo Received Files"),
        home.join("Downloads/Zalo Received Files"),
        home.join("Downloads/zalo-export"),
    ];
    #[cfg(target_os = "macos")]
    candidates.push(home.join("Library/Application Support/ZaloData"));
    #[cfg(target_os = "windows")]
    if let Some(p) = std::env::var_os("APPDATA") {
        candidates.push(PathBuf::from(p).join("ZaloData"));
    }
    candidates.push(home.join("Downloads"));
    candidates.into_iter().find(|d| d.is_dir())
}

fn preview_source(
    path: PathBuf,
    uid: &str,
    cancel: &Cancel,
) -> anyhow::Result<zalo_app::db::history_import::Preview> {
    use anyhow::{ensure, Error};
    use std::fs::{self, File};
    let core = crate::api::history_core();
    let mut preview = zalo_app::db::history_import::Preview::new(core, uid).map_err(Error::msg)?;
    if path.is_dir() {
        let mut stack = vec![(path, 0)];
        let mut candidates = Vec::new();
        let mut count = 0;
        while let Some((dir, depth)) = stack.pop() {
            for entry in fs::read_dir(dir)? {
                ensure!(!cancel.load(Ordering::Acquire), "Đã huỷ / Cancelled");
                count += 1;
                ensure!(count <= 100_000, "Choose a smaller folder");
                let e = entry?;
                let ty = e.file_type()?;
                let p = e.path();
                if ty.is_dir() && depth < 10 {
                    stack.push((p, depth + 1))
                } else if ty.is_file() {
                    if p.ends_with("transcript.jsonl") {
                        preview
                            .transcript(core, File::open(p)?, cancel)
                            .map_err(Error::msg)?;
                    } else if p
                        .file_name()
                        .and_then(|s| s.to_str())
                        .is_some_and(|s| !s.starts_with('.'))
                    {
                        candidates.push(p);
                    }
                }
            }
        }
        preview
            .match_files(core, candidates, cancel)
            .map_err(Error::msg)?;
    } else if path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("jsonl"))
    {
        preview
            .transcript(core, File::open(path)?, cancel)
            .map_err(Error::msg)?;
    } else {
        let mut archive = zip::ZipArchive::new(File::open(path)?)?;
        ensure!(archive.len() <= 10_000, "Archive too large");
        for i in 0..archive.len() {
            let entry = archive.by_index(i)?;
            if entry
                .enclosed_name()
                .is_some_and(|p| p.ends_with("transcript.jsonl"))
            {
                preview
                    .transcript(core, entry, cancel)
                    .map_err(Error::msg)?;
            } else {
                preview.skipped += 1
            }
        }
    }
    Ok(preview)
}

async fn import_source(
    lang: Lang,
    uid: String,
    file: bool,
    cancel: Cancel,
    progress: Progress,
) -> anyhow::Result<String> {
    let title = t(lang, "Nhập dữ liệu", "Import data");
    let mut picker = rfd::AsyncFileDialog::new().set_title(title);
    let selected = if file {
        picker
            .add_filter("Transcript / ZIP", &["jsonl", "zip"])
            .pick_file()
            .await
    } else {
        if let Some(dir) = tokio_rt().spawn_blocking(suggested_folder).await? {
            picker = picker.set_directory(dir);
        }
        picker.pick_folder().await
    };
    let Some(source) = selected else {
        return Ok(String::new());
    };
    let path = source.path().to_owned();
    let token = cancel.clone();
    let owner = uid.clone();
    let (preview, chats) = tokio_rt()
        .spawn_blocking(move || -> anyhow::Result<_> {
            let preview = preview_source(path, &owner, &token)?;
            let count = preview.chats();
            Ok((preview, count))
        })
        .await??;
    let total = preview.messages() + preview.attachments();
    if total == 0 {
        return Ok(t(lang,"Không có tin phù hợp với tài khoản hoặc tệp khớp. Chỉ hỗ trợ transcript.jsonl có thể xác minh và tệp đính kèm đã biết. Không đọc cơ sở dữ liệu Zalo PC được bảo vệ.",
            "No matching records. Choose a verifiable transcript.jsonl or files matching known attachments. Protected Zalo PC databases are unsupported.").into());
    }
    let desc = if lang.is_en() {
        format!("Account {uid} · {} chats\n{} text messages · {} matching files\n{} unsupported or unmatched. Existing messages will be kept.\n\nImport now?",chats,preview.messages(),preview.attachments(),preview.skipped)
    } else {
        format!("Tài khoản {uid} · {} hội thoại\n{} tin văn bản · {} tệp khớp\n{} mục không hỗ trợ hoặc không khớp. Tin hiện có sẽ được giữ lại.\n\nNhập ngay?",chats,preview.messages(),preview.attachments(),preview.skipped)
    };
    if cancel.load(Ordering::Acquire) || !confirm(title, &desc).await {
        return Ok(String::new());
    }
    let skipped = preview.skipped;
    progress.store(1, Ordering::Release);
    let (m, f) = tokio_rt()
        .spawn_blocking(move || {
            preview.apply_with_progress(crate::api::history_core(), &cancel, |count| {
                progress.store(1 + count * 100 / total, Ordering::Release)
            })
        })
        .await?
        .map_err(anyhow::Error::msg)?;
    let ignored = total - m - f + skipped;
    Ok(if lang.is_en() {
        format!("Imported {m} messages and {f} files. Skipped {ignored}.")
    } else {
        format!("Đã nhập {m} tin nhắn và {f} tệp. Bỏ qua {ignored} mục.")
    })
}
