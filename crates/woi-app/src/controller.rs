//! Pure functional wheel controller: Inputs in, Effects out. No gpui/AppKit types.

use std::path::{Path, PathBuf};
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
    JobProgress {
        job: JobId,
        fraction: f32,
    },
    ActionFinished(ActionOutcome),
    HudTimeout {
        generation: u64,
    },
    ProgressReveal {
        generation: u64,
    },
    HudClicked,
}

pub type JobId = u64;

#[derive(Clone, Debug, PartialEq)]
pub enum TransferVerb {
    Copied,
    Moved,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ActionOutcome {
    CopiedPaths(usize),
    Transferred {
        verb: TransferVerb,
        ok: usize,
        failed: Vec<(PathBuf, String)>,
        destination: PathBuf,
    },
    Failed(String),
    Silent,
}

#[derive(Clone, Debug, PartialEq)]
pub enum HudState {
    Progress {
        label: String,
        fraction: f32,
    },
    Success {
        title: String,
        subtitle: String,
        reveal: Vec<PathBuf>,
    },
    Warning {
        title: String,
        subtitle: String,
        reveal: Vec<PathBuf>,
    },
    Error {
        title: String,
        message: String,
    },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum HideReason {
    Drop,
    Cancel,
    GraceExpired,
}

/// Routes controller effects: view-local ones via `notify`/`begin_close`,
/// everything else (including Hide* so the app can park panels) to `sink`.
pub fn route_effects(
    effects: Vec<Effect>,
    notify: &mut dyn FnMut(),
    begin_close: &mut dyn FnMut(),
    sink: &dyn Fn(Vec<Effect>),
) {
    let mut forwarded = Vec::new();
    for effect in effects {
        match effect {
            Effect::UpdateWheel | Effect::UpdateHud => notify(),
            effect @ (Effect::HideWheel { .. } | Effect::HideHud) => {
                begin_close();
                forwarded.push(effect);
            }
            effect => forwarded.push(effect),
        }
    }
    if !forwarded.is_empty() {
        sink(forwarded);
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Effect {
    ShowWheel {
        kind: WheelKind,
        cursor: ScreenPoint,
    },
    UpdateWheel,
    HideWheel {
        reason: HideReason,
    },
    StartGraceTimer(Duration),
    RunConvert {
        files: Vec<PathBuf>,
        to: Format,
        first_job: JobId,
    },
    RunAction {
        action: FileAction,
        files: Vec<PathBuf>,
    },
    ShowHud {
        cursor: ScreenPoint,
    },
    UpdateHud,
    HideHud,
    StartHudTimer {
        generation: u64,
        duration: Duration,
    },
    StartProgressTimer {
        generation: u64,
        duration: Duration,
    },
    RevealInFinder(Vec<PathBuf>),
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

struct JobSet {
    first_job: JobId,
    total: usize,
    finished: usize,
    cancelled: usize,
    fractions: Vec<f32>,
    outputs: Vec<PathBuf>,
    failures: Vec<String>,
    to: Format,
    names: Vec<String>,
}

pub struct Controller {
    outputs_for: OutputsFor,
    open: Option<Open>,
    pending_job: JobId,
    hud: Option<HudState>,
    hud_generation: u64,
    hud_visible: bool,
    job_set: Option<JobSet>,
    last_cursor: ScreenPoint,
}

impl Controller {
    pub fn new(outputs_for: OutputsFor) -> Self {
        Controller {
            outputs_for,
            open: None,
            pending_job: 0,
            hud: None,
            hud_generation: 0,
            hud_visible: false,
            job_set: None,
            last_cursor: ScreenPoint::default(),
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

    pub fn hud(&self) -> Option<&HudState> {
        self.hud.as_ref()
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
                let mut effects = Vec::new();
                if self.hud.is_some() {
                    self.hud = None;
                    self.hud_generation += 1;
                    effects.push(Effect::HideHud);
                }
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
                effects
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
                    Some(SliceId::Convert(format)) => {
                        let first_job = self.pending_job + 1;
                        self.pending_job += paths.len() as u64;
                        self.hud_generation += 1;
                        self.job_set = Some(JobSet {
                            first_job,
                            total: paths.len(),
                            finished: 0,
                            cancelled: 0,
                            fractions: vec![0.0; paths.len()],
                            outputs: Vec::new(),
                            failures: Vec::new(),
                            to: *format,
                            names: paths
                                .iter()
                                .map(|path| {
                                    path.file_name()
                                        .map(|name| name.to_string_lossy().into_owned())
                                        .unwrap_or_else(|| "file".to_string())
                                })
                                .collect(),
                        });
                        self.hud = Some(HudState::Progress {
                            label: progress_label(&paths, *format),
                            fraction: 0.0,
                        });
                        vec![
                            Effect::HideWheel {
                                reason: HideReason::Drop,
                            },
                            Effect::StartProgressTimer {
                                generation: self.hud_generation,
                                duration: Duration::from_millis(250),
                            },
                            Effect::RunConvert {
                                files: paths,
                                to: *format,
                                first_job,
                            },
                        ]
                    }
                    Some(SliceId::Action(action)) => vec![
                        Effect::HideWheel {
                            reason: HideReason::Drop,
                        },
                        Effect::RunAction {
                            action: *action,
                            files: paths,
                        },
                    ],
                    None => vec![Effect::HideWheel {
                        reason: HideReason::Cancel,
                    }],
                }
            }
            Input::GraceExpired => {
                if self.open.as_ref().is_some_and(|open| open.grace_started) {
                    self.open = None;
                    vec![Effect::HideWheel {
                        reason: HideReason::GraceExpired,
                    }]
                } else {
                    Vec::new()
                }
            }
            Input::JobFinished { job, result } => self.finish_job(job, result),
            Input::JobProgress { job, fraction } => {
                let Some(set) = self.job_set.as_mut() else {
                    return Vec::new();
                };
                let index = job.saturating_sub(set.first_job) as usize;
                if index >= set.fractions.len() {
                    return Vec::new();
                }
                set.fractions[index] = fraction.clamp(0.0, 1.0);
                self.hud = Some(HudState::Progress {
                    label: progress_label_for(set),
                    fraction: set_fraction(set),
                });
                vec![Effect::UpdateHud]
            }
            Input::ActionFinished(outcome) => self.action_finished(outcome),
            Input::ProgressReveal { generation } => {
                if generation == self.hud_generation
                    && !self.hud_visible
                    && self.job_set.is_some()
                    && matches!(self.hud, Some(HudState::Progress { .. }))
                {
                    self.hud_visible = true;
                    return vec![
                        Effect::ShowHud {
                            cursor: self.last_cursor,
                        },
                        Effect::UpdateHud,
                    ];
                }
                Vec::new()
            }
            Input::HudTimeout { generation } => {
                if self.hud.is_some() && generation == self.hud_generation {
                    self.hud = None;
                    vec![Effect::HideHud]
                } else {
                    Vec::new()
                }
            }
            Input::HudClicked => match self.hud.take() {
                Some(HudState::Success { reveal, .. }) | Some(HudState::Warning { reveal, .. })
                    if !reveal.is_empty() =>
                {
                    vec![Effect::RevealInFinder(reveal), Effect::HideHud]
                }
                Some(HudState::Success { .. })
                | Some(HudState::Warning { .. })
                | Some(HudState::Error { .. }) => {
                    vec![Effect::HideHud]
                }
                other => {
                    self.hud = other;
                    Vec::new()
                }
            },
        }
    }

    fn finish_job(&mut self, job: JobId, result: Result<PathBuf, String>) -> Vec<Effect> {
        let Some(set) = self.job_set.as_mut() else {
            return Vec::new();
        };
        let index = job.saturating_sub(set.first_job) as usize;
        if index >= set.fractions.len() {
            return Vec::new();
        }
        match result {
            Ok(path) => {
                set.outputs.push(path);
                set.fractions[index] = 1.0;
            }
            Err(reason) if reason == "cancelled" => {
                set.cancelled += 1;
                set.fractions[index] = 1.0;
            }
            Err(reason) => {
                set.failures.push(reason);
                set.fractions[index] = 1.0;
            }
        }
        set.finished += 1;
        if set.finished < set.total {
            self.hud = Some(HudState::Progress {
                label: progress_label_for(set),
                fraction: set_fraction(set),
            });
            return if self.hud_visible {
                vec![Effect::UpdateHud]
            } else {
                Vec::new()
            };
        }
        let set = self.job_set.take().unwrap_or_else(|| JobSet {
            first_job: 0,
            total: 0,
            finished: 0,
            cancelled: 0,
            fractions: Vec::new(),
            outputs: Vec::new(),
            failures: Vec::new(),
            to: Format::Png,
            names: Vec::new(),
        });
        if set.cancelled == set.total {
            self.hud = None;
            self.hud_visible = false;
            return vec![Effect::HideHud];
        }
        let ok = set.outputs.len();
        let (state, duration) = if ok == set.total {
            let (title, subtitle) = if set.total == 1 {
                (
                    format!("Saved {}", file_name(&set.outputs[0])),
                    "Click to show in Finder".to_string(),
                )
            } else {
                (
                    format!("Converted {} files", set.total),
                    "Click to show in Finder".to_string(),
                )
            };
            (
                HudState::Success {
                    title,
                    subtitle,
                    reveal: set.outputs.clone(),
                },
                Duration::from_millis(2400),
            )
        } else if ok == 0 {
            let title = if set.total == 1 {
                format!("Couldn't convert {}", set.names[0])
            } else {
                format!("Couldn't convert {} files", set.total)
            };
            (
                HudState::Error {
                    title,
                    message: set.failures.first().cloned().unwrap_or_default(),
                },
                Duration::from_millis(5000),
            )
        } else {
            (
                HudState::Warning {
                    title: format!("Converted {} of {}", ok, set.total),
                    subtitle: set
                        .failures
                        .first()
                        .cloned()
                        .unwrap_or_default()
                        .chars()
                        .take(80)
                        .collect(),
                    reveal: set.outputs.clone(),
                },
                Duration::from_millis(5000),
            )
        };
        self.hud = Some(state);
        self.hud_generation += 1;
        if self.hud_visible {
            vec![
                Effect::UpdateHud,
                Effect::StartHudTimer {
                    generation: self.hud_generation,
                    duration,
                },
            ]
        } else {
            self.hud_visible = true;
            vec![
                Effect::ShowHud {
                    cursor: self.last_cursor,
                },
                Effect::UpdateHud,
                Effect::StartHudTimer {
                    generation: self.hud_generation,
                    duration,
                },
            ]
        }
    }

    fn action_finished(&mut self, outcome: ActionOutcome) -> Vec<Effect> {
        let (state, duration) = match outcome {
            ActionOutcome::CopiedPaths(count) => (
                HudState::Success {
                    title: if count == 1 {
                        "Copied path".to_string()
                    } else {
                        format!("Copied {count} paths")
                    },
                    subtitle: String::new(),
                    reveal: Vec::new(),
                },
                Duration::from_millis(1200),
            ),
            ActionOutcome::Transferred {
                verb,
                ok,
                failed,
                destination,
            } => {
                let verb_past = if verb == TransferVerb::Copied {
                    "Copied"
                } else {
                    "Moved"
                };
                let folder = destination
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_else(|| destination.to_string_lossy().into_owned());
                if failed.is_empty() {
                    (
                        HudState::Success {
                            title: format!(
                                "{verb_past} {} {} to {folder}",
                                ok,
                                if ok == 1 { "file" } else { "files" }
                            ),
                            subtitle: "Click to show in Finder".to_string(),
                            reveal: vec![destination],
                        },
                        Duration::from_millis(2400),
                    )
                } else if ok == 0 {
                    (
                        HudState::Error {
                            title: format!("Couldn't {verb_past} files"),
                            message: failed[0].1.clone(),
                        },
                        Duration::from_millis(5000),
                    )
                } else {
                    (
                        HudState::Warning {
                            title: format!("{verb_past} {} of {} files", ok, ok + failed.len()),
                            subtitle: failed[0].1.chars().take(80).collect(),
                            reveal: vec![destination],
                        },
                        Duration::from_millis(5000),
                    )
                }
            }
            ActionOutcome::Failed(reason) => (
                HudState::Error {
                    title: "Action failed".to_string(),
                    message: reason,
                },
                Duration::from_millis(5000),
            ),
            ActionOutcome::Silent => return Vec::new(),
        };
        self.hud = Some(state);
        self.hud_generation += 1;
        if self.hud_visible {
            vec![
                Effect::UpdateHud,
                Effect::StartHudTimer {
                    generation: self.hud_generation,
                    duration,
                },
            ]
        } else {
            self.hud_visible = true;
            vec![
                Effect::ShowHud {
                    cursor: self.last_cursor,
                },
                Effect::UpdateHud,
                Effect::StartHudTimer {
                    generation: self.hud_generation,
                    duration,
                },
            ]
        }
    }
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".to_string())
}

fn progress_label(files: &[PathBuf], to: Format) -> String {
    if files.len() == 1 {
        format!("Converting {} to {}", file_name(&files[0]), to.label())
    } else {
        format!("Converting {} files to {}", files.len(), to.label())
    }
}

fn progress_label_for(set: &JobSet) -> String {
    if set.total == 1 {
        format!("Converting {} to {}", set.names[0], set.to.label())
    } else {
        format!("Converting {} files to {}", set.total, set.to.label())
    }
}

fn set_fraction(set: &JobSet) -> f32 {
    if set.total == 0 {
        return 0.0;
    }
    set.fractions.iter().sum::<f32>() / set.total as f32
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
        assert_eq!(
            effects,
            vec![Effect::HideWheel {
                reason: HideReason::GraceExpired
            }]
        );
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
        match effects
            .iter()
            .find(|e| matches!(e, Effect::RunConvert { .. }))
            .expect("RunConvert")
        {
            Effect::RunConvert { files, to, .. } => {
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
    fn progress_fraction_is_mean_of_job_fractions() {
        let mut controller = controller();
        start(&mut controller);
        controller.update(Input::Dropped {
            paths: vec![touch("p.jpg"), touch("q.jpg")],
            offset: (0.0, -101.0),
        });
        let fraction = |controller: &Controller| match controller.hud() {
            Some(HudState::Progress { fraction, .. }) => *fraction,
            other => panic!("expected progress, got {other:?}"),
        };
        controller.update(Input::JobProgress {
            job: 1,
            fraction: 0.6,
        });
        assert!((fraction(&controller) - 0.3).abs() < 1e-5);
        controller.update(Input::JobFinished {
            job: 1,
            result: Ok(touch("p.png")),
        });
        controller.update(Input::JobProgress {
            job: 2,
            fraction: 0.5,
        });
        assert!((fraction(&controller) - 0.75).abs() < 1e-5);
    }

    #[test]
    fn route_effects_keeps_local_and_forwards_rest() {
        let forwarded = std::cell::RefCell::new(Vec::new());
        let mut notified = 0;
        let mut closed = 0;
        route_effects(
            vec![
                Effect::UpdateWheel,
                Effect::HideWheel {
                    reason: HideReason::Drop,
                },
                Effect::RunConvert {
                    files: vec![],
                    to: Format::Png,
                    first_job: 1,
                },
                Effect::UpdateHud,
            ],
            &mut || notified += 1,
            &mut || closed += 1,
            &|effects| forwarded.borrow_mut().extend(effects),
        );
        assert_eq!(notified, 2);
        assert_eq!(closed, 1);
        assert!(matches!(
            forwarded.borrow().as_slice(),
            [Effect::HideWheel { .. }, Effect::RunConvert { .. }]
        ));
    }

    #[test]
    fn route_drop_on_slice_forwards_convert_hud_hide() {
        let mut controller = controller();
        start(&mut controller);
        let effects = controller.update(Input::Dropped {
            paths: vec![jpg()],
            offset: (0.0, -101.0),
        });
        let forwarded = std::cell::RefCell::new(Vec::new());
        route_effects(effects, &mut || {}, &mut || {}, &|effects| {
            forwarded.borrow_mut().extend(effects)
        });
        let forwarded = forwarded.into_inner();
        assert!(forwarded.iter().any(|e| matches!(
            e,
            Effect::HideWheel {
                reason: HideReason::Drop
            }
        )));
        assert!(
            forwarded
                .iter()
                .any(|e| matches!(e, Effect::StartProgressTimer { .. }))
        );
        assert!(
            forwarded
                .iter()
                .any(|e| matches!(e, Effect::RunConvert { .. }))
        );
    }

    #[test]
    fn route_hub_drop_forwards_only_hide() {
        let mut controller = controller();
        start(&mut controller);
        let effects = controller.update(Input::Dropped {
            paths: vec![jpg()],
            offset: (10.0, 0.0),
        });
        let forwarded = std::cell::RefCell::new(Vec::new());
        route_effects(effects, &mut || {}, &mut || {}, &|effects| {
            forwarded.borrow_mut().extend(effects)
        });
        assert_eq!(
            forwarded.into_inner(),
            vec![Effect::HideWheel {
                reason: HideReason::Cancel
            }]
        );
    }

    #[test]
    fn route_hud_click_success_forwards_reveal_and_hide() {
        let mut controller = controller();
        controller.hud = Some(HudState::Success {
            title: "Saved x.png".into(),
            subtitle: "Click".into(),
            reveal: vec![jpg()],
        });
        let effects = controller.update(Input::HudClicked);
        let forwarded = std::cell::RefCell::new(Vec::new());
        route_effects(effects, &mut || {}, &mut || {}, &|effects| {
            forwarded.borrow_mut().extend(effects)
        });
        let forwarded = forwarded.into_inner();
        assert!(
            forwarded
                .iter()
                .any(|e| matches!(e, Effect::RevealInFinder(_)))
        );
        assert!(forwarded.iter().any(|e| matches!(e, Effect::HideHud)));
    }

    #[test]
    fn drop_on_hub_cancels() {
        let mut controller = controller();
        start(&mut controller);
        let effects = controller.update(Input::Dropped {
            paths: vec![jpg()],
            offset: (10.0, 0.0),
        });
        assert_eq!(
            effects,
            vec![Effect::HideWheel {
                reason: HideReason::Cancel
            }]
        );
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

#[cfg(test)]
mod hud_tests {
    use super::*;

    fn controller() -> Controller {
        Controller::new(Arc::new(|format| match format {
            Format::Jpeg => vec![Format::Png, Format::Webp],
            _ => Vec::new(),
        }))
    }

    fn touch(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!("woi-hud-{}", name));
        std::fs::write(&path, b"x").unwrap();
        path
    }

    fn open_and_drop(controller: &mut Controller, files: Vec<PathBuf>) -> Vec<Effect> {
        controller.update(Input::DragStarted {
            files: files.clone(),
            cursor: ScreenPoint::default(),
        });
        controller.update(Input::ModifierPressed {
            modifier: Modifier::Shift,
            cursor: ScreenPoint { x: 10.0, y: 20.0 },
        });
        controller.update(Input::Dropped {
            paths: files,
            offset: (0.0, -101.0),
        })
    }

    #[test]
    fn drop_creates_job_set_and_hud() {
        let mut controller = controller();
        let file = touch("a.jpg");
        let effects = open_and_drop(&mut controller, vec![file]);
        assert!(
            effects
                .iter()
                .any(|e| matches!(e, Effect::StartProgressTimer { .. }))
        );
        // delayed reveal: progress pill only after the timer fires
        let reveal = controller.update(Input::ProgressReveal { generation: 1 });
        assert!(reveal.iter().any(|e| matches!(e, Effect::ShowHud { .. })));
        match effects.last().unwrap() {
            Effect::RunConvert { first_job, .. } => assert_eq!(*first_job, 1),
            other => panic!("expected RunConvert, got {other:?}"),
        }
        assert!(matches!(controller.hud(), Some(HudState::Progress { .. })));
        if let Some(HudState::Progress { label, .. }) = controller.hud() {
            assert!(label.contains("a.jpg") && label.contains("PNG"));
        }
    }

    #[test]
    fn progress_aggregates() {
        let mut controller = controller();
        open_and_drop(&mut controller, vec![touch("a.jpg"), touch("b.jpg")]);
        let effects = controller.update(Input::JobProgress {
            job: 1,
            fraction: 0.5,
        });
        assert_eq!(effects, vec![Effect::UpdateHud]);
        if let Some(HudState::Progress { fraction, .. }) = controller.hud() {
            assert!(*fraction > 0.0 && *fraction < 1.0);
        }
    }

    #[test]
    fn single_success() {
        let mut controller = controller();
        open_and_drop(&mut controller, vec![touch("a.jpg")]);
        let out = touch("a.png");
        let effects = controller.update(Input::JobFinished {
            job: 1,
            result: Ok(out.clone()),
        });
        assert!(matches!(controller.hud(), Some(HudState::Success { .. })));
        if let Some(HudState::Success { title, reveal, .. }) = controller.hud() {
            assert!(title.starts_with("Saved "));
            assert_eq!(reveal, &vec![out]);
        }
        assert!(effects
            .iter()
            .any(|e| matches!(e, Effect::StartHudTimer { duration, .. } if *duration == Duration::from_millis(2400))));
    }

    #[test]
    fn all_failed_is_error() {
        let mut controller = controller();
        open_and_drop(&mut controller, vec![touch("a.jpg")]);
        controller.update(Input::JobFinished {
            job: 1,
            result: Err("decode failed".to_string()),
        });
        assert!(matches!(controller.hud(), Some(HudState::Error { .. })));
    }

    #[test]
    fn all_cancelled_hides() {
        let mut controller = controller();
        open_and_drop(&mut controller, vec![touch("a.jpg")]);
        let effects = controller.update(Input::JobFinished {
            job: 1,
            result: Err("cancelled".to_string()),
        });
        assert_eq!(effects, vec![Effect::HideHud]);
        assert!(controller.hud().is_none());
    }

    #[test]
    fn stale_timeout_ignored() {
        let mut controller = controller();
        open_and_drop(&mut controller, vec![touch("a.jpg")]);
        controller.update(Input::JobFinished {
            job: 1,
            result: Ok(touch("a.png")),
        });
        assert!(
            controller
                .update(Input::HudTimeout { generation: 0 })
                .is_empty()
        );
        assert!(controller.hud().is_some());
    }

    #[test]
    fn hud_clicked_reveals() {
        let mut controller = controller();
        open_and_drop(&mut controller, vec![touch("a.jpg")]);
        let out = touch("a.png");
        controller.update(Input::JobFinished {
            job: 1,
            result: Ok(out.clone()),
        });
        let effects = controller.update(Input::HudClicked);
        assert!(matches!(&effects[0], Effect::RevealInFinder(p) if p == &vec![out]));
        assert_eq!(effects[1], Effect::HideHud);
    }

    #[test]
    fn drag_started_hides_hud() {
        let mut controller = controller();
        open_and_drop(&mut controller, vec![touch("a.jpg")]);
        let effects = controller.update(Input::DragStarted {
            files: vec![touch("b.jpg")],
            cursor: ScreenPoint::default(),
        });
        assert!(effects.contains(&Effect::HideHud));
        assert!(controller.hud().is_none());
    }

    #[test]
    fn copied_paths_hud() {
        let mut controller = controller();
        let effects = controller.update(Input::ActionFinished(ActionOutcome::CopiedPaths(3)));
        assert!(matches!(
            controller.hud(),
            Some(HudState::Success { title, .. }) if title == "Copied 3 paths"
        ));
        assert!(effects
            .iter()
            .any(|e| matches!(e, Effect::StartHudTimer { duration, .. } if *duration == Duration::from_millis(1200))));
    }

    #[test]
    fn transferred_hud() {
        let mut controller = controller();
        controller.update(Input::ActionFinished(ActionOutcome::Transferred {
            verb: TransferVerb::Moved,
            ok: 3,
            failed: Vec::new(),
            destination: PathBuf::from("/Users/x/Documents"),
        }));
        assert!(matches!(
            controller.hud(),
            Some(HudState::Success { title, .. }) if title == "Moved 3 files to Documents"
        ));
    }
}
