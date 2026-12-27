//! A small stored ZIP for synthetic archive tests.

use starbreaker_p4k::MappedP4k;

pub(crate) fn put32(bytes: &mut [u8], offset: usize, v: u32) {
    bytes[offset..offset + 4].copy_from_slice(&v.to_le_bytes());
}
pub(crate) fn put16(bytes: &mut [u8], offset: usize, v: u16) {
    bytes[offset..offset + 2].copy_from_slice(&v.to_le_bytes());
}

pub(crate) struct SyntheticArchive {
    pub(crate) p4k: MappedP4k,
    _file: ScratchFile,
}
struct ScratchFile(std::path::PathBuf);

impl Drop for ScratchFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

pub(crate) fn archive(entries: &[(&str, Vec<u8>)]) -> SyntheticArchive {
    use std::io::Write;
    use std::sync::atomic::{AtomicUsize, Ordering};
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let path = std::env::temp_dir().join(format!(
        "synthetic-p4k-{}-{}.p4k",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let mut bytes = Vec::new();
    let mut central = Vec::new();
    for (name, data) in entries {
        let offset = bytes.len() as u32;
        let crc = crc32fast::hash(data);
        let mut local = vec![0; 30];
        put32(&mut local, 0, 0x04034b50);
        put16(&mut local, 4, 20);
        put32(&mut local, 14, crc);
        put32(&mut local, 18, data.len() as u32);
        put32(&mut local, 22, data.len() as u32);
        put16(&mut local, 26, name.len() as u16);
        bytes.extend(local);
        bytes.extend_from_slice(name.as_bytes());
        bytes.extend(data);
        let mut dir = vec![0; 46];
        put32(&mut dir, 0, 0x02014b50);
        put16(&mut dir, 4, 20);
        put16(&mut dir, 6, 20);
        put32(&mut dir, 16, crc);
        put32(&mut dir, 20, data.len() as u32);
        put32(&mut dir, 24, data.len() as u32);
        put16(&mut dir, 28, name.len() as u16);
        put32(&mut dir, 42, offset);
        central.extend(dir);
        central.extend_from_slice(name.as_bytes());
    }
    let mut end = vec![0; 22];
    put32(&mut end, 0, 0x06054b50);
    put16(&mut end, 8, entries.len() as u16);
    put16(&mut end, 10, entries.len() as u16);
    put32(&mut end, 12, central.len() as u32);
    put32(&mut end, 16, bytes.len() as u32);
    bytes.extend(central);
    bytes.extend(end);
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .unwrap();
    file.write_all(&bytes).unwrap();
    drop(file);
    let p4k = MappedP4k::open(&path).unwrap();
    SyntheticArchive {
        p4k,
        _file: ScratchFile(path),
    }
}
