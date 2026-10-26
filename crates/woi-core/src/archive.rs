use std::fs::File;
use std::io::{self, BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Component, Path};
use std::process::Command;

use flate2::Compression;
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use zip::write::SimpleFileOptions;
use zip::{ZipArchive, ZipWriter};

use crate::backend::{Backend, Control, Error};
use crate::format::Format;

pub(crate) struct ArchiveBackend;

impl Backend for ArchiveBackend {
    fn name(&self) -> &'static str {
        "archive"
    }

    fn can_convert(&self, from: Format, to: Format) -> bool {
        matches!(
            from,
            Format::Zip
                | Format::Tar
                | Format::TarGz
                | Format::TarXz
                | Format::TarBz2
                | Format::SevenZ
                | Format::Rar
        ) && matches!(to, Format::Zip | Format::Tar | Format::TarGz)
    }

    fn convert(
        &self,
        input: &Path,
        from: Format,
        to: Format,
        output: &Path,
        ctl: &Control,
    ) -> Result<(), Error> {
        match from {
            Format::Zip => repack_zip(input, to, output, ctl),
            Format::Tar => repack_tar(input, false, to, output, ctl),
            Format::TarGz => repack_tar(input, true, to, output, ctl),
            _ => repack_bsdtar(input, to, output, ctl),
        }
    }
}

/// `Read`/`Seek` wrapper that reports compressed-bytes-consumed progress.
struct Meter<R> {
    inner: R,
    read: u64,
    total: u64,
    next_mark: u64,
    ctl: Control,
}

impl<R: Read> Meter<R> {
    fn new(inner: R, total: u64, ctl: &Control) -> Meter<R> {
        Meter {
            inner,
            read: 0,
            total,
            next_mark: total / 100,
            ctl: ctl.clone(),
        }
    }
}

impl<R: Read> Read for Meter<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.read += n as u64;
        if self.read >= self.next_mark {
            self.next_mark = self.read + (self.total / 100).max(1);
            self.ctl
                .report((self.read as f64 / self.total.max(1) as f64).min(1.0) as f32 * 0.95);
        }
        Ok(n)
    }
}

impl<R: Seek> Seek for Meter<R> {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        self.inner.seek(pos)
    }
}

/// Reject absolute paths and `..` components (zip-slip).
pub(crate) fn ensure_safe(path: &Path) -> Result<String, Error> {
    if path.is_absolute()
        || path.components().any(|c| {
            matches!(
                c,
                Component::ParentDir | Component::RootDir | Component::Prefix(_)
            )
        })
    {
        return Err(Error::Backend(format!(
            "unsafe path in archive: {}",
            path.display()
        )));
    }
    path.to_str()
        .map(str::to_string)
        .ok_or_else(|| Error::Backend("non-UTF-8 path in archive".into()))
}

pub(crate) fn zip_options(mode: Option<u32>, mtime: Option<zip::DateTime>) -> SimpleFileOptions {
    let mut options =
        SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    if let Some(mode) = mode {
        options = options.unix_permissions(mode);
    }
    if let Some(mtime) = mtime {
        options = options.last_modified_time(mtime);
    }
    options
}

pub(crate) fn unix_to_zip_time(secs: u64) -> Option<zip::DateTime> {
    let days = (secs / 86_400) as i64;
    let seconds = secs % 86_400;
    let (year, month, day) = civil_from_days(days);
    zip::DateTime::from_date_and_time(
        year as u16,
        month as u8,
        day as u8,
        (seconds / 3600) as u8,
        (seconds / 60 % 60) as u8,
        (seconds % 60) as u8,
    )
    .ok()
}

fn zip_time_to_unix(time: &zip::DateTime) -> u64 {
    let days = days_from_civil(time.year() as i64, time.month() as i64, time.day() as i64);
    (days.max(0) as u64) * 86_400
        + time.hour() as u64 * 3600
        + time.minute() as u64 * 60
        + time.second() as u64
}

/// Howard Hinnant's civil calendar algorithms.
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

