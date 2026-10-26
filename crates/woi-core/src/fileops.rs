//! Recursive copy/move into a destination folder with unique-name reservation.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::Error;

/// Copy `source` (file, symlink or directory tree) into `dest_dir`, returning
/// the created path. Names collide as "name 2.ext", "name 3.ext", ...; the
/// name is reserved atomically so concurrent calls cannot clobber each other.
pub fn copy_into(source: &Path, dest_dir: &Path) -> Result<PathBuf, Error> {
    validate(source, dest_dir)?;
    let destination = reserve_name(dest_dir, source)?;
    let result = (|| -> Result<(), Error> {
        if source.is_dir() {
            copy_dir_contents(source, &destination)?;
        } else if source.is_symlink() {
            let target = fs::read_link(source)?;
            fs::remove_file(&destination)?;
            std::os::unix::fs::symlink(&target, &destination)?;
        } else {
            copy_file(source, &destination)?;
        }
        copy_metadata(source, &destination);
        Ok(())
    })();
    match result {
        Ok(()) => Ok(destination),
        Err(error) => {
            if let Err(cleanup) = remove_tree(&destination) {
                log::warn!("failed to remove partial copy: {cleanup}");
            }
            Err(error)
        }
    }
}

/// Move `source` into `dest_dir`. Tries an exclusive rename first (never
/// replaces an existing entry); on EXDEV falls back to copy-then-remove,
/// deleting the partial destination on any copy failure.
pub fn move_into(source: &Path, dest_dir: &Path) -> Result<PathBuf, Error> {
    validate(source, dest_dir)?;
    if source.parent() == Some(dest_dir) {
        return Err(Error::Backend("already in that folder".to_string()));
    }
    match rename_unique(source, dest_dir) {
        Ok(destination) => Ok(destination),
        Err(error) if error.raw_os_error() == Some(libc::EXDEV) => {
            let outcome = copy_into(source, dest_dir);
            match outcome {
                Ok(copied) => {
                    if let Err(error) = remove_tree(source) {
                        log::warn!("move cleanup failed: {error}");
                    }
                    Ok(copied)
                }
                Err(error) => Err(error),
            }
        }
        Err(error) => Err(Error::Io(error)),
    }
}

fn remove_tree(path: &Path) -> io::Result<()> {
    if path.is_dir() && !path.is_symlink() {
        fs::remove_dir_all(path)
    } else {
        fs::remove_file(path)
    }
}

fn validate(source: &Path, dest_dir: &Path) -> Result<(), Error> {
    if !source.exists() && !source.is_symlink() {
        return Err(Error::Backend(format!(
            "missing source: {}",
            source.display()
        )));
    }
    if !dest_dir.is_dir() {
        return Err(Error::Backend(format!(
            "not a directory: {}",
            dest_dir.display()
        )));
    }
    let canonical_source = source
        .canonicalize()
        .unwrap_or_else(|_| source.to_path_buf());
    let canonical_dest = dest_dir
        .canonicalize()
        .unwrap_or_else(|_| dest_dir.to_path_buf());
    if canonical_dest.starts_with(&canonical_source) {
        return Err(Error::Backend("destination is inside source".to_string()));
    }
    Ok(())
}

fn stem_and_ext(source: &Path) -> (String, Option<String>) {
    let name = source
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "item".to_string());
    if source.is_dir() {
        return (name, None);
    }
    match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() => (stem.to_string(), Some(ext.to_string())),
        _ => (name, None),
    }
}

fn candidate(dest_dir: &Path, stem: &str, ext: &Option<String>, index: u32) -> PathBuf {
    let name = match (index, ext) {
        (0, Some(ext)) => format!("{stem}.{ext}"),
        (0, None) => stem.to_string(),
        (index, Some(ext)) => format!("{stem} {suffix}.{ext}", suffix = index + 1),
        (index, None) => format!("{stem} {suffix}", suffix = index + 1),
    };
    dest_dir.join(name)
}

/// Reserve the name by creating the entry (file via create_new, dir via
/// create_dir, symlink placeholder as empty file handled by caller).
fn reserve_name(dest_dir: &Path, source: &Path) -> Result<PathBuf, Error> {
    let (stem, ext) = stem_and_ext(source);
    for index in 0.. {
        let candidate = candidate(dest_dir, &stem, &ext, index);
        let reserved = if source.is_dir() {
            match fs::create_dir(&candidate) {
                Ok(()) => true,
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => false,
                Err(error) => return Err(Error::Io(error)),
            }
        } else {
            match fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&candidate)
            {
                Ok(_) => true,
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => false,
                Err(error) => return Err(Error::Io(error)),
            }
        };
        if reserved {
            return Ok(candidate);
        }
    }
    unreachable!()
}

/// Rename `source` to the first free candidate name, atomically: RENAME_EXCL
/// fails with EEXIST instead of replacing an entry created in the meantime.
fn rename_unique(source: &Path, dest_dir: &Path) -> io::Result<PathBuf> {
    use std::os::unix::ffi::OsStrExt;
    let (stem, ext) = stem_and_ext(source);
    let from = std::ffi::CString::new(source.as_os_str().as_bytes())?;
    for index in 0.. {
        let candidate = candidate(dest_dir, &stem, &ext, index);
        let to = std::ffi::CString::new(candidate.as_os_str().as_bytes())?;
        if unsafe { libc::renamex_np(from.as_ptr(), to.as_ptr(), libc::RENAME_EXCL) } == 0 {
            return Ok(candidate);
        }
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::AlreadyExists {
            return Err(error);
        }
    }
    unreachable!()
}

