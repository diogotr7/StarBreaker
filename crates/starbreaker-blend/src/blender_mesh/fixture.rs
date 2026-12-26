//! Reader of `tests/data/blender_bmesh.txt`, the values that
//! `tests/data/blender_bmesh_fixture.py` has read out of Blender (tests only).

/// One mesh of the fixture: its lines as (key, values), in file order.
pub(crate) struct Case {
    pub(crate) name: String,
    lines: Vec<(String, Vec<String>)>,
}

/// All cases of a kind. Panics when the file is missing or has none.
pub(crate) fn cases(kind: &str) -> Vec<Case> {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/blender_bmesh.txt");
    let text = std::fs::read_to_string(path)
        .unwrap_or_else(|error| panic!("{path}: {error}; write it with tests/data/blender_bmesh_fixture.py"));
    let mut out: Vec<(String, Case)> = Vec::new();
    for line in text.lines() {
        let mut words = line.split(' ').map(str::to_string);
        let key = words.next().expect("a key");
        if key == "case" {
            let kind = words.next().expect("a kind");
            out.push((kind, Case { name: words.next().expect("a name"), lines: Vec::new() }));
        } else {
            out.last_mut().expect("a case line first").1.lines.push((key, words.collect()));
        }
    }
    let found: Vec<Case> = out.into_iter().filter(|(k, _)| k == kind).map(|(_, case)| case).collect();
    assert!(!found.is_empty(), "{path}: no case of kind {kind}");
    found
}

fn groups_of<T: Copy, const N: usize>(values: &[T]) -> Vec<[T; N]> {
    assert_eq!(values.len() % N, 0);
    values.chunks_exact(N).map(|chunk| std::array::from_fn(|i| chunk[i])).collect()
}

impl Case {
    pub(crate) fn words(&self, key: &str) -> &[String] {
        let line = self.lines.iter().find(|(k, _)| k == key);
        &line.unwrap_or_else(|| panic!("case {}: no {key}", self.name)).1
    }

    /// The values of every line with this key.
    pub(crate) fn all(&self, key: &str) -> impl Iterator<Item = &[String]> {
        self.lines.iter().filter(move |(k, _)| k == key).map(|(_, values)| values.as_slice())
    }

    pub(crate) fn has(&self, key: &str) -> bool {
        self.lines.iter().any(|(k, _)| k == key)
    }

    pub(crate) fn ints<T: std::str::FromStr>(&self, key: &str) -> Vec<T> {
        self.words(key).iter().map(|word| word.parse().ok().expect("an integer")).collect()
    }

    pub(crate) fn int_rows<T: std::str::FromStr + Copy, const N: usize>(&self, key: &str) -> Vec<[T; N]> {
        groups_of(&self.ints(key))
    }

    pub(crate) fn floats(&self, key: &str) -> Vec<f32> {
        parse_floats(self.words(key))
    }

    pub(crate) fn rows<const N: usize>(&self, key: &str) -> Vec<[f32; N]> {
        groups_of(&self.floats(key))
    }

    /// Compare floats by their bits; the message names the first row that differs.
    pub(crate) fn assert_rows<const N: usize>(&self, key: &str, found: &[[f32; N]]) {
        let wanted = self.rows::<N>(key);
        assert_eq!(found.len(), wanted.len(), "case {} {key}: number of rows", self.name);
        let differs = |(a, b): (&[f32; N], &[f32; N])| a.map(f32::to_bits) != b.map(f32::to_bits);
        let count = found.iter().zip(&wanted).filter(|&(a, b)| differs((a, b))).count();
        if let Some(i) = found.iter().zip(&wanted).position(differs) {
            panic!(
                "case {} {key}: {count} of {} rows differ, first row {i}: found {:?}, Blender {:?}",
                self.name,
                wanted.len(),
                found[i],
                wanted[i]
            );
        }
    }

    /// Compare anything else, with the case and key in the message.
    pub(crate) fn assert_same<T: PartialEq + std::fmt::Debug>(&self, key: &str, found: &[T], wanted: &[T]) {
        assert_eq!(found.len(), wanted.len(), "case {} {key}: number of values", self.name);
        if let Some(i) = (0..found.len()).find(|&i| found[i] != wanted[i]) {
            panic!("case {} {key}: value {i}: found {:?}, Blender {:?}", self.name, found[i], wanted[i]);
        }
    }
}

pub(crate) fn parse_floats(words: &[String]) -> Vec<f32> {
    words.iter().map(|word| f32::from_bits(u32::from_str_radix(word, 16).expect("8 hex digits"))).collect()
}
