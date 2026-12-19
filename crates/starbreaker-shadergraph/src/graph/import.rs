//! Import live scalar nodes from another graph, preserving sharing and
//! remapping input leaves. Used to compose compiled passes in one graph.

use super::{Graph, NodeId, Op};

impl Graph {
    /// Copy the cone of `roots` into this graph. `leaf` gives the destination
    /// name of each scalar or packed-word input. Textures keep their resource
    /// names; their coordinate nodes are copied as well.
    pub fn import(&mut self, other: &Graph, roots: &[NodeId], leaf: impl Fn(&str) -> String) -> Vec<NodeId> {
        let mut ids = vec![None; other.len()];
        for n in other.live(roots) {
            let node = other.node(n);
            let op = match &node.op {
                Op::Leaf(name) => Op::Leaf(leaf(name)),
                Op::Field {
                    leaf: name,
                    shift,
                    width,
                } => Op::Field {
                    leaf: leaf(name),
                    shift: *shift,
                    width: *width,
                },
                op => op.clone(),
            };
            let args = node
                .args
                .iter()
                .map(|&a| ids[a as usize].expect("live operand precedes its user"))
                .collect();
            ids[n as usize] = Some(self.intern(op, node.kind, args));
        }
        roots.iter().map(|&r| ids[r as usize].expect("root is live")).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::graph::{Kind, ScalarOp};

    #[test]
    fn imported_nodes_share_constants_and_keep_pass_inputs_separate() {
        let mut a = Graph::new();
        let x = a.leaf(Kind::F, "in.x");
        let two = a.float(2.0);
        let scaled = a.op(ScalarOp::Mul, &[x, two]);
        let field = a.bit_field("in.word", 8, 8);
        let mut b = Graph::new();
        let two_b = b.float(2.0);
        let imported = b.import(&a, &[scaled, field, two], |s| format!("pass2.{s}"));
        assert_eq!(imported[2], two_b);
        assert_eq!(b.node(b.node(imported[0]).args[0]).op, Op::Leaf("pass2.in.x".into()));
        assert_eq!(
            b.node(imported[1]).op,
            Op::Field {
                leaf: "pass2.in.word".into(),
                shift: 8,
                width: 8
            }
        );
        assert_eq!(b.import(&a, &[scaled], |s| format!("pass2.{s}"))[0], imported[0]);
    }
}
