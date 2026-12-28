//! An export writes nothing outside the folder the user chose: not for a `..`
//! in a name from the archive, and not through a link inside the folder (WOR-2869).

use super::*;
use starbreaker_3d::{ExportedFile, ExportedFileKind};

const TEXTURE: &str = "Data/Textures/hull.png";

/// A scratch folder with an empty archive, the export folder `out` and a file outside it.
struct Fixture {
    dir: PathBuf,
    out: PathBuf,
    outside: PathBuf,
    p4k: MappedP4k,
}

fn fixture(name: &str) -> Fixture {
    let dir = std::env::temp_dir().join(format!("sb-wor2869-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let out = dir.join("out");
    std::fs::create_dir_all(&out).unwrap();
    let outside = dir.join("outside.png");
    std::fs::write(&outside, b"old").unwrap();
    // An empty ZIP end-of-central-directory record is enough for the mtime lookup.
    let mut eocd = [0; 22];
    eocd[..4].copy_from_slice(b"PK\x05\x06");
    std::fs::write(dir.join("Data.p4k"), eocd).unwrap();
    let p4k = MappedP4k::open(dir.join("Data.p4k")).unwrap();
    Fixture { dir, out, outside, p4k }
}

impl Fixture {
    fn assert_outside_is_untouched(&self) {
        assert_eq!(std::fs::read(&self.outside).unwrap(), b"old");
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn exported(relative_path: &str) -> ExportedFile {
    ExportedFile { relative_path: relative_path.into(), bytes: b"new".to_vec(), kind: ExportedFileKind::TextureAsset }
}

#[test]
fn a_package_file_with_a_parent_folder_in_its_name_is_refused() {
    let f = fixture("package-parent");
    let bad = exported("Data/../../outside.png");
    let session = Mutex::new(HashMap::new());
    assert!(write_decomposed_file(&bad, &f.out, true, None, &f.p4k).is_err());
    assert!(write_decomposed_file(&bad, &f.out, true, Some(&session), &f.p4k).is_err());
    f.assert_outside_is_untouched();
    write_decomposed_file(&exported(TEXTURE), &f.out, true, None, &f.p4k).unwrap();
    assert_eq!(std::fs::read(f.out.join(TEXTURE)).unwrap(), b"new");
}

#[test]
fn an_export_with_one_bad_name_writes_nothing() {
    let f = fixture("nothing");
    let files = [exported(TEXTURE), exported("Data/../../outside.png")];
    assert!(prepare_decomposed_output_root(&f.out, "Ship", &files).is_err());
    assert_eq!(std::fs::read_dir(&f.out).unwrap().count(), 0);
}

#[test]
fn an_archive_entry_with_a_parent_folder_in_its_name_is_refused() {
    let f = fixture("entry-parent");
    assert!(write_p4k_entry(&f.out, r"Data\..\..\outside.png", b"new").is_err());
    f.assert_outside_is_untouched();
    write_p4k_entry(&f.out, r"Data\Textures\hull.png", b"new").unwrap();
    assert_eq!(std::fs::read(f.out.join(TEXTURE)).unwrap(), b"new");
}

#[cfg(unix)]
#[test]
fn an_export_does_not_write_through_a_link() {
    use std::os::unix::fs::symlink;
    let f = fixture("link");
    symlink(&f.outside, f.out.join("file.png")).unwrap();
    symlink(&f.dir, f.out.join("folder")).unwrap();
    for name in ["file.png", "folder/outside.png"] {
        assert!(write_decomposed_file(&exported(name), &f.out, true, None, &f.p4k).is_err(), "{name}");
        assert!(prepare_decomposed_output_root(&f.out, "Ship", &[exported(name)]).is_err(), "{name}");
        assert!(write_p4k_entry(&f.out, name, b"new").is_err(), "{name}");
        f.assert_outside_is_untouched();
    }
}
