//! BLS12-381 built-in function implementations (CIP-381 and CIP-133).
//!
//! Mirrors `PlutusCore.Crypto.BLS12_381.{G1,G2,Pairing,Bounds}` and the
//! corresponding `toBuiltinMeaning` definitions in `PlutusCore.Default.Builtins`
//! (Plutus tag `1.73.0.0`).

use std::sync::LazyLock;

use dashu_int::{IBig, Sign, UBig};
use pallas_crypto::bls12_381;

use crate::uplc::cost::SemanticsVariant;
use crate::uplc::cost::size::{ExMemoryUsage, LazySize};
use crate::uplc::{
    Bls12_381G1Element, Bls12_381G2Element, Bls12_381MlResult, Constant, ConstantList,
    DefaultFunction, Type,
};

use super::{BuiltinContext, CekValue, MachineError};

/// Maximum message byte length accepted by `hashToGroup` under `ensurableByteString`
/// semantics variants (`PlutusCore.Default.Universe.Cardano.maxBoundByteString`).
const MAX_BOUND_BYTESTRING: usize = 65_536;

/// Prime subgroup order `r` of BLS12-381 `G1` and `G2`.
static SCALAR_PERIOD_UBIG: LazyLock<UBig> =
    LazyLock::new(|| UBig::from_be_bytes(&bls12_381::SCALAR_PERIOD));

/// Lower bound (`-2^4095`) for scalars in `multiScalarMul` and guarded `scalarMul`.
static MSM_SCALAR_LB: LazyLock<IBig> = LazyLock::new(|| -(IBig::ONE << 4095));

/// Upper bound (`2^4095 - 1`) for scalars in `multiScalarMul` and guarded `scalarMul`.
static MSM_SCALAR_UB: LazyLock<IBig> = LazyLock::new(|| (IBig::ONE << 4095) - IBig::ONE);

#[inline]
fn msm_scalar_out_of_bounds(n: &IBig) -> bool {
    n < &*MSM_SCALAR_LB || n > &*MSM_SCALAR_UB
}

/// Semantics variants where `CByteString` and bounded `scalarMul` apply
/// (`PlutusCore.Default.Builtins.ensurableByteString`).
#[inline]
const fn ensurable_bytestring(semantics: SemanticsVariant) -> bool {
    matches!(
        semantics,
        SemanticsVariant::D | SemanticsVariant::E | SemanticsVariant::F | SemanticsVariant::G
    )
}

#[inline]
fn usize_to_i64(n: usize) -> i64 {
    i64::try_from(n).unwrap_or(i64::MAX)
}

/// Reduces an arbitrary signed integer modulo `bls12_381::SCALAR_PERIOD` into
/// a big-endian 32-byte canonical scalar in `0..r`.
fn reduce_scalar(n: &IBig) -> [u8; 32] {
    let (sign, mag) = n.clone().into_parts();
    let period = &*SCALAR_PERIOD_UBIG;
    let rem = mag % period;
    let reduced = if sign == Sign::Negative && rem != UBig::ZERO {
        period - rem
    } else {
        rem
    };
    let be = reduced.to_be_bytes();
    debug_assert!(be.len() <= 32);
    let mut out = [0u8; 32];
    out[32 - be.len()..].copy_from_slice(&be);
    out
}

fn take_one(fun: DefaultFunction, args: Vec<CekValue>) -> Result<CekValue, MachineError> {
    let [a]: [CekValue; 1] = args.try_into().map_err(|v: Vec<CekValue>| {
        MachineError::UnliftingError(format!("{fun} expected 1 argument, got {}", v.len()))
    })?;
    Ok(a)
}

fn take_two(
    fun: DefaultFunction,
    args: Vec<CekValue>,
) -> Result<(CekValue, CekValue), MachineError> {
    let [a, b]: [CekValue; 2] = args.try_into().map_err(|v: Vec<CekValue>| {
        MachineError::UnliftingError(format!("{fun} expected 2 arguments, got {}", v.len()))
    })?;
    Ok((a, b))
}

fn unlift_constant<'a>(value: &'a CekValue, expected: &str) -> Result<&'a Constant, MachineError> {
    value.as_constant().ok_or_else(|| {
        MachineError::UnliftingError(format!("expected {expected}, got non-constant"))
    })
}

fn unlift_g1(value: &CekValue) -> Result<&Bls12_381G1Element, MachineError> {
    match unlift_constant(value, "bls12_381_G1_element")? {
        Constant::Bls12_381G1Element(p) => Ok(p),
        other => Err(MachineError::UnliftingError(format!(
            "expected bls12_381_G1_element, got {:?}",
            other.ty()
        ))),
    }
}

