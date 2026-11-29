//! Pure functional wheel controller: Inputs in, Effects out. No gpui types.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use woi_core::{Format, Tool};
use woi_mac::{Modifier, ScreenPoint};

use crate::settings::WheelKeys;
use crate::theme::{DROP_GRACE_MS, TAP_MS};
use crate::wheel::{FileAction, Slice, SliceId, Wheel};

const REVEAL_HINT: &str = "Click to show in Finder";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WheelKind {
    Convert,
    Tools,
    Actions,
}

#[derive(Clone, Debug)]
pub enum Input {
    DragStarted {
        files: Vec<PathBuf>,
    },
    ModifierPressed {
        modifier: Modifier,
        cursor: ScreenPoint,
    },
    /// `held`: time since the matching press (`Duration::MAX` if it was
    /// already down when the drag started).
    ModifierReleased {
        modifier: Modifier,
        held: Duration,
    },
    /// Open `kind` without a key: the drag is hovering that wheel's card in
    /// the woi menu. Ignored unless a file drag is in progress.
    OpenWheel {
        kind: WheelKind,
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
    /// The wheel's modifier was held, then released.
    Released,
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
    /// One job when `tool.combines()`, else one per file (ids from
    /// `first_job`).
    RunTool {
        files: Vec<PathBuf>,
        tool: Tool,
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
type ToolsFor = Arc<dyn Fn(&[PathBuf]) -> Vec<Tool> + Send + Sync>;

/// What a job set is doing, for HUD wording.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Task {
    Convert(Format),
    Tool(Tool),
}

impl Task {
    fn progress(self, subject: &str) -> String {
        match self {
            Task::Convert(to) => format!("Converting {subject} to {}", to.label()),
            Task::Tool(tool) => format!("{} {subject}", tool.progress()),
        }
    }

    fn past(self) -> &'static str {
        match self {
            Task::Convert(_) => "Converted",
            Task::Tool(tool) => tool.past(),
        }
    }

    fn verb(self) -> &'static str {
        match self {
            Task::Convert(_) => "convert",
            Task::Tool(tool) => tool.verb(),
        }
    }
}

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
    task: Task,
    names: Vec<String>,
}

pub struct Controller {
    outputs_for: OutputsFor,
    tools_for: ToolsFor,
    open: Option<Open>,
    pending_job: JobId,
    hud: Option<HudState>,
    hud_generation: u64,
    hud_visible: bool,
    job_set: Option<JobSet>,
    last_cursor: ScreenPoint,
    keys: WheelKeys,
}

impl Controller {
    pub fn new(outputs_for: OutputsFor) -> Self {
        Controller {
            outputs_for,
            tools_for: Arc::new(|_| Vec::new()),
            open: None,
            pending_job: 0,
            hud: None,
            hud_generation: 0,
            hud_visible: false,
            job_set: None,
            last_cursor: ScreenPoint::default(),
            keys: WheelKeys::default(),
        }
    }

    /// Which modifier opens which wheel (from Settings).
    pub fn set_keys(&mut self, keys: WheelKeys) {
        self.keys = keys;
    }

    /// Source of the Tools wheel (none by default).
    pub fn with_tools(mut self, tools_for: ToolsFor) -> Self {
        self.tools_for = tools_for;
        self
    }

    pub fn wheel(&self) -> Option<&Wheel> {
        self.open.as_ref().map(|open| &open.wheel)
    }

    pub fn hover(&self) -> Option<usize> {
        self.open.as_ref().and_then(|open| open.hover)
    }

    /// A drag (or its drop grace) is in progress.
    pub fn is_open(&self) -> bool {
        self.open.is_some()
    }

    pub fn hud(&self) -> Option<&HudState> {
        self.hud.as_ref()
    }

