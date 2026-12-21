//! Integer, bytestring, string, and control built-in functions.
//!
//! Mirrors `PlutusCore.Default.Builtins`, `PlutusCore.Default.Universe`, and
//! `PlutusCore.Default.Universe.Cardano` from `IntersectMBO/plutus` at tag
//! `1.73.0.0`.

use dashu_int::ops::{BitTest, DivRem};
use dashu_int::{IBig, Sign};

use crate::uplc::cost::size::TextCostedByByteLength;
use crate::uplc::cost::{ExBudget, SemanticsVariant};
use crate::uplc::{Constant, DefaultFunction};

use super::BuiltinContext;
use crate::uplc::machine::{CekValue, MachineError};

/// Magnitude bit limit for Cardano on-chain integers (`-(2^262143) ..= 2^262143 - 1`).
const MAX_CARDANO_INTEGER_BITS: usize = 262_143;

/// Maximum byte length for Cardano on-chain bytestrings (`CByteString`).
const MAX_CARDANO_BYTESTRING_LEN: usize = 65_536;

#[inline]
const fn ensurable_integer(sem: SemanticsVariant) -> bool {
    matches!(sem, SemanticsVariant::D | SemanticsVariant::E)
}

#[inline]
const fn ensurable_bytestring(sem: SemanticsVariant) -> bool {
    matches!(
        sem,
        SemanticsVariant::D | SemanticsVariant::E | SemanticsVariant::F | SemanticsVariant::G
    )
}

#[inline]
const fn uses_text_byte_length(sem: SemanticsVariant) -> bool {
    matches!(
        sem,
        SemanticsVariant::D | SemanticsVariant::E | SemanticsVariant::F | SemanticsVariant::G
    )
}

#[inline]
const fn cons_bytestring_strict(sem: SemanticsVariant) -> bool {
    matches!(
        sem,
        SemanticsVariant::C | SemanticsVariant::E | SemanticsVariant::G
    )
}

#[inline]
fn is_within_cardano_integer_bounds(n: &IBig) -> bool {
    let bits = n.bit_len();
    if bits <= MAX_CARDANO_INTEGER_BITS {
        return true;
    }
    n.sign() == Sign::Negative
        && bits == MAX_CARDANO_INTEGER_BITS + 1
        && n.trailing_zeros() == Some(MAX_CARDANO_INTEGER_BITS)
}

/// Reduces an arbitrary-precision integer modulo 256 as Haskell `fromIntegral :: Integer -> Word8`.
/// `dashu_int::IBig::bit` returns two's-complement bits directly.
#[inline]
fn ibig_mod_256(n: &IBig) -> u8 {
    (0..8).fold(0u8, |acc, bit| acc | (u8::from(n.bit(bit)) << bit))
}

#[inline]
fn take_n<const N: usize>(args: Vec<CekValue>) -> Result<[CekValue; N], MachineError> {
    args.try_into().map_err(|v: Vec<CekValue>| {
        MachineError::UnliftingError(format!("expected {N} argument(s), got {}", v.len()))
    })
}

#[inline]
fn unlift_err(expected: &str, actual: &Constant) -> MachineError {
    MachineError::UnliftingError(format!("expected {expected}, got {:?}", actual.ty()))
}

#[inline]
fn unlift_constant(val: &CekValue) -> Result<&Constant, MachineError> {
    val.as_constant()
        .ok_or_else(|| MachineError::UnliftingError("expected constant value".into()))
}

#[inline]
fn unlift_integer(val: &CekValue) -> Result<&IBig, MachineError> {
    match unlift_constant(val)? {
        Constant::Integer(n) => Ok(n),
        other => Err(unlift_err("integer", other)),
    }
}

#[inline]
fn unlift_integer_for_sem(val: &CekValue, sem: SemanticsVariant) -> Result<&IBig, MachineError> {
    let n = unlift_integer(val)?;
    if ensurable_integer(sem) && !is_within_cardano_integer_bounds(n) {
        return Err(MachineError::UnliftingError("Integer out of bounds".into()));
    }
    Ok(n)
}

