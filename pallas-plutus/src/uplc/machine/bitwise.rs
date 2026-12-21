//! Bitwise, integer/bytestring conversion, and modular-exponentiation builtins.
//!
//! Implements CIP-109 (`expModInteger`), CIP-121 (`integerToByteString`,
//! `byteStringToInteger`), CIP-122 (logical and bit access ops), and CIP-123
//! (shifts, rotations, bit counts), following `PlutusCore.Bitwise`,
//! `PlutusCore.Crypto.ExpMod`, and `PlutusCore.Default.Builtins` (Plutus tag
//! `1.73.0.0`).

use dashu_int::fast_div::ConstDivisor;
use dashu_int::ops::{BitTest, UnsignedAbs};
use dashu_int::{IBig, Sign, UBig};

use crate::uplc::cost::size::{
    ExMemoryUsage, IntegerCostedLiterally, NumBytesCostedAsNumWords, SizeStream,
};
use crate::uplc::cost::{ExBudget, SemanticsVariant};
use crate::uplc::{Constant, ConstantList, DefaultFunction, Type};

use super::{BuiltinContext, CekValue, MachineError};

/// Maximum output byte length for `integerToByteString` and `replicateByte`.
const MAX_OUTPUT_LENGTH: usize = 8192;

/// Maximum input byte length for `writeBits` under semantics variants `D..=G`.
const MAX_WRITE_BITS_INPUT_LENGTH: usize = 4096;

/// Maximum byte length for `CByteString` arguments under semantics variants `D..=G`.
const MAX_CARDANO_BYTESTRING_LEN: usize = 65_536;

/// Bit bound for `expModInteger` arguments (`-2^8191 <= a, e < 2^8191`, `0 < m < 2^8191`).
const EXP_MOD_MAX_BITS: usize = 8191;

const fn ensurable_bytestring(sem: SemanticsVariant) -> bool {
    matches!(
        sem,
        SemanticsVariant::D | SemanticsVariant::E | SemanticsVariant::F | SemanticsVariant::G
    )
}

#[derive(Clone, Copy)]
struct ListLen(usize);

impl ExMemoryUsage for ListLen {
    fn memory_usage(&self) -> i64 {
        i64::try_from(self.0).unwrap_or(i64::MAX)
    }

    fn memory_usage_stream(&self) -> SizeStream<'_> {
        SizeStream::list_of_len(self.0)
    }
}

type BuiltinResult = Result<CekValue, MachineError>;

fn unlift_err(msg: impl Into<String>) -> MachineError {
    MachineError::UnliftingError(msg.into())
}

fn builtin_failure(builtin: DefaultFunction, msg: impl Into<String>) -> MachineError {
    MachineError::BuiltinFailure {
        builtin,
        message: msg.into(),
    }
}

fn bs_out(bytes: Vec<u8>) -> BuiltinResult {
    Ok(CekValue::constant(Constant::ByteString(bytes)))
}

fn int_out(value: IBig) -> BuiltinResult {
    Ok(CekValue::constant(Constant::Integer(value)))
}

fn unlift_bool(value: &CekValue) -> Result<bool, MachineError> {
    match value.as_constant() {
        Some(Constant::Bool(b)) => Ok(*b),
        _ => Err(unlift_err("expected bool")),
    }
}

fn unlift_int(value: &CekValue) -> Result<&IBig, MachineError> {
    match value.as_constant() {
        Some(Constant::Integer(i)) => Ok(i),
        _ => Err(unlift_err("expected integer")),
    }
}

fn unlift_i64(ctx: &mut BuiltinContext<'_>, value: &CekValue) -> Result<i64, MachineError> {
    let i = unlift_int(value)?;
    i64::try_from(i).map_err(|_| {
        let msg = format!("{i} is not within the bounds of Int64");
        ctx.log(msg.clone());
        unlift_err(msg)
    })
}

fn unlift_u8(ctx: &mut BuiltinContext<'_>, value: &CekValue) -> Result<u8, MachineError> {
    let i = unlift_int(value)?;
    u8::try_from(i).map_err(|_| {
        let msg = format!("{i} is not within the bounds of Word8");
        ctx.log(msg.clone());
        unlift_err(msg)
    })
}

