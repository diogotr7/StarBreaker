//! Resolves export paths beneath a caller-selected directory without following descendant links.

use std::fs::{self, Metadata};
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};

/// Check the export's portable, slash-separated path representation.
pub fn validate(relative: &str) -> io::Result<()> {
    if relative.split('/').any(|part| {
        part.is_empty()
            || part.ends_with(['.', ' '])
            || part.chars().any(|ch| ch.is_control() || "\\:*?\"<>|".contains(ch))
            || windows_device_name(part)
    }) {
        return Err(io::Error::new(ErrorKind::InvalidInput, format!("invalid export path {relative:?}")));
    }
    Ok(())
}

fn windows_device_name(part: &str) -> bool {
    let stem = part.split('.').next().unwrap().trim_end().to_ascii_uppercase();
    matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || stem.strip_prefix("COM").or_else(|| stem.strip_prefix("LPT")).is_some_and(|suffix| {
            matches!(suffix, "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³")
        })
}

fn is_link(metadata: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // FILE_ATTRIBUTE_REPARSE_POINT includes junctions.
        metadata.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        metadata.is_symlink()
    }
}

pub fn file_exists(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if !is_link(&metadata) && metadata.is_file() => Ok(true),
        Ok(_) => Err(unexpected_type(path, "regular file")),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

fn unexpected_type(path: &Path, expected: &str) -> io::Error {
    io::Error::new(ErrorKind::InvalidInput, format!("expected a {expected} at {}", path.display()))
}

/// Resolve a directory below a trusted root, optionally creating missing components.
pub fn directory(root: &Path, relative: &str, create: bool) -> io::Result<PathBuf> {
    validate(relative)?;
    let mut path = root.to_path_buf();
    for part in relative.split('/') {
        path.push(part);
        if create {
            match fs::create_dir(&path) {
                Ok(()) => continue,
                Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error),
            }
        }
        match fs::symlink_metadata(&path) {
            Ok(metadata) if !is_link(&metadata) && metadata.is_dir() => {}
            Err(error) if !create && error.kind() == ErrorKind::NotFound => {}
            Err(error) => return Err(error),
            Ok(_) => return Err(unexpected_type(&path, "directory")),
        }
    }
    Ok(path)
}

/// Resolve a file without following links below the root.
pub fn file(root: &Path, relative: &str, create_parents: bool) -> io::Result<PathBuf> {
    validate(relative)?;
    let path = match relative.rsplit_once('/') {
        Some((parent, name)) => directory(root, parent, create_parents)?.join(name),
        None => root.join(relative),
    };
    file_exists(&path)?;
    Ok(path)
}

/// Write a file below the root, which is made if missing, without following links below it.
pub fn write(root: &Path, relative: &str, bytes: &[u8]) -> io::Result<()> {
    fs::create_dir_all(root)?;
    fs::write(file(root, relative, true)?, bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn write_stays_below_the_root() {
        let dir = std::env::temp_dir().join(format!("sb-export-path-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let root = dir.join("out");
        write(&root, "Data/a.txt", b"inside").unwrap();
        assert_eq!(fs::read(root.join("Data/a.txt")).unwrap(), b"inside");
        assert!(write(&root, "../outside.txt", b"new").is_err());
        assert!(write(&root, "Data/../../outside.txt", b"new").is_err());
        assert!(!dir.join("outside.txt").exists());
        #[cfg(unix)]
        {
            let target = dir.join("target");
            fs::create_dir(&target).unwrap();
            fs::write(target.join("a.txt"), b"old").unwrap();
            std::os::unix::fs::symlink(&target, root.join("folder")).unwrap();
            std::os::unix::fs::symlink(target.join("a.txt"), root.join("file.txt")).unwrap();
            assert!(write(&root, "folder/a.txt", b"new").is_err());
            assert!(write(&root, "file.txt", b"new").is_err());
            assert_eq!(fs::read(target.join("a.txt")).unwrap(), b"old");
        }
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn requires_unambiguous_relative_paths() {
        for path in ["/Data/a.png", "Data/../a.png", "Data/./a.png", "Data//a.png",
                     "Data/a.png.", "Data/a.png ", "Data/test:stream", "Data/aux.png",
                     r"Data\a.png"] {
            assert!(validate(path).is_err(), "{path}");
        }
        validate("Data/Engine/ship texture.png").unwrap();
    }
}
