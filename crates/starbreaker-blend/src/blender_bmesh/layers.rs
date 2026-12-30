//! Attribute layers of a BMesh domain and how Blender copies and mixes them
//! (`customdata.cc`: `CustomData_bmesh_copy_block`, `CustomData_bmesh_interp`).
//!
//! A layer holds one value per element slot. [`Layer`] is the typed value array, also
//! in the arrays that go in and out; [`Layers`] is all layers of one domain with the
//! vertex groups. A [`Layer::Short2`] value is never mixed: a new corner keeps the value
//! that it was copied from.

/// The values of one attribute, one per element of its domain.
#[derive(Debug, Clone, PartialEq)]
pub enum Layer {
    /// `FLOAT`.
    Float(Vec<f32>),
    /// `FLOAT2`, a UV map.
    Float2(Vec<[f32; 2]>),
    /// `FLOAT_VECTOR`.
    Float3(Vec<[f32; 3]>),
    /// `FLOAT_COLOR`.
    FloatColor(Vec<[f32; 4]>),
    /// `BYTE_COLOR`, the stored bytes.
    ByteColor(Vec<[u8; 4]>),
    /// `INT16_2D`, the custom normals.
    Short2(Vec<[i16; 2]>),
    /// `INT`.
    Int(Vec<i32>),
    /// `BOOLEAN`.
    Bool(Vec<bool>),
}

/// Run `$body` with `$values` bound to the array of any kind of layer.
macro_rules! each_kind {
    ($layer:expr, $values:ident => $body:expr) => {
        match $layer {
            Layer::Float($values) => $body,
            Layer::Float2($values) => $body,
            Layer::Float3($values) => $body,
            Layer::FloatColor($values) => $body,
            Layer::ByteColor($values) => $body,
            Layer::Short2($values) => $body,
            Layer::Int($values) => $body,
            Layer::Bool($values) => $body,
        }
    };
}

/// Weighted sum per component, in source order from zero.
fn mix<const N: usize>(values: impl Iterator<Item = [f32; N]>, weights: &[f32]) -> [f32; N] {
    let mut sum = [0.0f32; N];
    for (value, &weight) in values.zip(weights) {
        for (s, v) in sum.iter_mut().zip(value) {
            *s += v * weight;
        }
    }
    sum
}

/// `round_fl_to_uchar_clamp`: the cast saturates as Blender's branches do.
fn round_to_byte(value: f32) -> u8 {
    (value + 0.5).floor() as u8
}

impl Layer {
    /// Number of values.
    pub fn len(&self) -> usize {
        each_kind!(self, values => values.len())
    }

    /// Whether the layer has no value.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Grow to `len` values; a new slot has the default of its type (white for a colour).
    fn grow(&mut self, len: usize) {
        match self {
            Layer::FloatColor(values) => values.resize(len, [1.0; 4]),
            Layer::ByteColor(values) => values.resize(len, [255; 4]),
            other => each_kind!(other, values => values.resize(len, Default::default())),
        }
    }

    fn set_default(&mut self, slot: usize) {
        match self {
            Layer::FloatColor(values) => values[slot] = [1.0; 4],
            Layer::ByteColor(values) => values[slot] = [255; 4],
            other => each_kind!(other, values => values[slot] = Default::default()),
        }
    }

    fn copy(&mut self, from: usize, to: usize) {
        each_kind!(self, values => values[to] = values[from]);
    }

    fn interpolate(&mut self, sources: &[u32], weights: &[f32], to: usize) {
        let from = sources.iter().map(|&s| s as usize);
        match self {
            Layer::Float(values) => values[to] = mix(from.map(|s| [values[s]]), weights)[0],
            Layer::Float2(values) => values[to] = mix(from.map(|s| values[s]), weights),
            Layer::Float3(values) => values[to] = mix(from.map(|s| values[s]), weights),
            Layer::FloatColor(values) => values[to] = mix(from.map(|s| values[s]), weights),
            Layer::ByteColor(values) => {
                values[to] = mix(from.map(|s| values[s].map(f32::from)), weights).map(round_to_byte);
            }
            Layer::Int(values) => values[to] = mix(from.map(|s| [values[s] as f32]), weights)[0].round() as i32,
            Layer::Bool(values) => values[to] = from.zip(weights).any(|(s, &w)| values[s] && w > 0.0),
            Layer::Short2(_) => {}
        }
    }