fn unlift_bytestring(value: &CekValue) -> Result<&[u8], MachineError> {
    match value.as_constant() {
        Some(Constant::ByteString(bs)) => Ok(bs.as_slice()),
        _ => Err(unlift_err("expected bytestring")),
    }
}

fn unlift_cbytestring<'a>(
    ctx: &mut BuiltinContext<'_>,
    value: &'a CekValue,
) -> Result<&'a [u8], MachineError> {
    let bs = unlift_bytestring(value)?;
    if ensurable_bytestring(ctx.semantics()) && bs.len() > MAX_CARDANO_BYTESTRING_LEN {
        ctx.log("ByteString overflow");
        return Err(unlift_err("ByteString overflow"));
    }
    Ok(bs)
}

fn unlift_int_list(value: &CekValue) -> Result<&ConstantList, MachineError> {
    match value.as_constant() {
        Some(Constant::List(elem_ty, items)) if **elem_ty == Type::Integer => Ok(items),
        _ => Err(unlift_err("expected list of integers")),
    }
}

const fn bit_pos(byte_len: usize, ix: u128) -> (usize, u8) {
    (byte_len - 1 - (ix / 8) as usize, 1u8 << (ix % 8) as u32)
}

fn spend(
    ctx: &mut BuiltinContext<'_>,
    fun: DefaultFunction,
    cost: Option<ExBudget>,
) -> Result<(), MachineError> {
    ctx.spend(cost.ok_or(MachineError::MissingBuiltinCost(fun))?)
}

fn shift_left_bytes(buf: &mut [u8], small: u32) {
    let inv = 8 - small;
    for i in 0..buf.len() - 1 {
        buf[i] = (buf[i] << small) | (buf[i + 1] >> inv);
    }
    buf[buf.len() - 1] <<= small;
}

enum ShiftArg<'a> {
    Small(i64),
    Big(&'a IBig),
}

fn unlift_shift_arg<'a>(
    ctx: &mut BuiltinContext<'_>,
    fun: DefaultFunction,
    bs: &[u8],
    arg: &'a CekValue,
) -> Result<ShiftArg<'a>, MachineError> {
    if ensurable_bytestring(ctx.semantics()) {
        let n = unlift_i64(ctx, arg)?;
        let cost = ctx.builtin_costs().eval_two_lazy(fun, bs, 1u64);
        spend(ctx, fun, cost)?;
        Ok(ShiftArg::Small(n))
    } else {
        let n = unlift_int(arg)?;
        let cost = ctx
            .builtin_costs()
            .eval_two_lazy(fun, bs, IntegerCostedLiterally(n));
        spend(ctx, fun, cost)?;
        Ok(ShiftArg::Big(n))
    }
}

