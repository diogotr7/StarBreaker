//! P4K archive decoders and bounded access to embedded ZIP archives.

pub mod archive;
mod bounded;
pub mod crypto;
pub mod discover;
mod embedded;
pub mod error;
pub mod owned;
pub(crate) mod posread;
pub mod types;
mod v2;
mod zip_footer;

// Host index budget shared by both directory formats. LIVE has about 1.43M entries.
const MAX_HOST_ENTRIES: u64 = 2_000_000;

pub use archive::{DirEntry, P4kArchive, P4kEntry};
pub use discover::{find_p4k, open_p4k};
pub use embedded::EmbeddedZip;
pub use error::P4kError;
pub use owned::MappedP4k;
