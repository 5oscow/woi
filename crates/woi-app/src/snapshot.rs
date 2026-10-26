//! `woi --snapshot <out_dir>`: render settled wheel states to transparent PNGs
//! via gpui's VisualTestAppContext + render_to_image (feature `snapshot`).

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use gpui::prelude::*;
use gpui::{
    Bounds, WindowBackgroundAppearance, WindowBounds, WindowKind, WindowOptions, point, px, size,
};
use woi_core::Format;
use woi_mac::{Modifier, ScreenPoint};

use crate::controller::{Controller, Input, WheelKind};
use crate::hud::{HUD_HEIGHT, HUD_WIDTH, HudView};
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

fn gradient_backdrop(width: u32, height: u32, from: [u8; 3], to: [u8; 3]) -> image::RgbaImage {
    image::RgbaImage::from_fn(width, height, |x, y| {
        let t = (x + y) as f32 / (width + height).max(1) as f32;
        let channel = |i: usize| (from[i] as f32 + (to[i] as f32 - from[i] as f32) * t) as u8;
        image::Rgba([channel(0), channel(1), channel(2), 255])
    })
}

fn composite(image: &image::RgbaImage, mut backdrop: image::RgbaImage) -> image::RgbaImage {
    image::imageops::overlay(&mut backdrop, image, 0, 0);
    backdrop
}

fn dark_backdrop(width: u32, height: u32) -> image::RgbaImage {
    gradient_backdrop(width, height, [0x1B, 0x22, 0x30], [0x3B, 0x2F, 0x4A])
}

fn save(image: &image::RgbaImage, path: &Path) {
    image.save(path).expect("png save");
    println!("wrote {}", path.display());
}

fn capture(
    cx: &mut gpui::VisualTestAppContext,
    controller: &Rc<RefCell<Controller>>,
    out: &Path,
) -> image::RgbaImage {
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
    save(&image, out);
    let (width, height) = (image.width(), image.height());
    save(
        &composite(&image, dark_backdrop(width, height)),
        &out.with_extension("dark.png"),
    );
    save(
        &composite(
            &image,
            gradient_backdrop(width, height, [0xE8, 0xEB, 0xF1], [0xE8, 0xEB, 0xF1]),
        ),
        &out.with_extension("light.png"),
    );
    image
}