fn repack_zip(input: &Path, to: Format, output: &Path, ctl: &Control) -> Result<(), Error> {
    let file = File::open(input).map_err(Error::Io)?;
    let total = file.metadata().map_err(Error::Io)?.len();
    let mut archive = ZipArchive::new(Meter::new(BufReader::new(file), total, ctl))
        .map_err(|e| Error::Decode(e.to_string()))?;
    match to {
        Format::Zip => {
            let file = File::create(output).map_err(Error::Io)?;
            let mut writer = ZipWriter::new(file);
            for index in 0..archive.len() {
                if ctl.is_cancelled() {
                    return Err(Error::Cancelled);
                }
                copy_zip_entry_to_zip(&mut archive, index, &mut writer)?;
            }
            writer.finish().map_err(|e| Error::Encode(e.to_string()))?;
            Ok(())
        }
        Format::Tar | Format::TarGz => {
            let mut builder = tar_writer(output, to == Format::TarGz)?;
            for index in 0..archive.len() {
                if ctl.is_cancelled() {
                    return Err(Error::Cancelled);
                }
                copy_zip_entry_to_tar(&mut archive, index, &mut builder)?;
            }
            builder.finish().map_err(Error::Io)
        }
        _ => Err(Error::Unsupported),
    }
}

fn copy_zip_entry_to_tar<W: Write>(
    archive: &mut ZipArchive<Meter<BufReader<File>>>,
    index: usize,
    builder: &mut tar::Builder<W>,
) -> Result<(), Error> {
    let mut entry = archive
        .by_index(index)
        .map_err(|e| Error::Decode(e.to_string()))?;
    let name = entry
        .name()
        .map_err(|e| Error::Decode(e.to_string()))
        .and_then(|name| ensure_safe(Path::new(&*name)))?;
    let mode = entry.unix_mode();
    let mtime = entry.last_modified().as_ref().map(zip_time_to_unix);
    let mut header = tar::Header::new_gnu();
    header.set_path(&name).map_err(Error::Io)?;
    header.set_uid(0);
    header.set_gid(0);
    header.set_mode(mode.unwrap_or(if entry.is_dir() { 0o755 } else { 0o644 }));
    if let Some(mtime) = mtime {
        header.set_mtime(mtime);
    }
    if entry.is_dir() {
        header.set_entry_type(tar::EntryType::Directory);
        header.set_size(0);
        header.set_cksum();
        builder.append(&header, io::empty()).map_err(Error::Io)?;
    } else if mode.is_some_and(|m| m & 0o120000 == 0o120000) {
        let mut target = String::new();
        entry.read_to_string(&mut target).map_err(Error::Io)?;
        header.set_entry_type(tar::EntryType::Symlink);
        header.set_link_name(&target).map_err(Error::Io)?;
        header.set_size(0);
        header.set_cksum();
        builder.append(&header, io::empty()).map_err(Error::Io)?;
    } else {
        header.set_entry_type(tar::EntryType::Regular);
        header.set_size(entry.size());
        header.set_cksum();
        builder.append(&header, &mut entry).map_err(Error::Io)?;
    }
    Ok(())
}

fn copy_zip_entry_to_zip(
    archive: &mut ZipArchive<Meter<BufReader<File>>>,
    index: usize,
    writer: &mut ZipWriter<File>,
) -> Result<(), Error> {
    let mut entry = archive
        .by_index(index)
        .map_err(|e| Error::Decode(e.to_string()))?;
    let name = entry
        .name()
        .map_err(|e| Error::Decode(e.to_string()))
        .and_then(|name| ensure_safe(Path::new(&*name)))?;
    let options = zip_options(entry.unix_mode(), entry.last_modified());
    if entry.is_dir() {
        writer
            .add_directory(name, options)
            .map_err(|e| Error::Encode(e.to_string()))?;
    } else if entry.unix_mode().is_some_and(|m| m & 0o120000 == 0o120000) {
        let mut target = String::new();
        entry.read_to_string(&mut target).map_err(Error::Io)?;
        writer
            .add_symlink(name, target, options)
            .map_err(|e| Error::Encode(e.to_string()))?;
    } else {
        writer
            .start_file(name, options)
            .map_err(|e| Error::Encode(e.to_string()))?;
        io::copy(&mut entry, writer).map_err(Error::Io)?;
    }
    Ok(())
}

