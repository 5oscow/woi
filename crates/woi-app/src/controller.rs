//! Pure functional wheel controller: Inputs in, Effects out. No gpui/AppKit types.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use woi_core::Format;
use woi_mac::{Modifier, ScreenPoint};

use crate::theme::DROP_GRACE_MS;
use crate::wheel::{FileAction, Slice, SliceId, Wheel};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WheelKind {
    Convert,
    Tools,
    Actions,
}

#[allow(dead_code)]
#[derive(Clone, Debug)]
pub enum Input {
    DragStarted {
        files: Vec<PathBuf>,
        cursor: ScreenPoint,
    },
    ModifierPressed {
        modifier: Modifier,
        cursor: ScreenPoint,
    },
    DragEnded,
    PointerMoved {
        offset: (f32, f32),
    },
    Dropped {
        paths: Vec<PathBuf>,
        offset: (f32, f32),
    },
    GraceExpired,
    JobFinished {
        job: JobId,
        result: Result<PathBuf, String>,
    },
}

pub type JobId = u64;

#[derive(Clone, Debug, PartialEq)]
pub enum Effect {
    ShowWheel {
        kind: WheelKind,
        cursor: ScreenPoint,
    },
    UpdateWheel,
    HideWheel,
    StartGraceTimer(Duration),
    RunConvert {
        files: Vec<PathBuf>,
        to: Format,
    },
    RunAction {
        action: FileAction,
        files: Vec<PathBuf>,
    },
}

type OutputsFor = Arc<dyn Fn(Format) -> Vec<Format> + Send + Sync>;

#[allow(dead_code)]
struct Open {
    kind: WheelKind,
    wheel: Wheel,
    files: Vec<PathBuf>,
    hover: Option<usize>,
    grace_started: bool,
    shown: bool,
}

pub struct Controller {
    outputs_for: OutputsFor,
    open: Option<Open>,
    pending_job: JobId,
}

impl Controller {
    pub fn new(outputs_for: OutputsFor) -> Self {
        Controller {
            outputs_for,
            open: None,
            pending_job: 0,
        }
    }

    pub fn wheel(&self) -> Option<&Wheel> {
        self.open.as_ref().map(|open| &open.wheel)
    }

    pub fn hover(&self) -> Option<usize> {
        self.open.as_ref().and_then(|open| open.hover)
    }

    #[allow(dead_code)]
    pub fn is_open(&self) -> bool {
        self.open.is_some()
    }

    #[allow(dead_code)]
    pub fn is_grace(&self) -> bool {
        self.open.as_ref().is_some_and(|open| open.grace_started)
    }

    /// Next job id for correlating `RunConvert` spawn -> `JobFinished`.
    #[allow(dead_code)]
    pub fn next_job(&mut self) -> JobId {
        self.pending_job += 1;
        self.pending_job
    }

    fn build_wheel(&self, kind: WheelKind, files: &[PathBuf]) -> Wheel {
        match kind {
            WheelKind::Tools => Wheel {
                kind,
                slices: Vec::new(),
                empty_reason: Some("Tools are coming soon"),
                subject: subject(files),
            },
            WheelKind::Actions => Wheel {
                kind,
                slices: FileAction::ALL
                    .iter()
                    .map(|action| Slice {
                        id: SliceId::Action(*action),
                        label: action.label().into(),
                        enabled: true,
                    })
                    .collect(),
                empty_reason: None,
                subject: subject(files),
            },
            WheelKind::Convert => {
                let formats = convert_targets(&self.outputs_for, files);
                if formats.is_empty() {
                    Wheel {
                        kind,
                        slices: Vec::new(),
                        empty_reason: Some("No conversions available"),
                        subject: subject(files),
                    }
                } else {
                    Wheel {
                        kind,
                        slices: formats
                            .iter()
                            .take(crate::theme::MAX_SLICES)
                            .map(|format| Slice {
                                id: SliceId::Convert(*format),
                                label: format.label().into(),
                                enabled: true,
                            })
                            .collect(),
                        empty_reason: None,
                        subject: subject(files),
                    }
                }
            }
        }
    }