    /// The values at these places.
    pub(crate) fn at(&self, places: impl Iterator<Item = usize>) -> Layer {
        match self {
            Layer::Float(values) => Layer::Float(places.map(|place| values[place]).collect()),
            Layer::Float2(values) => Layer::Float2(places.map(|place| values[place]).collect()),
            Layer::Float3(values) => Layer::Float3(places.map(|place| values[place]).collect()),
            Layer::FloatColor(values) => Layer::FloatColor(places.map(|place| values[place]).collect()),
            Layer::ByteColor(values) => Layer::ByteColor(places.map(|place| values[place]).collect()),
            Layer::Short2(values) => Layer::Short2(places.map(|place| values[place]).collect()),
            Layer::Int(values) => Layer::Int(places.map(|place| values[place]).collect()),
            Layer::Bool(values) => Layer::Bool(places.map(|place| values[place]).collect()),
        }
    }

    /// The values of `slots`. A layer whose values are all equal comes out as copies of the
    /// first one: Blender stores it as a single value, which drops the sign of a zero.
    fn gather(&self, slots: &[u32]) -> Layer {
        fn pick<T: Copy + PartialEq>(values: &[T], slots: &[u32]) -> Vec<T> {
            let mut out: Vec<T> = slots.iter().map(|&s| values[s as usize]).collect();
            if let Some(&first) = out.first()
                && out.iter().all(|value| *value == first)
            {
                out.fill(first);
            }
            out
        }
        match self {
            Layer::Float(values) => Layer::Float(pick(values, slots)),
            Layer::Float2(values) => Layer::Float2(pick(values, slots)),
            Layer::Float3(values) => Layer::Float3(pick(values, slots)),
            Layer::FloatColor(values) => Layer::FloatColor(pick(values, slots)),
            Layer::ByteColor(values) => Layer::ByteColor(pick(values, slots)),
            Layer::Short2(values) => Layer::Short2(pick(values, slots)),
            Layer::Int(values) => Layer::Int(pick(values, slots)),
            Layer::Bool(values) => Layer::Bool(pick(values, slots)),
        }
    }
}

/// The groups of one vertex in stored order: (group number, weight).
pub type VertexGroups = Vec<(u32, f32)>;

/// `layerInterp_mdeformvert`: the weights of each group are summed. The new vertex has
/// the groups in the reverse of the order in which the sources name them; a group whose
/// weights are all zero is dropped.
fn mix_groups(groups: &[VertexGroups], sources: &[u32], weights: &[f32]) -> VertexGroups {
    let mut out = VertexGroups::new();
    for (&source, &factor) in sources.iter().zip(weights) {
        for &(group, weight) in &groups[source as usize] {
            let weight = weight * factor;
            if weight == 0.0 {
                continue;
            }
            match out.iter_mut().find(|(known, _)| *known == group) {
                Some((_, sum)) => *sum += weight,
                None => out.push((group, weight)),
            }
        }
    }
    out.reverse();
    for (_, weight) in &mut out {
        // `std::min(weight, 1.0f)`, which keeps a NaN.
        if 1.0 < *weight {
            *weight = 1.0;
        }
    }
    out
}

/// All layers of one domain, indexed by element slot.
#[derive(Debug, Clone, Default)]
pub(super) struct Layers {
    pub(super) values: Vec<Layer>,
    /// Only for vertices; `None` for a mesh without vertex groups.
    pub(super) groups: Option<Vec<VertexGroups>>,
}

impl Layers {
    /// Make room for `slot` and give it the default values (`CustomData_bmesh_set_default`).
    pub(super) fn set_default(&mut self, slot: u32) {
        let slot = slot as usize;
        self.make_room(slot);
        for layer in &mut self.values {
            layer.set_default(slot);
        }
        if let Some(groups) = &mut self.groups {
            groups[slot].clear();
        }
    }

    /// Copy every value of `from` to `to`, which may be a new slot.
    pub(super) fn copy(&mut self, from: u32, to: u32) {
        let (from, to) = (from as usize, to as usize);
        self.make_room(to);
        for layer in &mut self.values {
            layer.copy(from, to);
        }
        if let Some(groups) = &mut self.groups {
            groups[to] = groups[from].clone();
        }
    }

    /// `CustomData_bmesh_interp`; `to` may be one of the sources.
    pub(super) fn interpolate(&mut self, sources: &[u32], weights: &[f32], to: u32) {
        for layer in &mut self.values {
            layer.interpolate(sources, weights, to as usize);
        }
        if let Some(groups) = &mut self.groups {
            groups[to as usize] = mix_groups(groups, sources, weights);
        }
    }

    pub(super) fn gather(&self, slots: &[u32]) -> Vec<Layer> {
        self.values.iter().map(|layer| layer.gather(slots)).collect()
    }

    fn make_room(&mut self, slot: usize) {
        for layer in &mut self.values {
            if layer.len() <= slot {
                layer.grow(slot + 1);
            }
        }
        if let Some(groups) = &mut self.groups
            && groups.len() <= slot
        {
            groups.resize(slot + 1, VertexGroups::new());
        }
    }
}