pub(super) fn integer_to_byte_string(
    ctx: &mut BuiltinContext<'_>,
    args: Vec<CekValue>,
) -> BuiltinResult {
    let fun = DefaultFunction::IntegerToByteString;
    let [a0, a1, a2] = args.as_slice() else {
        return Err(unlift_err("wrong argument count"));
    };
    let (endianness, width, input) = (unlift_bool(a0)?, unlift_int(a1)?, unlift_int(a2)?);
    let cost = ctx.builtin_costs().eval_three_lazy(
        fun,
        endianness,
        NumBytesCostedAsNumWords(width),
        input,
    );
    spend(ctx, fun, cost)?;

    if width.sign() == Sign::Negative {
        ctx.log("integerToByteString: negative length argument");
        ctx.log(format!("Length requested: {width}"));
        return Err(builtin_failure(fun, "negative length argument"));
    }
    let Some(w) = usize::try_from(width)
        .ok()
        .filter(|&w| w <= MAX_OUTPUT_LENGTH)
    else {
        ctx.log(format!(
            "integerToByteString: requested length is too long (maximum is {MAX_OUTPUT_LENGTH} bytes)"
        ));
        ctx.log(format!("Length requested: {width}"));
        return Err(builtin_failure(fun, "requested length exceeds 8192 bytes"));
    };
    if input.sign() == Sign::Negative {
        ctx.log("integerToByteString: cannot convert negative Integer");
        ctx.log(format!("Input: {input}"));
        return Err(builtin_failure(fun, "cannot convert negative integer"));
    }
    if input.is_zero() {
        return bs_out(vec![0u8; w]);
    }
    let min_len = input.bit_len().div_ceil(8);
    if w == 0 {
        if min_len > MAX_OUTPUT_LENGTH {
            ctx.log(format!(
                "integerToByteString: input too long (maximum is 2^{}-1)",
                8 * MAX_OUTPUT_LENGTH
            ));
            ctx.log(format!("Length required: {min_len}"));
            return Err(builtin_failure(fun, "input exceeds 2^65536 - 1"));
        }
        let mag = input.unsigned_abs();
        let out = if endianness {
            mag.to_be_bytes()
        } else {
            mag.to_le_bytes()
        };
        return bs_out(out.into_vec());
    }
    if min_len > w {
        ctx.log("integerToByteString: cannot represent Integer in given number of bytes");
        ctx.log(format!("Input: {input}"));
        ctx.log(format!("Bytes requested: {width}"));
        return Err(builtin_failure(
            fun,
            "cannot represent integer in requested number of bytes",
        ));
    }
    let mag = input.unsigned_abs();
    let mut out = vec![0u8; w];
    if endianness {
        let bytes = mag.to_be_bytes();
        out[w - bytes.len()..].copy_from_slice(&bytes);
    } else {
        let bytes = mag.to_le_bytes();
        out[..bytes.len()].copy_from_slice(&bytes);
    }
    bs_out(out)
}

pub(super) fn byte_string_to_integer(
    ctx: &mut BuiltinContext<'_>,
    args: Vec<CekValue>,
) -> BuiltinResult {
    let fun = DefaultFunction::ByteStringToInteger;
    let [a0, a1] = args.as_slice() else {
        return Err(unlift_err("wrong argument count"));
    };
    let endianness = unlift_bool(a0)?;
    let bs = unlift_cbytestring(ctx, a1)?;
    let cost = ctx.builtin_costs().eval_two_lazy(fun, endianness, bs);
    spend(ctx, fun, cost)?;

    let value = if bs.is_empty() {
        IBig::ZERO
    } else if endianness {
        IBig::from(UBig::from_be_bytes(bs))
    } else {
        IBig::from(UBig::from_le_bytes(bs))
    };
    int_out(value)
}

fn binary_bitwise(
    ctx: &mut BuiltinContext<'_>,
    args: Vec<CekValue>,
    fun: DefaultFunction,
    op: impl Fn(u8, u8) -> u8,
) -> BuiltinResult {
    let [a0, a1, a2] = args.as_slice() else {
        return Err(unlift_err("wrong argument count"));
    };
    let should_pad = unlift_bool(a0)?;
    let bs1 = unlift_cbytestring(ctx, a1)?;
    let bs2 = unlift_cbytestring(ctx, a2)?;
    let cost = ctx
        .builtin_costs()
        .eval_three_lazy(fun, should_pad, bs1, bs2);
    spend(ctx, fun, cost)?;

    let (shorter, longer) = if bs1.len() < bs2.len() {
        (bs1, bs2)
    } else {
        (bs2, bs1)
    };
    // Extending the shorter input with 0xFF (AND) or 0x00 (OR/XOR) leaves the
    // longer input's trailing bytes unchanged.
    let (mut out, other) = if should_pad {
        (longer.to_vec(), shorter)
    } else {
        (shorter.to_vec(), longer)
    };
    for (dst, &src) in out.iter_mut().zip(other.iter()) {
        *dst = op(*dst, src);
    }
    bs_out(out)
}

pub(super) fn and_byte_string(ctx: &mut BuiltinContext<'_>, args: Vec<CekValue>) -> BuiltinResult {
    binary_bitwise(ctx, args, DefaultFunction::AndByteString, |a, b| a & b)
}

pub(super) fn or_byte_string(ctx: &mut BuiltinContext<'_>, args: Vec<CekValue>) -> BuiltinResult {
    binary_bitwise(ctx, args, DefaultFunction::OrByteString, |a, b| a | b)
}

