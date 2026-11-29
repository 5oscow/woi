//! The Settings window: launch at login, wheel keys, save location.
//! Every change applies at once (no Save button) and is reported through
//! `on_change` so the app can store it and update the wheels.

use std::path::PathBuf;
use std::rc::Rc;

use gpui::{Context, FocusHandle, KeyDownEvent, Render, Window, div, prelude::*, px};
use woi_mac::LoginItem;

use crate::controller::WheelKind;
use crate::settings::{MODIFIERS, Settings, modifier_name, modifier_symbol};
use crate::theme::{self, color};

pub const SETTINGS_WIDTH: f32 = 500.0;
pub const SETTINGS_HEIGHT: f32 = 612.0;
const LOGIN_ITEMS_URL: &str = "x-apple.systempreferences:com.apple.LoginItems-Settings.extension";

pub struct SettingsView {
    settings: Settings,
    login: LoginItem,
    login_error: Option<String>,
    focus: FocusHandle,
    on_change: Rc<dyn Fn(Settings)>,
    /// Hides the window (it is never destroyed, see `app::open_settings`).
    on_close: Rc<dyn Fn()>,
}

impl SettingsView {
    pub fn new(
        settings: Settings,
        on_change: Rc<dyn Fn(Settings)>,
        on_close: Rc<dyn Fn()>,
        cx: &mut Context<Self>,
    ) -> Self {
        SettingsView {
            settings,
            login: woi_mac::login_item(),
            login_error: None,
            focus: cx.focus_handle(),
            on_change,
            on_close,
        }
    }

    pub fn focus_handle(&self) -> FocusHandle {
        self.focus.clone()
    }

    /// Re-read state macOS owns (the window was brought back to front).
    pub fn refresh(&mut self, settings: Settings) {
        self.settings = settings;
        self.login = woi_mac::login_item();
    }

    fn update_settings(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut Settings)) {
        change(&mut self.settings);
        (self.on_change)(self.settings.clone());
        cx.notify();
    }

    fn toggle_login(&mut self, cx: &mut Context<Self>) {
        let enable = !matches!(self.login, LoginItem::On | LoginItem::NeedsApproval);
        match woi_mac::set_login_item(enable) {
            Ok(state) => {
                log::info!("launch at login: {state:?}");
                self.login = state;
                self.login_error = None;
            }
            Err(error) => {
                log::warn!("launch at login failed: {error}");
                self.login = woi_mac::login_item();
                self.login_error = Some(error);
            }
        }
        cx.notify();
    }

    fn choose_folder(&mut self, cx: &mut Context<Self>) {
        let initial = self.settings.save_folder.clone().or_else(|| {
            std::env::var("HOME")
                .ok()
                .map(|home| PathBuf::from(home).join("Downloads"))
        });
        let (tx, rx) = async_channel::bounded::<Option<PathBuf>>(1);
        // AppKit's panel calls back into gpui while opening, so it is started
        // from a task, outside this update.
        cx.spawn(async move |this, cx| {
            if let Some(mtm) = objc2::MainThreadMarker::new() {
                woi_mac::choose_folder(
                    mtm,
                    "Choose",
                    "Choose where woi saves new files",
                    initial.as_deref(),
                    move |chosen| {
                        tx.try_send(chosen).ok();
                    },
                );
            }
            if let Ok(Some(folder)) = rx.recv().await {
                this.update(cx, |view, cx| {
                    view.update_settings(cx, |settings| settings.save_folder = Some(folder));
                })
                .ok();
            }
        })
        .detach();
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, _window: &mut Window, _cx: &mut Context<Self>) {
        let command = event.keystroke.modifiers.platform;
        if event.keystroke.key == "escape" || (command && event.keystroke.key == "w") {
            (self.on_close)();
        }
    }
}

fn section(title: &'static str, ink: u32) -> gpui::Div {
    div().flex().flex_col().gap(px(10.0)).child(
        div()
            .text_size(px(12.0))
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .text_color(color(ink, 0.55))
            .child(title),
    )
}

fn group(ink: u32) -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .rounded(px(12.0))
        .bg(color(ink, 0.05))
        .border_1()
        .border_color(color(ink, 0.07))
}

