use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;

use crate::backend::{Backend, Control, Error};
use crate::format::{Format, detect};
use crate::outputs::curated;

/// A single conversion request.
#[derive(Clone, Debug)]
pub struct Job {
    /// File to convert; must exist and be a regular file.
    pub input: PathBuf,
    /// Target format.
    pub to: Format,
    /// Destination directory; defaults to the input's parent.
    pub output_dir: Option<PathBuf>,
}

/// Progress reported on a job's channel. Every job sends exactly one terminal
/// message (`Done`, `Failed`, or `Cancelled`), after which the channel closes.
#[derive(Clone, Debug)]
pub enum Progress {
    /// Fraction of work complete, `0.0`–`1.0`.
    Fraction(f32),
    /// Finished; the produced file.
    Done(PathBuf),
    /// Failed; human-readable reason.
    Failed(String),
    /// The job was cancelled.
    Cancelled,
}

/// Handle to a running job.
pub struct JobHandle {
    /// Stream of [`Progress`] updates; closed after the terminal message.
    pub progress: async_channel::Receiver<Progress>,
    cancel: Arc<AtomicBool>,
    _thread: Option<JoinHandle<()>>,
}

impl JobHandle {
    /// Request cancellation. The job emits [`Progress::Cancelled`] and stops.
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

/// The conversion engine. Cheap to construct; all heavy work happens on
/// per-job threads capped by a counting semaphore.
pub struct Engine {
    backends: Vec<Arc<dyn Backend>>,
    permit_tx: async_channel::Sender<()>,
    permit_rx: async_channel::Receiver<()>,
    temp_seq: std::sync::atomic::AtomicU64,
    fallback_dir: Option<PathBuf>,
}

impl Engine {
    /// Register the built-in backends and probe system capabilities.
    pub fn new() -> Arc<Engine> {
        Self::with_backends(vec![
            Arc::new(crate::image::ImageIoBackend::new()),
            Arc::new(crate::subtitle::SubtitleBackend),
            Arc::new(crate::archive::ArchiveBackend),
            Arc::new(crate::document::TextutilBackend::new()),
            Arc::new(crate::document::MarkdownBackend::new()),
            Arc::new(crate::pdf::PdfBackend),
            Arc::new(crate::typeset::TypesetBackend::new()),
            Arc::new(crate::sheet::SheetBackend),
            Arc::new(crate::epub::EpubBackend::new()),
            Arc::new(crate::slides::PowerPointBackend::new()),
            Arc::new(crate::media::MediaBackend::new()),
        ])
    }

    pub(crate) fn with_backends(backends: Vec<Arc<dyn Backend>>) -> Arc<Engine> {
        let capacity = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(4);
        let (permit_tx, permit_rx) = async_channel::bounded(capacity);
        Arc::new(Engine {
            fallback_dir: std::env::var_os("HOME")
                .map(std::path::PathBuf::from)
                .map(|home| {
                    let downloads = home.join("Downloads");
                    if downloads.is_dir() {
                        downloads
                    } else {
                        let desktop = home.join("Desktop");
                        if desktop.is_dir() { desktop } else { home }
                    }
                }),
            backends,
            permit_tx,
            permit_rx,
            temp_seq: std::sync::atomic::AtomicU64::new(0),
        })
    }

    /// Wheel order for `input`: the curated list intersected with what a
    /// registered backend can do, then any other supported targets. Never
    /// includes `input` itself.
    pub fn outputs_for(&self, input: Format) -> Vec<Format> {
        let mut outputs: Vec<Format> = curated(input)
            .iter()
            .copied()
            .filter(|to| *to != input && self.can_convert(input, *to))
            .collect();
        for &to in Format::ALL {
            if to != input && !outputs.contains(&to) && self.can_convert(input, to) {
                outputs.push(to);
            }
        }
        outputs
    }

    /// Whether any registered backend can convert `from` to `to`.
    pub fn can_convert(&self, from: Format, to: Format) -> bool {
        self.backends.iter().any(|b| b.can_convert(from, to))
    }

    /// Run a job on its own OS thread. Concurrency is capped at
    /// `available_parallelism`; extra jobs wait for a permit.
    pub fn spawn(self: &Arc<Engine>, job: Job) -> JobHandle {
        self.spawn_work(move |engine, ctl| engine.execute(&job, ctl))
    }