#[inline]
fn unlift_i64(val: &CekValue) -> Result<i64, MachineError> {
    let n = unlift_integer(val)?;
    i64::try_from(n)
        .map_err(|_| MachineError::UnliftingError(format!("{n} is not within the bounds of Int64")))
}

#[inline]
fn unlift_u8(val: &CekValue) -> Result<u8, MachineError> {
    let n = unlift_integer(val)?;
    u8::try_from(n)
        .map_err(|_| MachineError::UnliftingError(format!("{n} is not within the bounds of Word8")))
}

#[inline]
fn unlift_bytestring(val: &CekValue) -> Result<&[u8], MachineError> {
    match unlift_constant(val)? {
        Constant::ByteString(bs) => Ok(bs.as_slice()),
        other => Err(unlift_err("bytestring", other)),
    }
}

#[inline]
fn unlift_bytestring_for_sem(val: &CekValue, sem: SemanticsVariant) -> Result<&[u8], MachineError> {
    let bs = unlift_bytestring(val)?;
    if ensurable_bytestring(sem) && bs.len() > MAX_CARDANO_BYTESTRING_LEN {
        return Err(MachineError::UnliftingError("ByteString overflow".into()));
    }
    Ok(bs)
}

#[inline]
fn unlift_str(val: &CekValue) -> Result<&str, MachineError> {
    match unlift_constant(val)? {
        Constant::String(s) => Ok(s.as_str()),
        other => Err(unlift_err("string", other)),
    }
}

#[inline]
fn unlift_bool(val: &CekValue) -> Result<bool, MachineError> {
    match unlift_constant(val)? {
        Constant::Bool(b) => Ok(*b),
        other => Err(unlift_err("bool", other)),
    }
}

#[inline]
fn unlift_unit(val: &CekValue) -> Result<(), MachineError> {
    match unlift_constant(val)? {
        Constant::Unit => Ok(()),
        other => Err(unlift_err("unit", other)),
    }
}

#[inline]
fn spend_cost(
    ctx: &mut BuiltinContext<'_>,
    fun: DefaultFunction,
    cost: Option<ExBudget>,
) -> Result<(), MachineError> {
    let budget = cost.ok_or(MachineError::MissingBuiltinCost(fun))?;
    ctx.spend(budget)
}

#[inline]
fn int_binop(
    ctx: &mut BuiltinContext<'_>,
    args: Vec<CekValue>,
    fun: DefaultFunction,
    check_bounds: bool,
    f: impl FnOnce(&IBig, &IBig) -> Constant,
) -> Result<CekValue, MachineError> {
    let [a, b] = take_n(args)?;
    let sem = ctx.semantics();
    let (x, y) = if check_bounds {
        (
            unlift_integer_for_sem(&a, sem)?,
            unlift_integer_for_sem(&b, sem)?,
        )
    } else {
        (unlift_integer(&a)?, unlift_integer(&b)?)
    };
    let cost = ctx.builtin_costs().eval_two_lazy(fun, x, y);
    spend_cost(ctx, fun, cost)?;
    Ok(CekValue::constant(f(x, y)))
}

#[inline]
fn int_divop(
    ctx: &mut BuiltinContext<'_>,
    args: Vec<CekValue>,
    fun: DefaultFunction,
    f: impl FnOnce(&IBig, &IBig) -> IBig,
) -> Result<CekValue, MachineError> {
    let [a, b] = take_n(args)?;
    let sem = ctx.semantics();
    let x = unlift_integer_for_sem(&a, sem)?;
    let y = unlift_integer_for_sem(&b, sem)?;
    let cost = ctx.builtin_costs().eval_two_lazy(fun, x, y);
    spend_cost(ctx, fun, cost)?;
    if *y == IBig::ZERO {
        return Err(MachineError::BuiltinFailure {
            builtin: fun,
            message: "Cannot divide by zero".into(),
        });
    }
    Ok(CekValue::constant(Constant::Integer(f(x, y))))
}