fn unlift_g2(value: &CekValue) -> Result<&Bls12_381G2Element, MachineError> {
    match unlift_constant(value, "bls12_381_G2_element")? {
        Constant::Bls12_381G2Element(p) => Ok(p),
        other => Err(MachineError::UnliftingError(format!(
            "expected bls12_381_G2_element, got {:?}",
            other.ty()
        ))),
    }
}

fn unlift_ml_result(value: &CekValue) -> Result<&Bls12_381MlResult, MachineError> {
    match unlift_constant(value, "bls12_381_mlresult")? {
        Constant::Bls12_381MlResult(m) => Ok(m),
        other => Err(MachineError::UnliftingError(format!(
            "expected bls12_381_mlresult, got {:?}",
            other.ty()
        ))),
    }
}

fn unlift_integer(value: &CekValue) -> Result<&IBig, MachineError> {
    match unlift_constant(value, "integer")? {
        Constant::Integer(n) => Ok(n),
        other => Err(MachineError::UnliftingError(format!(
            "expected integer, got {:?}",
            other.ty()
        ))),
    }
}

fn unlift_bytestring(value: &CekValue) -> Result<&[u8], MachineError> {
    match unlift_constant(value, "bytestring")? {
        Constant::ByteString(bs) => Ok(bs.as_slice()),
        other => Err(MachineError::UnliftingError(format!(
            "expected bytestring, got {:?}",
            other.ty()
        ))),
    }
}

fn unlift_cbytestring(value: &CekValue, enforce_bound: bool) -> Result<&[u8], MachineError> {
    let bs = unlift_bytestring(value)?;
    if enforce_bound && bs.len() > MAX_BOUND_BYTESTRING {
        return Err(MachineError::UnliftingError("ByteString overflow".into()));
    }
    Ok(bs)
}

fn unlift_list<'a>(
    value: &'a CekValue,
    expected_elem_ty: &Type,
) -> Result<&'a ConstantList, MachineError> {
    match unlift_constant(value, "list")? {
        Constant::List(elem_ty, items) if elem_ty.as_ref() == expected_elem_ty => Ok(items),
        Constant::List(elem_ty, _) => Err(MachineError::UnliftingError(format!(
            "expected list of {expected_elem_ty:?}, got list of {elem_ty:?}"
        ))),
        other => Err(MachineError::UnliftingError(format!(
            "expected list of {expected_elem_ty:?}, got {:?}",
            other.ty()
        ))),
    }
}

#[inline]
fn charge_one(
    ctx: &mut BuiltinContext<'_>,
    fun: DefaultFunction,
    x: impl ExMemoryUsage,
) -> Result<(), MachineError> {
    let cost = ctx
        .builtin_costs()
        .eval_one_lazy(fun, x)
        .ok_or(MachineError::MissingBuiltinCost(fun))?;
    ctx.spend(cost)
}

#[inline]
fn charge_two(
    ctx: &mut BuiltinContext<'_>,
    fun: DefaultFunction,
    x: impl ExMemoryUsage,
    y: impl ExMemoryUsage,
) -> Result<(), MachineError> {
    let cost = ctx
        .builtin_costs()
        .eval_two_lazy(fun, x, y)
        .ok_or(MachineError::MissingBuiltinCost(fun))?;
    ctx.spend(cost)
}

fn builtin_failure(fun: DefaultFunction, message: impl Into<String>) -> MachineError {
    MachineError::BuiltinFailure {
        builtin: fun,
        message: message.into(),
    }
}

fn collect_msm_scalars(
    scalars: &ConstantList,
    keep: usize,
    fun: DefaultFunction,
    bound_msg: &str,
) -> Result<Vec<[u8; 32]>, MachineError> {
    let mut reduced = Vec::with_capacity(keep);
    for (idx, item) in scalars.iter().enumerate() {
        let Constant::Integer(n) = item else {
            return Err(MachineError::UnliftingError(format!(
                "expected integer list element, got {:?}",
                item.ty()
            )));
        };
        if msm_scalar_out_of_bounds(n) {
            return Err(builtin_failure(fun, bound_msg));
        }
        if idx < keep {
            reduced.push(reduce_scalar(n));
        }
    }
    Ok(reduced)
}

// ---------------------------------------------------------------------------
// G1 builtins
// ---------------------------------------------------------------------------

