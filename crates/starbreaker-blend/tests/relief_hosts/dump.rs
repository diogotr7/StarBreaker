//! Reads the files of `tests/data/relief_hosts_fixture.py`: the input of the pass of the old add-on
//! and what it did.
//!
//! The records of the text, in order (`#` comes before a name for people):
//!
//! - `pass <objects>`: a new pass.
//! - `mesh <number> <offsets>`, then `a <domain> <type> <array> <name>` and `groups <counts> <groups>
//!   <weights>` of that mesh. `<array>` is `offset:bytes` in the .bin file.
//! - `object <mesh> <matrix, by rows> <lift> <lift group> <takes decals> <items> <added slots> <slots>`.
//! - `round <object> <cuts> <face:others:band>...`, `over <object> <face:object:triangle>...`,
//!   `hidden <object> <face>...`, `clear <object> <face:slot>...`, `refused <decal:host>...`,
//!   `after <object> <slots>` (behind the records of its mesh, `mesh after<object>`).
//! - `map <width> <height> <array>`, `material <host> <light> <relief> <cover> <map>`, `bound <faces>`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::Arc;

use starbreaker_blend::blender_bmesh::{Layer, MeshArrays};
use starbreaker_blend::relief_hosts::{Across, AlphaMap, Cover, CutRound, LightKind, Material, Mesh, Object, Slot, Variant};

/// One recorded pass.
#[derive(Default)]
pub struct Pass {
    pub names: Vec<String>,
    pub objects: Vec<Object>,
    pub materials: Vec<Material>,
    pub refused: BTreeSet<(u32, u32)>,
    pub maps: Vec<Option<Arc<AlphaMap>>>,
    pub rounds: Vec<CutRound>,
    pub over: BTreeMap<u32, BTreeMap<u32, (u32, u32)>>,
    pub hidden: BTreeMap<u32, BTreeSet<u32>>,
    pub clear: BTreeMap<u32, BTreeMap<u32, u32>>,
    pub after: BTreeMap<u32, (Mesh, Vec<Slot>)>,
    pub bound: usize,
}

struct Bin(Vec<u8>);

impl Bin {
    fn bytes(&self, place: &str) -> &[u8] {
        let (at, len) = place.split_once(':').unwrap();
        let at: usize = at.parse().unwrap();
        &self.0[at..at + len.parse::<usize>().unwrap()]
    }

    fn numbers<const N: usize, T: Copy + Default>(&self, place: &str, read: fn([u8; N]) -> T) -> Vec<T> {
        self.bytes(place).chunks_exact(N).map(|bytes| read(bytes.try_into().unwrap())).collect()
    }

    fn rows<const N: usize, const W: usize, T: Copy + Default>(&self, place: &str, read: fn([u8; N]) -> T) -> Vec<[T; W]> {
        self.numbers(place, read).chunks_exact(W).map(|row| row.try_into().ok().unwrap()).collect()
    }
}

fn slot(word: &str) -> Slot {
    let end = word.find(|c: char| !c.is_ascii_digit()).unwrap_or(word.len());
    let Ok(number) = word[..end].parse() else { return Slot::Empty };
    let variant = match &word[end..] {
        "" => return Slot::Material(number),
        "c" => Variant::Clear,
        "v" => Variant::Other,
        host => Variant::Host(host[1..].parse().unwrap()),
    };
    Slot::Variant { decal: number, variant }
}

fn list(word: &str) -> Vec<u32> {
    if word == "-" { Vec::new() } else { word.split(',').map(|n| n.parse().unwrap()).collect() }
}

fn floats(word: &str) -> Vec<f32> {
    (0..word.len() / 8).map(|i| f32::from_bits(u32::from_str_radix(&word[8 * i..8 * i + 8], 16).unwrap())).collect()
}

/// `a:b` or `a:b:c` as numbers.
fn numbers<const N: usize>(word: &str) -> [u32; N] {
    let numbers: Vec<u32> = word.split(':').map(|n| n.parse().unwrap()).collect();
    numbers.try_into().unwrap()
}

