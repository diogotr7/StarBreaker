//! Opens every CryXmlB document of a `Data.p4k` with the reader: loose files, files inside
//! nested archives (`.socpak`, `.pak`) and chunks of chunk files. Prints how many opened, each
//! refused one with its error, the deepest and the largest tree (the limits `MAX_DEPTH` and
//! `MAX_ITEMS` of `starbreaker_cryxml` rest on them) and the time that `from_bytes` took next to the time to read the entries.
//!
//! Usage: `cargo run -p starbreaker-3d --example cryxml_census -- <Data.p4k>`
use rayon::prelude::*;
use starbreaker_chunks::ChunkFile;
use starbreaker_cryxml::{CryXml, from_bytes, is_cryxmlb};
use starbreaker_p4k::{MappedP4k, P4kArchive};
use std::time::{Duration, Instant};

/// Sounds, videos and mesh data: with the textures most of the bytes of the archive. A run that
/// skipped only textures and `.wem` found the same documents (30 Dec 2026).
const NO_XML: [&str; 8] = [".wem", ".bnk", ".usm", ".bk2", ".cgfm", ".cgam", ".skinm", ".chrm"];

#[derive(Default)]
struct Census {
    opened: usize,
    bytes: usize,
    nodes: usize,
    refused: Vec<String>,
    unread: Vec<String>,
    deepest: (usize, String),
    /// The most nodes and attributes that a walk visits.
    largest: (usize, String),
    parse: Duration,
    read: Duration,
}

impl Census {
    fn merge(mut self, other: Self) -> Self {
        self.opened += other.opened;
        self.bytes += other.bytes;
        self.nodes += other.nodes;
        self.refused.extend(other.refused);
        self.unread.extend(other.unread);
        self.deepest = self.deepest.max(other.deepest);
        self.largest = self.largest.max(other.largest);
        self.parse += other.parse;
        self.read += other.read;
        self
    }

    fn visit(&mut self, name: &str, data: &[u8]) {
        if is_cryxmlb(data) {
            let start = Instant::now();
            let parsed = from_bytes(data);
            self.parse += start.elapsed();
            match parsed {
                Ok(xml) => {
                    let (depth, nodes, items) = measure(&xml);
                    self.opened += 1;
                    self.bytes += data.len();
                    self.nodes += nodes;
                    if items > self.largest.0 {
                        self.largest = (items, name.to_owned());
                    }
                    if depth > self.deepest.0 {
                        self.deepest = (depth, name.to_owned());
                    }
                }
                Err(error) => self.refused.push(format!("{name}: {error}")),
            }
        } else if data.starts_with(b"CrCh") || data.starts_with(b"#ivo") {
            match ChunkFile::from_bytes(data) {
                Ok(ChunkFile::CrCh(file)) => {
                    for chunk in file.chunks() {
                        self.visit_chunk(&format!("{name}#{}", chunk.id), file.chunk_data(chunk));
                    }
                }
                Ok(ChunkFile::Ivo(file)) => {
                    for chunk in file.chunks() {
                        self.visit_chunk(&format!("{name}#{:#x}", chunk.chunk_type), file.chunk_data(chunk));
                    }
                }
                Err(error) => self.unread.push(format!("{name}: {error}")),
            }
        } else if name.ends_with(".socpak") || name.ends_with(".pak") {
            match P4kArchive::from_bytes(data) {
                Ok(archive) => {
                    for entry in archive.entries() {
                        let name = format!("{name}|{}", entry.name);
                        match archive.read(entry) {
                            Ok(data) => self.visit(&name, &data),
                            Err(error) => self.unread.push(format!("{name}: {error}")),
                        }
                    }
                }
                Err(error) => self.unread.push(format!("{name}: {error}")),
            }
        }
    }

    fn visit_chunk(&mut self, name: &str, data: &[u8]) {
        if is_cryxmlb(data) {
            self.visit(name, data);
        }
    }
}

/// The depth (a lone root is 1), the nodes and the nodes plus attributes of the whole tree.
fn measure(xml: &CryXml) -> (usize, usize, usize) {
    let (mut depth, mut nodes, mut items) = (0, 0, 0);
    let mut level = vec![xml.root()];
    while !level.is_empty() {
        depth += 1;
        nodes += level.len();
        items += level.iter().map(|node| 1 + usize::from(node.attribute_count)).sum::<usize>();
        level = level.into_iter().flat_map(|node| xml.node_children(node)).collect();
    }
    (depth, nodes, items)
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let path = std::env::args().nth(1).ok_or("usage: cryxml_census <Data.p4k>")?;
    let p4k = MappedP4k::open(&path)?;
    let census = p4k
        .entries()
        .par_iter()
        .filter(|entry| {
            let name = entry.name.to_ascii_lowercase();
            entry.uncompressed_size > 0 && !name.contains(".dds") && !NO_XML.iter().any(|end| name.ends_with(end))
        })
        .fold(Census::default, |mut census, entry| {
            let start = Instant::now();
            let data = p4k.read(entry);
            census.read += start.elapsed();
            match data {
                Ok(data) => census.visit(&entry.name.to_ascii_lowercase(), &data),
                Err(error) => census.unread.push(format!("{}: {error}", entry.name)),
            }
            census
        })
        .reduce(Census::default, Census::merge);

    println!("opened {} documents, {} bytes, {} nodes", census.opened, census.bytes, census.nodes);
    println!("deepest tree: {} levels, {}", census.deepest.0, census.deepest.1);
    println!("largest tree: {} nodes and attributes, {}", census.largest.0, census.largest.1);
    println!("from_bytes {:?}, reading the entries {:?} (sum over all threads)", census.parse, census.read);
    println!("not readable as an entry, archive or chunk file: {}", census.unread.len());
    census.unread.iter().take(20).for_each(|line| println!("  {line}"));
    println!("refused {}", census.refused.len());
    census.refused.iter().for_each(|line| println!("  {line}"));
    if census.refused.is_empty() { Ok(()) } else { Err("a document was refused".into()) }
}
