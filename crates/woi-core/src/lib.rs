//! woi core: the conversion engine. UI-agnostic; must not depend on gpui.

mod archive;
mod backend;
mod document;
mod engine;
mod fileops;
mod format;
mod image;
mod outputs;
mod pdf;
mod subtitle;

pub use backend::{Backend, Control, Error};
pub use document::{MarkdownBackend, TextutilBackend};
pub use engine::{Engine, Job, JobHandle, Progress, unique_output_path};
pub use fileops::{copy_into, move_into};
pub use format::{Category, Format, detect};
pub use pdf::PdfBackend;
