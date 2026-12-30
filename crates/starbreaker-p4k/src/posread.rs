//! Platform-specific positional read helpers that don't mutate the file cursor.
//!
//! Lets multiple threads read from a single `File` handle concurrently and
//! cuts one syscall per random read (no separate seek).

use std::fs::File;
use std::io;

/// Read exactly `buf.len()` bytes from `file` starting at absolute byte
/// offset `offset`. Loops until the buffer is full or returns
/// `UnexpectedEof`.
#[cfg(windows)]
pub fn pread_exact(file: &File, buf: &mut [u8], offset: u64) -> io::Result<()> {
    use std::os::windows::fs::FileExt;
    let mut total = 0;
    while total < buf.len() {
        let n = file.seek_read(&mut buf[total..], offset + total as u64)?;
        if n == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        total += n;
    }
    Ok(())
}

/// Read exactly `buf.len()` bytes from `file` starting at absolute byte
/// offset `offset`.
#[cfg(unix)]
pub fn pread_exact(file: &File, buf: &mut [u8], offset: u64) -> io::Result<()> {
    use std::os::unix::fs::FileExt;
    file.read_exact_at(buf, offset)
}

/// Bytes that can be read at an offset through a shared reference.
pub(crate) trait ReadAt: Send + Sync {
    fn read_at_exact(&self, buf: &mut [u8], offset: u64) -> io::Result<()>;
}

impl ReadAt for File {
    fn read_at_exact(&self, buf: &mut [u8], offset: u64) -> io::Result<()> {
        pread_exact(self, buf, offset)
    }
}

impl ReadAt for Vec<u8> {
    fn read_at_exact(&self, buf: &mut [u8], offset: u64) -> io::Result<()> {
        let source = usize::try_from(offset)
            .ok()
            .and_then(|start| self.get(start..start.checked_add(buf.len())?))
            .ok_or(io::ErrorKind::UnexpectedEof)?;
        buf.copy_from_slice(source);
        Ok(())
    }
}