/// (name, files, wheel kind, hover offset)
type WheelCase = (&'static str, Vec<PathBuf>, WheelKind, Option<(f32, f32)>);
/// (name, controller setup)
type HudCase = (&'static str, Box<dyn Fn(&Rc<RefCell<Controller>>)>);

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

    let engine = woi_core::Engine::new();
    let real_outputs: Arc<dyn Fn(Format) -> Vec<Format> + Send + Sync> = {
        let engine = Arc::clone(&engine);
        Arc::new(move |format| engine.outputs_for(format))
    };
    let synthetic_outputs: Arc<dyn Fn(Format) -> Vec<Format> + Send + Sync> = Arc::new(outputs);
    let synthetic_cases = ["convert-1slice", "convert-8slices-hover0"];

    let cases: Vec<WheelCase> = vec![
        (
            "convert-heic-hover2",
            vec![heic],
            WheelKind::Convert,
            Some(center_offset(2.0, 6.0)),
        ),
        (
            "convert-multi-idle",
            vec![jpg.clone(), png, webp],
            WheelKind::Convert,
            None,
        ),
        (
            "convert-empty",
            vec![empty_dir.clone()],
            WheelKind::Convert,
            None,
        ),
        (
            "tools-image-hover3",
            vec![jpg.clone()],
            WheelKind::Tools,
            Some(center_offset(3.0, 7.0)),
        ),
        (
            "tools-folder",
            vec![empty_dir.clone()],
            WheelKind::Tools,
            None,
        ),
        ("actions-idle", vec![jpg.clone()], WheelKind::Actions, None),
        (
            "actions-hover-airdrop",
            vec![jpg.clone()],
            WheelKind::Actions,
            Some(center_offset(4.0, 5.0)),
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
            Some(center_offset(0.0, 8.0)),
        ),
    ];

    let modifier = |kind: &WheelKind| match kind {
        WheelKind::Convert => Modifier::Shift,
        WheelKind::Tools => Modifier::Command,
        WheelKind::Actions => Modifier::Control,
    };

    let mut captured = Vec::new();
    for (name, files, kind, hover_offset) in cases {
        let outputs_fn = if synthetic_cases.contains(&name) {
            Arc::clone(&synthetic_outputs)
        } else {
            Arc::clone(&real_outputs)
        };
        let tools_engine = Arc::clone(&engine);
        let controller = Rc::new(RefCell::new(Controller::new(outputs_fn).with_tools(
            Arc::new(move |files: &[std::path::PathBuf]| tools_engine.tools_for(files)),
        )));
        controller.borrow_mut().update(Input::DragStarted { files });
        controller.borrow_mut().update(Input::ModifierPressed {
            modifier: modifier(&kind),
            cursor,
        });
        if let Some(offset) = hover_offset {
            controller
                .borrow_mut()
                .update(Input::PointerMoved { offset });
        }
        captured.push(capture(
            &mut cx,
            &controller,
            &out_dir.join(format!("{name}.png")),
        ));
    }

    let columns = 4u32;
    let rows = (captured.len() as u32).div_ceil(columns);
    let tile = theme::WINDOW_SIZE as u32;
    let (sheet_width, sheet_height) = (
        tile.max(captured[0].width()) * columns,
        tile.max(captured[0].height()) * rows,
    );
    // ---- HUD states ----
    let jpg_drop = vec![fixtures.join("a.jpg")];
    let heic_for_hud = fixtures.join("shot.heic");
    let hud_cases: Vec<HudCase> = vec![
        (
            "hud-progress",
            Box::new(move |controller: &Rc<RefCell<Controller>>| {
                controller.borrow_mut().update(Input::DragStarted {
                    files: jpg_drop.clone(),
                });
                controller.borrow_mut().update(Input::ModifierPressed {
                    modifier: Modifier::Shift,
                    cursor,
                });
                controller.borrow_mut().update(Input::Dropped {
                    paths: vec![PathBuf::from("/tmp/photo.heic")],
                    offset: (0.0, -101.0),
                });
                controller.borrow_mut().update(Input::JobProgress {
                    job: 1,
                    fraction: 0.6,
                });
            }),
        ),
        (
            "hud-success",
            Box::new(move |controller: &Rc<RefCell<Controller>>| {
                controller.borrow_mut().update(Input::DragStarted {
                    files: vec![heic_for_hud.clone()],
                });
                controller.borrow_mut().update(Input::ModifierPressed {
                    modifier: Modifier::Shift,
                    cursor,
                });
                controller.borrow_mut().update(Input::Dropped {
                    paths: vec![PathBuf::from("/tmp/photo.heic")],
                    offset: (0.0, -101.0),
                });
                controller.borrow_mut().update(Input::JobFinished {
                    job: 1,
                    result: Ok(PathBuf::from("/tmp/photo.webp")),
                });
            }),
        ),
        (
            "hud-multi-success",
            Box::new(|controller: &Rc<RefCell<Controller>>| {
                controller.borrow_mut().update(Input::ActionFinished(
                    crate::controller::ActionOutcome::Transferred {
                        verb: crate::controller::TransferVerb::Copied,
                        ok: 3,
                        failed: Vec::new(),
                        destination: PathBuf::from("/Users/x/Documents"),
                    },
                ));
            }),
        ),
        (
            "hud-partial",
            Box::new(|controller: &Rc<RefCell<Controller>>| {
                controller.borrow_mut().update(Input::ActionFinished(
                    crate::controller::ActionOutcome::Transferred {
                        verb: crate::controller::TransferVerb::Moved,
                        ok: 2,
                        failed: vec![(
                            PathBuf::from("/tmp/b.png"),
                            "permission denied".to_string(),
                        )],
                        destination: PathBuf::from("/Users/x/Documents"),
                    },
                ));
            }),
        ),
        (
            "hud-error",
            Box::new(|controller: &Rc<RefCell<Controller>>| {
                controller.borrow_mut().update(Input::ActionFinished(
                    crate::controller::ActionOutcome::Failed(
                        "decode failed: truncated input".to_string(),
                    ),
                ));
            }),
        ),
    ];
    let mut hud_images = Vec::new();
    for (name, drive) in hud_cases {
        let controller = Rc::new(RefCell::new(Controller::new(std::sync::Arc::new(outputs))));
        drive(&controller);
        hud_images.push(capture_hud(
            &mut cx,
            &controller,
            &out_dir.join(format!("{name}.png")),
        ));
    }
    if !hud_images.is_empty() {
        let pad = 24u32;
        let single_w = hud_images[0].width();
        let single_h = hud_images[0].height();
        let mut sheet = dark_backdrop(
            single_w + pad * 2,
            single_h * hud_images.len() as u32 + pad * (hud_images.len() as u32 + 1),
        );
        for (index, image) in hud_images.iter().enumerate() {
            let y = pad + index as u32 * (single_h + pad);
            image::imageops::overlay(&mut sheet, image, pad as i64, y as i64);
        }
        save(&sheet, &out_dir.join("hud-sheet.png"));
    }

    let mut sheet = dark_backdrop(sheet_width, sheet_height);
    for (index, image) in captured.iter().enumerate() {
        let column = index as u32 % columns;
        let row = index as u32 / columns;
        image::imageops::overlay(
            &mut sheet,
            image,
            i64::from(column * image.width()),
            i64::from(row * image.height()),
        );
    }
    save(&sheet, &out_dir.join("contact-sheet.png"));
}

fn capture_hud(
    cx: &mut gpui::VisualTestAppContext,
    controller: &Rc<RefCell<Controller>>,
    out: &Path,
) -> image::RgbaImage {
    let handle = cx
        .update(|cx| {
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::centered_at(
                        point(px(0.), px(0.)),
                        size(px(HUD_WIDTH), px(HUD_HEIGHT)),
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
                        let mut view = HudView::new(Rc::clone(controller));
                        view.settle();
                        view
                    })
                },
            )
        })
        .expect("open_window");
    let image = cx.capture_screenshot(handle.into()).expect("screenshot");
    save(&image, out);
    let (width, height) = (image.width(), image.height());
    save(
        &composite(&image, dark_backdrop(width, height)),
        &out.with_extension("dark.png"),
    );
    image
}

fn webp_fixture(dir: &Path) -> PathBuf {
    fixture(dir, "one.webp", b"RIFF....WEBP")
}
