//! DataCore database parsing, queries, and export.

pub use starbreaker_common;

pub mod database;
pub mod dcb_builder;
pub mod enums;
pub mod error;
pub mod export;
pub mod reader;
pub mod sink;
pub mod types;
pub mod walker;

pub use database::{Database, OwnedDatabase};
mod load_index;
pub mod loadout;
pub mod loadout_repairs;
pub mod material_variants;
pub mod query;

pub use error::{ExportError, ParseError, QueryError, QueryResultExt};