#[inline]
fn bs_binop(
    ctx: &mut BuiltinContext<'_>,
    args: Vec<CekValue>,
    fun: DefaultFunction,
    f: impl FnOnce(&[u8], &[u8]) -> Constant,
) -> Result<CekValue, MachineError> {
    let [a, b] = take_n(args)?;
    let sem = ctx.semantics();
    let x = unlift_bytestring_for_sem(&a, sem)?;
    let y = unlift_bytestring_for_sem(&b, sem)?;
    let cost = ctx.builtin_costs().eval_two_lazy(fun, x, y);
    spend_cost(ctx, fun, cost)?;
    Ok(CekValue::constant(f(x, y)))
}

#[inline]
fn str_binop(
    ctx: &mut BuiltinContext<'_>,
    args: Vec<CekValue>,
    fun: DefaultFunction,
    f: impl FnOnce(&str, &str) -> Constant,
) -> Result<CekValue, MachineError> {
    let [a, b] = take_n(args)?;
    let x = unlift_str(&a)?;
    let y = unlift_str(&b)?;
    let cost = if uses_text_byte_length(ctx.semantics()) {
        ctx.builtin_costs()
            .eval_two_lazy(fun, TextCostedByByteLength(x), TextCostedByByteLength(y))
    } else {
        ctx.builtin_costs().eval_two_lazy(fun, x, y)
    };
    spend_cost(ctx, fun, cost)?;
    Ok(CekValue::constant(f(x, y)))
}

#[inline]
fn int_bool_binop(
    ctx: &mut BuiltinContext<'_>,
    args: Vec<CekValue>,
    fun: DefaultFunction,
    check_bounds: bool,
    f: impl FnOnce(&IBig, &IBig) -> bool,
) -> Result<CekValue, MachineError> {
    let [a, b] = take_n(args)?;
    let sem = ctx.semantics();
    let (x, y) = if check_bounds {
        (
            unlift_integer_for_sem(&a, sem)?,
            unlift_integer_for_sem(&b, sem)?,
        )
    } else {
        (unlift_integer(&a)?, unlift_integer(&b)?)
    };
    let cost = ctx.builtin_costs().eval_two_lazy(fun, x, y);
    spend_cost(ctx, fun, cost)?;
    Ok(CekValue::bool(f(x, y)))
}

#[inline]
fn bs_bool_binop(
    ctx: &mut BuiltinContext<'_>,
    args: Vec<CekValue>,
    fun: DefaultFunction,
    f: impl FnOnce(&[u8], &[u8]) -> bool,
) -> Result<CekValue, MachineError> {
    let [a, b] = take_n(args)?;
    let sem = ctx.semantics();
    let x = unlift_bytestring_for_sem(&a, sem)?;
    let y = unlift_bytestring_for_sem(&b, sem)?;
    let cost = ctx.builtin_costs().eval_two_lazy(fun, x, y);
    spend_cost(ctx, fun, cost)?;
    Ok(CekValue::bool(f(x, y)))
}

#[inline]
fn str_bool_binop(
    ctx: &mut BuiltinContext<'_>,
    args: Vec<CekValue>,
    fun: DefaultFunction,
    f: impl FnOnce(&str, &str) -> bool,
) -> Result<CekValue, MachineError> {
    let [a, b] = take_n(args)?;
    let x = unlift_str(&a)?;
    let y = unlift_str(&b)?;
    let cost = if uses_text_byte_length(ctx.semantics()) {
        ctx.builtin_costs()
            .eval_two_lazy(fun, TextCostedByByteLength(x), TextCostedByByteLength(y))
    } else {
        ctx.builtin_costs().eval_two_lazy(fun, x, y)
    };
    spend_cost(ctx, fun, cost)?;
    Ok(CekValue::bool(f(x, y)))
}

