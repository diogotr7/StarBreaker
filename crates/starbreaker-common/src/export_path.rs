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

#[cfg(test)]
mod tests {
    use super::*;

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
