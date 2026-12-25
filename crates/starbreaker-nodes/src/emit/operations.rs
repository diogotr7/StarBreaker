//! The setting of the Math and Vector Math node for each operation of the contract.

use starbreaker_shadergraph::OpKind;

/// `operation` of the Math node.
pub(super) fn math_operation(op: OpKind) -> Option<&'static str> {
    Some(match op {
        OpKind::Add => "ADD",
        OpKind::Sub => "SUBTRACT",
        OpKind::Mul => "MULTIPLY",
        OpKind::Div => "DIVIDE",
        OpKind::Min => "MINIMUM",
        OpKind::Max => "MAXIMUM",
        OpKind::Pow => "POWER",
        OpKind::Lt => "LESS_THAN",
        OpKind::Gt => "GREATER_THAN",
        OpKind::Sqrt => "SQRT",
        OpKind::Abs => "ABSOLUTE",
        OpKind::Floor => "FLOOR",
        OpKind::Fract => "FRACT",
        OpKind::Sin => "SINE",
        OpKind::Cos => "COSINE",
        OpKind::Sign => "SIGN",
        OpKind::Compare => "COMPARE",
        OpKind::Madd => "MULTIPLY_ADD",
        OpKind::Frem => "MODULO",
        OpKind::Exp => "EXPONENT",
        OpKind::Log => "LOGARITHM",
        _ => return None,
    })
}

/// `operation` of the Vector Math node.
pub(super) fn vector_operation(op: OpKind) -> Option<&'static str> {
    Some(match op {
        OpKind::Vadd => "ADD",
        OpKind::Vsub => "SUBTRACT",
        OpKind::Vmul => "MULTIPLY",
        OpKind::Vdiv => "DIVIDE",
        OpKind::Vmin => "MINIMUM",
        OpKind::Vmax => "MAXIMUM",
        OpKind::Vabs => "ABSOLUTE",
        OpKind::Vfloor => "FLOOR",
        OpKind::Vfract => "FRACTION",
        OpKind::Normalize => "NORMALIZE",
        OpKind::Vmadd => "MULTIPLY_ADD",
        _ => return None,
    })
}