macro_rules! define_binops {
    ($( $name:ident => $helper:ident ( $fun:expr $(, $flag:literal)? , |$x:ident, $y:ident| $body:expr ) ),* $(,)?) => {
        $(
            pub(super) fn $name(
                ctx: &mut BuiltinContext<'_>,
                args: Vec<CekValue>,
            ) -> Result<CekValue, MachineError> {
                $helper(ctx, args, $fun $(, $flag)?, |$x, $y| $body)
            }
        )*
    };
}

define_binops! {
    // Integers
    add_integer => int_binop(DefaultFunction::AddInteger, true, |x, y| Constant::Integer(x + y)),
    subtract_integer => int_binop(DefaultFunction::SubtractInteger, true, |x, y| Constant::Integer(x - y)),
    multiply_integer => int_binop(DefaultFunction::MultiplyInteger, true, |x, y| Constant::Integer(x * y)),
    divide_integer => int_divop(DefaultFunction::DivideInteger, |x, y| {
        let (q, r) = x.div_rem(y);
        if r != IBig::ZERO && r.sign() != y.sign() { q - 1 } else { q }
    }),
    quotient_integer => int_divop(DefaultFunction::QuotientInteger, |x, y| x / y),
    remainder_integer => int_divop(DefaultFunction::RemainderInteger, |x, y| x % y),
    mod_integer => int_divop(DefaultFunction::ModInteger, |x, y| {
        let r = x % y;
        if r != IBig::ZERO && r.sign() != y.sign() { r + y } else { r }
    }),
    // `equalsInteger` intentionally does not enforce `CInteger` bounds in any variant.
    equals_integer => int_bool_binop(DefaultFunction::EqualsInteger, false, |x, y| x == y),
    less_than_integer => int_bool_binop(DefaultFunction::LessThanInteger, true, |x, y| x < y),
    less_than_equals_integer => int_bool_binop(DefaultFunction::LessThanEqualsInteger, true, |x, y| x <= y),
    // Bytestrings
    append_bytestring => bs_binop(DefaultFunction::AppendByteString, |x, y| {
        let mut out = Vec::with_capacity(x.len().saturating_add(y.len()));
        out.extend_from_slice(x);
        out.extend_from_slice(y);
        Constant::ByteString(out)
    }),
    equals_bytestring => bs_bool_binop(DefaultFunction::EqualsByteString, |x, y| x == y),
    less_than_bytestring => bs_bool_binop(DefaultFunction::LessThanByteString, |x, y| x < y),
    less_than_equals_bytestring => bs_bool_binop(DefaultFunction::LessThanEqualsByteString, |x, y| x <= y),
    // Strings
    append_string => str_binop(DefaultFunction::AppendString, |x, y| {
        let mut out = String::with_capacity(x.len().saturating_add(y.len()));
        out.push_str(x);
        out.push_str(y);
        Constant::String(out)
    }),
    equals_string => str_bool_binop(DefaultFunction::EqualsString, |x, y| x == y),
}

pub(super) fn cons_bytestring(
    ctx: &mut BuiltinContext<'_>,
    args: Vec<CekValue>,
) -> Result<CekValue, MachineError> {
    let [a, b] = take_n(args)?;
    let sem = ctx.semantics();
    let (byte, xs) = if cons_bytestring_strict(sem) {
        let byte = unlift_u8(&a)?;
        let xs = unlift_bytestring_for_sem(&b, sem)?;
        let cost = ctx
            .builtin_costs()
            .eval_two_lazy(DefaultFunction::ConsByteString, byte, xs);
        spend_cost(ctx, DefaultFunction::ConsByteString, cost)?;
        (byte, xs)
    } else {
        let n = unlift_integer_for_sem(&a, sem)?;
        let xs = unlift_bytestring_for_sem(&b, sem)?;
        let cost = ctx
            .builtin_costs()
            .eval_two_lazy(DefaultFunction::ConsByteString, n, xs);
        spend_cost(ctx, DefaultFunction::ConsByteString, cost)?;
        (ibig_mod_256(n), xs)
    };
    let mut out = Vec::with_capacity(xs.len().saturating_add(1));
    out.push(byte);
    out.extend_from_slice(xs);
    Ok(CekValue::constant(Constant::ByteString(out)))
}