    /// Run `work` on its own thread under the engine's concurrency cap,
    /// reporting its result as the job's terminal message.
    pub(crate) fn spawn_work(
        self: &Arc<Engine>,
        work: impl FnOnce(&Engine, &Control) -> Result<PathBuf, Error> + Send + 'static,
    ) -> JobHandle {
        let (tx, rx) = async_channel::unbounded();
        let cancel = Arc::new(AtomicBool::new(false));
        let thread = std::thread::spawn({
            let engine = Arc::clone(self);
            let cancel = Arc::clone(&cancel);
            move || engine.run(work, tx, cancel)
        });
        JobHandle {
            progress: rx,
            cancel,
            _thread: Some(thread),
        }
    }

    fn run(
        &self,
        work: impl FnOnce(&Engine, &Control) -> Result<PathBuf, Error>,
        tx: async_channel::Sender<Progress>,
        cancel: Arc<AtomicBool>,
    ) {
        if let Err(error) = self.permit_tx.send_blocking(()) {
            log::error!("permit channel closed: {error}");
            if let Err(send_error) = tx.send_blocking(Progress::Failed("engine shut down".into())) {
                log::debug!("failure report dropped (handle gone): {send_error}");
            }
            return;
        }
        // backends use AppKit/PDFKit off the main thread: drain their
        // autoreleased objects per job
        let ctl = Control::new(Arc::clone(&cancel), tx.clone());
        let result = catch_unwind(AssertUnwindSafe(|| {
            objc2::rc::autoreleasepool(|_| {
                if ctl.is_cancelled() {
                    return Err(Error::Cancelled);
                }
                work(self, &ctl)
            })
        }));
        if let Err(error) = self.permit_rx.try_recv() {
            log::warn!("permit release failed: {error}");
        }
        let terminal = match result {
            Ok(Ok(path)) => Progress::Done(path),
            Ok(Err(Error::Cancelled)) => Progress::Cancelled,
            Ok(Err(err)) => Progress::Failed(err.to_string()),
            Err(_) => Progress::Failed("backend panicked".to_string()),
        };
        if let Err(error) = tx.send_blocking(terminal) {
            log::debug!("job result dropped (handle gone): {error}");
        }
    }

    fn execute(&self, job: &Job, ctl: &Control) -> Result<PathBuf, Error> {
        let metadata = std::fs::metadata(&job.input).map_err(Error::Io)?;
        if !metadata.is_file() {
            return Err(Error::Backend("input is not a regular file".into()));
        }
        let from = detect(&job.input).ok_or(Error::Unsupported)?;
        let backend = self
            .backends
            .iter()
            .find(|b| b.can_convert(from, job.to))
            .ok_or(Error::Unsupported)?;
        let stem = output_stem(&job.input);
        let ext = job.to.extension();
        let (tmp, dir) =
            self.write_beside(&job.input, job.output_dir.clone(), &stem, ext, ctl, |tmp| {
                backend.convert(&job.input, from, job.to, tmp, ctl)
            })?;
        if tmp.is_dir() {
            let kind = if job.to.category() == crate::format::Category::Spreadsheet {
                "sheets"
            } else {
                "pages"
            };
            finalize_dir(&tmp, &format!("{stem} {kind}"), &dir)
        } else {
            link_unique(&tmp, &stem, ext, &dir)
        }
    }

