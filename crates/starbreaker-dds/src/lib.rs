//! DDS parsing, decoding (8-bit and half-float RGBA in `float`), split reassembly, and package serialization.
pub mod alpha;
mod array;
pub mod dds_file;
pub mod decode;
pub mod error;
pub mod float;
mod selected;
pub mod sibling;
pub mod types;

// Re-exports for convenience.
pub use alpha::{AlphaMipFormat, AlphaMipLayout};
pub use dds_file::{DdsFile, resolve_format};
pub use error::DdsError;
pub use selected::SelectedDds;
pub use sibling::{FsSiblingReader, ReadSibling};
pub use types::{DdsHeader, DdsHeaderDxt10, DdsPixelFormat, DxgiFormat};

pub mod package;