pub(super) fn slice_bytestring(
    ctx: &mut BuiltinContext<'_>,
    args: Vec<CekValue>,
) -> Result<CekValue, MachineError> {
    let [a, b, c] = take_n(args)?;
    let sem = ctx.semantics();
    let start = unlift_i64(&a)?;
    let len = unlift_i64(&b)?;
    let xs = unlift_bytestring_for_sem(&c, sem)?;
    let cost =
        ctx.builtin_costs()
            .eval_three_lazy(DefaultFunction::SliceByteString, 1u64, 1u64, xs);
    spend_cost(ctx, DefaultFunction::SliceByteString, cost)?;
    // Follows `BS.take len (BS.drop start xs)`: negative `start` drops 0 bytes.
    let out = if len <= 0 {
        Vec::new()
    } else {
        let drop = usize::try_from(start.max(0)).unwrap_or(usize::MAX);
        let take = usize::try_from(len).unwrap_or(usize::MAX);
        let dropped = xs.get(drop..).unwrap_or(&[]);
        dropped[..take.min(dropped.len())].to_vec()
    };
    Ok(CekValue::constant(Constant::ByteString(out)))
}

pub(super) fn length_of_bytestring(
    ctx: &mut BuiltinContext<'_>,
    args: Vec<CekValue>,
) -> Result<CekValue, MachineError> {
    let [a] = take_n(args)?;
    // `lengthOfByteString` intentionally does not enforce `CByteString` bounds in any variant.
    let xs = unlift_bytestring(&a)?;
    let cost = ctx
        .builtin_costs()
        .eval_one_lazy(DefaultFunction::LengthOfByteString, xs);
    spend_cost(ctx, DefaultFunction::LengthOfByteString, cost)?;
    Ok(CekValue::constant(Constant::Integer(IBig::from(xs.len()))))
}

pub(super) fn index_bytestring(
    ctx: &mut BuiltinContext<'_>,
    args: Vec<CekValue>,
) -> Result<CekValue, MachineError> {
    let [a, b] = take_n(args)?;
    let sem = ctx.semantics();
    let xs = unlift_bytestring_for_sem(&a, sem)?;
    let index = unlift_i64(&b)?;
    let cost = ctx
        .builtin_costs()
        .eval_two_lazy(DefaultFunction::IndexByteString, xs, 1u64);
    spend_cost(ctx, DefaultFunction::IndexByteString, cost)?;
    let Some(byte) = usize::try_from(index).ok().and_then(|i| xs.get(i).copied()) else {
        return Err(MachineError::BuiltinFailure {
            builtin: DefaultFunction::IndexByteString,
            message: "Index out of bounds".into(),
        });
    };
    Ok(CekValue::constant(Constant::Integer(IBig::from(byte))))
}

pub(super) fn encode_utf8(
    ctx: &mut BuiltinContext<'_>,
    args: Vec<CekValue>,
) -> Result<CekValue, MachineError> {
    let [a] = take_n(args)?;
    let s = unlift_str(&a)?;
    let cost = if uses_text_byte_length(ctx.semantics()) {
        ctx.builtin_costs()
            .eval_one_lazy(DefaultFunction::EncodeUtf8, TextCostedByByteLength(s))
    } else {
        ctx.builtin_costs()
            .eval_one_lazy(DefaultFunction::EncodeUtf8, s)
    };
    spend_cost(ctx, DefaultFunction::EncodeUtf8, cost)?;
    Ok(CekValue::constant(Constant::ByteString(
        s.as_bytes().to_vec(),
    )))
}

