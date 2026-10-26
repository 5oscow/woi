//! woi core: the conversion engine. UI-agnostic; must not depend on gpui.

mod archive;
mod backend;
mod document;
mod edit;
mod engine;
mod epub;
mod fileops;
mod format;
mod image;
mod media;
mod outputs;
mod pdf;
mod process;
mod sheet;
mod slides;
mod subtitle;
mod tools;
mod typeset;

pub use backend::{Backend, Control, Error};
pub use document::{MarkdownBackend, TextutilBackend};
pub use engine::{Engine, Job, JobHandle, Progress, unique_output_path};
pub use fileops::{copy_into, move_into};
pub use format::{Category, Format, detect, format_from_name};
pub use pdf::PdfBackend;
pub use tools::{Tool, ToolJob};