fn row(ink: u32, first: bool) -> gpui::Div {
    let row = div()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .px(px(14.0))
        .py(px(11.0));
    if first {
        row
    } else {
        row.border_t_1().border_color(color(ink, 0.07))
    }
}

fn label(title: impl Into<gpui::SharedString>, detail: Option<String>, ink: u32) -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .flex_1()
        .gap(px(2.0))
        .child(
            div()
                .text_size(px(13.0))
                .text_color(color(ink, 0.90))
                .child(title.into()),
        )
        .children(detail.map(|detail| {
            div()
                .text_size(px(11.5))
                .line_height(px(15.0))
                .text_color(color(ink, 0.55))
                .child(detail)
        }))
}

fn small_button(id: &'static str, text: &'static str, ink: u32) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .px(px(12.0))
        .py(px(4.0))
        .rounded(px(7.0))
        .bg(color(ink, 0.09))
        .hover(|style| style.bg(color(ink, 0.16)))
        .cursor_pointer()
        .text_size(px(12.5))
        .text_color(color(ink, 0.88))
        .child(text)
}

fn radio(selected: bool, ink: u32) -> gpui::Div {
    let ring = div()
        .w(px(16.0))
        .h(px(16.0))
        .rounded(px(8.0))
        .flex()
        .items_center()
        .justify_center();
    if selected {
        ring.bg(color(theme::ACCENT_CONVERT, 1.0)).child(
            div()
                .w(px(6.0))
                .h(px(6.0))
                .rounded(px(3.0))
                .bg(color(0xFFFFFF, 1.0)),
        )
    } else {
        ring.border_1().border_color(color(ink, 0.35))
    }
}

/// `~/…` for paths in the home folder.
fn display_path(path: &std::path::Path) -> String {
    let full = path.to_string_lossy().into_owned();
    match std::env::var("HOME") {
        Ok(home) if full.starts_with(&home) => format!("~{}", &full[home.len()..]),
        _ => full,
    }
}