fn add_attribute(mesh: &mut Mesh, bin: &Bin, domain: &str, kind: &str, place: &str, name: &str) {
    let arrays = &mut mesh.arrays;
    let flags = || bin.bytes(place).iter().map(|&byte| byte != 0).collect::<Vec<bool>>();
    match name {
        "position" => arrays.positions = bin.rows(place, f32::from_le_bytes),
        ".edge_verts" => arrays.edges = bin.rows(place, u32::from_le_bytes),
        ".corner_vert" => arrays.corner_verts = bin.numbers(place, u32::from_le_bytes),
        ".corner_edge" => arrays.corner_edges = bin.numbers(place, u32::from_le_bytes),
        "material_index" => arrays.material_index = bin.numbers(place, i32::from_le_bytes),
        "sharp_face" => arrays.sharp_face = flags(),
        "sharp_edge" => arrays.sharp_edge = flags(),
        "uv_seam" => arrays.uv_seam = flags(),
        _ => {
            let layer = match kind {
                "f1" => Layer::Float(bin.numbers(place, f32::from_le_bytes)),
                "f2" => Layer::Float2(bin.rows(place, f32::from_le_bytes)),
                "f3" => Layer::Float3(bin.rows(place, f32::from_le_bytes)),
                "f4" => Layer::FloatColor(bin.rows(place, f32::from_le_bytes)),
                "b4" => Layer::ByteColor(bin.rows(place, u8::from_le_bytes)),
                "s2" => Layer::Short2(bin.rows(place, i16::from_le_bytes)),
                "i1" => Layer::Int(bin.numbers(place, i32::from_le_bytes)),
                "t1" => Layer::Bool(flags()),
                _ => panic!("attribute {name} of type {kind}"),
            };
            let layers = match domain {
                "v" => {
                    mesh.vert_names.push(name.to_string());
                    &mut arrays.vert_layers
                }
                "c" => {
                    mesh.corner_names.push(name.to_string());
                    &mut arrays.corner_layers
                }
                "e" => &mut arrays.edge_layers,
                _ => &mut arrays.face_layers,
            };
            layers.push(layer);
        }
    }
}

