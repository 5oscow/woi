//! Child processes for tool-backed conversions: cancellable, with stdout
//! lines streamed to a callback (progress parsing) and stderr captured for
//! error messages.

use std::io::{BufRead, BufReader, Read};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::Duration;

use crate::backend::{Control, Error};

const POLL: Duration = Duration::from_millis(15);

/// Run `command` to completion, killing it if the job is cancelled. Each
/// stdout line is passed to `on_line` as it arrives. Returns the captured
/// stderr; a non-zero exit becomes `Error::Backend` naming the tool and its
/// first stderr line.
pub(crate) fn run(
    command: &mut Command,
    ctl: &Control,
    mut on_line: impl FnMut(&str),
) -> Result<String, Error> {
    let tool = Path::new(command.get_program())
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(Error::Io)?;
    let stderr = child.stderr.take();
    let stderr_reader = thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut pipe) = stderr {
            pipe.read_to_end(&mut buf).ok();
        }
        String::from_utf8_lossy(&buf).into_owned()
    });
    let (line_tx, line_rx) = mpsc::channel::<String>();
    let stdout = child.stdout.take();
    let stdout_reader = thread::spawn(move || {
        let Some(pipe) = stdout else { return };
        for line in BufReader::new(pipe).lines() {
            let Ok(line) = line else { break };
            if line_tx.send(line).is_err() {
                break;
            }
        }
    });
    loop {
        match line_rx.recv_timeout(POLL) {
            Ok(line) => on_line(&line),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => thread::sleep(POLL),
        }
        if ctl.is_cancelled() {
            child.kill().ok();
            child.wait().ok();
            return Err(Error::Cancelled);
        }
        if let Some(status) = child.try_wait().map_err(Error::Io)? {
            stdout_reader.join().ok();
            for line in line_rx.try_iter() {
                on_line(&line);
            }
            let stderr = stderr_reader.join().unwrap_or_default();
            if status.success() {
                return Ok(stderr);
            }
            let reason = stderr
                .lines()
                .map(str::trim)
                .find(|line| !line.is_empty())
                .unwrap_or("failed");
            return Err(Error::Backend(format!("{tool}: {reason}")));
        }
    }
}

/// Some tools pick the container from the output extension, but the engine's
/// temp path ends in `.woi-part`. Run `write` on a sibling path ending in
/// `ext`, then move the result onto `output`.
pub(crate) fn staged(
    output: &Path,
    ext: &str,
    write: impl FnOnce(&Path) -> Result<(), Error>,
) -> Result<(), Error> {
    let staged = output.with_extension(ext);
    let result = write(&staged).and_then(|()| std::fs::rename(&staged, output).map_err(Error::Io));
    if result.is_err() {
        std::fs::remove_file(&staged).ok();
    }
    result
}
