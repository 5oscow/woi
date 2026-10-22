//! woi core: the conversion engine. UI-agnostic; must not depend on gpui.

mod archive;
mod backend;
mod engine;
mod fileops;
mod format;
mod image;
mod outputs;
mod subtitle;

pub use backend::{Backend, Control, Error};
pub use engine::{Engine, Job, JobHandle, Progress, unique_output_path};
pub use fileops::{copy_into, move_into};
pub use format::{Category, Format, detect};