    /// Run `write` against a fresh temp path in `dir` (default: beside
    /// `input`), retrying once in the fallback directory when the folder is
    /// not writable. Returns the written temp path and the directory it is
    /// in; on error or cancellation the temp path is removed.
    pub(crate) fn write_beside(
        &self,
        input: &Path,
        dir: Option<PathBuf>,
        stem: &str,
        ext: &str,
        ctl: &Control,
        write: impl Fn(&Path) -> Result<(), Error>,
    ) -> Result<(PathBuf, PathBuf), Error> {
        let mut dir = dir
            .or_else(|| input.parent().map(Path::to_path_buf))
            .unwrap_or_else(|| PathBuf::from("."));
        let mut tmp = self.unique_temp_path(stem, ext, &dir);
        let mut result = std::fs::create_dir_all(&dir)
            .map_err(Error::Io)
            .and_then(|()| write(&tmp));
        if let Err(Error::Io(error)) = &result
            && error.kind() == std::io::ErrorKind::PermissionDenied
            && let Some(fallback) = self.fallback_dir()
        {
            remove_path(&tmp);
            if let Err(error) = std::fs::create_dir_all(&fallback) {
                log::warn!("fallback dir unavailable: {error}");
            } else {
                log::info!("output fallback to the downloads folder");
                tmp = self.unique_temp_path(stem, ext, &fallback);
                dir = fallback;
                result = write(&tmp);
            }
        }
        match result {
            Ok(()) if ctl.is_cancelled() => {
                remove_path(&tmp);
                Err(Error::Cancelled)
            }
            Ok(()) => Ok((tmp, dir)),
            Err(err) => {
                remove_path(&tmp);
                Err(err)
            }
        }
    }
}

/// Stem used for output names: `a.tar.gz` → `a`, everything else → file stem.
pub(crate) fn output_stem(input: &Path) -> String {
    let name = input
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("output");
    let stem = [".tar.gz", ".tar.xz", ".tar.bz2"]
        .iter()
        .find_map(|suffix| name.strip_suffix(suffix))
        .unwrap_or_else(|| name.rsplit_once('.').map_or(name, |(s, _)| s));
    if stem.is_empty() { name } else { stem }.to_string()
}

fn output_candidate(stem: &str, ext: &str, dir: &Path, index: u32) -> PathBuf {
    let ext = if ext.is_empty() {
        String::new()
    } else {
        format!(".{ext}")
    };
    let name = if index == 0 {
        format!("{stem}{ext}")
    } else {
        format!("{stem} {}{ext}", index + 1)
    };
    dir.join(name)
}

/// `<stem>.<ext>` beside the input (or in `dir`), with `" 2"`, `" 3"`, …
/// appended when the name is taken.
pub fn unique_output_path(input: &Path, ext: &str, dir: Option<&Path>) -> PathBuf {
    let dir = dir
        .map(Path::to_path_buf)
        .or_else(|| input.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."));
    let stem = output_stem(input);
    for index in 0.. {
        let candidate = output_candidate(&stem, ext, &dir, index);
        if !candidate.exists() {
            return candidate;
        }
    }
    unreachable!()
}

impl Engine {
    /// Directory for outputs when the input's folder is not writable.
    /// Defaults to ~/Downloads, else ~/Desktop, else $HOME. `with_fallback_dir`
    /// overrides it (tests inject a temp dir).
    pub fn fallback_dir(&self) -> Option<PathBuf> {
        self.fallback_dir.clone()
    }

    /// `.<stem>.<ext>.woi-part` in `dir`, made unique across concurrent jobs
    /// by a per-engine sequence number.
    pub(crate) fn unique_temp_path(&self, stem: &str, ext: &str, dir: &Path) -> PathBuf {
        let seq = self.temp_seq.fetch_add(1, Ordering::Relaxed);
        dir.join(format!(".{stem}.{ext}.{seq}.woi-part"))
    }
}

pub(crate) fn remove_path(path: &Path) {
    let result = if path.is_dir() {
        std::fs::remove_dir_all(path)
    } else {
        std::fs::remove_file(path)
    };
    if let Err(error) = result {
        log::warn!("could not remove temp path: {error}");
    }
}

/// A backend may leave a directory at the temp path (multi-page PDF renders,
/// multi-sheet workbooks, extracted archives). Finalize it as `<base>`,
/// `<base> 2`, … with the same no-clobber semantics as files: reserve by
/// `create_dir`, then rename over our own empty placeholder.
pub(crate) fn finalize_dir(tmp: &Path, base: &str, dir: &Path) -> Result<PathBuf, Error> {
    for index in 0.. {
        let name = if index == 0 {
            base.to_string()
        } else {
            format!("{base} {}", index + 1)
        };
        let candidate = dir.join(name);
        match std::fs::create_dir(&candidate) {
            Ok(()) => {
                if let Err(err) = std::fs::rename(tmp, &candidate) {
                    remove_path(&candidate);
                    remove_path(tmp);
                    return Err(Error::Io(err));
                }
                return Ok(candidate);
            }
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(err) => {
                remove_path(tmp);
                return Err(Error::Io(err));
            }
        }
    }
    unreachable!()
}

/// Atomically move `tmp` to a unique final name. `link`+`unlink` gives
/// no-clobber semantics: concurrent jobs racing for the same name each win a
/// different slot.
pub(crate) fn link_unique(tmp: &Path, stem: &str, ext: &str, dir: &Path) -> Result<PathBuf, Error> {
    for index in 0.. {
        let candidate = output_candidate(stem, ext, dir, index);
        match std::fs::hard_link(tmp, &candidate) {
            Ok(()) => {
                std::fs::remove_file(tmp).map_err(Error::Io)?;
                return Ok(candidate);
            }
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(_) => return reserve_and_rename(tmp, stem, ext, dir, index),
        }
    }
    unreachable!()
}

/// Filesystems without hard links (exFAT, SMB): reserve the destination name
/// with an atomic `create_new` placeholder, then rename the temp over it.
fn reserve_and_rename(
    tmp: &Path,
    stem: &str,
    ext: &str,
    dir: &Path,
    start_index: u32,
) -> Result<PathBuf, Error> {
    for index in start_index.. {
        let candidate = output_candidate(stem, ext, dir, index);
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(_) => {
                if let Err(err) = std::fs::rename(tmp, &candidate) {
                    if let Err(error) = std::fs::remove_file(&candidate) {
                        log::warn!("could not remove placeholder: {error}");
                    }
                    if let Err(error) = std::fs::remove_file(tmp) {
                        log::warn!("could not remove temp file: {error}");
                    }
                    return Err(Error::Io(err));
                }
                return Ok(candidate);
            }
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(err) => {
                if let Err(error) = std::fs::remove_file(tmp) {
                    log::warn!("could not remove temp file: {error}");
                }
                return Err(Error::Io(err));
            }
        }
    }
    unreachable!()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;
    use std::time::Duration;

    #[test]
    fn reserve_and_rename_fallback() {
        let dir = tempfile::tempdir().unwrap();
        let tmp = dir.path().join("tmp.bin");
        std::fs::write(&tmp, b"data").unwrap();
        let out = reserve_and_rename(&tmp, "photo", "jpg", dir.path(), 0).unwrap();
        assert_eq!(out, dir.path().join("photo.jpg"));
        assert_eq!(std::fs::read(&out).unwrap(), b"data");
        assert!(!tmp.exists());
        // existing candidate -> next index
        let tmp2 = dir.path().join("tmp2.bin");
        std::fs::write(&tmp2, b"new").unwrap();
        let out = reserve_and_rename(&tmp2, "photo", "jpg", dir.path(), 0).unwrap();
        assert_eq!(out, dir.path().join("photo 2.jpg"));
        assert_eq!(
            std::fs::read(dir.path().join("photo.jpg")).unwrap(),
            b"data"
        );
        assert_eq!(std::fs::read(&out).unwrap(), b"new");
    }

    #[test]
    fn outputs_never_include_the_input_format() {
        let engine = Engine::new();
        for &format in Format::ALL {
            assert!(
                !engine.outputs_for(format).contains(&format),
                "{format:?} offers itself"
            );
        }
    }

    #[test]
    fn unique_output_path_collisions() {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("photo.png");
        std::fs::write(&input, b"x").unwrap();
        assert_eq!(
            unique_output_path(&input, "jpg", None),
            dir.path().join("photo.jpg")
        );
        std::fs::write(dir.path().join("photo.jpg"), b"").unwrap();
        std::fs::write(dir.path().join("photo 2.jpg"), b"").unwrap();
        assert_eq!(
            unique_output_path(&input, "jpg", None),
            dir.path().join("photo 3.jpg")
        );
    }

    #[test]
    fn unique_output_path_dir_override_and_no_extension() {
        let dir = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let input = dir.path().join("LICENSE");
        std::fs::write(&input, b"x").unwrap();
        assert_eq!(
            unique_output_path(&input, "txt", Some(other.path())),
            other.path().join("LICENSE.txt")
        );
    }

    #[test]
    fn output_stem_tar_gz() {
        assert_eq!(output_stem(Path::new("/a/b/x.tar.gz")), "x");
        assert_eq!(output_stem(Path::new("/a/b/x.png")), "x");
    }

    struct WriteBackend;

    impl Backend for WriteBackend {
        fn name(&self) -> &'static str {
            "write-test"
        }

        fn can_convert(&self, from: Format, to: Format) -> bool {
            from == Format::Txt && to == Format::Png
        }

        fn convert(
            &self,
            _input: &Path,
            _from: Format,
            _to: Format,
            output: &Path,
            ctl: &Control,
        ) -> Result<(), Error> {
            ctl.report(0.5);
            std::fs::write(output, b"png-bytes").map_err(Error::Io)
        }
    }

