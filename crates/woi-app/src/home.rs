//! The woi menu: a glass panel in the dead center of the screen, opened by
//! launching woi again while it runs or from the menu-bar icon. It shows the
//! three wheels and their keys; dragging files onto a card opens that wheel
//! without a key. Esc or clicking elsewhere closes it.

use std::rc::Rc;

use gpui::{
    Context, ExternalPaths, FocusHandle, KeyDownEvent, Render, Rgba, Window, canvas, div,
    prelude::*, px,
};

use crate::controller::WheelKind;
use crate::logo;
use crate::settings::{WheelKeys, modifier_name, modifier_symbol};
use crate::theme::{self, color};

pub const HOME_WIDTH: f32 = 620.0;
pub const HOME_HEIGHT: f32 = 372.0;
pub const HOME_RADIUS: f32 = 30.0;
const PAD: f32 = 28.0;
const LOGO_HEIGHT: f32 = 40.0;
const CARD_GAP: f32 = 12.0;
/// Three cards share the width inside the padding.
const CARD_WIDTH: f32 = (HOME_WIDTH - 2.0 * PAD - 2.0 * CARD_GAP) / 3.0;

/// What the menu asks the app to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HomeCommand {
    Close,
    OpenSettings,
    Quit,
    /// A file drag is over this wheel's card.
    OpenWheel(WheelKind),
}

pub struct HomeView {
    pub keys: WheelKeys,
    focus: FocusHandle,
    on_command: Rc<dyn Fn(HomeCommand)>,
    pub subscriptions: Vec<gpui::Subscription>,
}

impl HomeView {
    pub fn new(
        keys: WheelKeys,
        on_command: Rc<dyn Fn(HomeCommand)>,
        cx: &mut Context<Self>,
    ) -> Self {
        HomeView {
            keys,
            focus: cx.focus_handle(),
            on_command,
            subscriptions: Vec::new(),
        }
    }

    pub fn focus_handle(&self) -> FocusHandle {
        self.focus.clone()
    }

    pub fn on_command(&self) -> Rc<dyn Fn(HomeCommand)> {
        Rc::clone(&self.on_command)
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, _window: &mut Window, _cx: &mut Context<Self>) {
        let key = event.keystroke.key.as_str();
        let command = event.keystroke.modifiers.platform;
        match key {
            "escape" => (self.on_command)(HomeCommand::Close),
            "," if command => (self.on_command)(HomeCommand::OpenSettings),
            "q" if command => (self.on_command)(HomeCommand::Quit),
            "w" if command => (self.on_command)(HomeCommand::Close),
            _ => {}
        }
    }
}

fn describe(kind: WheelKind) -> (&'static str, &'static str) {
    match kind {
        WheelKind::Convert => ("Convert", "Change a file into another format"),
        WheelKind::Tools => ("Tools", "Compress, resize, rotate, cut out, merge, zip"),
        WheelKind::Actions => ("Actions", "Copy the path, copy or move, Terminal, AirDrop"),
    }
}