pub(super) fn g1_add(
    ctx: &mut BuiltinContext<'_>,
    args: Vec<CekValue>,
) -> Result<CekValue, MachineError> {
    let (a, b) = take_two(DefaultFunction::Bls12_381G1Add, args)?;
    let a = unlift_g1(&a)?;
    let b = unlift_g1(&b)?;
    charge_two(ctx, DefaultFunction::Bls12_381G1Add, a, b)?;
    Ok(CekValue::constant(Constant::Bls12_381G1Element(
        Bls12_381G1Element::from(a.as_point().add(b.as_point())),
    )))
}

pub(super) fn g1_neg(
    ctx: &mut BuiltinContext<'_>,
    args: Vec<CekValue>,
) -> Result<CekValue, MachineError> {
    let a = take_one(DefaultFunction::Bls12_381G1Neg, args)?;
    let a = unlift_g1(&a)?;
    charge_one(ctx, DefaultFunction::Bls12_381G1Neg, a)?;
    Ok(CekValue::constant(Constant::Bls12_381G1Element(
        Bls12_381G1Element::from(a.as_point().neg()),
    )))
}

pub(super) fn g1_scalar_mul(
    ctx: &mut BuiltinContext<'_>,
    args: Vec<CekValue>,
) -> Result<CekValue, MachineError> {
    let fun = DefaultFunction::Bls12_381G1ScalarMul;
    let (n, p) = take_two(fun, args)?;
    let n = unlift_integer(&n)?;
    let p = unlift_g1(&p)?;
    charge_two(ctx, fun, n, p)?;
    if ensurable_bytestring(ctx.semantics()) && msm_scalar_out_of_bounds(n) {
        return Err(builtin_failure(
            fun,
            "Scalar exceeds 512-byte bound for G1.scalarMul",
        ));
    }
    Ok(CekValue::constant(Constant::Bls12_381G1Element(
        Bls12_381G1Element::from(p.as_point().scalar_mul(&reduce_scalar(n))),
    )))
}

pub(super) fn g1_equal(
    ctx: &mut BuiltinContext<'_>,
    args: Vec<CekValue>,
) -> Result<CekValue, MachineError> {
    let (a, b) = take_two(DefaultFunction::Bls12_381G1Equal, args)?;
    let a = unlift_g1(&a)?;
    let b = unlift_g1(&b)?;
    charge_two(ctx, DefaultFunction::Bls12_381G1Equal, a, b)?;
    Ok(CekValue::constant(Constant::Bool(
        a.as_point().equal(b.as_point()),
    )))
}

pub(super) fn g1_compress(
    ctx: &mut BuiltinContext<'_>,
    args: Vec<CekValue>,
) -> Result<CekValue, MachineError> {
    let a = take_one(DefaultFunction::Bls12_381G1Compress, args)?;
    let a = unlift_g1(&a)?;
    charge_one(ctx, DefaultFunction::Bls12_381G1Compress, a)?;
    Ok(CekValue::constant(Constant::ByteString(
        a.to_compressed().to_vec(),
    )))
}

pub(super) fn g1_uncompress(
    ctx: &mut BuiltinContext<'_>,
    args: Vec<CekValue>,
) -> Result<CekValue, MachineError> {
    let fun = DefaultFunction::Bls12_381G1Uncompress;
    let bs = take_one(fun, args)?;
    let bs = unlift_bytestring(&bs)?;
    charge_one(ctx, fun, bs)?;
    let point = Bls12_381G1Element::from_compressed(bs)
        .map_err(|err| builtin_failure(fun, err.to_string()))?;
    Ok(CekValue::constant(Constant::Bls12_381G1Element(point)))
}

pub(super) fn g1_hash_to_group(
    ctx: &mut BuiltinContext<'_>,
    args: Vec<CekValue>,
) -> Result<CekValue, MachineError> {
    let fun = DefaultFunction::Bls12_381G1HashToGroup;
    let (msg, dst) = take_two(fun, args)?;
    let msg = unlift_cbytestring(&msg, ensurable_bytestring(ctx.semantics()))?;
    let dst = unlift_bytestring(&dst)?;
    charge_two(ctx, fun, msg, dst)?;
    let point = bls12_381::G1::hash_to_group(msg, dst)
        .map_err(|err| builtin_failure(fun, err.to_string()))?;
    Ok(CekValue::constant(Constant::Bls12_381G1Element(
        Bls12_381G1Element::from(point),
    )))
}

