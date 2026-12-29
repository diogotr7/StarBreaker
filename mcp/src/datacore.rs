//! DataCore database that owns the bytes it was parsed from.
//!
//! [`Database`] borrows its input. [`OwnedDatabase`] keeps the two together, so
//! the bytes are freed when the last `Arc<OwnedDatabase>` is dropped. Requests
//! that still hold one keep working after the server switches archives.

use std::sync::Arc;

use starbreaker_datacore::{database::Database, error::ParseError};

pub(crate) struct OwnedDatabase {
    // Declared before `bytes`, so it is dropped first. The lifetime is really
    // that of `bytes`: never hand this out as `'static`, only through `db()`.
    db: Database<'static>,
    bytes: Vec<u8>,
}

impl OwnedDatabase {
    /// Parse `bytes` and take ownership of them. Rejected bytes are freed.
    pub(crate) fn parse(bytes: Vec<u8>) -> Result<Arc<Self>, ParseError> {
        // SAFETY: the slice points to the heap buffer of `bytes`, which does not
        // move when the `Vec` moves. `bytes` is private and never changed, and it
        // lives as long as `db`. `db()` limits every borrow to that of `self`.
        let borrowed: &'static [u8] =
            unsafe { std::slice::from_raw_parts(bytes.as_ptr(), bytes.len()) };
        let db = Database::from_bytes(borrowed)?;
        Ok(Arc::new(Self { db, bytes }))
    }

    /// The database, borrowed for no longer than `self`.
    pub(crate) fn db(&self) -> &Database<'_> {
        &self.db
    }

    pub(crate) fn bytes(&self) -> &[u8] {
        &self.bytes
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use starbreaker_datacore::types::StringId2;

    #[test]
    fn database_reads_its_own_bytes_until_the_last_owner_drops() {
        // A version 8 header with no records, then string table 2.
        let names = b"name\0";
        let mut bytes = vec![0; 120];
        bytes[4..8].copy_from_slice(&8u32.to_le_bytes());
        bytes[116..120].copy_from_slice(&(names.len() as u32).to_le_bytes());
        bytes.extend_from_slice(names);

        let active = OwnedDatabase::parse(bytes).unwrap();
        let request = Arc::clone(&active);
        let freed = Arc::downgrade(&active);
        drop(active);
        assert_eq!(request.db().resolve_string2(StringId2(0)), "name");
        drop(request);
        assert!(freed.upgrade().is_none());
    }

    #[test]
    fn invalid_bytes_are_rejected() {
        assert!(OwnedDatabase::parse(vec![0; 16]).is_err());
    }
}