pub(super) fn xor_byte_string(ctx: &mut BuiltinContext<'_>, args: Vec<CekValue>) -> BuiltinResult {
    binary_bitwise(ctx, args, DefaultFunction::XorByteString, |a, b| a ^ b)
}

pub(super) fn complement_byte_string(
    ctx: &mut BuiltinContext<'_>,
    args: Vec<CekValue>,
) -> BuiltinResult {
    let fun = DefaultFunction::ComplementByteString;
    let [a0] = args.as_slice() else {
        return Err(unlift_err("wrong argument count"));
    };
    let bs = unlift_cbytestring(ctx, a0)?;
    let cost = ctx.builtin_costs().eval_one_lazy(fun, bs);
    spend(ctx, fun, cost)?;
    bs_out(bs.iter().map(|&b| !b).collect())
}

pub(super) fn read_bit(ctx: &mut BuiltinContext<'_>, args: Vec<CekValue>) -> BuiltinResult {
    let fun = DefaultFunction::ReadBit;
    let [a0, a1] = args.as_slice() else {
        return Err(unlift_err("wrong argument count"));
    };
    let bs = unlift_cbytestring(ctx, a0)?;
    let ix = unlift_i64(ctx, a1)?;
    let cost = ctx.builtin_costs().eval_two_lazy(fun, bs, 1u64);
    spend(ctx, fun, cost)?;

    let bit_len = (bs.len() as u128) * 8;
    if ix < 0 || (ix as u128) >= bit_len {
        ctx.log("readBit: index out of bounds");
        ctx.log(format!("Index: {ix}"));
        return Err(builtin_failure(fun, "index out of bounds"));
    }
    let (byte_ix, mask) = bit_pos(bs.len(), ix as u128);
    Ok(CekValue::constant(Constant::Bool(
        (bs[byte_ix] & mask) != 0,
    )))
}

pub(super) fn write_bits(ctx: &mut BuiltinContext<'_>, args: Vec<CekValue>) -> BuiltinResult {
    let fun = DefaultFunction::WriteBits;
    let [a0, a1, a2] = args.as_slice() else {
        return Err(unlift_err("wrong argument count"));
    };
    let (bs, indices, bit) = (
        unlift_bytestring(a0)?,
        unlift_int_list(a1)?,
        unlift_bool(a2)?,
    );
    let cost = ctx
        .builtin_costs()
        .eval_three_lazy(fun, bs, ListLen(indices.len()), bit);
    spend(ctx, fun, cost)?;

    if ensurable_bytestring(ctx.semantics()) && bs.len() > MAX_WRITE_BITS_INPUT_LENGTH {
        ctx.log(format!(
            "writeBits: input too long (maximum is {MAX_WRITE_BITS_INPUT_LENGTH} bytes)"
        ));
        ctx.log(format!("Length: {}", bs.len()));
        return Err(builtin_failure(fun, "input exceeds 4096 bytes"));
    }
    if indices.is_empty() {
        return bs_out(bs.to_vec());
    }

    let bit_len = (bs.len() as u128) * 8;
    let mut out = bs.to_vec();
    for elem in indices.iter() {
        let Constant::Integer(i) = elem else {
            return Err(unlift_err(
                "expected integer element in writeBits index list",
            ));
        };
        let Some(ix) = u128::try_from(i).ok().filter(|&ix| ix < bit_len) else {
            ctx.log("writeBits: index out of bounds");
            ctx.log(format!("Index: {i}"));
            return Err(builtin_failure(fun, "index out of bounds"));
        };
        let (byte_ix, mask) = bit_pos(out.len(), ix);
        if bit {
            out[byte_ix] |= mask;
        } else {
            out[byte_ix] &= !mask;
        }
    }
    bs_out(out)
}