pub(super) fn g1_multi_scalar_mul(
    ctx: &mut BuiltinContext<'_>,
    args: Vec<CekValue>,
) -> Result<CekValue, MachineError> {
    let fun = DefaultFunction::Bls12_381G1MultiScalarMul;
    let (scalars, points) = take_two(fun, args)?;
    let scalars = unlift_list(&scalars, &Type::Integer)?;
    let points = unlift_list(&points, &Type::Bls12_381G1Element)?;
    charge_two(
        ctx,
        fun,
        LazySize(|| usize_to_i64(scalars.len())),
        LazySize(|| usize_to_i64(points.len())),
    )?;
    let len = scalars.len().min(points.len());
    let reduced = collect_msm_scalars(
        scalars,
        len,
        fun,
        "Scalar exceeds 512-byte bound for G1.multiScalarMul",
    )?;
    if len == 0 {
        return Ok(CekValue::constant(Constant::Bls12_381G1Element(
            Bls12_381G1Element::zero(),
        )));
    }
    let mut pts = Vec::with_capacity(len);
    for item in points.iter().take(len) {
        let Constant::Bls12_381G1Element(p) = item else {
            return Err(MachineError::UnliftingError(format!(
                "expected bls12_381_G1_element list element, got {:?}",
                item.ty()
            )));
        };
        pts.push(p.as_point().clone());
    }
    Ok(CekValue::constant(Constant::Bls12_381G1Element(
        Bls12_381G1Element::from(bls12_381::G1::multi_scalar_mul(&reduced, &pts)),
    )))
}

// ---------------------------------------------------------------------------
// G2 builtins
// ---------------------------------------------------------------------------

pub(super) fn g2_add(
    ctx: &mut BuiltinContext<'_>,
    args: Vec<CekValue>,
) -> Result<CekValue, MachineError> {
    let (a, b) = take_two(DefaultFunction::Bls12_381G2Add, args)?;
    let a = unlift_g2(&a)?;
    let b = unlift_g2(&b)?;
    charge_two(ctx, DefaultFunction::Bls12_381G2Add, a, b)?;
    Ok(CekValue::constant(Constant::Bls12_381G2Element(
        Bls12_381G2Element::from(a.as_point().add(b.as_point())),
    )))
}

pub(super) fn g2_neg(
    ctx: &mut BuiltinContext<'_>,
    args: Vec<CekValue>,
) -> Result<CekValue, MachineError> {
    let a = take_one(DefaultFunction::Bls12_381G2Neg, args)?;
    let a = unlift_g2(&a)?;
    charge_one(ctx, DefaultFunction::Bls12_381G2Neg, a)?;
    Ok(CekValue::constant(Constant::Bls12_381G2Element(
        Bls12_381G2Element::from(a.as_point().neg()),
    )))
}

pub(super) fn g2_scalar_mul(
    ctx: &mut BuiltinContext<'_>,
    args: Vec<CekValue>,
) -> Result<CekValue, MachineError> {
    let fun = DefaultFunction::Bls12_381G2ScalarMul;
    let (n, p) = take_two(fun, args)?;
    let n = unlift_integer(&n)?;
    let p = unlift_g2(&p)?;
    charge_two(ctx, fun, n, p)?;
    if ensurable_bytestring(ctx.semantics()) && msm_scalar_out_of_bounds(n) {
        return Err(builtin_failure(
            fun,
            "Scalar exceeds 512-byte bound for G2.scalarMul",
        ));
    }
    Ok(CekValue::constant(Constant::Bls12_381G2Element(
        Bls12_381G2Element::from(p.as_point().scalar_mul(&reduce_scalar(n))),
    )))
}

pub(super) fn g2_equal(
    ctx: &mut BuiltinContext<'_>,
    args: Vec<CekValue>,
) -> Result<CekValue, MachineError> {
    let (a, b) = take_two(DefaultFunction::Bls12_381G2Equal, args)?;
    let a = unlift_g2(&a)?;
    let b = unlift_g2(&b)?;
    charge_two(ctx, DefaultFunction::Bls12_381G2Equal, a, b)?;
    Ok(CekValue::constant(Constant::Bool(
        a.as_point().equal(b.as_point()),
    )))
}

pub(super) fn g2_compress(
    ctx: &mut BuiltinContext<'_>,
    args: Vec<CekValue>,
) -> Result<CekValue, MachineError> {
    let a = take_one(DefaultFunction::Bls12_381G2Compress, args)?;
    let a = unlift_g2(&a)?;
    charge_one(ctx, DefaultFunction::Bls12_381G2Compress, a)?;
    Ok(CekValue::constant(Constant::ByteString(
        a.to_compressed().to_vec(),
    )))
}

pub(super) fn g2_uncompress(
    ctx: &mut BuiltinContext<'_>,
    args: Vec<CekValue>,
) -> Result<CekValue, MachineError> {
    let fun = DefaultFunction::Bls12_381G2Uncompress;
    let bs = take_one(fun, args)?;
    let bs = unlift_bytestring(&bs)?;
    charge_one(ctx, fun, bs)?;
    let point = Bls12_381G2Element::from_compressed(bs)
        .map_err(|err| builtin_failure(fun, err.to_string()))?;
    Ok(CekValue::constant(Constant::Bls12_381G2Element(point)))
}

