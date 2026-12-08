//! The tidy graph while it is made: contract operations on floats and vectors.
//!
//! [`Tidy`] is an arena of [`TNode`]. Equal nodes are shared, and operands
//! always have a lower index. A [`TRef`] is an operand: a constant, or one
//! result of a node. The operations are those of the contract ([`OpKind`]),
//! so `emit` writes each node as one operation.

use std::collections::HashMap;

use crate::{OpKind, OpOutputs, Signature, ValueType};

/// An operand: a constant (by its bits), or result `.1` of node `.0`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TRef {
    F(u32),
    V([u32; 3]),
    N(u32, u8),
}

impl TRef {
    pub fn float(v: f32) -> Self {
        TRef::F(v.to_bits())
    }

    /// The constant as three floats; `None` for a node.
    pub fn constant(self) -> Option<[f32; 3]> {
        match self {
            TRef::F(x) => Some([f32::from_bits(x); 3]),
            TRef::V(v) => Some(v.map(f32::from_bits)),
            TRef::N(..) => None,
        }
    }
}

/// What a node is.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum TOp {
    /// A graph input that is not a texture; `vector` is its type.
    Input { name: String, vector: bool },
    /// A read of a texture input. Operand: the coordinates. Results: colour, alpha.
    Sample(String),
    /// A contract operation. `Separate` has the results x, y, z.
    Math(OpKind),
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct TNode {
    pub op: TOp,
    pub args: Vec<TRef>,
}

/// The arena of the tidy graph.
#[derive(Debug, Default)]
pub struct Tidy {
    pub nodes: Vec<TNode>,
    index: HashMap<TNode, u32>,
}

impl Tidy {
    pub fn node(&self, n: u32) -> &TNode {
        &self.nodes[n as usize]
    }

    /// The node with this operation and these operands; made if it is new.
    pub fn add(&mut self, op: TOp, args: Vec<TRef>) -> u32 {
        let node = TNode { op, args };
        if let Some(&n) = self.index.get(&node) {
            return n;
        }
        let n = self.nodes.len() as u32;
        self.nodes.push(node.clone());
        self.index.insert(node, n);
        n
    }

    /// The single result of a contract operation.
    pub fn math(&mut self, kind: OpKind, args: &[TRef]) -> TRef {
        TRef::N(self.add(TOp::Math(kind), args.to_vec()), 0)
    }

    /// Component `c` of the vector `v`.
    pub fn component(&mut self, v: TRef, c: u8) -> TRef {
        match v {
            TRef::F(_) => v,
            TRef::V(k) => TRef::F(k[c as usize]),
            TRef::N(..) if !self.is_vector(v) => v,
            TRef::N(..) => TRef::N(self.add(TOp::Math(OpKind::Separate), vec![v]), c),
        }
    }

    /// True if the operand is a vector. A float can go where a vector is necessary.
    pub fn is_vector(&self, r: TRef) -> bool {
        let TRef::N(n, out) = r else { return matches!(r, TRef::V(_)) };
        match &self.node(n).op {
            TOp::Input { vector, .. } => *vector,
            TOp::Sample(_) => out == 0,
            TOp::Math(kind) => match kind.signature() {
                Signature::Fixed(_, OpOutputs::One(t)) => t == ValueType::Vector,
                _ => false,
            },
        }
    }

    /// The nodes that `roots` depend on, in rising order.
    pub fn live(&self, roots: &[TRef]) -> Vec<u32> {
        let mut seen = vec![false; self.nodes.len()];
        let mut stack: Vec<u32> = roots.iter().filter_map(|r| if let TRef::N(n, _) = r { Some(*n) } else { None }).collect();
        while let Some(n) = stack.pop() {
            if !std::mem::replace(&mut seen[n as usize], true) {
                stack.extend(self.node(n).args.iter().filter_map(|r| if let TRef::N(a, _) = r { Some(*a) } else { None }));
            }
        }
        (0..self.nodes.len() as u32).filter(|&n| seen[n as usize]).collect()
    }

    /// A copy with only the nodes that `roots` depend on, and the roots in it.
    pub fn compact(&self, roots: &Roots) -> (Tidy, Roots) {
        let mut out = Tidy::default();
        let mut new: HashMap<u32, u32> = HashMap::new();
        let map = |r: TRef, new: &HashMap<u32, u32>| match r {
            TRef::N(n, o) => TRef::N(new[&n], o),
            constant => constant,
        };
        for n in self.live(&roots.iter().map(|r| r.1).collect::<Vec<_>>()) {
            let node = self.node(n);
            let args = node.args.iter().map(|&a| map(a, &new)).collect();
            new.insert(n, out.add(node.op.clone(), args));
        }
        let roots = roots.iter().map(|&(name, r, vector)| (name, map(r, &new), vector)).collect();
        (out, roots)
    }
}

/// The surface values as operands of a [`Tidy`] graph, in the order of
/// [`super::Surface::values`]: name, operand, and whether the value is a vector.
pub type Roots = Vec<(&'static str, TRef, bool)>;