pub(super) fn replicate_byte(ctx: &mut BuiltinContext<'_>, args: Vec<CekValue>) -> BuiltinResult {
    let fun = DefaultFunction::ReplicateByte;
    let [a0, a1] = args.as_slice() else {
        return Err(unlift_err("wrong argument count"));
    };
    let len = unlift_int(a0)?;
    let byte = unlift_u8(ctx, a1)?;
    let cost = ctx
        .builtin_costs()
        .eval_two_lazy(fun, NumBytesCostedAsNumWords(len), byte);
    spend(ctx, fun, cost)?;

    if len.sign() == Sign::Negative {
        ctx.log("replicateByte: negative length requested");
        return Err(builtin_failure(fun, "negative length requested"));
    }
    let Some(n) = usize::try_from(len)
        .ok()
        .filter(|&n| n <= MAX_OUTPUT_LENGTH)
    else {
        ctx.log(format!(
            "replicateByte: requested length is too long (maximum is {MAX_OUTPUT_LENGTH} bytes)"
        ));
        ctx.log(format!("Length requested: {len}"));
        return Err(builtin_failure(fun, "requested length exceeds 8192 bytes"));
    };
    bs_out(vec![byte; n])
}

pub(super) fn shift_byte_string(
    ctx: &mut BuiltinContext<'_>,
    args: Vec<CekValue>,
) -> BuiltinResult {
    let fun = DefaultFunction::ShiftByteString;
    let [a0, a1] = args.as_slice() else {
        return Err(unlift_err("wrong argument count"));
    };
    let bs = unlift_bytestring(a0)?;
    let (is_neg, mag) = match unlift_shift_arg(ctx, fun, bs, a1)? {
        ShiftArg::Small(n) => (n < 0, Some(u128::from(n.unsigned_abs()))),
        ShiftArg::Big(n) => (
            n.sign() == Sign::Negative,
            (n.bit_len() <= 128).then(|| u128::try_from(&n.unsigned_abs()).unwrap()),
        ),
    };
    if bs.is_empty() || mag == Some(0) {
        return bs_out(bs.to_vec());
    }
    let bit_len = (bs.len() as u128) * 8;
    let Some(amount) = mag.filter(|&m| m < bit_len) else {
        return bs_out(vec![0u8; bs.len()]);
    };

    let (big, small) = ((amount / 8) as usize, (amount % 8) as u32);
    let mut out = vec![0u8; bs.len()];
    let copy_len = bs.len() - big;
    if is_neg {
        out[big..].copy_from_slice(&bs[..copy_len]);
        if small > 0 {
            let inv = 8 - small;
            for i in (big + 1..bs.len()).rev() {
                out[i] = (out[i] >> small) | (out[i - 1] << inv);
            }
            out[big] >>= small;
        }
    } else {
        out[..copy_len].copy_from_slice(&bs[big..]);
        if small > 0 {
            shift_left_bytes(&mut out[..copy_len], small);
        }
    }
    bs_out(out)
}

pub(super) fn rotate_byte_string(
    ctx: &mut BuiltinContext<'_>,
    args: Vec<CekValue>,
) -> BuiltinResult {
    let fun = DefaultFunction::RotateByteString;
    let [a0, a1] = args.as_slice() else {
        return Err(unlift_err("wrong argument count"));
    };
    let bs = unlift_bytestring(a0)?;
    let shift = unlift_shift_arg(ctx, fun, bs, a1)?;
    if bs.is_empty() {
        return bs_out(Vec::new());
    }
    let bit_len = (bs.len() as u128) * 8;
    let (is_neg, rem) = match shift {
        ShiftArg::Small(n) => (n < 0, u128::from(n.unsigned_abs()) % bit_len),
        ShiftArg::Big(n) => (
            n.sign() == Sign::Negative,
            u128::try_from(&(n.unsigned_abs() % UBig::from(bit_len))).expect("rem < bit_len"),
        ),
    };
    let reduced = if is_neg && rem != 0 {
        bit_len - rem
    } else {
        rem
    };
    if reduced == 0 {
        return bs_out(bs.to_vec());
    }

    let (big, small) = ((reduced / 8) as usize, (reduced % 8) as u32);
    let mut out = vec![0u8; bs.len()];
    let split = bs.len() - big;
    out[..split].copy_from_slice(&bs[big..]);
    out[split..].copy_from_slice(&bs[..big]);
    if small > 0 {
        let first = out[0];
        let last = bs.len() - 1;
        shift_left_bytes(&mut out, small);
        out[last] |= first >> (8 - small);
    }
    bs_out(out)
}

