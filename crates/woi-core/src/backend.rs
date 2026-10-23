use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::engine::Progress;
use crate::format::Format;

/// A conversion provider. Backends are stateless and may run concurrently.
pub trait Backend: Send + Sync + 'static {
    /// Short name for logging and debugging.
    fn name(&self) -> &'static str;
    /// Whether this backend can produce `to` from `from` on this machine.
    fn can_convert(&self, from: Format, to: Format) -> bool;
    /// Convert `input` to `to`, writing the result to `output`.
    ///
    /// Implementations must check `ctl.is_cancelled()` periodically, report
    /// progress with `ctl.report`, and leave `output` absent or partial on
    /// error (the engine deletes it). A backend may leave a DIRECTORY at
    /// `output` (e.g. one file per page); the engine then finalizes it as
    /// `<stem> pages`, `<stem> pages 2`, … in the destination directory.
    fn convert(
        &self,
        input: &Path,
        from: Format,
        to: Format,
        output: &Path,
        ctl: &Control,
    ) -> Result<(), Error>;
}

/// Per-job handle handed to backends: cancellation flag + progress sink.
#[derive(Clone, Debug)]
pub struct Control {
    cancelled: Arc<AtomicBool>,
    progress: async_channel::Sender<Progress>,
}

impl Control {
    pub(crate) fn new(
        cancelled: Arc<AtomicBool>,
        progress: async_channel::Sender<Progress>,
    ) -> Self {
        Self {
            cancelled,
            progress,
        }
    }

    /// Whether the job has been cancelled; backends should bail with
    /// [`Error::Cancelled`].
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Relaxed)
    }

    /// Report fractional progress; `0.0`–`1.0`, values outside are clamped.
    pub fn report(&self, fraction: f32) {
        if let Err(error) = self
            .progress
            .try_send(Progress::Fraction(fraction.clamp(0.0, 1.0)))
        {
            log::debug!("progress report dropped: {error}");
        }
    }
}

/// Errors a backend can return. All are fatal for the job.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The conversion pair is not supported by this backend.
    #[error("unsupported conversion")]
    Unsupported,
    /// Filesystem or stream failure.
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    /// The input could not be decoded.
    #[error("decode failed: {0}")]
    Decode(String),
    /// The output could not be encoded.
    #[error("encode failed: {0}")]
    Encode(String),
    /// The job was cancelled.
    #[error("cancelled")]
    Cancelled,
    /// Any other backend failure.
    #[error("{0}")]
    Backend(String),
}
