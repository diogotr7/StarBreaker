//! The values of the reference interpreter, and its component-wise helpers.
//!
//! [`Value`] keeps the shape of the SPIR-V type: a scalar, or a composite of
//! values. The helpers apply a scalar function to each component (`f1`, `f2`,
//! `fcmp`, `u2`, ...), and hold the two pieces of arithmetic that more than one
//! instruction uses: the dot product and the half-float decode. Nothing here
//! is shared with the graph's arithmetic in `fold.rs`.

use crate::Error;

/// A value with the shape of its SPIR-V type.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    F(f32),
    /// An integer of either sign, by its bits.
    U(u32),
    B(bool),
    /// A vector, a matrix (its columns), an array or a struct.
    Agg(Vec<Value>),
    /// A pointer into input data: pointee type and leaf path.
    Ptr(u32, String),
    /// A pointer into a function variable or an output: the variable id and
    /// the indices from its top.
    Local(u32, Vec<u32>),
    /// An image or sampler variable.
    Resource(String),
    /// Image and sampler.
    Sampled(String, String),
}

impl Value {
    /// The 32-bit scalars of the value, in flat order.
    pub fn flatten(&self, out: &mut Vec<u32>) {
        match self {
            Value::F(x) => out.push(x.to_bits()),
            Value::U(x) => out.push(*x),
            Value::B(x) => out.push(*x as u32),
            Value::Agg(parts) => parts.iter().for_each(|p| p.flatten(out)),
            _ => {}
        }
    }
}

pub(crate) fn bad<T>(what: impl std::fmt::Display) -> Result<T, Error> {
    Err(Error::Malformed(what.to_string()))
}

pub(crate) fn float(v: &Value) -> Result<f32, Error> {
    match v {
        Value::F(x) => Ok(*x),
        other => bad(format!("{other:?} is not a float")),
    }
}

pub(crate) fn uint(v: &Value) -> Result<u32, Error> {
    match v {
        Value::U(x) => Ok(*x),
        other => bad(format!("{other:?} is not an integer")),
    }
}

pub(crate) fn boolean(v: &Value) -> Result<bool, Error> {
    match v {
        Value::B(x) => Ok(*x),
        other => bad(format!("{other:?} is not a boolean")),
    }
}

pub(crate) fn parts(v: &Value) -> Result<&[Value], Error> {
    match v {
        Value::Agg(p) => Ok(p),
        other => bad(format!("{other:?} is not a composite")),
    }
}

pub(crate) fn floats(v: &Value) -> Result<Vec<f32>, Error> {
    parts(v)?.iter().map(float).collect()
}

pub(crate) fn vector(v: impl IntoIterator<Item = f32>) -> Value {
    Value::Agg(v.into_iter().map(Value::F).collect())
}

/// Apply a scalar function to each component of same-shaped operands.
pub(crate) fn each(v: &[&Value], f: &dyn Fn(&[&Value]) -> Result<Value, Error>) -> Result<Value, Error> {
    let Value::Agg(first) = v[0] else { return f(v) };
    let mut out = Vec::with_capacity(first.len());
    for c in 0..first.len() {
        let mut column = Vec::with_capacity(v.len());
        for x in v {
            column.push(parts(x)?.get(c).ok_or_else(|| Error::Malformed("operands of different sizes".into()))?);
        }
        out.push(f(&column)?);
    }
    Ok(Value::Agg(out))
}

pub(crate) fn f1(v: &[&Value], f: impl Fn(f32) -> f32) -> Result<Value, Error> {
    each(v, &|x| Ok(Value::F(f(float(x[0])?))))
}

pub(crate) fn f2(v: &[&Value], f: impl Fn(f32, f32) -> f32) -> Result<Value, Error> {
    each(v, &|x| Ok(Value::F(f(float(x[0])?, float(x[1])?))))
}

pub(crate) fn f3(v: &[&Value], f: impl Fn(f32, f32, f32) -> f32) -> Result<Value, Error> {
    each(v, &|x| Ok(Value::F(f(float(x[0])?, float(x[1])?, float(x[2])?))))
}

pub(crate) fn fcmp(v: &[&Value], f: impl Fn(f32, f32) -> bool) -> Result<Value, Error> {
    each(v, &|x| Ok(Value::B(f(float(x[0])?, float(x[1])?))))
}

pub(crate) fn u2(v: &[&Value], f: impl Fn(u32, u32) -> u32) -> Result<Value, Error> {
    each(v, &|x| Ok(Value::U(f(uint(x[0])?, uint(x[1])?))))
}

pub(crate) fn ucmp(v: &[&Value], f: impl Fn(u32, u32) -> bool) -> Result<Value, Error> {
    each(v, &|x| Ok(Value::B(f(uint(x[0])?, uint(x[1])?))))
}

pub(crate) fn scmp(v: &[&Value], f: impl Fn(i32, i32) -> bool) -> Result<Value, Error> {
    each(v, &|x| Ok(Value::B(f(uint(x[0])? as i32, uint(x[1])? as i32))))
}

pub(crate) fn b2(v: &[&Value], f: impl Fn(bool, bool) -> bool) -> Result<Value, Error> {
    each(v, &|x| Ok(Value::B(f(boolean(x[0])?, boolean(x[1])?))))
}

/// Dot product: the products summed from the first component to the last.
pub(crate) fn dot(x: &[f32], y: &[f32]) -> f32 {
    let mut sum = x[0] * y[0];
    for c in 1..x.len() {
        sum += x[c] * y[c];
    }
    sum
}

/// IEEE 754 binary16 to a float, by its definition: sign, exponent, fraction.
pub(crate) fn half(bits: u32) -> f32 {
    let sign = if bits & 0x8000 != 0 { -1.0f32 } else { 1.0 };
    let exponent = ((bits >> 10) & 31) as i32;
    let fraction = (bits & 1023) as f32 / 1024.0;
    match exponent {
        0 => sign * fraction * 2.0f32.powi(-14),
        31 if fraction == 0.0 => sign * f32::INFINITY,
        31 => f32::NAN,
        e => sign * (1.0 + fraction) * 2.0f32.powi(e - 15),
    }
}

#[cfg(test)]
mod tests {
    use super::half;

    #[test]
    fn half_floats_decode() {
        assert_eq!(half(0x3C00), 1.0);
        assert_eq!(half(0xC000), -2.0);
        assert_eq!(half(0x0001), 2.0f32.powi(-24));
        assert_eq!(half(0x7C00), f32::INFINITY);
        assert!(half(0x7E00).is_nan());
    }
}