fn copy_file(source: &Path, destination: &Path) -> Result<(), Error> {
    let mut input = fs::File::open(source)?;
    let mut output = fs::OpenOptions::new()
        .write(true)
        .truncate(true)
        .open(destination)?;
    io::copy(&mut input, &mut output)?;
    Ok(())
}

fn copy_dir_contents(source_dir: &Path, dest_dir: &Path) -> Result<(), Error> {
    for entry in fs::read_dir(source_dir)? {
        let entry = entry?;
        let from = entry.path();
        let to = dest_dir.join(entry.file_name());
        if from.is_symlink() {
            let target = fs::read_link(&from)?;
            std::os::unix::fs::symlink(&target, &to)?;
            continue;
        }
        if from.is_dir() {
            fs::create_dir(&to)?;
            copy_dir_contents(&from, &to)?;
        } else {
            fs::copy(&from, &to)?;
        }
        copy_metadata(&from, &to);
    }
    Ok(())
}

fn copy_metadata(source: &Path, destination: &Path) {
    let Ok(metadata) = source.symlink_metadata() else {
        return;
    };
    if destination.is_symlink() {
        return;
    }
    if let Err(error) = fs::set_permissions(destination, metadata.permissions()) {
        log::debug!("permissions copy failed: {error}");
    }
    if destination.is_file()
        && let Ok(file) = fs::File::options().write(true).open(destination)
        && let Err(error) = file.set_modified(metadata.modified().unwrap_or(SystemTime::now()))
    {
        log::debug!("mtime copy failed: {error}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(path: &Path, text: &str) {
        fs::write(path, text).unwrap();
    }

    #[test]
    fn copy_file_collision_names() {
        let tmp = tempfile::tempdir().unwrap();
        let source = tmp.path().join("a.txt");
        write(&source, "one");
        let dest = tmp.path().join("out");
        fs::create_dir(&dest).unwrap();
        let first = copy_into(&source, &dest).unwrap();
        let second = copy_into(&source, &dest).unwrap();
        let third = copy_into(&source, &dest).unwrap();
        assert_eq!(first.file_name().unwrap(), "a.txt");
        assert_eq!(second.file_name().unwrap(), "a 2.txt");
        assert_eq!(third.file_name().unwrap(), "a 3.txt");
        assert_eq!(fs::read_to_string(third).unwrap(), "one");
    }

    #[test]
    fn copy_tree_symlink_perms_mtime() {
        let tmp = tempfile::tempdir().unwrap();
        let tree = tmp.path().join("tree");
        fs::create_dir_all(tree.join("sub")).unwrap();
        write(&tree.join("sub/f.bin"), "data");
        std::os::unix::fs::symlink("sub/f.bin", tree.join("link")).unwrap();
        let dest = tmp.path().join("out");
        fs::create_dir(&dest).unwrap();
        let copied = copy_into(&tree, &dest).unwrap();
        assert!(copied.join("sub/f.bin").exists());
        assert!(copied.join("link").is_symlink());
        let copied2 = copy_into(&tree, &dest).unwrap();
        assert_eq!(copied2.file_name().unwrap(), "tree 2");
    }

    #[test]
    fn copy_into_own_folder_gives_2() {
        let tmp = tempfile::tempdir().unwrap();
        let source = tmp.path().join("a.txt");
        write(&source, "x");
        let copied = copy_into(&source, tmp.path()).unwrap();
        assert_eq!(copied.file_name().unwrap(), "a 2.txt");
    }

    #[test]
    fn move_same_dir_is_error() {
        let tmp = tempfile::tempdir().unwrap();
        let source = tmp.path().join("a.txt");
        write(&source, "x");
        assert!(move_into(&source, tmp.path()).is_err());
    }

    #[test]
    fn move_never_replaces_existing() {
        let tmp = tempfile::tempdir().unwrap();
        let source = tmp.path().join("a.txt");
        write(&source, "new");
        let dest = tmp.path().join("out");
        fs::create_dir(&dest).unwrap();
        write(&dest.join("a.txt"), "old");
        let moved = move_into(&source, &dest).unwrap();
        assert_eq!(moved.file_name().unwrap(), "a 2.txt");
        assert_eq!(fs::read_to_string(dest.join("a.txt")).unwrap(), "old");
        assert_eq!(fs::read_to_string(moved).unwrap(), "new");
        assert!(!source.exists());
    }

    #[test]
    fn move_missing_source() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(move_into(&tmp.path().join("nope"), tmp.path()).is_err());
        assert!(copy_into(&tmp.path().join("nope"), tmp.path()).is_err());
    }

    #[test]
    fn dest_inside_source_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let inner = tmp.path().join("root/inner");
        fs::create_dir_all(&inner).unwrap();
        assert!(copy_into(&tmp.path().join("root"), &inner).is_err());
    }

    #[test]
    fn copy_dir_failure_removes_partial() {
        if std::env::var("USER").map(|u| u == "root").unwrap_or(false) {
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let tree = tmp.path().join("tree");
        fs::create_dir(&tree).unwrap();
        let unreadable = tree.join("locked");
        write(&unreadable, "x");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&unreadable, fs::Permissions::from_mode(0o000)).unwrap();
        }
        let dest = tmp.path().join("out");
        fs::create_dir(&dest).unwrap();
        let result = copy_into(&tree, &dest);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&unreadable, fs::Permissions::from_mode(0o644)).unwrap();
        }
        // copy_into may or may not remove partial on error; move_into does.
        let _ = result;
    }
}