pub(super) fn decode_utf8(
    ctx: &mut BuiltinContext<'_>,
    args: Vec<CekValue>,
) -> Result<CekValue, MachineError> {
    let [a] = take_n(args)?;
    let xs = unlift_bytestring_for_sem(&a, ctx.semantics())?;
    let cost = ctx
        .builtin_costs()
        .eval_one_lazy(DefaultFunction::DecodeUtf8, xs);
    spend_cost(ctx, DefaultFunction::DecodeUtf8, cost)?;
    let s = std::str::from_utf8(xs).map_err(|_| MachineError::BuiltinFailure {
        builtin: DefaultFunction::DecodeUtf8,
        message: "decodeUtf8: invalid input".into(),
    })?;
    Ok(CekValue::constant(Constant::String(s.to_owned())))
}

pub(super) fn if_then_else(
    ctx: &mut BuiltinContext<'_>,
    args: Vec<CekValue>,
) -> Result<CekValue, MachineError> {
    let [cond, then_val, else_val] = take_n(args)?;
    let b = unlift_bool(&cond)?;
    let cost = ctx
        .builtin_costs()
        .eval_three_lazy(DefaultFunction::IfThenElse, b, (), ());
    spend_cost(ctx, DefaultFunction::IfThenElse, cost)?;
    Ok(if b { then_val } else { else_val })
}

pub(super) fn choose_unit(
    ctx: &mut BuiltinContext<'_>,
    args: Vec<CekValue>,
) -> Result<CekValue, MachineError> {
    let [unit_val, result_val] = take_n(args)?;
    unlift_unit(&unit_val)?;
    let cost = ctx
        .builtin_costs()
        .eval_two_lazy(DefaultFunction::ChooseUnit, (), ());
    spend_cost(ctx, DefaultFunction::ChooseUnit, cost)?;
    Ok(result_val)
}

pub(super) fn trace(
    ctx: &mut BuiltinContext<'_>,
    args: Vec<CekValue>,
) -> Result<CekValue, MachineError> {
    let [msg_val, result_val] = take_n(args)?;
    let msg = unlift_str(&msg_val)?;
    let cost = ctx
        .builtin_costs()
        .eval_two_lazy(DefaultFunction::Trace, msg, ());
    spend_cost(ctx, DefaultFunction::Trace, cost)?;
    ctx.log(msg.to_owned());
    Ok(result_val)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ibig_mod_256_handles_signs_and_large_magnitudes() {
        let cases: &[(IBig, u8)] = &[
            (IBig::from(0), 0),
            (IBig::from(1), 1),
            (IBig::from(255), 255),
            (IBig::from(256), 0),
            (IBig::from(257), 1),
            (IBig::from(-1), 255),
            (IBig::from(-2), 254),
            (IBig::from(-255), 1),
            (IBig::from(-256), 0),
            (IBig::from(-257), 255),
            ((IBig::from(1u8) << 128) + IBig::from(5u8), 5),
            (-((IBig::from(1u8) << 128) + IBig::from(5u8)), 251),
        ];
        for (input, expected) in cases {
            assert_eq!(ibig_mod_256(input), *expected, "input={input}");
        }
    }

    #[test]
    fn cardano_integer_bounds_exact_edges() {
        let max_valid = (IBig::from(1u8) << MAX_CARDANO_INTEGER_BITS) - IBig::from(1u8);
        let too_high = IBig::from(1u8) << MAX_CARDANO_INTEGER_BITS;
        let min_valid = -(IBig::from(1u8) << MAX_CARDANO_INTEGER_BITS);
        let min_valid_plus_one = &min_valid + IBig::from(1u8);
        let too_low = &min_valid - IBig::from(1u8);

        assert!(is_within_cardano_integer_bounds(&IBig::ZERO));
        assert!(is_within_cardano_integer_bounds(&max_valid));
        assert!(!is_within_cardano_integer_bounds(&too_high));
        assert!(is_within_cardano_integer_bounds(&min_valid));
        assert!(is_within_cardano_integer_bounds(&min_valid_plus_one));
        assert!(!is_within_cardano_integer_bounds(&too_low));
    }
}