    pub fn update(&mut self, input: Input) -> Vec<Effect> {
        match input {
            Input::DragStarted { files, .. } => {
                // fresh state; wheel opens only when a modifier arrives
                self.open = None;
                self.open = Some(Open {
                    kind: WheelKind::Convert,
                    wheel: self.build_wheel(WheelKind::Convert, &files),
                    files,
                    hover: None,
                    grace_started: false,
                    shown: false,
                });
                Vec::new()
            }
            Input::ModifierPressed { modifier, cursor } => {
                let Some(open) = self.open.as_mut() else {
                    return Vec::new();
                };
                let kind = match modifier {
                    Modifier::Shift => WheelKind::Convert,
                    Modifier::Command => WheelKind::Tools,
                    Modifier::Control => WheelKind::Actions,
                    Modifier::Option => return Vec::new(),
                };
                if open.kind == kind && open.shown {
                    return Vec::new();
                }
                open.kind = kind;
                open.hover = None;
                open.grace_started = false;
                let files = open.files.clone();
                self.open = Some(Open {
                    kind,
                    wheel: self.build_wheel(kind, &files),
                    files,
                    hover: None,
                    grace_started: false,
                    shown: true,
                });
                vec![Effect::ShowWheel { kind, cursor }, Effect::UpdateWheel]
            }
            Input::DragEnded => match self.open.as_mut() {
                Some(open) if !open.grace_started => {
                    open.grace_started = true;
                    vec![Effect::StartGraceTimer(Duration::from_millis(
                        DROP_GRACE_MS,
                    ))]
                }
                _ => Vec::new(),
            },
            Input::PointerMoved { offset } => {
                let Some(open) = self.open.as_mut() else {
                    return Vec::new();
                };
                let hover = match crate::wheel::hit_test(offset, open.wheel.slices.len()) {
                    crate::wheel::Hit::Slice(index)
                        if open
                            .wheel
                            .slices
                            .get(index)
                            .is_some_and(|slice| slice.enabled) =>
                    {
                        Some(index)
                    }
                    _ => None,
                };
                if hover == open.hover {
                    Vec::new()
                } else {
                    open.hover = hover;
                    vec![Effect::UpdateWheel]
                }
            }
            Input::Dropped { paths, offset } => {
                let Some(open) = self.open.take() else {
                    return Vec::new();
                };
                let slice = match crate::wheel::hit_test(offset, open.wheel.slices.len()) {
                    crate::wheel::Hit::Slice(index) => open.wheel.slices.get(index),
                    crate::wheel::Hit::Hub => None,
                };
                match slice.map(|slice| &slice.id) {
                    Some(SliceId::Convert(format)) => vec![
                        Effect::HideWheel,
                        Effect::RunConvert {
                            files: paths,
                            to: *format,
                        },
                    ],
                    Some(SliceId::Action(action)) => vec![
                        Effect::HideWheel,
                        Effect::RunAction {
                            action: *action,
                            files: paths,
                        },
                    ],
                    None => vec![Effect::HideWheel],
                }
            }
            Input::GraceExpired => {
                if self.open.as_ref().is_some_and(|open| open.grace_started) {
                    self.open = None;
                    vec![Effect::HideWheel]
                } else {
                    Vec::new()
                }
            }
            Input::JobFinished { .. } => Vec::new(),
        }
    }
}

fn subject(files: &[PathBuf]) -> gpui::SharedString {
    match files {
        [single] => single
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "1 file".into())
            .into(),
        [] => "0 files".into(),
        many => format!("{} files", many.len()).into(),
    }
}

