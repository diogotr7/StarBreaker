//! Names of the style tags on BuildingBlocks nodes.
//!
//! [`StyleTagNames`] answers "what is the name of this tag?" for one screen.
//! Nearly all tags point to the tag database, a tree of about 18,000 tags, and
//! the IR compiler asks for the tags of each node and of all its parents. So
//! the tree is read once into a table from tag ID to name. A tag that points
//! somewhere else is fetched as a record of its own.

use std::collections::HashMap;

use super::resolve_record;
use crate::pipeline::CanvasFetcher;

/// Tag ID to tag name. A tag without a `tagName` has an entry with no name.
type NameTable = HashMap<String, Option<String>>;

/// The tag names of one screen, read from the tag database on first use.
pub(crate) struct StyleTagNames<'a> {
    canvas_fetcher: Option<&'a dyn CanvasFetcher>,
    /// One table for each tag database path.
    tables: HashMap<String, NameTable>,
}

impl<'a> StyleTagNames<'a> {
    pub(crate) fn new(canvas_fetcher: Option<&'a dyn CanvasFetcher>) -> Self {
        Self { canvas_fetcher, tables: HashMap::new() }
    }

    /// The name of the tag `tag_uuid`, or `None` when it is unknown.
    ///
    /// A `record_path` into the tag database is answered from the table. For
    /// any other tag, the record is fetched by path, by name and by ID.
    pub(crate) fn name(&mut self, record_path: &str, record_name: &str, tag_uuid: &str) -> Option<String> {
        let path = record_path.trim();
        if !path.to_ascii_lowercase().contains("tagdatabase") {
            let record = resolve_record(self.canvas_fetcher, &[path, record_name, tag_uuid])?;
            return tag_name(record.get("_RecordValue_")?);
        }
        if !self.tables.contains_key(path) {
            let table = read_tag_database(self.canvas_fetcher?, path);
            self.tables.insert(path.to_owned(), table);
        }
        self.tables[path].get(tag_uuid).cloned().flatten()
    }
}

/// Read the whole tag database at `path`. Empty when there is no such record.
fn read_tag_database(canvas_fetcher: &dyn CanvasFetcher, path: &str) -> NameTable {
    let mut table = NameTable::new();
    if let Ok(database) = canvas_fetcher.fetch_canvas_by_path_shared(path) {
        add_tags(database.get("_RecordValue_").and_then(|value| value.get("tags")), &mut table);
    }
    table
}

/// Add `tags` and all tags below them, in tree order: the first tag with an ID wins.
fn add_tags(tags: Option<&serde_json::Value>, table: &mut NameTable) {
    for tag in tags.and_then(|value| value.as_array()).into_iter().flatten() {
        if let Some(id) = tag.get("_RecordId_").and_then(|value| value.as_str()) {
            table.entry(id.to_owned()).or_insert_with(|| tag_name(tag));
        }
        add_tags(tag.get("children"), table);
    }
}

fn tag_name(tag: &serde_json::Value) -> Option<String> {
    tag.get("tagName").and_then(|value| value.as_str()).map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use serde_json::{json, Value};

    use super::*;
    use crate::UiError;

    const DATABASE_PATH: &str = "libs/foundry/records/tagdatabase/tagdatabase.tagdatabase.json";

    /// Serves the tag database by path and one tag record by ID, and counts the database reads.
    struct Fetcher {
        database: Value,
        database_reads: Cell<usize>,
    }

    impl CanvasFetcher for Fetcher {
        fn fetch_canvas_json(&self, guid: &str) -> Result<Value, UiError> {
            match guid {
                "own-record" => Ok(json!({"_RecordValue_": {"tagName": "OwnRecord"}})),
                _ => Err(UiError::RenderError(format!("missing guid: {guid}"))),
            }
        }

        fn fetch_canvas_by_path(&self, path: &str) -> Result<Value, UiError> {
            self.database_reads.set(self.database_reads.get() + 1);
            match path {
                DATABASE_PATH => Ok(self.database.clone()),
                _ => Err(UiError::RenderError(format!("missing path: {path}"))),
            }
        }
    }

    fn fetcher() -> Fetcher {
        let database = json!({"_RecordValue_": {"tags": [
            {"_RecordId_": "top", "tagName": "Top", "children": [
                {"_RecordId_": "middle", "tagName": "Middle", "children": [
                    {"_RecordId_": "deep", "tagName": "Deep"},
                    {"_RecordId_": "twice", "tagName": "DeepFirst"},
                    {"_RecordId_": "nameless-first"}
                ]},
                {"tagName": "NoId", "children": [{"_RecordId_": "below-no-id", "tagName": "BelowNoId"}]}
            ]},
            {"_RecordId_": "twice", "tagName": "TopSecond"},
            {"_RecordId_": "nameless-first", "tagName": "TooLate"}
        ]}});
        Fetcher { database, database_reads: Cell::new(0) }
    }

    /// The rule the table must keep: walk the tree from the start to the first tag with the ID.
    fn walk<'a>(tags: Option<&'a Value>, id: &str) -> Option<&'a Value> {
        tags?.as_array()?.iter().find_map(|tag| {
            if tag.get("_RecordId_").and_then(Value::as_str) == Some(id) {
                return Some(tag);
            }
            walk(tag.get("children"), id)
        })
    }

    #[test]
    fn the_table_gives_the_same_names_as_a_walk_of_the_tree() {
        let fetcher = fetcher();
        let mut names = StyleTagNames::new(Some(&fetcher));
        for (id, expected) in [
            ("top", Some("Top")),
            ("deep", Some("Deep")),
            ("below-no-id", Some("BelowNoId")),
            ("twice", Some("DeepFirst")),
            ("nameless-first", None),
            ("unknown", None),
        ] {
            let walked = walk(fetcher.database["_RecordValue_"].get("tags"), id).and_then(tag_name);
            assert_eq!(walked.as_deref(), expected, "walk: {id}");
            assert_eq!(names.name(DATABASE_PATH, "", id).as_deref(), expected, "table: {id}");
        }
        assert_eq!(fetcher.database_reads.get(), 1, "the database is read once");
    }

    #[test]
    fn a_missing_tag_database_gives_no_name() {
        let fetcher = fetcher();
        let mut names = StyleTagNames::new(Some(&fetcher));
        assert_eq!(names.name("libs/other/tagdatabase.json", "", "top"), None);
        assert_eq!(StyleTagNames::new(None).name(DATABASE_PATH, "", "top"), None);
    }

    #[test]
    fn a_tag_outside_the_tag_database_is_fetched_as_a_record() {
        let fetcher = fetcher();
        let mut names = StyleTagNames::new(Some(&fetcher));
        assert_eq!(names.name("", "Tag.own-record", "own-record").as_deref(), Some("OwnRecord"));
        assert_eq!(names.name("", "Tag.top", "top"), None);
    }
}