/// The passes of `<path>.txt` and `<path>.bin`.
pub fn read(path: &Path) -> Vec<Pass> {
    let with = |extension: &str| {
        let file = path.with_file_name(format!("{}.{extension}", path.file_name().unwrap().to_str().unwrap()));
        std::fs::read(&file).unwrap_or_else(|error| panic!("{}: {error}", file.display()))
    };
    let (text, bin) = (String::from_utf8(with("txt")).unwrap(), Bin(with("bin")));
    let mut passes: Vec<Pass> = Vec::new();
    let mut meshes: BTreeMap<String, Arc<Mesh>> = BTreeMap::new();
    let mut lines = text.lines().peekable();
    while let Some(line) = lines.next() {
        let (words, name) = line.split_once(" # ").unwrap_or((line, ""));
        let words: Vec<&str> = words.split(' ').collect();
        if words[0] == "pass" {
            passes.push(Pass::default());
            meshes.clear();
            continue;
        }
        let pass = passes.last_mut().unwrap();
        let pairs = || words[1..].iter().filter(|word| !word.is_empty());
        match words[0] {
            "mesh" => {
                let mut mesh = Mesh::default();
                mesh.arrays.face_offsets = bin.numbers(words[2], i32::from_le_bytes);
                while let Some(line) = lines.next_if(|line| line.starts_with("a ") || line.starts_with("groups ")) {
                    let words: Vec<&str> = line.splitn(5, ' ').collect();
                    if words[0] == "a" {
                        add_attribute(&mut mesh, &bin, words[1], words[2], words[3], words[4]);
                        continue;
                    }
                    let (numbers, weights) = (bin.numbers(words[2], u32::from_le_bytes), bin.numbers(words[3], f32::from_le_bytes));
                    let mut all = numbers.into_iter().zip(weights);
                    let counts = bin.numbers(words[1], u32::from_le_bytes);
                    mesh.arrays.vertex_groups =
                        Some(counts.into_iter().map(|count| all.by_ref().take(count as usize).collect()).collect());
                }
                meshes.insert(words[1].to_string(), Arc::new(mesh));
            }
            "object" => {
                let rows = floats(words[2]);
                pass.names.push(name.to_string());
                pass.objects.push(Object {
                    mesh: meshes[words[1]].clone(),
                    matrix: std::array::from_fn(|column| std::array::from_fn(|row| rows[4 * row + column])),
                    is_drawn: true,
                    takes_decals: words[5] == "1",
                    decal_lift: floats(words[3])[0],
                    lift_group: words[4].parse().ok(),
                    items: list(words[6]),
                    added_slots: list(words[7]),
                    slots: words[8..].iter().filter(|word| !word.is_empty()).map(|word| slot(word)).collect(),
                });
            }
            "after" => {
                let object: u32 = words[1].parse().unwrap();
                let mesh = Arc::unwrap_or_clone(meshes.remove(&format!("after{object}")).unwrap());
                pass.after.insert(object, (mesh, words[2..].iter().filter(|word| !word.is_empty()).map(|word| slot(word)).collect()));
            }
            "round" => pass.rounds.push(CutRound {
                object: words[1].parse().unwrap(),
                cuts: words[2].parse().unwrap(),
                across: words[3..]
                    .iter()
                    .map(|word| {
                        let [face, others, band]: [&str; 3] = word.split(':').collect::<Vec<_>>().try_into().unwrap();
                        let band = f64::from_bits(u64::from_str_radix(band, 16).unwrap());
                        (face.parse().unwrap(), Across { others: list(others).into_iter().collect(), band })
                    })
                    .collect(),
            }),
            "over" => {
                let faces = words[2..].iter().map(|word| numbers(word)).map(|[face, object, triangle]| (face, (object, triangle)));
                pass.over.insert(words[1].parse().unwrap(), faces.collect());
            }
            "hidden" => {
                pass.hidden.insert(words[1].parse().unwrap(), words[2..].iter().map(|word| word.parse().unwrap()).collect());
            }
            "clear" => {
                let faces = words[2..].iter().map(|word| numbers(word)).map(|[face, slot]| (face, slot));
                pass.clear.insert(words[1].parse().unwrap(), faces.collect());
            }
            "refused" => pass.refused = pairs().map(|word| numbers(word)).map(|[decal, host]| (decal, host)).collect(),
            "map" => {
                let alpha = (words[3] != "-").then(|| bin.numbers(words[3], f32::from_le_bytes));
                pass.maps.push(AlphaMap::new(words[1].parse().unwrap(), words[2].parse().unwrap(), alpha).map(Arc::new));
            }
            "material" => pass.materials.push(Material {
                is_host: words[1] == "1",
                light: match words[2] {
                    "o" => Some(LightKind::Opaque),
                    "b" => Some(LightKind::Blended),
                    _ => None,
                },
                is_relief: words[3] == "1",
                cover: match words[4] {
                    "l" => Some(Cover::Light),
                    "m" => Some(Cover::Marking),
                    "d" => Some(Cover::Decal { glows: false }),
                    "g" => Some(Cover::Decal { glows: true }),
                    _ => None,
                },
                // `?`: a map that the pass did not read, so it is not in the file.
                alpha_map: if words[5] == "-" { None } else { Some(words[5].parse().unwrap_or(u32::MAX)) },
            }),
            "bound" => pass.bound = words[1].parse().unwrap(),
            other => panic!("a record {other:?}"),
        }
    }
    passes
}

/// The arrays with a value for each face and edge, also where Blender has no attribute.
pub fn filled(arrays: &MeshArrays) -> MeshArrays {
    let mut out = arrays.clone();
    let faces = out.face_offsets.len() - 1;
    out.material_index.resize(faces, 0);
    out.sharp_face.resize(faces, false);
    out.sharp_edge.resize(out.edges.len(), false);
    out.uv_seam.resize(out.edges.len(), false);
    out
}