fn convert_targets(outputs_for: &OutputsFor, files: &[PathBuf]) -> Vec<Format> {
    let mut targets: Option<Vec<Format>> = None;
    for file in files {
        let Some(format) = woi_core::detect(file) else {
            return Vec::new();
        };
        let outputs = outputs_for(format);
        targets = Some(match targets {
            None => outputs,
            Some(previous) => previous
                .into_iter()
                .filter(|format| outputs.contains(format))
                .collect(),
        });
        if targets.as_ref().is_some_and(Vec::is_empty) {
            return Vec::new();
        }
    }
    targets.unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn controller() -> Controller {
        Controller::new(Arc::new(|format| match format {
            Format::Jpeg => vec![Format::Png, Format::Webp, Format::Heic],
            Format::Png => vec![Format::Jpeg, Format::Webp],
            Format::Srt => vec![Format::Vtt, Format::Txt],
            _ => Vec::new(),
        }))
    }

    fn touch(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!("woi-ctl-{}", name));
        std::fs::write(&path, b"x").unwrap();
        path
    }

    fn jpg() -> PathBuf {
        touch("a.jpg")
    }

    fn start(controller: &mut Controller) {
        controller.update(Input::DragStarted {
            files: vec![jpg()],
            cursor: ScreenPoint { x: 100.0, y: 100.0 },
        });
        controller.update(Input::ModifierPressed {
            modifier: Modifier::Shift,
            cursor: ScreenPoint { x: 100.0, y: 100.0 },
        });
    }

    #[test]
    fn modifier_without_files_ignored() {
        let mut controller = controller();
        let effects = controller.update(Input::ModifierPressed {
            modifier: Modifier::Shift,
            cursor: ScreenPoint::default(),
        });
        assert!(effects.is_empty());
    }

    #[test]
    fn shift_opens_convert() {
        let mut controller = controller();
        controller.update(Input::DragStarted {
            files: vec![jpg()],
            cursor: ScreenPoint::default(),
        });
        let effects = controller.update(Input::ModifierPressed {
            modifier: Modifier::Shift,
            cursor: ScreenPoint { x: 50.0, y: 60.0 },
        });
        assert!(matches!(
            effects[0],
            Effect::ShowWheel {
                kind: WheelKind::Convert,
                ..
            }
        ));
        assert_eq!(controller.wheel().unwrap().slices.len(), 3);
    }

    #[test]
    fn same_kind_press_is_noop() {
        let mut controller = controller();
        start(&mut controller);
        assert!(
            controller
                .update(Input::ModifierPressed {
                    modifier: Modifier::Shift,
                    cursor: ScreenPoint::default(),
                })
                .is_empty()
        );
    }

    #[test]
    fn option_ignored() {
        let mut controller = controller();
        start(&mut controller);
        assert!(
            controller
                .update(Input::ModifierPressed {
                    modifier: Modifier::Option,
                    cursor: ScreenPoint::default(),
                })
                .is_empty()
        );
        assert!(controller.is_open());
    }

    #[test]
    fn kind_switch_emits_show() {
        let mut controller = controller();
        start(&mut controller);
        let effects = controller.update(Input::ModifierPressed {
            modifier: Modifier::Control,
            cursor: ScreenPoint::default(),
        });
        assert!(matches!(
            effects[0],
            Effect::ShowWheel {
                kind: WheelKind::Actions,
                ..
            }
        ));
        assert_eq!(controller.wheel().unwrap().slices.len(), 5);
    }

    #[test]
    fn ended_starts_grace_and_expiry_hides() {
        let mut controller = controller();
        start(&mut controller);
        let effects = controller.update(Input::DragEnded);
        assert!(matches!(effects[0], Effect::StartGraceTimer(_)));
        let effects = controller.update(Input::GraceExpired);
        assert_eq!(effects, vec![Effect::HideWheel]);
        assert!(!controller.is_open());
    }

    #[test]
    fn drop_on_slice_runs_convert() {
        let mut controller = controller();
        start(&mut controller);
        controller.update(Input::DragEnded);
        let dropped = vec![touch("x.jpg"), touch("y.jpg")];
        let effects = controller.update(Input::Dropped {
            paths: dropped.clone(),
            offset: (0.0, -101.0), // top slice (index 0 = PNG)
        });
        match &effects[1] {
            Effect::RunConvert { files, to } => {
                assert_eq!(*to, Format::Png);
                assert_eq!(files, &dropped);
            }
            other => panic!("expected RunConvert, got {other:?}"),
        }
        assert!(!controller.is_open());
        // stale grace expiry is a no-op after a drop
        assert!(controller.update(Input::GraceExpired).is_empty());
    }

    #[test]
    fn drop_on_hub_cancels() {
        let mut controller = controller();
        start(&mut controller);
        let effects = controller.update(Input::Dropped {
            paths: vec![jpg()],
            offset: (10.0, 0.0),
        });
        assert_eq!(effects, vec![Effect::HideWheel]);
    }

    #[test]
    fn new_drag_started_resets() {
        let mut controller = controller();
        start(&mut controller);
        controller.update(Input::DragStarted {
            files: vec![touch("b.png")],
            cursor: ScreenPoint::default(),
        });
        assert!(controller.wheel().unwrap().subject.ends_with("b.png"));
    }

    #[test]
    fn tools_wheel_empty_reason() {
        let mut controller = controller();
        controller.update(Input::DragStarted {
            files: vec![jpg()],
            cursor: ScreenPoint::default(),
        });
        controller.update(Input::ModifierPressed {
            modifier: Modifier::Command,
            cursor: ScreenPoint::default(),
        });
        let wheel = controller.wheel().unwrap();
        assert!(wheel.slices.is_empty());
        assert_eq!(wheel.empty_reason, Some("Tools are coming soon"));
    }

    #[test]
    fn multi_file_intersection() {
        let mut controller = controller();
        controller.update(Input::DragStarted {
            files: vec![jpg(), touch("b.png")],
            cursor: ScreenPoint::default(),
        });
        controller.update(Input::ModifierPressed {
            modifier: Modifier::Shift,
            cursor: ScreenPoint::default(),
        });
        let wheel = controller.wheel().unwrap();
        // jpg outputs [Png,Webp,Heic] ∩ png outputs [Jpeg,Webp] = [Webp]
        assert_eq!(wheel.slices.len(), 1);
        assert_eq!(wheel.slices[0].label.to_string(), "WEBP");
        assert_eq!(wheel.subject.to_string(), "2 files");
    }

    #[test]
    fn pointer_move_updates_hover() {
        let mut controller = controller();
        start(&mut controller);
        assert_eq!(
            controller.update(Input::PointerMoved {
                offset: (0.0, -101.0)
            }),
            vec![Effect::UpdateWheel]
        );
        assert_eq!(controller.hover(), Some(0));
        // hub -> hover clears
        assert_eq!(
            controller.update(Input::PointerMoved { offset: (0.0, 0.0) }),
            vec![Effect::UpdateWheel]
        );
        assert_eq!(controller.hover(), None);
        // no change -> no effect
        assert!(
            controller
                .update(Input::PointerMoved { offset: (5.0, 0.0) })
                .is_empty()
        );
    }
}