pub(super) fn count_set_bits(ctx: &mut BuiltinContext<'_>, args: Vec<CekValue>) -> BuiltinResult {
    let fun = DefaultFunction::CountSetBits;
    let [a0] = args.as_slice() else {
        return Err(unlift_err("wrong argument count"));
    };
    let bs = unlift_cbytestring(ctx, a0)?;
    let cost = ctx.builtin_costs().eval_one_lazy(fun, bs);
    spend(ctx, fun, cost)?;
    int_out(IBig::from(
        bs.iter().map(|b| u128::from(b.count_ones())).sum::<u128>(),
    ))
}

pub(super) fn find_first_set_bit(
    ctx: &mut BuiltinContext<'_>,
    args: Vec<CekValue>,
) -> BuiltinResult {
    let fun = DefaultFunction::FindFirstSetBit;
    let [a0] = args.as_slice() else {
        return Err(unlift_err("wrong argument count"));
    };
    let bs = unlift_cbytestring(ctx, a0)?;
    let cost = ctx.builtin_costs().eval_one_lazy(fun, bs);
    spend(ctx, fun, cost)?;
    for (offset, &byte) in bs.iter().rev().enumerate() {
        if byte != 0 {
            return int_out(IBig::from(
                (offset as u128) * 8 + u128::from(byte.trailing_zeros()),
            ));
        }
    }
    int_out(IBig::from(-1))
}

fn is_exp_mod_oob(x: &IBig) -> bool {
    let bits = x.bit_len();
    if bits <= EXP_MOD_MAX_BITS {
        return false;
    }
    if bits > EXP_MOD_MAX_BITS + 1 {
        return true;
    }
    // The only 8192-bit value in [-2^8191, 2^8191 - 1] is -2^8191 itself.
    !(x.sign() == Sign::Negative && x.trailing_zeros() == Some(EXP_MOD_MAX_BITS))
}

pub(super) fn exp_mod_integer(ctx: &mut BuiltinContext<'_>, args: Vec<CekValue>) -> BuiltinResult {
    let fun = DefaultFunction::ExpModInteger;
    let [a0, a1, a2] = args.as_slice() else {
        return Err(unlift_err("wrong argument count"));
    };
    let (a, e, m) = (unlift_int(a0)?, unlift_int(a1)?, unlift_int(a2)?);
    let cost = ctx.builtin_costs().eval_three_lazy(fun, a, e, m);
    spend(ctx, fun, cost)?;

    if m.sign() == Sign::Negative {
        ctx.log("expModInteger: negative modulus");
        return Err(builtin_failure(fun, "negative modulus"));
    }
    if m.is_zero() || m.bit_len() > EXP_MOD_MAX_BITS {
        ctx.log("expMod: invalid modulus");
        return Err(builtin_failure(fun, "invalid modulus"));
    }
    if *m == IBig::ONE {
        return int_out(IBig::ZERO);
    }
    if a.is_zero() && e.sign() == Sign::Negative {
        let msg = format!("expMod: 0 is not invertible modulo {m}");
        ctx.log(msg.clone());
        return Err(builtin_failure(fun, msg));
    }
    if is_exp_mod_oob(a) || is_exp_mod_oob(e) {
        ctx.log("expMod: out of bounds");
        return Err(builtin_failure(fun, "out of bounds"));
    }
    if e.is_zero() {
        return int_out(IBig::ONE);
    }

    let ring = ConstDivisor::new(m.unsigned_abs());
    let reduced = ring.reduce(a.clone());
    let exp = e.unsigned_abs();
    let res = if e.sign() == Sign::Negative {
        let Some(inv) = reduced.inv() else {
            let msg = format!("expMod: {a} is not invertible modulo {m}");
            ctx.log(msg.clone());
            return Err(builtin_failure(fun, msg));
        };
        inv.pow(&exp).residue()
    } else {
        reduced.pow(&exp).residue()
    };
    int_out(IBig::from(res))
}
