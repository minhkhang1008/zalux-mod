use super::*;
use sound::editor;

#[derive(Default)]
pub(super) struct Draft {
    source: Option<PathBuf>,
    inputs: Option<[Entity<InputState>; 2]>,
    _subscriptions: Vec<Subscription>,
    wave: Rc<editor::Waveform>,
    drag: Option<(Drag, f32)>,
    volume: i16,
    fade: bool,
    busy: bool,
}

impl Draft {
    pub(super) fn release(&mut self) {
        if !self.busy && self.source.is_some() {
            *self = Self::default();
        }
    }
}

enum Output {
    Saved(String),
    Preview(tempfile::TempPath),
}

impl SettingsModalView {
    fn pick_audio(&mut self, lang: Lang, window: &mut Window, cx: &mut Context<Self>) {
        self.ring.busy = true;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let selected = rfd::AsyncFileDialog::new()
                .set_title(t(lang, "Chọn nhạc", "Choose audio"))
                .add_filter("Audio", &["mp3", "wav", "flac"])
                .pick_file()
                .await;
            let loaded = if let Some(file) = selected {
                let path = file.path().to_owned();
                Some(
                    crate::app::tokio_rt()
                        .spawn_blocking(move || editor::waveform(&path).map(|wave| (path, wave)))
                        .await,
                )
            } else {
                None
            };
            let _ = this.update_in(cx, |view, window, cx| {
                view.ring.busy = false;
                if !view.store.read(cx).settings_open {
                    view.ring.release();
                    return;
                }
                match loaded {
                    Some(Ok(Ok((path, wave)))) => {
                        sound::stop_preview();
                        view.playing_file = None;
                        let end = wave.duration_ms.min(30000);
                        let inputs = ["0", "+30"]
                            .map(|hint| cx.new(|cx| InputState::new(window, cx).placeholder(hint)));
                        let subscriptions = inputs
                            .iter()
                            .map(|input| {
                                cx.subscribe_in(input, window, |_, _, ev: &InputEvent, _, cx| {
                                    if matches!(ev, InputEvent::Change) {
                                        cx.notify();
                                    }
                                })
                            })
                            .collect();
                        view.ring = Draft {
                            inputs: Some(inputs),
                            _subscriptions: subscriptions,
                            source: Some(path),
                            wave: Rc::new(wave),
                            volume: 100,
                            fade: true,
                            ..Default::default()
                        };
                        view.set_trim((0, end), window, cx);
                    }
                    Some(_) => {
                        let msg = t(
                            lang,
                            "Không đọc được âm thanh. Chọn MP3, WAV hoặc FLAC tối đa 128 MiB.",
                            "Cannot read audio. Choose MP3, WAV or FLAC up to 128 MiB.",
                        );
                        view.store.update(cx, |s, cx| s.show_toast(msg, true, cx));
                    }
                    None => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn export_audio(&mut self, save: bool, lang: Lang, cx: &mut Context<Self>) {
        let Some(path) = self.ring.source.clone() else {
            return;
        };
        let Some((start, end)) = self.trim(cx) else {
            let msg = t(
                lang,
                "Kiểm tra hai mốc cắt. Đoạn nhạc phải nằm trong tệp và dài tối đa 60 giây.",
                "Choose a valid range of up to 60 seconds within the track.",
            );
            self.store.update(cx, |s, cx| s.show_toast(msg, true, cx));
            return;
        };
        let edit = editor::Edit {
            start: start as f64 / 1000.,
            end: end as f64 / 1000.,
            volume: self.ring.volume,
            fade: self.ring.fade,
        };
        self.playing_seq = self.playing_seq.wrapping_add(1);
        let seq = self.playing_seq;
        sound::stop_preview();
        self.playing_file = None;
        self.ring.busy = true;
        cx.notify();
        cx.spawn(async move |this, cx: &mut AsyncApp| {
            let result = crate::app::tokio_rt().spawn_blocking(move || -> anyhow::Result<Output> {
                let rendered = editor::render(&path, edit);
                crate::app::media_cache::purge_allocator_memory();
                let clip = rendered?;
                if save {
                    Ok(Output::Saved(editor::save(clip, &path)?))
                } else {
                    Ok(Output::Preview(clip))
                }
            }).await;
            let _ = this.update(cx, |view, cx| {
                view.ring.busy = false;
                cx.notify();
                if !view.store.read(cx).settings_open {view.ring.release();}
                match result {
                    Ok(Ok(Output::Saved(name))) => {
                        apply_shell_patch(&view.store, json!({"ringtone":name}), None, cx);
                        view.ring = Draft::default();
                        let msg = t(lang, "Đã đặt nhạc chuông", "Ringtone applied");
                        view.store.update(cx, |s, cx| s.show_toast(msg, false, cx));
                    }
                    Ok(Ok(Output::Preview(clip))) => {
                        if seq != view.playing_seq || !view.store.read(cx).settings_open
                            || view.tab != SettingsTab::Sound || view.audio_call_section != 1 {
                            return;
                        }
                        let clip_path = clip.to_path_buf();
                        cx.spawn(async move |this, cx: &mut AsyncApp| {
                            let play_res = crate::app::tokio_rt()
                                .spawn_blocking(move || sound::play_preview_checked(&clip_path))
                                .await;
                            let _ = this.update(cx, |view, cx| {
                                let still_active = seq == view.playing_seq
                                    && view.store.read(cx).settings_open
                                    && view.tab == SettingsTab::Sound
                                    && view.audio_call_section == 1;
                                if !still_active {
                                    if matches!(play_res, Ok(Ok(_))) {
                                        std::mem::drop(crate::app::tokio_rt().spawn_blocking(move || {
                                            sound::stop_preview();
                                            drop(clip);
                                        }));
                                    }
                                    return;
                                }
                                match play_res {
                                    Ok(Ok(generation)) => {
                                        view.playing_file = Some("edit".into());
                                        view.watch_clip(clip, generation, seq, cx);
                                    }
                                    _ => {
                                        drop(clip);
                                        let msg = t(lang, "Không phát được âm thanh", "Audio playback unavailable");
                                        view.store.update(cx, |s, cx| s.show_toast(msg, true, cx));
                                    }
                                }
                                cx.notify();
                            });
                        })
                        .detach();
                    }
                    _ => {
                        let msg = t(lang,
                            "Kiểm tra tệp và đoạn cắt (tối đa 60 giây trong giờ đầu).",
                            "Check the file and trim range (up to 60 seconds within the first hour).");
                        view.store.update(cx, |s, cx| s.show_toast(msg, true, cx));
                    }
                }
            });
        }).detach();
    }

    fn watch_clip(
        &self,
        clip: tempfile::TempPath,
        generation: u64,
        seq: u64,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |this, cx: &mut AsyncApp| {
            let _ = crate::app::spawn_bg(async move {
                loop {
                    tokio::time::sleep(Duration::from_millis(250)).await;
                    if generation != sound::preview_generation() || !sound::preview_is_playing() {
                        break;
                    }
                }
                #[cfg(target_os = "windows")]
                {
                    for _ in 0..8 {
                        if !clip.exists() || std::fs::remove_file(&*clip).is_ok() {
                            break;
                        }
                        tokio::time::sleep(Duration::from_millis(100)).await;
                    }
                }
                drop(clip);
            })
            .await;
            let _ = this.update(cx, |view, cx| {
                if seq == view.playing_seq {
                    view.playing_file = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn ringtone_editor(
        &self,
        lang: Lang,
        pal: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut panel = div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(8.))
            .p(px(10.))
            .rounded(px(10.))
            .bg(pal.surface)
            .text_size(px(12.))
            .text_color(pal.text2);
        if self.ring.busy {
            return panel
                .child(t(lang, "Đang xử lý…", "Working…"))
                .into_any_element();
        }
        let view = cx.entity();
        let pick = action_btn(
            "ring-pick",
            t(lang, "Chọn tệp", "Choose audio"),
            false,
            false,
            pal,
            move |window, cx| view.update(cx, |v, cx| v.pick_audio(lang, window, cx)),
        );
        let mut row = div().flex().items_center().gap(px(8.)).child(pick);
        let (Some(path), Some([start, end])) = (&self.ring.source, &self.ring.inputs) else {
            return panel
                .child(row.child("MP3 · WAV · FLAC   ≤ 128 MiB"))
                .into_any_element();
        };
        row = row.child(
            div().flex_1().min_w_0().truncate().child(
                path.file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned(),
            ),
        );
        let view = cx.entity();
        let fade = action_btn(
            "ring-fade",
            if self.ring.fade { "✓ Fade" } else { "Fade" },
            self.ring.fade,
            false,
            pal,
            move |_, cx| {
                view.update(cx, |v, cx| {
                    v.ring.fade = !v.ring.fade;
                    cx.notify()
                })
            },
        );
        let view = cx.entity();
        panel = panel
            .child(row)
            .child(self.timeline(lang, pal, cx))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(t(lang, "Từ (giây)", "Start (s)"))
                    .child(div().w(px(70.)).child(Input::new(start).small()))
                    .child(t(lang, "Đến", "End"))
                    .child(div().w(px(70.)).child(Input::new(end).small()))
                    .child(t(lang, "Tối đa 60s", "60s max"))
                    .child(fade),
            )
            .child(SteppedSlider {
                id: "ring-volume".into(),
                label: t(lang, "Âm lượng", "Volume"),
                inline: false,
                percent_input_max: None,
                scale: Scale::Uniform,
                steps: &[10, 25, 50, 75, 100, 125, 150, 175, 200],
                value: self.ring.volume,
                default: 100,
                format: |v, _| format!("{v}%"),
                on_change: Rc::new(move |value, cx| {
                    view.update(cx, |v, cx| {
                        v.ring.volume = value;
                        cx.notify()
                    })
                }),
                release_only: true,
                disabled: false,
                pal,
                lang,
            });
        let view = cx.entity();
        let save = action_btn(
            "ring-save",
            t(lang, "Lưu và dùng", "Save & use"),
            true,
            false,
            pal,
            move |_, cx| view.update(cx, |v, cx| v.export_audio(true, lang, cx)),
        );
        let view = cx.entity();
        let playing = self.playing_file.as_deref() == Some("edit");
        let preview = action_btn(
            "ring-preview",
            if playing {
                t(lang, "Dừng", "Stop")
            } else {
                t(lang, "Nghe thử", "Preview")
            },
            false,
            false,
            pal,
            move |_, cx| {
                view.update(cx, |v, cx| {
                    if playing {
                        sound::stop_preview();
                        v.playing_file = None;
                        cx.notify()
                    } else {
                        v.export_audio(false, lang, cx)
                    }
                })
            },
        );
        let view = cx.entity();
        let cancel = action_btn(
            "ring-cancel",
            t(lang, "Huỷ", "Cancel"),
            false,
            false,
            pal,
            move |_, cx| {
                view.update(cx, |v, cx| {
                    sound::stop_preview();
                    v.playing_file = None;
                    v.ring = Draft::default();
                    cx.notify();
                })
            },
        );
        panel
            .child(
                div()
                    .flex()
                    .gap(px(8.))
                    .child(preview)
                    .child(save)
                    .child(cancel),
            )
            .into_any_element()
    }
}

#[derive(Clone, Copy)]
enum Drag {
    Start(u32),
    End(u32),
    Move { offset: u32, length: u32 },
}

impl Drag {
    fn range(self, at: u32, total: u32) -> (u32, u32) {
        match self {
            Self::Start(end) => (at.clamp(end.saturating_sub(60000), end - 1), end),
            Self::End(start) => (start, at.clamp(start + 1, total.min(start + 60000))),
            Self::Move { offset, length } => {
                let start = at.saturating_sub(offset).min(total - length);
                (start, start + length)
            }
        }
    }
}

impl SettingsModalView {
    fn trim(&self, cx: &App) -> Option<(u32, u32)> {
        let total = self.ring.wave.duration_ms;
        let read = |input: &Entity<InputState>, fallback: u32| {
            let value = input.read(cx).value();
            let raw = value.trim();
            if raw.is_empty() {
                return Some(fallback);
            }
            let seconds = raw.replace(',', ".").parse::<f64>().ok()?;
            (0.0..=3600.)
                .contains(&seconds)
                .then(|| (seconds * 1000.).round() as u32)
        };
        let [from, to] = self.ring.inputs.as_ref()?;
        let start = read(from, 0)?;
        let end = read(to, total.min(start + 30000))?;
        (start < end && end <= total && end - start <= 60000).then_some((start, end))
    }

    fn set_trim(&mut self, range: (u32, u32), window: &mut Window, cx: &mut Context<Self>) {
        let Some([from, to]) = &self.ring.inputs else {
            return;
        };
        for (input, ms) in [(from, range.0), (to, range.1)] {
            let text = (ms as f64 / 1000.).to_string();
            if input.read(cx).value().as_str() != text {
                input.update(cx, |i, cx| i.set_value(text, window, cx));
            }
        }
        cx.notify();
    }

    fn timeline(&self, lang: Lang, pal: Palette, cx: &mut Context<Self>) -> AnyElement {
        use gpui::{
            fill, point, size, DispatchPhase, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
        };
        let wave = self.ring.wave.clone();
        let total = wave.duration_ms;
        let selection = self.trim(cx);
        let (a, b) = selection.unwrap_or((0, total.min(30000)));
        let view = cx.entity();
        let summary = if selection.is_some() {
            format!(
                "{:.3} s / {:.3} s",
                (b - a) as f64 / 1000.,
                total as f64 / 1000.
            )
        } else {
            t(lang, "Mốc cắt không hợp lệ", "Invalid range").to_owned()
        };
        let canvas = canvas(
            |_, _, _| (),
            move |bounds, _, window, _| {
                let mask = window.content_mask().bounds;
                let width = (logical(bounds.size.width) - 28.).max(1.);
                let x = |ms: u32| 14. + width * ms as f32 / total as f32;
                let (left, right) = (x(a), x(b));
                let time = move |p: Pixels| {
                    let frac = ((logical(p - bounds.left()) - 14.) / width).clamp(0., 1.);
                    (frac * total as f32).round() as u32
                };
                let mut rect = |x: f32, y: f32, w: f32, h: f32, color: gpui::Hsla, r: f32| {
                    window.paint_quad(
                        fill(
                            Bounds::new(
                                point(bounds.left() + px(x), bounds.top() + px(y)),
                                size(px(w), px(h)),
                            ),
                            color,
                        )
                        .corner_radii(px(r)),
                    );
                };
                rect(left, 3., right - left, 46., pal.accent_soft, 0.);
                let n = (width / 3.).floor().clamp(1., 256.) as usize;
                for i in 0..n {
                    let peak = *wave.peaks[i * 256 / n..(i + 1) * 256 / n]
                        .iter()
                        .max()
                        .unwrap_or(&0);
                    let h = 2. + 38. * (peak as f32 / 255.).sqrt();
                    let center = 14. + (i as f32 + 0.5) * width / n as f32;
                    rect(
                        center - 1.,
                        26. - h / 2.,
                        2.,
                        h,
                        if center >= left && center <= right {
                            pal.accent
                        } else {
                            pal.muted
                        },
                        1.,
                    );
                }
                for edge in [left - 13., right] {
                    rect(edge, 1., 13., 50., pal.accent, 4.);
                    rect(edge + 5.5, 19., 2., 14., hex(0xffffff), 1.);
                }
                let down = view.clone();
                window.on_mouse_event(move |ev: &MouseDownEvent, phase, window, cx| {
                    if phase != DispatchPhase::Bubble
                        || ev.button != MouseButton::Left
                        || !bounds.contains(&ev.position)
                        || !mask.contains(&ev.position)
                    {
                        return;
                    }
                    let dx = logical(ev.position.x - bounds.left());
                    let at = time(ev.position.x);
                    let drag = if dx >= left - 14. && dx <= left {
                        Drag::Start(b)
                    } else if dx >= right && dx <= right + 14. {
                        Drag::End(a)
                    } else if dx > left && dx < right {
                        Drag::Move {
                            offset: at.saturating_sub(a),
                            length: b - a,
                        }
                    } else {
                        Drag::Move {
                            offset: (b - a) / 2,
                            length: b - a,
                        }
                    };
                    let bias = match drag {
                        Drag::Start(_) => left - dx,
                        Drag::End(_) => right - dx,
                        Drag::Move { .. } => 0.,
                    };
                    down.update(cx, |v, cx| {
                        if v.playing_file.take().is_some() {
                            sound::stop_preview();
                        }
                        v.ring.drag = Some((drag, bias));
                        v.set_trim(
                            drag.range(time(ev.position.x + px(bias)), total),
                            window,
                            cx,
                        );
                    });
                    cx.stop_propagation();
                });
                let moving = view.clone();
                window.on_mouse_event(move |ev: &MouseMoveEvent, phase, window, cx| {
                    if phase != DispatchPhase::Bubble {
                        return;
                    }
                    if let Some((drag, bias)) = moving.read(cx).ring.drag {
                        moving.update(cx, |v, cx| {
                            if ev.pressed_button == Some(MouseButton::Left) {
                                v.set_trim(
                                    drag.range(time(ev.position.x + px(bias)), total),
                                    window,
                                    cx,
                                );
                            } else {
                                v.ring.drag = None;
                            }
                        });
                    }
                });
                let up = view.clone();
                window.on_mouse_event(move |ev: &MouseUpEvent, phase, window, cx| {
                    if phase == DispatchPhase::Bubble
                        && ev.button == MouseButton::Left
                        && up.read(cx).ring.drag.is_some()
                    {
                        up.update(cx, |v, cx| {
                            if let Some((drag, bias)) = v.ring.drag.take() {
                                v.set_trim(
                                    drag.range(time(ev.position.x + px(bias)), total),
                                    window,
                                    cx,
                                );
                            }
                        });
                    }
                });
            },
        )
        .w_full()
        .h(px(52.));
        div()
            .flex()
            .flex_col()
            .gap(px(3.))
            .child(div().cursor_pointer().child(canvas))
            .child(
                div()
                    .flex()
                    .justify_between()
                    .text_size(px(11.))
                    .child(t(
                        lang,
                        "Kéo hai đầu để cắt, kéo ở giữa để di chuyển",
                        "Drag either edge to trim or the middle to move",
                    ))
                    .child(summary),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn handles_stay_ordered_and_within_one_minute() {
        assert_eq!(Drag::Start(90000).range(0, 100000), (30000, 90000));
        assert_eq!(Drag::Start(90000).range(99000, 100000), (89999, 90000));
        assert_eq!(Drag::End(10).range(100000, 100000), (10, 60010));
        assert_eq!(Drag::End(10).range(0, 100), (10, 11));
        let drag = Drag::Move {
            offset: 25,
            length: 50,
        };
        assert_eq!(drag.range(0, 100), (0, 50));
        assert_eq!(drag.range(100, 100), (50, 100));
    }
}
