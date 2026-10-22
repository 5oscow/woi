//! `woi --snapshot <out_dir>`: render settled wheel states to transparent PNGs
//! via gpui's VisualTestAppContext + render_to_image (feature `snapshot`).

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    Bounds, SharedString, WindowBackgroundAppearance, WindowBounds, WindowKind, WindowOptions,
    point, px, size,
};
use woi_core::Format;
use woi_mac::{Modifier, ScreenPoint};

use crate::controller::{Controller, Input, WheelKind};
use crate::theme;
use crate::wheel::WheelView;

fn fixture(dir: &Path, name: &str, head: &[u8]) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, head).expect("fixture write");
    path
}

fn outputs(format: Format) -> Vec<Format> {
    match format {
        Format::Heic => vec![
            Format::Jpeg,
            Format::Png,
            Format::Webp,
            Format::Tiff,
            Format::Avif,
            Format::Bmp,
        ],
        Format::Jpeg => vec![
            Format::Png,
            Format::Webp,
            Format::Heic,
            Format::Tiff,
            Format::Avif,
            Format::Bmp,
            Format::Gif,
            Format::Srt,
            Format::Vtt,
        ],
        Format::Png => vec![Format::Jpeg, Format::Webp],
        Format::Webp => vec![Format::Png],
        _ => Vec::new(),
    }
}

fn capture(cx: &mut gpui::VisualTestAppContext, controller: &Rc<RefCell<Controller>>, out: &Path) {
    let handle = cx
        .update(|cx| {
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::centered_at(
                        point(px(0.), px(0.)),
                        size(px(theme::WINDOW_SIZE), px(theme::WINDOW_SIZE)),
                    ))),
                    titlebar: None,
                    window_background: WindowBackgroundAppearance::Transparent,
                    focus: false,
                    show: false,
                    kind: WindowKind::PopUp,
                    is_movable: false,
                    is_resizable: false,
                    ..Default::default()
                },
                |_w, cx| {
                    cx.new(|_cx| {
                        let mut view = WheelView::new(Rc::clone(controller));
                        view.settle();
                        view
                    })
                },
            )
        })
        .expect("open_window");
    let image = cx.capture_screenshot(handle.into()).expect("screenshot");
    image.save(out).expect("png save");
    println!("wrote {}", out.display());
}

pub fn run(out_dir: &Path) {
    std::fs::create_dir_all(out_dir).expect("mkdir");
    let platform = gpui_platform::current_platform(false);
    let mut cx = gpui::VisualTestAppContext::new(platform);

    let fixtures = out_dir.join("fixtures");
    std::fs::create_dir_all(&fixtures).expect("fixtures");
    let heic = fixture(
        &fixtures,
        "shot.heic",
        b"\x00\x00\x00\x18ftypheic\x00\x00\x00\x00heic",
    );
    let jpg = fixture(&fixtures, "a.jpg", b"\xff\xd8\xff\xe0....");
    let png = fixture(&fixtures, "b.png", b"\x89PNG\r\n\x1a\n....");
    let webp = fixture(&fixtures, "c.webp", b"RIFF....WEBP");
    let empty_dir = out_dir.join("fixtures").join("emptydir");
    std::fs::create_dir_all(&empty_dir).expect("emptydir");

    let cursor = ScreenPoint { x: 220.0, y: 220.0 };
    let center_offset = |index: f32, count: f32| {
        let angle = index * std::f32::consts::TAU / count;
        let radius = (theme::INNER_RADIUS + theme::OUTER_RADIUS) / 2.0;
        (radius * angle.sin(), -radius * angle.cos())
    };

    let cases: Vec<(&str, Vec<PathBuf>, WheelKind, Option<(f32, f32)>)> = vec![
        (
            "convert-heic-hover2",
            vec![heic],
            WheelKind::Convert,
            Some(center_offset(2.5, 6.0)),
        ),
        (
            "convert-multi-idle",
            vec![jpg.clone(), png, webp],
            WheelKind::Convert,
            None,
        ),
        ("convert-empty", vec![empty_dir], WheelKind::Convert, None),
        ("tools-empty", vec![jpg.clone()], WheelKind::Tools, None),
        (
            "actions-hover-airdrop",
            vec![jpg.clone()],
            WheelKind::Actions,
            Some(center_offset(4.5, 5.0)),
        ),
        (
            "convert-1slice",
            vec![webp_fixture(&fixtures)],
            WheelKind::Convert,
            None,
        ),
        (
            "convert-8slices-hover0",
            vec![jpg],
            WheelKind::Convert,
            Some(center_offset(0.5, 8.0)),
        ),
    ];

    let modifier = |kind: &WheelKind| match kind {
        WheelKind::Convert => Modifier::Shift,
        WheelKind::Tools => Modifier::Command,
        WheelKind::Actions => Modifier::Control,
    };

    for (name, files, kind, hover_offset) in cases {
        let controller = Rc::new(RefCell::new(Controller::new(std::sync::Arc::new(outputs))));
        controller
            .borrow_mut()
            .update(Input::DragStarted { files, cursor });
        controller.borrow_mut().update(Input::ModifierPressed {
            modifier: modifier(&kind),
            cursor,
        });
        if let Some(offset) = hover_offset {
            controller
                .borrow_mut()
                .update(Input::PointerMoved { offset });
        }
        capture(&mut cx, &controller, &out_dir.join(format!("{name}.png")));
    }
}

fn webp_fixture(dir: &Path) -> PathBuf {
    fixture(dir, "one.webp", b"RIFF....WEBP")
}