    fn collect(handle: &JobHandle) -> Vec<Progress> {
        let mut events = Vec::new();
        while let Ok(p) = handle.progress.recv_blocking() {
            events.push(p);
        }
        events
    }

    fn terminal(events: &[Progress]) -> &Progress {
        events.last().expect("no progress events")
    }

    #[test]
    fn job_done_emits_exactly_one_terminal() {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("note.txt");
        std::fs::write(&input, b"hi").unwrap();
        let engine = Engine::with_backends(vec![Arc::new(WriteBackend)]);
        let handle = engine.spawn(Job {
            input,
            to: Format::Png,
            output_dir: None,
        });
        let events = collect(&handle);
        assert!(matches!(terminal(&events), Progress::Done(_)));
        if let Progress::Done(path) = terminal(&events) {
            assert_eq!(std::fs::read(path).unwrap(), b"png-bytes");
        }
    }

    struct DirBackend;

    impl Backend for DirBackend {
        fn name(&self) -> &'static str {
            "dir-test"
        }

        fn can_convert(&self, from: Format, to: Format) -> bool {
            from == Format::Txt && to == Format::Png
        }

        fn convert(
            &self,
            _input: &Path,
            _from: Format,
            _to: Format,
            output: &Path,
            ctl: &Control,
        ) -> Result<(), Error> {
            if ctl.is_cancelled() {
                return Err(Error::Cancelled);
            }
            std::fs::create_dir(output).map_err(Error::Io)?;
            std::fs::write(output.join("page 1.png"), b"x").map_err(Error::Io)
        }
    }

    #[test]
    fn directory_output_finalizes_with_pages_suffix_and_no_clobber() {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("doc.txt");
        std::fs::write(&input, b"hi").unwrap();
        let engine = Engine::with_backends(vec![Arc::new(DirBackend)]);
        let first = engine.spawn(Job {
            input: input.clone(),
            to: Format::Png,
            output_dir: None,
        });
        let first_events = collect(&first);
        let second = engine.spawn(Job {
            input,
            to: Format::Png,
            output_dir: None,
        });
        let second_events = collect(&second);
        let Progress::Done(first_path) = terminal(&first_events) else {
            panic!("expected Done");
        };
        let Progress::Done(second_path) = terminal(&second_events) else {
            panic!("expected Done");
        };
        assert_eq!(
            first_path.file_name().unwrap().to_string_lossy(),
            "doc pages"
        );
        assert_eq!(
            second_path.file_name().unwrap().to_string_lossy(),
            "doc pages 2"
        );
        assert!(first_path.join("page 1.png").is_file());
        assert!(second_path.join("page 1.png").is_file());
        // no .woi-part leftovers (files or dirs)
        let leftovers: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .filter_map(|entry| entry.ok())
            .filter(|entry| entry.file_name().to_string_lossy().contains("woi-part"))
            .collect();
        assert!(leftovers.is_empty(), "{leftovers:?}");
    }

    struct SpinBackend;

    impl Backend for SpinBackend {
        fn name(&self) -> &'static str {
            "spin"
        }

        fn can_convert(&self, _from: Format, _to: Format) -> bool {
            true
        }

        fn convert(
            &self,
            _input: &Path,
            _from: Format,
            _to: Format,
            output: &Path,
            ctl: &Control,
        ) -> Result<(), Error> {
            std::fs::write(output, b"partial").map_err(Error::Io)?;
            while !ctl.is_cancelled() {
                std::thread::sleep(Duration::from_millis(1));
            }
            Err(Error::Cancelled)
        }
    }

    #[test]
    fn cancelled_job_cleans_up() {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("note.txt");
        std::fs::write(&input, b"hi").unwrap();
        let engine = Engine::with_backends(vec![Arc::new(SpinBackend)]);
        let handle = engine.spawn(Job {
            input: input.clone(),
            to: Format::Png,
            output_dir: None,
        });
        std::thread::sleep(Duration::from_millis(50));
        handle.cancel();
        let events = collect(&handle);
        assert!(matches!(terminal(&events), Progress::Cancelled));
        let leftovers: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().contains("woi-part"))
            .collect();
        assert!(leftovers.is_empty());
    }

    struct PanicBackend;

    impl Backend for PanicBackend {
        fn name(&self) -> &'static str {
            "panic"
        }

        fn can_convert(&self, _from: Format, _to: Format) -> bool {
            true
        }

        fn convert(
            &self,
            _: &Path,
            _: Format,
            _: Format,
            _: &Path,
            _: &Control,
        ) -> Result<(), Error> {
            panic!("boom");
        }
    }

    #[test]
    fn panicking_backend_reports_failed() {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("note.txt");
        std::fs::write(&input, b"hi").unwrap();
        let engine = Engine::with_backends(vec![Arc::new(PanicBackend)]);
        let handle = engine.spawn(Job {
            input,
            to: Format::Png,
            output_dir: None,
        });
        let events = collect(&handle);
        assert!(matches!(terminal(&events), Progress::Failed(_)));
    }

    #[test]
    fn concurrent_jobs_do_not_clobber() {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("note.txt");
        std::fs::write(&input, b"hi").unwrap();
        let engine = Engine::with_backends(vec![Arc::new(WriteBackend)]);
        let handles: Vec<_> = (0..4)
            .map(|_| {
                engine.spawn(Job {
                    input: input.clone(),
                    to: Format::Png,
                    output_dir: None,
                })
            })
            .collect();
        let mut paths = std::collections::HashSet::new();
        for handle in &handles {
            let events = collect(handle);
            if let Progress::Done(path) = terminal(&events) {
                assert!(paths.insert(path.clone()));
                assert_eq!(std::fs::read(path).unwrap(), b"png-bytes");
            } else {
                panic!("expected Done");
            }
        }
        assert_eq!(paths.len(), 4);
        assert_eq!(std::fs::read(&input).unwrap(), b"hi");
    }

    #[test]
    fn missing_input_fails() {
        let dir = tempfile::tempdir().unwrap();
        let engine = Engine::with_backends(vec![Arc::new(WriteBackend)]);
        let handle = engine.spawn(Job {
            input: dir.path().join("gone.txt"),
            to: Format::Png,
            output_dir: None,
        });
        let events = collect(&handle);
        assert!(matches!(terminal(&events), Progress::Failed(_)));
    }

    struct SlowBackend {
        running: Arc<AtomicUsize>,
        max: Arc<AtomicUsize>,
    }

    impl Backend for SlowBackend {
        fn name(&self) -> &'static str {
            "slow"
        }

        fn can_convert(&self, _from: Format, _to: Format) -> bool {
            true
        }

        fn convert(
            &self,
            _input: &Path,
            _from: Format,
            _to: Format,
            output: &Path,
            _ctl: &Control,
        ) -> Result<(), Error> {
            let n = self.running.fetch_add(1, Ordering::SeqCst) + 1;
            let mut seen = self.max.load(Ordering::SeqCst);
            while n > seen {
                match self
                    .max
                    .compare_exchange(seen, n, Ordering::SeqCst, Ordering::SeqCst)
                {
                    Ok(_) => break,
                    Err(s) => seen = s,
                }
            }
            std::thread::sleep(Duration::from_millis(40));
            self.running.fetch_sub(1, Ordering::SeqCst);
            std::fs::write(output, b"x").map_err(Error::Io)
        }
    }

    #[test]
    fn concurrency_is_capped() {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("note.txt");
        std::fs::write(&input, b"hi").unwrap();
        let capacity = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(4);
        let backend = Arc::new(SlowBackend {
            running: Arc::new(AtomicUsize::new(0)),
            max: Arc::new(AtomicUsize::new(0)),
        });
        let engine = Engine::with_backends(vec![backend.clone()]);
        let handles: Vec<_> = (0..capacity + 2)
            .map(|_| {
                engine.spawn(Job {
                    input: input.clone(),
                    to: Format::Png,
                    output_dir: None,
                })
            })
            .collect();
        for handle in &handles {
            collect(handle);
        }
        assert!(backend.max.load(Ordering::SeqCst) <= capacity);
    }
}
