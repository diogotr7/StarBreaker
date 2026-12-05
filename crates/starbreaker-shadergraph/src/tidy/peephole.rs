//! Known patterns of the tidy graph become one operation.
//!
//! [`simplify`] copies the live part of a [`Tidy`] graph and rewrites two
//! patterns on the way:
//!
//! - `v * (1 / sqrt(dot(v, v)))` becomes `normalize(v)`.
//! - A chain of "multiply by a constant" and "add a constant" becomes one
//!   `madd` (`x * a + b`), or `x` itself when a is 1 and b is 0. A step that
//!   adds a constant ends a chain: in f32 the add rounds, and a step after it
//!   works on the rounded value. `1 - (1 - x)` is 0 for a small x, not x, and
//!   a shader that compares it with 0 would take the other side.
//! - Arithmetic below comparisons keeps each rounding step: even reciprocal
//!   scales can change an equality or threshold by one ULP.

use std::collections::HashMap;

use super::ir::{Roots, TOp, TRef, Tidy};
use crate::OpKind;

/// A constant operand: the same for all components, or one for each.
type Constant = [f32; 3];

/// `base * a + b`.
type Affine = (TRef, Constant, Constant);

fn reference(c: Constant) -> TRef {
    if c[0] == c[1] && c[1] == c[2] { TRef::float(c[0]) } else { TRef::V(c.map(f32::to_bits)) }
}

fn zip(a: Constant, b: Constant, f: impl Fn(f32, f32) -> f32) -> Constant {
    std::array::from_fn(|i| f(a[i], b[i]))
}

/// `kind(args)` as `base * a + b` with constants a and b, if it has that form.
fn affine(kind: OpKind, args: &[TRef]) -> Option<Affine> {
    use OpKind as K;
    const ONE: Constant = [1.0; 3];
    const ZERO: Constant = [0.0; 3];
    if let (K::Madd | K::Vmadd, [x @ TRef::N(..), a, b]) = (kind, args) {
        return Some((*x, a.constant()?, b.constant()?));
    }
    let [p, q] = args else { return None };
    let (x, c, x_first) = match (p.constant(), q.constant()) {
        (None, Some(c)) => (*p, c, true),
        (Some(c), None) => (*q, c, false),
        _ => return None,
    };
    match kind {
        K::Add | K::Vadd => Some((x, ONE, c)),
        K::Mul | K::Vmul | K::Scale => Some((x, c, ZERO)),
        K::Sub | K::Vsub if x_first => Some((x, ONE, c.map(|v| -v))),
        K::Sub | K::Vsub => Some((x, [-1.0; 3], c)),
        K::Div | K::Vdiv if x_first && c.iter().all(|&v| v != 0.0) => Some((x, c.map(|v| 1.0 / v), ZERO)),
        _ => None,
    }
}

/// `scale(v, 1 / sqrt(dot(v, v)))`: the vector `v`.
fn normalized(t: &Tidy, kind: OpKind, args: &[TRef]) -> Option<TRef> {
    let math = |r: TRef, want: OpKind| match r {
        TRef::N(n, 0) if t.node(n).op == TOp::Math(want) => Some(t.node(n).args.as_slice()),
        _ => None,
    };
    let (OpKind::Scale, [v, factor]) = (kind, args) else { return None };
    let [one, root] = math(*factor, OpKind::Div)? else { return None };
    let [square] = math(*root, OpKind::Sqrt)? else { return None };
    let [a, b] = math(*square, OpKind::Dot)? else { return None };
    (*one == TRef::float(1.0) && a == v && b == v).then_some(*v)
}

/// A copy of the live part of `t` with the patterns rewritten.
pub fn simplify(t: &Tidy, roots: &Roots) -> (Tidy, Roots) {
    let mut out = Tidy::default();
    let mut new: HashMap<u32, u32> = HashMap::new();
    let mut whole: HashMap<u32, TRef> = HashMap::new(); // old node that is another operand in the copy
    let mut forms: HashMap<u32, Affine> = HashMap::new(); // by node of the copy
    let map = |r: TRef, new: &HashMap<u32, u32>, whole: &HashMap<u32, TRef>| match r {
        TRef::N(n, 0) if whole.contains_key(&n) => whole[&n],
        TRef::N(n, o) => TRef::N(new[&n], o),
        constant => constant,
    };
    let live = t.live(&roots.iter().map(|r| r.1).collect::<Vec<_>>());
    let comparisons: Vec<TRef> = live.iter().filter_map(|&n| {
        matches!(t.node(n).op, TOp::Math(OpKind::Compare | OpKind::Lt | OpKind::Gt)).then_some(TRef::N(n, 0))
    }).collect();
    let precise: std::collections::HashSet<u32> = t.live(&comparisons).into_iter().collect();
    for n in live {
        let node = t.node(n);
        let args: Vec<TRef> = node.args.iter().map(|&a| map(a, &new, &whole)).collect();
        let TOp::Math(kind) = node.op else {
            new.insert(n, out.add(node.op.clone(), args));
            continue;
        };
        if precise.contains(&n) {
            new.insert(n, out.add(node.op.clone(), args));
            continue;
        }
        if let Some(v) = normalized(&out, kind, &args) {
            let is_unit = matches!(v, TRef::N(x, 0) if out.node(x).op == TOp::Math(OpKind::Normalize));
            whole.insert(n, if is_unit { v } else { out.math(OpKind::Normalize, &[v]) });
            continue;
        }
        let vector = t.is_vector(TRef::N(n, 0));
        let mut form = affine(kind, &args);
        // The base is `y * a2` itself: one operation on `y`. A base that
        // adds a constant (`c2`) is not, as its add rounds (module text).
        let chain = match form {
            Some((TRef::N(b, 0), a, c)) => forms
                .get(&b)
                .filter(|(_, _, c2)| c2.iter().all(|&v| v == 0.0))
                .map(|&(y, a2, _)| (y, zip(a, a2, |p, q| p * q), c)),
            _ => None,
        };
        if let Some((y, a, c)) = chain {
            // A scale near 1 keeps the sign and the size of `y`; an add of
            // even a small constant does not (a compare with 0).
            let near = |v: Constant, k: f32| v.iter().all(|x| (x - k).abs() < 1e-6);
            if near(a, 1.0) && c.iter().all(|&v| v == 0.0) && (out.is_vector(y) || !vector) {
                whole.insert(n, y);
                continue;
            }
            form = Some((y, a, c));
        }
        let made = match chain {
            Some((y, a, c)) => out.add(TOp::Math(if vector { OpKind::Vmadd } else { OpKind::Madd }), vec![y, reference(a), reference(c)]),
            None => out.add(node.op.clone(), args),
        };
        if let Some(f) = form {
            forms.insert(made, f);
        }
        new.insert(n, made);
    }
    let roots: Roots = roots.iter().map(|&(name, r, vector)| (name, map(r, &new, &whole), vector)).collect();
    // A rewrite leaves the nodes that it replaced behind.
    out.compact(&roots)
}