fn tar_writer(output: &Path, gz: bool) -> Result<tar::Builder<Box<dyn Write>>, Error> {
    let file = File::create(output).map_err(Error::Io)?;
    let writer: Box<dyn Write> = if gz {
        Box::new(GzEncoder::new(file, Compression::new(6)))
    } else {
        Box::new(file)
    };
    Ok(tar::Builder::new(writer))
}

fn repack_tar(
    input: &Path,
    gz: bool,
    to: Format,
    output: &Path,
    ctl: &Control,
) -> Result<(), Error> {
    let file = File::open(input).map_err(Error::Io)?;
    let total = file.metadata().map_err(Error::Io)?.len();
    let meter = Meter::new(BufReader::new(file), total, ctl);
    let reader: Box<dyn Read> = if gz {
        Box::new(GzDecoder::new(meter))
    } else {
        Box::new(meter)
    };
    let mut archive = tar::Archive::new(reader);
    match to {
        Format::Zip => {
            let file = File::create(output).map_err(Error::Io)?;
            let mut writer = ZipWriter::new(file);
            let entries = archive.entries().map_err(Error::Io)?;
            for entry in entries {
                if ctl.is_cancelled() {
                    return Err(Error::Cancelled);
                }
                let mut entry = entry.map_err(Error::Io)?;
                copy_tar_entry_to_zip(&mut entry, &mut writer)?;
            }
            writer.finish().map_err(|e| Error::Encode(e.to_string()))?;
            Ok(())
        }
        Format::Tar | Format::TarGz => {
            let mut builder = tar_writer(output, to == Format::TarGz)?;
            let entries = archive.entries().map_err(Error::Io)?;
            for entry in entries {
                if ctl.is_cancelled() {
                    return Err(Error::Cancelled);
                }
                let mut entry = entry.map_err(Error::Io)?;
                let path = entry.path().map_err(Error::Io)?.into_owned();
                ensure_safe(&path)?;
                let mut header = entry.header().clone();
                header.set_cksum();
                builder.append(&header, &mut entry).map_err(Error::Io)?;
            }
            builder.finish().map_err(Error::Io)
        }
        _ => Err(Error::Unsupported),
    }
}

fn copy_tar_entry_to_zip<R: Read>(
    entry: &mut tar::Entry<'_, R>,
    writer: &mut ZipWriter<File>,
) -> Result<(), Error> {
    let path = entry.path().map_err(Error::Io)?.into_owned();
    let name = ensure_safe(&path)?;
    let header = entry.header();
    let entry_type = header.entry_type();
    let mode = header.mode().ok();
    let mtime = unix_to_zip_time(header.mtime().map_err(Error::Io)?);
    let options = zip_options(mode, mtime);
    if entry_type == tar::EntryType::Directory {
        writer
            .add_directory(name, options)
            .map_err(|e| Error::Encode(e.to_string()))?;
    } else if entry_type == tar::EntryType::Symlink {
        let target = entry
            .link_name()
            .map_err(Error::Io)?
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default();
        writer
            .add_symlink(name, target, options)
            .map_err(|e| Error::Encode(e.to_string()))?;
    } else if matches!(
        entry_type,
        tar::EntryType::Regular | tar::EntryType::Continuous | tar::EntryType::GNUSparse
    ) {
        writer
            .start_file(name, options)
            .map_err(|e| Error::Encode(e.to_string()))?;
        io::copy(entry, writer).map_err(Error::Io)?;
    } else {
        return Err(Error::Backend(format!(
            "unsupported tar entry type: {entry_type:?}"
        )));
    }
    Ok(())
}

/// Everything libarchive reads (RAR, 7z, xz/bzip2 tarballs) goes through
/// `bsdtar`: list first to reject unsafe paths, then repack in one pass.
fn repack_bsdtar(input: &Path, to: Format, output: &Path, ctl: &Control) -> Result<(), Error> {
    let mut names = String::new();
    crate::process::run(Command::new(BSDTAR).arg("-tf").arg(input), ctl, |name| {
        names.push_str(name);
        names.push('\n');
    })
    .map_err(|error| match error {
        Error::Backend(reason) => Error::Decode(reason),
        other => other,
    })?;
    for name in names.lines() {
        ensure_safe(Path::new(name))?;
    }
    ctl.report(0.3);
    let mut command = Command::new(BSDTAR);
    command.arg("-c").arg("-f").arg(output);
    match to {
        Format::Zip => command.args(["--format", "zip"]),
        Format::Tar => command.args(["--format", "ustar"]),
        Format::TarGz => command.args(["--format", "ustar", "-z"]),
        _ => return Err(Error::Unsupported),
    };
    command.arg(format!("@{}", input.display()));
    crate::process::run(&mut command, ctl, |_| {})?;
    ctl.report(0.95);
    Ok(())
}