    fn build_wheel(&self, kind: WheelKind, files: &[PathBuf]) -> Wheel {
        match kind {
            WheelKind::Tools => {
                let tools = (self.tools_for)(files);
                Wheel {
                    kind,
                    slices: tools
                        .iter()
                        .take(crate::theme::MAX_SLICES)
                        .map(|tool| Slice {
                            id: SliceId::Tool(*tool),
                            label: tool.label().into(),
                        })
                        .collect(),
                    empty_reason: tools.is_empty().then_some("No tools for these files"),
                    subject: subject(files),
                }
            }
            WheelKind::Actions => Wheel {
                kind,
                slices: FileAction::ALL
                    .iter()
                    .map(|action| Slice {
                        id: SliceId::Action(*action),
                        label: action.label().into(),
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
                            })
                            .collect(),
                        empty_reason: None,
                        subject: subject(files),
                    }
                }
            }
        }
    }

    /// Show the `kind` wheel for the drag in progress (shared by a key press
    /// and by hovering a card in the woi menu).
    fn show_kind(&mut self, kind: WheelKind, cursor: ScreenPoint) -> Vec<Effect> {
        let Some(open) = self.open.take() else {
            return Vec::new();
        };
        if open.kind == kind && open.shown {
            self.open = Some(open);
            return Vec::new();
        }
        // the Convert wheel is prebuilt at drag start, off the
        // modifier -> show path
        let wheel = if open.kind == kind {
            open.wheel
        } else {
            self.build_wheel(kind, &open.files)
        };
        self.open = Some(Open {
            kind,
            wheel,
            files: open.files,
            hover: None,
            grace_started: false,
            shown: true,
        });
        vec![Effect::ShowWheel { kind, cursor }, Effect::UpdateWheel]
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
                self.open = Some(Open {
                    kind: WheelKind::Convert,
                    wheel: self.build_wheel(WheelKind::Convert, &files),
                    files,
                    hover: None,
                    grace_started: false,
                    shown: false,
                });
                // draw the Convert wheel now, while hidden, so Shift only has
                // to start the open motion
                effects.push(Effect::UpdateWheel);
                effects
            }
            Input::ModifierPressed { modifier, cursor } => {
                // the HUD later appears where the wheel last opened
                self.last_cursor = cursor;
                let Some(kind) = self.keys.kind_for(modifier) else {
                    return Vec::new();
                };
                self.show_kind(kind, cursor)
            }
            Input::OpenWheel { kind, cursor } => {
                self.last_cursor = cursor;
                self.show_kind(kind, cursor)
            }
            Input::ModifierReleased { modifier, held } => {
                // Files and wheel stay: pressing again reopens, and a drop
                // landing during the close animation still counts.
                match self.open.as_mut() {
                    Some(open)
                        if open.shown
                            && self.keys.kind_for(modifier) == Some(open.kind)
                            && held >= Duration::from_millis(TAP_MS) =>
                    {
                        open.shown = false;
                        vec![Effect::HideWheel {
                            reason: HideReason::Released,
                        }]
                    }
                    _ => Vec::new(),
                }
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
                    crate::wheel::Hit::Slice(index) => Some(index),
                    crate::wheel::Hit::Hub => None,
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
                        let first_job = self.start_jobs(Task::Convert(*format), &paths);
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
                    Some(SliceId::Tool(tool)) => {
                        let first_job = self.start_jobs(Task::Tool(*tool), &paths);
                        vec![
                            Effect::HideWheel {
                                reason: HideReason::Drop,
                            },
                            Effect::StartProgressTimer {
                                generation: self.hud_generation,
                                duration: Duration::from_millis(250),
                            },
                            Effect::RunTool {
                                files: paths,
                                tool: *tool,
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

    /// Open a job set for `paths` (one job per file, or one in all for a
    /// combining tool) with its progress HUD state; returns the first job id.
    fn start_jobs(&mut self, task: Task, paths: &[PathBuf]) -> JobId {
        let combined = matches!(task, Task::Tool(tool) if tool.combines());
        let names: Vec<String> = match paths {
            [_, _, ..] if combined => vec![format!("{} files", paths.len())],
            _ => paths.iter().map(|path| file_name(path)).collect(),
        };
        let total = names.len();
        let first_job = self.pending_job + 1;
        self.pending_job += total as u64;
        self.hud_generation += 1;
        let set = JobSet {
            first_job,
            total,
            finished: 0,
            cancelled: 0,
            fractions: vec![0.0; total],
            outputs: Vec::new(),
            failures: Vec::new(),
            task,
            names,
        };
        self.hud = Some(HudState::Progress {
            label: progress_label_for(&set),
            fraction: 0.0,
        });
        self.job_set = Some(set);
        first_job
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
        let Some(set) = self.job_set.take() else {
            return Vec::new();
        };
        if set.cancelled == set.total {
            self.hud = None;
            self.hud_visible = false;
            return vec![Effect::HideHud];
        }
        let ok = set.outputs.len();
        let (state, duration) = if ok == set.total {
            let title = if set.total == 1 {
                format!("Saved {}", file_name(&set.outputs[0]))
            } else {
                format!("{} {} files", set.task.past(), set.total)
            };
            (
                HudState::Success {
                    title,
                    subtitle: REVEAL_HINT.to_string(),
                    reveal: set.outputs.clone(),
                },
                Duration::from_millis(2400),
            )
        } else if ok == 0 {
            let title = if set.total == 1 {
                format!("Couldn't {} {}", set.task.verb(), set.names[0])
            } else {
                format!("Couldn't {} {} files", set.task.verb(), set.total)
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
                    title: format!("{} {} of {}", set.task.past(), ok, set.total),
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
        self.present_hud(state, duration)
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
                            subtitle: REVEAL_HINT.to_string(),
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
        self.present_hud(state, duration)
    }

    /// Show a finished-state HUD (or update the visible one) and arm its
    /// dismiss timer.
    fn present_hud(&mut self, state: HudState, duration: Duration) -> Vec<Effect> {
        self.hud = Some(state);
        self.hud_generation += 1;
        let timer = Effect::StartHudTimer {
            generation: self.hud_generation,
            duration,
        };
        if self.hud_visible {
            return vec![Effect::UpdateHud, timer];
        }
        self.hud_visible = true;
        vec![
            Effect::ShowHud {
                cursor: self.last_cursor,
            },
            Effect::UpdateHud,
            timer,
        ]
    }
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".to_string())
}

fn progress_label_for(set: &JobSet) -> String {
    if set.total == 1 {
        set.task.progress(&set.names[0])
    } else {
        set.task.progress(&format!("{} files", set.total))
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

/// Targets every dragged file supports. Formats come from the file name
/// when it has a known extension (no disk access); otherwise from a sniff.
fn convert_targets(outputs_for: &OutputsFor, files: &[PathBuf]) -> Vec<Format> {
    let mut formats: Vec<Format> = Vec::new();
    for file in files {
        let Some(format) = woi_core::format_from_name(file).or_else(|| woi_core::detect(file))
        else {
            return Vec::new();
        };
        if !formats.contains(&format) {
            formats.push(format);
        }
    }
    let Some((first, rest)) = formats.split_first() else {
        return Vec::new();
    };
    let mut targets = outputs_for(*first);
    for format in rest {
        let outputs = outputs_for(*format);
        targets.retain(|target| outputs.contains(target));
    }
    targets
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
        controller.update(Input::DragStarted { files: vec![jpg()] });
        controller.update(Input::ModifierPressed {
            modifier: Modifier::Shift,
            cursor: ScreenPoint { x: 100.0, y: 100.0 },
        });
    }

    fn shown_kind(effects: &[Effect]) -> Option<WheelKind> {
        effects.iter().find_map(|effect| match effect {
            Effect::ShowWheel { kind, .. } => Some(*kind),
            _ => None,
        })
    }

    #[test]
    fn remapped_keys_open_their_wheels() {
        let mut controller = controller();
        let mut keys = WheelKeys::default();
        keys.assign(WheelKind::Convert, Modifier::Option);
        controller.set_keys(keys);
        controller.update(Input::DragStarted { files: vec![jpg()] });
        let cursor = ScreenPoint { x: 10.0, y: 10.0 };
        // Shift no longer opens anything; Option opens Convert
        let shift = controller.update(Input::ModifierPressed {
            modifier: Modifier::Shift,
            cursor,
        });
        assert_eq!(shown_kind(&shift), None);
        let option = controller.update(Input::ModifierPressed {
            modifier: Modifier::Option,
            cursor,
        });
        assert_eq!(shown_kind(&option), Some(WheelKind::Convert));
        // releasing the remapped key after a hold closes it
        assert!(matches!(
            controller.update(release(Modifier::Option, 600)).as_slice(),
            [Effect::HideWheel {
                reason: HideReason::Released
            }]
        ));
    }

    #[test]
    fn open_wheel_needs_a_drag_and_shows_that_kind() {
        let mut controller = controller();
        let cursor = ScreenPoint { x: 50.0, y: 60.0 };
        assert!(
            controller
                .update(Input::OpenWheel {
                    kind: WheelKind::Tools,
                    cursor
                })
                .is_empty()
        );
        controller.update(Input::DragStarted { files: vec![jpg()] });
        let effects = controller.update(Input::OpenWheel {
            kind: WheelKind::Actions,
            cursor,
        });
        assert_eq!(shown_kind(&effects), Some(WheelKind::Actions));
        // hovering the same card again does nothing
        assert!(
            controller
                .update(Input::OpenWheel {
                    kind: WheelKind::Actions,
                    cursor
                })
                .is_empty()
        );
    }

    fn release(modifier: Modifier, held_ms: u64) -> Input {
        Input::ModifierReleased {
            modifier,
            held: Duration::from_millis(held_ms),
        }
    }

    #[test]
    fn hold_then_release_closes_and_repress_reopens() {
        let mut controller = controller();
        start(&mut controller);
        assert_eq!(
            controller.update(release(Modifier::Shift, 600)),
            vec![Effect::HideWheel {
                reason: HideReason::Released
            }]
        );
        // the wheel content stays for the close animation and a re-press
        assert!(controller.wheel().is_some());
        let effects = controller.update(Input::ModifierPressed {
            modifier: Modifier::Shift,
            cursor: ScreenPoint::default(),
        });
        assert!(matches!(
            effects[0],
            Effect::ShowWheel {
                kind: WheelKind::Convert,
                ..
            }
        ));
    }

    #[test]
    fn tap_keeps_wheel_open() {
        let mut controller = controller();
        start(&mut controller);
        assert!(controller.update(release(Modifier::Shift, 60)).is_empty());
        // still shown: pressing again does not re-show it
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
    fn releasing_another_modifier_is_ignored() {
        let mut controller = controller();
        start(&mut controller);
        assert!(
            controller
                .update(release(Modifier::Control, 600))
                .is_empty()
        );
        assert!(controller.update(release(Modifier::Option, 600)).is_empty());
    }

    #[test]
    fn drop_during_release_close_still_converts() {
        let mut controller = controller();
        start(&mut controller);
        controller.update(release(Modifier::Shift, 600));
        let effects = controller.update(Input::Dropped {
            paths: vec![jpg()],
            offset: (0.0, -101.0),
        });
        assert!(
            effects
                .iter()
                .any(|effect| matches!(effect, Effect::RunConvert { .. }))
        );
    }

    #[test]
    fn release_when_never_shown_is_ignored() {
        let mut controller = controller();
        controller.update(Input::DragStarted { files: vec![jpg()] });
        assert!(
            controller
                .update(release(Modifier::Shift, u64::MAX))
                .is_empty()
        );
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
        controller.update(Input::DragStarted { files: vec![jpg()] });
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
        });
        assert!(controller.wheel().unwrap().subject.ends_with("b.png"));
    }

    #[test]
    fn tools_wheel_empty_reason() {
        let mut controller = controller();
        controller.update(Input::DragStarted { files: vec![jpg()] });
        controller.update(Input::ModifierPressed {
            modifier: Modifier::Command,
            cursor: ScreenPoint::default(),
        });
        let wheel = controller.wheel().unwrap();
        assert!(wheel.slices.is_empty());
        assert_eq!(wheel.empty_reason, Some("No tools for these files"));
    }

    fn tools_controller() -> Controller {
        controller().with_tools(Arc::new(|files: &[PathBuf]| {
            if files.len() > 1 {
                vec![Tool::MergePdfs, Tool::Compress]
            } else {
                vec![Tool::Compress, Tool::RotateRight]
            }
        }))
    }

    fn progress_label(controller: &Controller) -> String {
        match controller.hud() {
            Some(HudState::Progress { label, .. }) => label.clone(),
            other => panic!("expected progress, got {other:?}"),
        }
    }

    #[test]
    fn tool_drop_runs_one_job_per_file() {
        let mut controller = tools_controller();
        controller.update(Input::DragStarted { files: vec![jpg()] });
        controller.update(Input::ModifierPressed {
            modifier: Modifier::Command,
            cursor: ScreenPoint::default(),
        });
        let wheel = controller.wheel().unwrap();
        assert_eq!(
            wheel
                .slices
                .iter()
                .map(|slice| slice.id.clone())
                .collect::<Vec<_>>(),
            [
                SliceId::Tool(Tool::Compress),
                SliceId::Tool(Tool::RotateRight)
            ]
        );
        assert_eq!(wheel.slices[0].label, "Compress");
        let (a, b) = (touch("tool-a.jpg"), touch("tool-b.jpg"));
        let effects = controller.update(Input::Dropped {
            paths: vec![a.clone(), b.clone()],
            offset: (0.0, -101.0),
        });
        assert!(effects.contains(&Effect::RunTool {
            files: vec![a, b],
            tool: Tool::Compress,
            first_job: 1,
        }));
        assert_eq!(progress_label(&controller), "Compressing 2 files");
        controller.update(Input::JobFinished {
            job: 1,
            result: Ok(touch("tool-a compressed.jpg")),
        });
        controller.update(Input::JobFinished {
            job: 2,
            result: Err("already as small as it gets".into()),
        });
        match controller.hud() {
            Some(HudState::Warning {
                title, subtitle, ..
            }) => {
                assert_eq!(title, "Compressed 1 of 2");
                assert_eq!(subtitle, "already as small as it gets");
            }
            other => panic!("expected warning, got {other:?}"),
        }
    }

    #[test]
    fn combining_tool_is_one_job() {
        let mut controller = tools_controller();
        let files = vec![touch("one.pdf"), touch("two.pdf")];
        controller.update(Input::DragStarted {
            files: files.clone(),
        });
        controller.update(Input::ModifierPressed {
            modifier: Modifier::Command,
            cursor: ScreenPoint::default(),
        });
        let effects = controller.update(Input::Dropped {
            paths: files.clone(),
            offset: (0.0, -101.0),
        });
        assert!(effects.contains(&Effect::RunTool {
            files,
            tool: Tool::MergePdfs,
            first_job: 1,
        }));
        assert_eq!(progress_label(&controller), "Merging 2 files");
        controller.update(Input::JobFinished {
            job: 1,
            result: Ok(PathBuf::from("/tmp/one merged.pdf")),
        });
        match controller.hud() {
            Some(HudState::Success { title, .. }) => assert_eq!(title, "Saved one merged.pdf"),
            other => panic!("expected success, got {other:?}"),
        }
        // the next job set starts after the single merge job
        controller.update(Input::DragStarted { files: vec![jpg()] });
        controller.update(Input::ModifierPressed {
            modifier: Modifier::Command,
            cursor: ScreenPoint::default(),
        });
        let effects = controller.update(Input::Dropped {
            paths: vec![jpg()],
            offset: (0.0, -101.0),
        });
        assert!(
            effects
                .iter()
                .any(|effect| matches!(effect, Effect::RunTool { first_job: 2, .. }))
        );
        controller.update(Input::JobFinished {
            job: 2,
            result: Err("decode failed".into()),
        });
        match controller.hud() {
            Some(HudState::Error { title, .. }) => {
                assert!(title.starts_with("Couldn't compress "), "{title}")
            }
            other => panic!("expected error, got {other:?}"),
        }
    }

    #[test]
    fn multi_file_intersection() {
        let mut controller = controller();
        controller.update(Input::DragStarted {
            files: vec![jpg(), touch("b.png")],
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