/// A rounded, low-contrast button.
fn pill_button(
    id: &'static str,
    label: &'static str,
    ink: u32,
    on_click: impl Fn(&mut Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .px(px(16.0))
        .py(px(7.0))
        .rounded(px(999.0))
        .bg(color(ink, 0.08))
        .hover(|style| style.bg(color(ink, 0.15)))
        .cursor_pointer()
        .text_size(px(13.0))
        .text_color(color(ink, 0.88))
        .child(label)
        .on_click(move |_event, window, cx| on_click(window, cx))
}

impl Render for HomeView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let dark = matches!(
            window.appearance(),
            gpui::WindowAppearance::Dark | gpui::WindowAppearance::VibrantDark
        );
        let ink = theme::ink(dark);
        let (slice, accent): (Rgba, Rgba) = if dark {
            (color(0xA59CFF, 1.0), color(0xD2CCFF, 1.0))
        } else {
            (color(0x4A40B8, 1.0), color(0x8B7CFF, 1.0))
        };
        let wordmark_ink = color(ink, 0.92);

        let mark = canvas(
            |_bounds, _window, _cx| (),
            move |bounds, _unit, window, _cx| {
                logo::paint_wordmark(
                    window,
                    (bounds.origin.x.as_f32(), bounds.origin.y.as_f32()),
                    LOGO_HEIGHT,
                    wordmark_ink,
                    slice,
                    accent,
                );
            },
        )
        .w(px(logo::wordmark_width(LOGO_HEIGHT)))
        .h(px(LOGO_HEIGHT));

        let header = div()
            .flex()
            .flex_row()
            .items_end()
            .justify_between()
            .child(
                div().flex().flex_col().gap(px(12.0)).child(mark).child(
                    div()
                        .text_size(px(15.0))
                        .text_color(color(ink, 0.72))
                        .child("Drag a file, tap a key, drop it on a slice."),
                ),
            )
            .child(
                div()
                    .text_size(px(12.0))
                    .text_color(color(ink, 0.45))
                    .child(concat!("v", env!("CARGO_PKG_VERSION"))),
            );

        let cards = [WheelKind::Convert, WheelKind::Tools, WheelKind::Actions].map(|kind| {
            let (title, blurb) = describe(kind);
            let modifier = self.keys.modifier_for(kind);
            let on_command = Rc::clone(&self.on_command);
            div()
                .id(title)
                .w(px(CARD_WIDTH))
                .flex_none()
                .flex()
                .flex_col()
                .gap(px(10.0))
                .p(px(16.0))
                .rounded(px(18.0))
                .bg(color(ink, 0.06))
                .border_1()
                .border_color(color(ink, 0.06))
                .drag_over::<ExternalPaths>(move |style, _paths, _window, _cx| {
                    style
                        .bg(color(theme::ACCENT_CONVERT, 0.22))
                        .border_color(color(theme::ACCENT_CONVERT, 0.85))
                })
                .on_drag_move::<ExternalPaths>(move |event, _window, _cx| {
                    if event.bounds.contains(&event.event.position) {
                        on_command(HomeCommand::OpenWheel(kind));
                    }
                })
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            div()
                                .w(px(34.0))
                                .h(px(34.0))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(px(9.0))
                                .bg(color(ink, 0.10))
                                .text_size(px(18.0))
                                .text_color(color(ink, 0.92))
                                .child(modifier_symbol(modifier)),
                        )
                        .child(
                            div()
                                .text_size(px(12.0))
                                .text_color(color(ink, 0.55))
                                .child(modifier_name(modifier)),
                        ),
                )
                .child(
                    div()
                        .text_size(px(16.0))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(color(ink, 0.92))
                        .child(title),
                )
                .child(
                    div()
                        .text_size(px(13.0))
                        .line_height(px(18.0))
                        .text_color(color(ink, 0.62))
                        .child(blurb),
                )
        });

        let settings = Rc::clone(&self.on_command);
        let quit = Rc::clone(&self.on_command);
        let footer = div()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .child(
                div()
                    .text_size(px(12.0))
                    .text_color(color(ink, 0.45))
                    .child("Drag files onto a card to open its wheel  ·  Esc to close"),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap(px(8.0))
                    .child(pill_button("settings", "Settings", ink, move |_w, _cx| {
                        settings(HomeCommand::OpenSettings)
                    }))
                    .child(pill_button("quit", "Quit woi", ink, move |_w, _cx| {
                        quit(HomeCommand::Quit)
                    })),
            );

        div()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key_down))
            .size_full()
            .flex()
            .flex_col()
            .justify_between()
            .p(px(PAD))
            .rounded(px(HOME_RADIUS))
            // a faint tint over the glass so text stays readable on busy
            // wallpapers
            .bg(if dark {
                color(0x000000, 0.30)
            } else {
                color(0xFFFFFF, 0.45)
            })
            .child(header)
            .child(div().flex().flex_row().gap(px(CARD_GAP)).children(cards))
            .child(footer)
    }
}