pub(super) fn g2_hash_to_group(
    ctx: &mut BuiltinContext<'_>,
    args: Vec<CekValue>,
) -> Result<CekValue, MachineError> {
    let fun = DefaultFunction::Bls12_381G2HashToGroup;
    let (msg, dst) = take_two(fun, args)?;
    let msg = unlift_cbytestring(&msg, ensurable_bytestring(ctx.semantics()))?;
    let dst = unlift_bytestring(&dst)?;
    charge_two(ctx, fun, msg, dst)?;
    let point = bls12_381::G2::hash_to_group(msg, dst)
        .map_err(|err| builtin_failure(fun, err.to_string()))?;
    Ok(CekValue::constant(Constant::Bls12_381G2Element(
        Bls12_381G2Element::from(point),
    )))
}

pub(super) fn g2_multi_scalar_mul(
    ctx: &mut BuiltinContext<'_>,
    args: Vec<CekValue>,
) -> Result<CekValue, MachineError> {
    let fun = DefaultFunction::Bls12_381G2MultiScalarMul;
    let (scalars, points) = take_two(fun, args)?;
    let scalars = unlift_list(&scalars, &Type::Integer)?;
    let points = unlift_list(&points, &Type::Bls12_381G2Element)?;
    charge_two(
        ctx,
        fun,
        LazySize(|| usize_to_i64(scalars.len())),
        LazySize(|| usize_to_i64(points.len())),
    )?;
    let len = scalars.len().min(points.len());
    let reduced = collect_msm_scalars(
        scalars,
        len,
        fun,
        "Scalar exceeds 512-byte bound for G2.multiScalarMul",
    )?;
    if len == 0 {
        return Ok(CekValue::constant(Constant::Bls12_381G2Element(
            Bls12_381G2Element::zero(),
        )));
    }
    let mut pts = Vec::with_capacity(len);
    for item in points.iter().take(len) {
        let Constant::Bls12_381G2Element(p) = item else {
            return Err(MachineError::UnliftingError(format!(
                "expected bls12_381_G2_element list element, got {:?}",
                item.ty()
            )));
        };
        pts.push(p.as_point().clone());
    }
    Ok(CekValue::constant(Constant::Bls12_381G2Element(
        Bls12_381G2Element::from(bls12_381::G2::multi_scalar_mul(&reduced, &pts)),
    )))
}

// ---------------------------------------------------------------------------
// Pairing builtins
// ---------------------------------------------------------------------------

pub(super) fn miller_loop(
    ctx: &mut BuiltinContext<'_>,
    args: Vec<CekValue>,
) -> Result<CekValue, MachineError> {
    let (p, q) = take_two(DefaultFunction::Bls12_381MillerLoop, args)?;
    let p = unlift_g1(&p)?;
    let q = unlift_g2(&q)?;
    charge_two(ctx, DefaultFunction::Bls12_381MillerLoop, p, q)?;
    Ok(CekValue::constant(Constant::Bls12_381MlResult(
        Bls12_381MlResult::from(bls12_381::miller_loop(p.as_point(), q.as_point())),
    )))
}

pub(super) fn mul_ml_result(
    ctx: &mut BuiltinContext<'_>,
    args: Vec<CekValue>,
) -> Result<CekValue, MachineError> {
    let (a, b) = take_two(DefaultFunction::Bls12_381MulMlResult, args)?;
    let a = unlift_ml_result(&a)?;
    let b = unlift_ml_result(&b)?;
    charge_two(ctx, DefaultFunction::Bls12_381MulMlResult, a, b)?;
    Ok(CekValue::constant(Constant::Bls12_381MlResult(
        Bls12_381MlResult::from(a.as_ml_result().mul(b.as_ml_result())),
    )))
}

pub(super) fn final_verify(
    ctx: &mut BuiltinContext<'_>,
    args: Vec<CekValue>,
) -> Result<CekValue, MachineError> {
    let (a, b) = take_two(DefaultFunction::Bls12_381FinalVerify, args)?;
    let a = unlift_ml_result(&a)?;
    let b = unlift_ml_result(&b)?;
    charge_two(ctx, DefaultFunction::Bls12_381FinalVerify, a, b)?;
    Ok(CekValue::constant(Constant::Bool(bls12_381::final_verify(
        a.as_ml_result(),
        b.as_ml_result(),
    ))))
}
