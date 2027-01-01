//! A loop with no constant number of steps refuses a material only if a
//! target that the exporter takes reads it (WOR-4306). Synthetic SPIR-V
//! through `translate_spirv`; the binding is that of a small table.

use rspirv::binary::Assemble;
use rspirv::dr::{Builder, Operand};
use rspirv::spirv::{
    AddressingModel, Capability, Decoration, ExecutionModel, FunctionControl, LoopControl, MemoryModel, StorageClass,
};
use starbreaker_shadergraph::binding::{Blend, MaterialValues, Table, TableBinding, tables};
use starbreaker_shadergraph::graph::Op;
use starbreaker_shadergraph::translate::loop_trip_refusal;
use starbreaker_shadergraph::variant::specialize;

use super::{MeshBinding, translate_spirv};

/// Targets 0 to 3 are 0.25 in each channel. Target `reads` has in its red
/// channel the sum of `for (i = 0; i < Count; i++) sum += 0.25`.
fn shader(reads: usize) -> Vec<u8> {
    let mut b = Builder::new();
    b.set_version(1, 0);
    b.capability(Capability::Shader);
    b.memory_model(AddressingModel::Logical, MemoryModel::GLSL450);
    let (void, float, uint, boolean) = (b.type_void(), b.type_float(32, None), b.type_int(32, 0), b.type_bool());
    let vec4 = b.type_vector(float, 4);
    let output = b.type_pointer(None, StorageClass::Output, vec4);
    let outputs: Vec<u32> = (0..4u32)
        .map(|n| {
            let out = b.variable(output, None, StorageClass::Output, None);
            b.name(out, format!("SV_TARGET{n}"));
            b.decorate(out, Decoration::Location, [Operand::LiteralBit32(n)]);
            out
        })
        .collect();
    let uniform = b.type_pointer(None, StorageClass::Uniform, uint);
    let count_in = b.variable(uniform, None, StorageClass::Uniform, None);
    b.name(count_in, "Count");
    let (zero, one) = (b.constant_bit32(uint, 0), b.constant_bit32(uint, 1));
    let (none, quarter) = (b.constant_bit32(float, 0), b.constant_bit32(float, 0.25f32.to_bits()));
    let fn_ty = b.type_function(void, []);
    let main = b.begin_function(void, None, FunctionControl::NONE, fn_ty).unwrap();
    let first = b.begin_block(None).unwrap();
    let count = b.load(uint, None, count_in, None, []).unwrap();
    let (header, body, cont, merge, i_next, sum_next) = (b.id(), b.id(), b.id(), b.id(), b.id(), b.id());
    b.branch(header).unwrap();
    b.begin_block(Some(header)).unwrap();
    let i = b.phi(uint, None, [(zero, first), (i_next, cont)]).unwrap();
    let sum = b.phi(float, None, [(none, first), (sum_next, cont)]).unwrap();
    let go = b.u_less_than(boolean, None, i, count).unwrap();
    b.loop_merge(merge, cont, LoopControl::NONE, []).unwrap();
    b.branch_conditional(go, body, merge, []).unwrap();
    b.begin_block(Some(body)).unwrap();
    b.f_add(float, Some(sum_next), sum, quarter).unwrap();
    b.branch(cont).unwrap();
    b.begin_block(Some(cont)).unwrap();
    b.i_add(uint, Some(i_next), i, one).unwrap();
    b.branch(header).unwrap();
    b.begin_block(Some(merge)).unwrap();
    for (n, &out) in outputs.iter().enumerate() {
        let red = if n == reads { sum } else { quarter };
        let v = b.composite_construct(vec4, None, [red, quarter, quarter, quarter]).unwrap();
        b.store(out, v, None, []).unwrap();
    }
    b.ret().unwrap();
    b.end_function().unwrap();
    b.entry_point(ExecutionModel::Fragment, main, "main", outputs);
    b.module().assemble().iter().flat_map(|w| w.to_le_bytes()).collect()
}

/// The refusal of the shader, from the translation or from `specialize`.
fn refusal(reads: usize, blend: Option<Blend>) -> Option<String> {
    let table = Table::parse(
        r#"{"family":"Demo", "gbuffer_entry":"PS", "lighting_models":{}, "material_block":"MAT.",
            "stage_input_prefix":"in.", "view_prefixes":[], "palette":{"entries_prefix":"PAL[","words":{}}}"#,
    )
    .unwrap();
    let values = MaterialValues::default();
    let t = match translate_spirv(&shader(reads), blend, None, &Default::default()) {
        Ok(t) => t,
        Err(why) => return Some(why),
    };
    let variant = match specialize(&t.graph, &t.roots, &TableBinding::new(&table, &values)) {
        Ok(v) => v,
        Err(why) => return Some(why.to_string()),
    };
    let leaf = variant.graph.live(&variant.roots).into_iter().any(|n| matches!(variant.graph.node(n).op, Op::Leaf(_)));
    assert!(!leaf, "each drawn value is a constant");
    None
}

#[test]
fn a_loop_into_a_target_that_the_exporter_does_not_take_is_no_refusal() {
    let why = Some(format!("not supported: {}", loop_trip_refusal(&["Count"])));
    // A G-buffer pass: targets 0 to 2 are taken, target 3 (the motion) is not.
    assert_eq!(refusal(3, None), None);
    for target in 0..3 {
        assert_eq!(refusal(target, None), why, "target {target}");
    }
    // A forward pass takes one target, a dual-source pass two.
    assert_eq!(refusal(1, Some(Blend::Alpha)), None);
    assert_eq!(refusal(0, Some(Blend::Alpha)), why);
    assert_eq!(refusal(1, Some(Blend::DualSource)), why);
}

/// The lit cut picks the normal and the smoothness by what they read: a leaf
/// in place of a value could make it pick another value.
#[test]
fn a_loop_into_the_colour_of_a_lit_pass_is_refused_before_the_cut() {
    let tables = tables().unwrap();
    let rule = tables.iter().find(|t| t.family == "UIMesh").and_then(|t| t.lit.as_ref()).unwrap();
    let why = translate_spirv(&shader(0), Some(Blend::Alpha), Some((rule, &MeshBinding::new())), &Default::default()).err();
    assert_eq!(why, Some(format!("not supported: {}", loop_trip_refusal(&["Count"]))));
}