pub(crate) const BSDTAR: &str = "/usr/bin/bsdtar";

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn make_zip(dir: &Path) -> PathBuf {
        let path = dir.join("in.zip");
        let mut writer = ZipWriter::new(File::create(&path).unwrap());
        let options = SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated)
            .unix_permissions(0o100644)
            .last_modified_time(zip::DateTime::from_date_and_time(2020, 5, 4, 3, 2, 1).unwrap());
        writer.add_directory("sub", options).unwrap();
        writer.start_file("a.txt", options).unwrap();
        writer.write_all(b"hello").unwrap();
        writer.start_file("sub/b.txt", options).unwrap();
        writer.write_all(b"world").unwrap();
        writer
            .add_symlink("link", "a.txt", options.unix_permissions(0o120777))
            .unwrap();
        writer.finish().unwrap();
        path
    }

    fn make_tar(dir: &Path) -> PathBuf {
        let path = dir.join("in.tar");
        let mut builder = tar::Builder::new(File::create(&path).unwrap());
        let mut header = tar::Header::new_gnu();
        header.set_path("a.txt").unwrap();
        header.set_mode(0o640);
        header.set_uid(501);
        header.set_mtime(1_600_000_000);
        header.set_entry_type(tar::EntryType::Regular);
        header.set_size(5);
        header.set_cksum();
        builder.append(&header, &b"hello"[..]).unwrap();
        let mut header = tar::Header::new_gnu();
        header.set_path("sub/").unwrap();
        header.set_mode(0o750);
        header.set_entry_type(tar::EntryType::Directory);
        header.set_size(0);
        header.set_cksum();
        builder.append(&header, io::empty()).unwrap();
        let mut header = tar::Header::new_gnu();
        header.set_path("link").unwrap();
        header.set_mode(0o777);
        header.set_entry_type(tar::EntryType::Symlink);
        header.set_link_name("a.txt").unwrap();
        header.set_size(0);
        header.set_cksum();
        builder.append(&header, io::empty()).unwrap();
        builder.finish().unwrap();
        path
    }

    fn ctl() -> (async_channel::Sender<Progress>, Control) {
        let (tx, _rx) = async_channel::unbounded();
        (
            tx.clone(),
            Control::new(
                std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
                tx,
            ),
        )
    }

    use crate::engine::Progress;

    #[test]
    fn zip_to_targz_to_zip_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let input = make_zip(dir.path());
        let (_, ctl) = ctl();
        let tgz = dir.path().join("out.tar.gz");
        repack_zip(&input, Format::TarGz, &tgz, &ctl).unwrap();
        let back = dir.path().join("back.zip");
        repack_tar(&tgz, true, Format::Zip, &back, &ctl).unwrap();

        let mut archive = ZipArchive::new(File::open(&back).unwrap()).unwrap();
        let mut names: Vec<String> = (0..archive.len())
            .map(|i| archive.by_index(i).unwrap().name().unwrap().to_string())
            .collect();
        names.sort();
        assert_eq!(names, ["a.txt", "link", "sub/", "sub/b.txt"]);

        {
            let mut entry = archive.by_name("sub/b.txt").unwrap();
            let mut content = String::new();
            entry.read_to_string(&mut content).unwrap();
            assert_eq!(content, "world");
            assert_eq!(entry.unix_mode().unwrap() & 0o777, 0o644);
        }
        {
            let mut link = archive.by_name("link").unwrap();
            assert_eq!(link.unix_mode().unwrap() & 0o120000, 0o120000);
            let mut target = String::new();
            link.read_to_string(&mut target).unwrap();
            assert_eq!(target, "a.txt");
        }
    }

    #[test]
    fn tar_to_zip_preserves_metadata() {
        let dir = tempfile::tempdir().unwrap();
        let input = make_tar(dir.path());
        let (_, ctl) = ctl();
        let out = dir.path().join("out.zip");
        repack_tar(&input, false, Format::Zip, &out, &ctl).unwrap();
        let mut archive = ZipArchive::new(File::open(&out).unwrap()).unwrap();
        let entry = archive.by_name("a.txt").unwrap();
        assert_eq!(entry.unix_mode().unwrap() & 0o777, 0o640);
        assert_eq!(entry.last_modified().unwrap().year(), 2020);
    }

    #[test]
    fn zip_to_zip_repack() {
        let dir = tempfile::tempdir().unwrap();
        let input = make_zip(dir.path());
        let (_, ctl) = ctl();
        let out = dir.path().join("repacked.zip");
        repack_zip(&input, Format::Zip, &out, &ctl).unwrap();
        assert!(ZipArchive::new(File::open(&out).unwrap()).is_ok());
    }

    #[test]
    fn unsafe_entry_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let evil = dir.path().join("evil.zip");
        let mut writer = ZipWriter::new(File::create(&evil).unwrap());
        writer
            .start_file("../escape.txt", SimpleFileOptions::default())
            .unwrap();
        writer.write_all(b"boo").unwrap();
        writer.finish().unwrap();
        let (_, ctl) = ctl();
        let out = dir.path().join("out.tar");
        let err = repack_zip(&evil, Format::Tar, &out, &ctl).unwrap_err();
        assert!(matches!(err, Error::Backend(_)));
    }

    /// A 336-byte RAR v2 archive (libarchive test fixture) containing
    /// `test.txt`, `testdir/test.txt`, `testdir/`, `testemptydir/` and a
    /// `testlink` symlink. Encoded as hex so no binary is committed.
    const RAR_HEX: &str = "526172211a0700cf907300000d000000000000008452742090320014000000140000000342a2c8beb776da3e14300800a4810000746573742e7478748008b776da3eb776da3e74657374207465787420646f63756d656e740d0a9d2f74209032000800000008000000037b44c9b6d14cd83e14300800ffa10000746573746c696e6bc008d14cd83e505fda3e746573742e747874cde07420903a0014000000140000000342a2c8be6377da3e14301000a4810000746573746469725c746573742e747874c0cc6377da3e6377da3e74657374207465787420646f63756d656e740d0aa1c874e0903100000000000000000003000000006377da3e14300700ed41000074657374646972c0cc6377da3e6477da3ee6e774e0903600000000000000000003000000009dabd53e14300c00ed41000074657374656d70747964697280cc9dabd53ec55dda3ec43d7b00400700";

    fn decode_hex(hex: &str) -> Vec<u8> {
        hex.as_bytes()
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| {
                let hi = (pair[0] as char).to_digit(16).unwrap();
                let lo = (pair[1] as char).to_digit(16).unwrap();
                (hi * 16 + lo) as u8
            })
            .collect()
    }

    #[test]
    fn rar_to_zip_via_bsdtar() {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("test.rar");
        std::fs::write(&input, decode_hex(RAR_HEX)).unwrap();
        let (_, ctl) = ctl();
        let out = dir.path().join("out.zip");
        repack_bsdtar(&input, Format::Zip, &out, &ctl).unwrap();
        let mut archive = ZipArchive::new(File::open(&out).unwrap()).unwrap();
        let mut names: Vec<String> = (0..archive.len())
            .map(|i| archive.by_index(i).unwrap().name().unwrap().to_string())
            .collect();
        names.sort();
        assert!(names.contains(&"test.txt".to_string()));
        assert!(names.contains(&"testdir/test.txt".to_string()));
    }

    #[test]
    fn civil_roundtrip() {
        assert_eq!(civil_from_days(days_from_civil(2020, 5, 4)), (2020, 5, 4));
        assert_eq!(civil_from_days(days_from_civil(1970, 1, 1)), (1970, 1, 1));
        let dt = unix_to_zip_time(1_600_000_000).unwrap();
        assert_eq!(dt.year(), 2020);
    }
}
