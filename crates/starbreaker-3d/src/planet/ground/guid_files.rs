//! The JSON files of the planet tools that other files name by a GUID: [`files_by_guid`].

use std::collections::HashMap;

use rayon::prelude::*;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use starbreaker_p4k::MappedP4k;

use crate::Error;
use crate::planet::planet_error;

#[derive(Deserialize)]
struct Named<T> {
    #[serde(rename = "GUID")]
    guid: String,
    #[serde(flatten)]
    content: T,
}

/// The content of each file with its P4k path, by GUID.
pub(in crate::planet) struct GuidFiles<'a, T> {
    extension: &'static str,
    files: HashMap<String, (&'a str, T)>,
}

/// Reads every file below `directory` that ends in `extension`. Both are in lower case.
pub(in crate::planet) fn files_by_guid<'a, T: DeserializeOwned + Send>(p4k: &'a MappedP4k, directory: &str, extension: &'static str) -> Result<GuidFiles<'a, T>, Error> {
    let entries: Vec<_> = p4k.entries().iter()
        .filter(|entry| {
            let name = entry.name.to_ascii_lowercase();
            name.starts_with(directory) && name.ends_with(extension)
        })
        .collect();
    let files = entries.into_par_iter()
        .map(|entry| {
            let text = p4k.read(entry).map_err(|error| planet_error(&entry.name, error))?;
            let file: Named<T> = serde_json::from_slice(&text).map_err(|error| planet_error(&entry.name, error))?;
            Ok((file.guid.to_ascii_lowercase(), (entry.name.as_str(), file.content)))
        })
        .collect::<Result<_, Error>>()?;
    Ok(GuidFiles { extension, files })
}

impl<T> GuidFiles<'_, T> {
    /// The path and the content of the file with `guid`. `file` names it as its `what`.
    pub(in crate::planet) fn get(&self, guid: &str, file: &str, what: &str) -> Result<(&str, &T), Error> {
        self.files.get(&guid.to_ascii_lowercase())
            .map(|(path, content)| (*path, content))
            .ok_or_else(|| planet_error(file, format!("no {} file has the GUID {guid} of a {what}", self.extension)))
    }
}