impl Render for SettingsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let dark = matches!(
            window.appearance(),
            gpui::WindowAppearance::Dark | gpui::WindowAppearance::VibrantDark
        );
        let ink = theme::ink(dark);
        let accent = theme::ACCENT_CONVERT;

        // --- General ---
        let on = matches!(self.login, LoginItem::On | LoginItem::NeedsApproval);
        let available = self.login != LoginItem::Unavailable;
        let login_detail = match (&self.login_error, self.login) {
            (Some(error), _) => Some(format!("Couldn't change it: {error}")),
            (None, LoginItem::NeedsApproval) => Some(
                "macOS needs your OK: allow woi in System Settings › General › Login Items."
                    .to_string(),
            ),
            (None, LoginItem::Unavailable) => Some("Needs macOS 13 or later.".to_string()),
            _ => Some("Start woi automatically when you log in.".to_string()),
        };
        let switch = div()
            .id("login-switch")
            .w(px(38.0))
            .h(px(22.0))
            .rounded(px(11.0))
            .p(px(2.0))
            .flex()
            .flex_row()
            .when(on, |s| s.justify_end())
            .bg(if on {
                color(accent, 1.0)
            } else {
                color(ink, 0.18)
            })
            .opacity(if available { 1.0 } else { 0.4 })
            .when(available, |s| {
                s.cursor_pointer()
                    .on_click(cx.listener(|view, _e, _w, cx| view.toggle_login(cx)))
            })
            .child(
                div()
                    .w(px(18.0))
                    .h(px(18.0))
                    .rounded(px(9.0))
                    .bg(color(0xFFFFFF, 1.0)),
            );
        let mut general_row = row(ink, true)
            .child(label("Launch at login", login_detail, ink))
            .child(switch);
        if self.login == LoginItem::NeedsApproval {
            general_row = general_row.child(small_button("login-open", "Open", ink).on_click(
                |_e, _w, _cx| {
                    if let Some(mtm) = objc2::MainThreadMarker::new() {
                        woi_mac::open_url(mtm, LOGIN_ITEMS_URL);
                    }
                },
            ));
        }
        let general = section("General", ink).child(group(ink).child(general_row));

        // --- Wheel keys ---
        let keys = self.settings.keys;
        let key_rows = [WheelKind::Convert, WheelKind::Tools, WheelKind::Actions]
            .into_iter()
            .enumerate()
            .map(|(index, kind)| {
                let title = match kind {
                    WheelKind::Convert => "Convert",
                    WheelKind::Tools => "Tools",
                    WheelKind::Actions => "Actions",
                };
                let current = keys.modifier_for(kind);
                let segments = MODIFIERS.into_iter().map(|modifier| {
                    let selected = modifier == current;
                    div()
                        .id(gpui::SharedString::from(format!(
                            "key-{title}-{}",
                            modifier_name(modifier)
                        )))
                        .w(px(36.0))
                        .h(px(26.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(6.0))
                        .text_size(px(15.0))
                        .when(selected, |s| {
                            s.bg(color(accent, 1.0)).text_color(color(0xFFFFFF, 1.0))
                        })
                        .when(!selected, |s| {
                            s.text_color(color(ink, 0.75))
                                .hover(|style| style.bg(color(ink, 0.10)))
                                .cursor_pointer()
                        })
                        .child(modifier_symbol(modifier))
                        .on_click(cx.listener(move |view, _e, _w, cx| {
                            view.update_settings(cx, |settings| {
                                settings.keys.assign(kind, modifier)
                            });
                        }))
                });
                row(ink, index == 0)
                    .child(label(
                        title,
                        Some(format!("{} while dragging", modifier_name(current))),
                        ink,
                    ))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .gap(px(2.0))
                            .p(px(2.0))
                            .rounded(px(8.0))
                            .bg(color(ink, 0.06))
                            .children(segments),
                    )
            });
        let wheel_keys = section("Wheel keys", ink)
            .child(group(ink).children(key_rows))
            .child(
                div()
                    .text_size(px(11.5))
                    .text_color(color(ink, 0.5))
                    .child("Picking a key another wheel already uses swaps the two."),
            );

        // --- Save location ---
        let beside = self.settings.save_folder.is_none();
        let folder_text = self
            .settings
            .save_folder
            .as_deref()
            .map(display_path)
            .unwrap_or_else(|| "Choose a folder…".to_string());
        let missing = self
            .settings
            .save_folder
            .as_ref()
            .is_some_and(|folder| !folder.is_dir());
        let save = section("Save location", ink).child(
            group(ink)
                .child(
                    row(ink, true)
                        .id("save-beside")
                        .cursor_pointer()
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(10.0))
                                .child(radio(beside, ink))
                                .child(label(
                                    "Next to the original file",
                                    Some("photo.heic → photo.jpg in the same folder".into()),
                                    ink,
                                )),
                        )
                        .on_click(cx.listener(|view, _e, _w, cx| {
                            view.update_settings(cx, |settings| settings.save_folder = None);
                        })),
                )
                .child(
                    row(ink, false)
                        .child(
                            div()
                                .id("save-folder")
                                .flex()
                                .flex_row()
                                .flex_1()
                                .items_center()
                                .gap(px(10.0))
                                .cursor_pointer()
                                .child(radio(!beside, ink))
                                .child(label(
                                    "In one folder",
                                    Some(if missing {
                                        format!(
                                            "{folder_text} (not found, saving next to the original)"
                                        )
                                    } else {
                                        folder_text
                                    }),
                                    ink,
                                ))
                                .on_click(cx.listener(|view, _e, _w, cx| {
                                    if view.settings.save_folder.is_none() {
                                        view.choose_folder(cx);
                                    }
                                })),
                        )
                        .child(
                            small_button("save-choose", "Choose…", ink)
                                .on_click(cx.listener(|view, _e, _w, cx| view.choose_folder(cx))),
                        ),
                ),
        );

        div()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key_down))
            .size_full()
            .flex()
            .flex_col()
            .gap(px(22.0))
            .px(px(24.0))
            .pt(px(44.0))
            .pb(px(24.0))
            .bg(color(if dark { 0x1E1E22 } else { 0xF2F2F6 }, 1.0))
            .child(general)
            .child(wheel_keys)
            .child(save)
    }
}
