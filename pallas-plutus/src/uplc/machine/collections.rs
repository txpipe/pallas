//! Pair, list, array, and `Data` built-in functions.

use std::sync::Arc;

use dashu_int::{IBig, UBig};
use pallas_codec::minicbor;
use pallas_codec::utils::{Int, KeyValuePairs, MaybeIndefArray};
use pallas_primitives::{BigInt, BoundedBytes, Constr, PlutusData};

use crate::uplc::cost::ExBudget;
use crate::uplc::cost::size::{ExMemoryUsage, IntegerCostedLiterally};
use crate::uplc::{Constant, ConstantList, DefaultFunction as F, SemanticsVariant, Type};

use super::{BuiltinContext, CekValue, MachineError};

const MAX_MULTI_INDEX_COUNT: usize = 1024;

type BuiltinResult = Result<CekValue, MachineError>;

fn take_args<const N: usize>(args: Vec<CekValue>) -> [CekValue; N] {
    args.try_into()
        .unwrap_or_else(|_| unreachable!("exact arity"))
}

fn unlift_err(msg: &str) -> MachineError {
    MachineError::UnliftingError(msg.into())
}

fn fail(builtin: F, message: impl Into<String>) -> MachineError {
    MachineError::BuiltinFailure {
        builtin,
        message: message.into(),
    }
}

fn charge(
    ctx: &mut BuiltinContext<'_>,
    fun: F,
    cost: Option<ExBudget>,
) -> Result<(), MachineError> {
    ctx.spend(cost.ok_or(MachineError::MissingBuiltinCost(fun))?)
}

fn charge_one(
    ctx: &mut BuiltinContext<'_>,
    fun: F,
    x: impl ExMemoryUsage,
) -> Result<(), MachineError> {
    charge(ctx, fun, ctx.builtin_costs().eval_one_lazy(fun, x))
}

fn charge_two(
    ctx: &mut BuiltinContext<'_>,
    fun: F,
    x: impl ExMemoryUsage,
    y: impl ExMemoryUsage,
) -> Result<(), MachineError> {
    charge(ctx, fun, ctx.builtin_costs().eval_two_lazy(fun, x, y))
}

fn charge_three(
    ctx: &mut BuiltinContext<'_>,
    fun: F,
    x: impl ExMemoryUsage,
    y: impl ExMemoryUsage,
    z: impl ExMemoryUsage,
) -> Result<(), MachineError> {
    charge(ctx, fun, ctx.builtin_costs().eval_three_lazy(fun, x, y, z))
}

fn unlift_const(v: CekValue) -> Result<Arc<Constant>, MachineError> {
    v.into_constant()
        .map_err(|_| unlift_err("expected a constant"))
}

fn unlift_int(v: CekValue) -> Result<Arc<Constant>, MachineError> {
    let c = unlift_const(v)?;
    matches!(c.as_ref(), Constant::Integer(_))
        .then_some(c)
        .ok_or_else(|| unlift_err("expected integer"))
}

fn unlift_bs(v: CekValue) -> Result<Arc<Constant>, MachineError> {
    let c = unlift_const(v)?;
    matches!(c.as_ref(), Constant::ByteString(_))
        .then_some(c)
        .ok_or_else(|| unlift_err("expected bytestring"))
}

fn unlift_unit(v: CekValue) -> Result<(), MachineError> {
    let c = unlift_const(v)?;
    matches!(c.as_ref(), Constant::Unit)
        .then_some(())
        .ok_or_else(|| unlift_err("expected unit"))
}

fn unlift_data(v: CekValue) -> Result<Arc<Constant>, MachineError> {
    let c = unlift_const(v)?;
    matches!(c.as_ref(), Constant::Data(_))
        .then_some(c)
        .ok_or_else(|| unlift_err("expected data"))
}

fn unlift_list_matching(
    v: CekValue,
    msg: &str,
    ty_ok: impl Fn(&Type) -> bool,
    item_ok: impl Fn(&Constant) -> bool,
) -> Result<Arc<Constant>, MachineError> {
    let c = unlift_const(v)?;
    match c.as_ref() {
        Constant::List(ty, items) if ty_ok(ty) && items.iter().all(item_ok) => Ok(c),
        _ => Err(unlift_err(msg)),
    }
}

fn is_data_pair(c: &Constant) -> bool {
    matches!(c, Constant::Pair(k, v) if matches!(k.as_ref(), Constant::Data(_)) && matches!(v.as_ref(), Constant::Data(_)))
}

fn unlift_data_list(v: CekValue) -> Result<Arc<Constant>, MachineError> {
    unlift_list_matching(
        v,
        "expected list of data",
        |t| *t == Type::Data,
        |x| matches!(x, Constant::Data(_)),
    )
}

fn unlift_pair_data_list(v: CekValue) -> Result<Arc<Constant>, MachineError> {
    unlift_list_matching(
        v,
        "expected list of data pairs",
        |t| matches!(t, Type::Pair(a, b) if **a == Type::Data && **b == Type::Data),
        is_data_pair,
    )
}

fn unlift_int_list(v: CekValue) -> Result<Arc<Constant>, MachineError> {
    unlift_list_matching(
        v,
        "expected list of integers",
        |t| *t == Type::Integer,
        |x| matches!(x, Constant::Integer(_)),
    )
}

fn as_int(c: &Constant) -> &IBig {
    match c {
        Constant::Integer(n) => n,
        _ => unreachable!("unlifted integer"),
    }
}

fn as_data(c: &Constant) -> &PlutusData {
    match c {
        Constant::Data(d) => d,
        _ => unreachable!("unlifted data"),
    }
}

fn as_list(c: &Constant) -> &ConstantList {
    match c {
        Constant::List(_, items) => items,
        _ => unreachable!("unlifted list"),
    }
}

fn data_ty() -> Arc<Type> {
    Arc::new(Type::Data)
}
fn pair_data_ty() -> Arc<Type> {
    Arc::new(Type::Pair(data_ty(), data_ty()))
}

fn constant_has_type(constant: &Constant, expected: &Type) -> bool {
    let mut stack = vec![(constant, expected)];
    while let Some((c, ty)) = stack.pop() {
        match (c, ty) {
            (Constant::Integer(_), Type::Integer)
            | (Constant::ByteString(_), Type::ByteString)
            | (Constant::String(_), Type::String)
            | (Constant::Unit, Type::Unit)
            | (Constant::Bool(_), Type::Bool)
            | (Constant::Data(_), Type::Data)
            | (Constant::Bls12_381G1Element(_), Type::Bls12_381G1Element)
            | (Constant::Bls12_381G2Element(_), Type::Bls12_381G2Element)
            | (Constant::Bls12_381MlResult(_), Type::Bls12_381MlResult)
            | (Constant::Value(_), Type::Value) => {}
            (Constant::List(ct, _), Type::List(et)) | (Constant::Array(ct, _), Type::Array(et)) => {
                if !Arc::ptr_eq(ct, et) && ct != et {
                    return false;
                }
            }
            (Constant::Pair(lf, ls), Type::Pair(rf, rs)) => {
                stack.push((ls, rs));
                stack.push((lf, rf));
            }
            _ => return false,
        }
    }
    true
}

fn constr_index(c: &Constr<PlutusData>) -> Result<u64, (u64, Option<u64>)> {
    match c.tag {
        121..=127 => Ok(c.tag - 121),
        1280..=1400 => Ok(c.tag - 1280 + 7),
        102 => c.any_constructor.ok_or((c.tag, None)),
        other => Err((other, c.any_constructor)),
    }
}

fn strip_zeros(bytes: &[u8]) -> &[u8] {
    bytes
        .iter()
        .position(|&b| b != 0)
        .map_or(&[], |pos| &bytes[pos..])
}

fn bytes_eq_u64(bytes: &[u8], expected: u64) -> bool {
    let s = strip_zeros(bytes);
    s.len() <= 8 && s.iter().fold(0u64, |acc, &b| (acc << 8) | u64::from(b)) == expected
}

fn bigint_eq(a: &BigInt, b: &BigInt) -> bool {
    match (a, b) {
        (BigInt::Int(x), BigInt::Int(y)) => i128::from(*x) == i128::from(*y),
        (BigInt::BigUInt(x), BigInt::BigUInt(y)) | (BigInt::BigNInt(x), BigInt::BigNInt(y)) => {
            strip_zeros(x) == strip_zeros(y)
        }
        (BigInt::BigUInt(_), BigInt::BigNInt(_)) | (BigInt::BigNInt(_), BigInt::BigUInt(_)) => {
            false
        }
        (BigInt::Int(x), BigInt::BigUInt(y)) | (BigInt::BigUInt(y), BigInt::Int(x)) => {
            let v = i128::from(*x);
            v >= 0 && bytes_eq_u64(y, v as u64)
        }
        (BigInt::Int(x), BigInt::BigNInt(y)) | (BigInt::BigNInt(y), BigInt::Int(x)) => {
            let v = i128::from(*x);
            v < 0 && bytes_eq_u64(y, (-1i128 - v) as u64)
        }
    }
}

/// Iterative, panic-free structural equality on `PlutusData`.
///
/// Ignores definite vs indefinite container encodings, preserves map entry
/// order, compares integers by exact mathematical value, and never panics on
/// malformed `Constr` tags.
pub(crate) fn plutus_data_eq(a: &PlutusData, b: &PlutusData) -> bool {
    let mut stack = vec![(a, b)];
    while let Some((left, right)) = stack.pop() {
        if std::ptr::eq(left, right) {
            continue;
        }
        match (left, right) {
            (PlutusData::Constr(lc), PlutusData::Constr(rc)) => {
                if constr_index(lc) != constr_index(rc) || lc.fields.len() != rc.fields.len() {
                    return false;
                }
                stack.extend(lc.fields.iter().rev().zip(rc.fields.iter().rev()));
            }
            (PlutusData::Map(lm), PlutusData::Map(rm)) => {
                if lm.len() != rm.len() {
                    return false;
                }
                for ((lk, lv), (rk, rv)) in lm.iter().rev().zip(rm.iter().rev()) {
                    stack.push((lv, rv));
                    stack.push((lk, rk));
                }
            }
            (PlutusData::Array(la), PlutusData::Array(ra)) => {
                if la.len() != ra.len() {
                    return false;
                }
                stack.extend(la.iter().rev().zip(ra.iter().rev()));
            }
            (PlutusData::BigInt(li), PlutusData::BigInt(ri)) => {
                if !bigint_eq(li, ri) {
                    return false;
                }
            }
            (PlutusData::BoundedBytes(lb), PlutusData::BoundedBytes(rb)) => {
                if lb.as_slice() != rb.as_slice() {
                    return false;
                }
            }
            _ => return false,
        }
    }
    true
}

fn ibig_to_plutus_bigint(n: &IBig) -> BigInt {
    if let Some(ci) = i128::try_from(n)
        .ok()
        .and_then(|v| minicbor::data::Int::try_from(v).ok())
    {
        return BigInt::Int(Int(ci));
    }
    if n > &IBig::from(0) {
        let (_, mag) = n.clone().into_parts();
        BigInt::BigUInt(BoundedBytes::from(mag.to_be_bytes().into_vec()))
    } else {
        let (_, mag) = (IBig::from(-1) - n).into_parts();
        BigInt::BigNInt(BoundedBytes::from(mag.to_be_bytes().into_vec()))
    }
}

fn plutus_bigint_to_ibig(n: &BigInt) -> IBig {
    match n {
        BigInt::Int(v) => IBig::from(i128::from(*v)),
        BigInt::BigUInt(bs) => IBig::from(UBig::from_be_bytes(bs)),
        BigInt::BigNInt(bs) => IBig::from(-1) - IBig::from(UBig::from_be_bytes(bs)),
    }
}

fn maybe_indef(items: Vec<PlutusData>) -> MaybeIndefArray<PlutusData> {
    if items.is_empty() {
        MaybeIndefArray::Def(items)
    } else {
        MaybeIndefArray::Indef(items)
    }
}

// Pairs

pub(super) fn fst_pair(ctx: &mut BuiltinContext<'_>, args: Vec<CekValue>) -> BuiltinResult {
    let [p] = take_args(args);
    let pair = unlift_const(p)?;
    charge_one(ctx, F::FstPair, pair.as_ref())?;
    match pair.as_ref() {
        Constant::Pair(fst, _) => Ok(CekValue::Constant(Arc::clone(fst))),
        _ => Err(unlift_err("expected a pair")),
    }
}

pub(super) fn snd_pair(ctx: &mut BuiltinContext<'_>, args: Vec<CekValue>) -> BuiltinResult {
    let [p] = take_args(args);
    let pair = unlift_const(p)?;
    charge_one(ctx, F::SndPair, pair.as_ref())?;
    match pair.as_ref() {
        Constant::Pair(_, snd) => Ok(CekValue::Constant(Arc::clone(snd))),
        _ => Err(unlift_err("expected a pair")),
    }
}

// Lists

pub(super) fn choose_list(ctx: &mut BuiltinContext<'_>, args: Vec<CekValue>) -> BuiltinResult {
    let [l, empty_br, cons_br] = take_args(args);
    let list = unlift_const(l)?;
    charge_three(ctx, F::ChooseList, list.as_ref(), 1u8, 1u8)?;
    match list.as_ref() {
        Constant::List(_, items) => Ok(if items.is_empty() { empty_br } else { cons_br }),
        _ => Err(unlift_err("expected a list")),
    }
}

pub(super) fn mk_cons(ctx: &mut BuiltinContext<'_>, args: Vec<CekValue>) -> BuiltinResult {
    let [e, l] = take_args(args);
    let elem = unlift_const(e)?;
    let list = unlift_const(l)?;
    charge_two(ctx, F::MkCons, elem.as_ref(), list.as_ref())?;
    match list.as_ref() {
        Constant::List(elem_ty, items) => {
            if !constant_has_type(&elem, elem_ty) {
                return Err(unlift_err("element type does not match list element type"));
            }
            Ok(CekValue::constant(Constant::List(
                Arc::clone(elem_ty),
                items.cons(elem),
            )))
        }
        _ => Err(unlift_err("expected a list")),
    }
}

pub(super) fn head_list(ctx: &mut BuiltinContext<'_>, args: Vec<CekValue>) -> BuiltinResult {
    let [l] = take_args(args);
    let list = unlift_const(l)?;
    charge_one(ctx, F::HeadList, list.as_ref())?;
    match list.as_ref() {
        Constant::List(_, items) => items
            .first()
            .map(|h| CekValue::Constant(Arc::clone(h)))
            .ok_or_else(|| fail(F::HeadList, "empty list")),
        _ => Err(unlift_err("expected a list")),
    }
}

pub(super) fn tail_list(ctx: &mut BuiltinContext<'_>, args: Vec<CekValue>) -> BuiltinResult {
    let [l] = take_args(args);
    let list = unlift_const(l)?;
    charge_one(ctx, F::TailList, list.as_ref())?;
    match list.as_ref() {
        Constant::List(elem_ty, items) => items
            .split_first()
            .map(|(_, tail)| CekValue::constant(Constant::List(Arc::clone(elem_ty), tail.clone())))
            .ok_or_else(|| fail(F::TailList, "empty list")),
        _ => Err(unlift_err("expected a list")),
    }
}

pub(super) fn null_list(ctx: &mut BuiltinContext<'_>, args: Vec<CekValue>) -> BuiltinResult {
    let [l] = take_args(args);
    let list = unlift_const(l)?;
    charge_one(ctx, F::NullList, list.as_ref())?;
    match list.as_ref() {
        Constant::List(_, items) => Ok(CekValue::constant(Constant::Bool(items.is_empty()))),
        _ => Err(unlift_err("expected a list")),
    }
}

pub(super) fn drop_list(ctx: &mut BuiltinContext<'_>, args: Vec<CekValue>) -> BuiltinResult {
    let [c, l] = take_args(args);
    let count = unlift_int(c)?;
    let list = unlift_const(l)?;
    let n = as_int(&count);
    charge_two(ctx, F::DropList, IntegerCostedLiterally(n), list.as_ref())?;
    match list.as_ref() {
        Constant::List(elem_ty, items) => {
            let result = if n <= &IBig::from(0) {
                items.clone()
            } else if let Ok(k) = usize::try_from(n)
                && k < items.len()
            {
                let mut cur = items;
                for _ in 0..k {
                    cur = cur.split_first().expect("k < items.len()").1;
                }
                cur.clone()
            } else {
                ConstantList::new()
            };
            Ok(CekValue::constant(Constant::List(
                Arc::clone(elem_ty),
                result,
            )))
        }
        _ => Err(unlift_err("expected a list")),
    }
}

// Arrays

pub(super) fn length_of_array(ctx: &mut BuiltinContext<'_>, args: Vec<CekValue>) -> BuiltinResult {
    let [a] = take_args(args);
    let arr = unlift_const(a)?;
    charge_one(ctx, F::LengthOfArray, arr.as_ref())?;
    match arr.as_ref() {
        Constant::Array(_, items) => Ok(CekValue::constant(Constant::Integer(IBig::from(
            items.len(),
        )))),
        _ => Err(unlift_err("expected an array")),
    }
}

pub(super) fn list_to_array(ctx: &mut BuiltinContext<'_>, args: Vec<CekValue>) -> BuiltinResult {
    let [l] = take_args(args);
    let list = unlift_const(l)?;
    charge_one(ctx, F::ListToArray, list.as_ref())?;
    match list.as_ref() {
        Constant::List(elem_ty, items) => Ok(CekValue::constant(Constant::Array(
            Arc::clone(elem_ty),
            items.iter().cloned().collect(),
        ))),
        _ => Err(unlift_err("expected a list")),
    }
}

pub(super) fn index_array(ctx: &mut BuiltinContext<'_>, args: Vec<CekValue>) -> BuiltinResult {
    let [a, i] = take_args(args);
    let arr = unlift_const(a)?;
    let idx_const = unlift_int(i)?;
    let idx = i64::try_from(as_int(&idx_const))
        .map_err(|_| unlift_err("array index is not within the bounds of Int64"))?;
    charge_two(ctx, F::IndexArray, arr.as_ref(), 1u8)?;
    match arr.as_ref() {
        Constant::Array(_, items) => usize::try_from(idx)
            .ok()
            .and_then(|k| items.get(k))
            .map(|item| CekValue::constant(item.clone()))
            .ok_or_else(|| fail(F::IndexArray, "array index out of bounds")),
        _ => Err(unlift_err("expected an array")),
    }
}

pub(super) fn multi_index_array(
    ctx: &mut BuiltinContext<'_>,
    args: Vec<CekValue>,
) -> BuiltinResult {
    let [a, idxs] = take_args(args);
    let arr = unlift_const(a)?;
    let idx_const = unlift_int_list(idxs)?;
    charge_two(ctx, F::MultiIndexArray, arr.as_ref(), idx_const.as_ref())?;
    let Constant::Array(elem_ty, items) = arr.as_ref() else {
        return Err(unlift_err("expected an array"));
    };
    let indices = as_list(&idx_const);
    if indices.len() > MAX_MULTI_INDEX_COUNT {
        return Err(fail(
            F::MultiIndexArray,
            format!("too many indices (maximum is {MAX_MULTI_INDEX_COUNT})"),
        ));
    }
    let mut out = Vec::with_capacity(indices.len());
    for entry in indices {
        let i = as_int(entry);
        let elem = usize::try_from(i)
            .ok()
            .and_then(|k| items.get(k))
            .ok_or_else(|| {
                fail(
                    F::MultiIndexArray,
                    format!("array index out of bounds: {i}"),
                )
            })?;
        out.push(elem.clone());
    }
    Ok(CekValue::constant(Constant::List(
        Arc::clone(elem_ty),
        out.into(),
    )))
}

// Data

pub(super) fn choose_data(ctx: &mut BuiltinContext<'_>, args: Vec<CekValue>) -> BuiltinResult {
    let [d_val, c_br, m_br, l_br, i_br, b_br] = take_args(args);
    let data = unlift_data(d_val)?;
    charge(
        ctx,
        F::ChooseData,
        ctx.builtin_costs()
            .eval_six_lazy(F::ChooseData, as_data(&data), 1u8, 1u8, 1u8, 1u8, 1u8),
    )?;
    Ok(match as_data(&data) {
        PlutusData::Constr(_) => c_br,
        PlutusData::Map(_) => m_br,
        PlutusData::Array(_) => l_br,
        PlutusData::BigInt(_) => i_br,
        PlutusData::BoundedBytes(_) => b_br,
    })
}

pub(super) fn constr_data(ctx: &mut BuiltinContext<'_>, args: Vec<CekValue>) -> BuiltinResult {
    let [t, f] = take_args(args);
    let tag_const = unlift_int(t)?;
    let tag_big = as_int(&tag_const);
    let enforces_u64 = matches!(
        ctx.semantics(),
        SemanticsVariant::D | SemanticsVariant::E | SemanticsVariant::F | SemanticsVariant::G
    );
    let checked = if enforces_u64 {
        Some(
            u64::try_from(tag_big)
                .map_err(|_| unlift_err("constructor tag is not within the bounds of Word64"))?,
        )
    } else {
        None
    };
    let fields_const = unlift_data_list(f)?;
    match checked {
        Some(u) => charge_two(ctx, F::ConstrData, u, fields_const.as_ref())?,
        None => charge_two(ctx, F::ConstrData, tag_big, fields_const.as_ref())?,
    }
    // `pallas_primitives::Constr` stores tags as `u64`, so earlier variants
    // cannot represent out-of-range tags in `Constant::Data`.
    let index = match checked {
        Some(u) => u,
        None => u64::try_from(tag_big)
            .map_err(|_| fail(F::ConstrData, "constructor tag outside u64 range"))?,
    };
    let (tag, any_constructor) = match index {
        0..=6 => (121 + index, None),
        7..=127 => (1280 + (index - 7), None),
        _ => (102, Some(index)),
    };
    let fields = maybe_indef(
        as_list(&fields_const)
            .iter()
            .map(|x| as_data(x).clone())
            .collect(),
    );
    Ok(CekValue::constant(Constant::Data(PlutusData::Constr(
        Constr {
            tag,
            any_constructor,
            fields,
        },
    ))))
}

pub(super) fn map_data(ctx: &mut BuiltinContext<'_>, args: Vec<CekValue>) -> BuiltinResult {
    let [e] = take_args(args);
    let entries_const = unlift_pair_data_list(e)?;
    charge_one(ctx, F::MapData, entries_const.as_ref())?;
    let pairs = as_list(&entries_const)
        .iter()
        .map(|item| match item {
            Constant::Pair(k, v) => (as_data(k).clone(), as_data(v).clone()),
            _ => unreachable!("unlifted list of data pairs"),
        })
        .collect();
    Ok(CekValue::constant(Constant::Data(PlutusData::Map(
        KeyValuePairs::Def(pairs),
    ))))
}

pub(super) fn list_data(ctx: &mut BuiltinContext<'_>, args: Vec<CekValue>) -> BuiltinResult {
    let [l] = take_args(args);
    let items_const = unlift_data_list(l)?;
    charge_one(ctx, F::ListData, items_const.as_ref())?;
    let items = as_list(&items_const)
        .iter()
        .map(|x| as_data(x).clone())
        .collect();
    Ok(CekValue::constant(Constant::Data(PlutusData::Array(
        maybe_indef(items),
    ))))
}

pub(super) fn i_data(ctx: &mut BuiltinContext<'_>, args: Vec<CekValue>) -> BuiltinResult {
    let [i] = take_args(args);
    let int_const = unlift_int(i)?;
    let n = as_int(&int_const);
    charge_one(ctx, F::IData, n)?;
    Ok(CekValue::constant(Constant::Data(PlutusData::BigInt(
        ibig_to_plutus_bigint(n),
    ))))
}

pub(super) fn b_data(ctx: &mut BuiltinContext<'_>, args: Vec<CekValue>) -> BuiltinResult {
    let [b] = take_args(args);
    let bs_const = unlift_bs(b)?;
    let Constant::ByteString(bs) = bs_const.as_ref() else {
        unreachable!("unlifted bytestring")
    };
    charge_one(ctx, F::BData, bs.as_slice())?;
    Ok(CekValue::constant(Constant::Data(
        PlutusData::BoundedBytes(BoundedBytes::from(bs.clone())),
    )))
}

pub(super) fn un_constr_data(ctx: &mut BuiltinContext<'_>, args: Vec<CekValue>) -> BuiltinResult {
    let [d_val] = take_args(args);
    let data_const = unlift_data(d_val)?;
    let d = as_data(&data_const);
    charge_one(ctx, F::UnConstrData, d)?;
    let PlutusData::Constr(c) = d else {
        return Err(fail(F::UnConstrData, "expected Constr constructor"));
    };
    let idx = constr_index(c)
        .map_err(|(tag, _)| fail(F::UnConstrData, format!("malformed Constr tag {tag}")))?;
    let fields: ConstantList = c.fields.iter().cloned().map(Constant::Data).collect();
    Ok(CekValue::constant(Constant::Pair(
        Arc::new(Constant::Integer(IBig::from(idx))),
        Arc::new(Constant::List(data_ty(), fields)),
    )))
}

pub(super) fn un_map_data(ctx: &mut BuiltinContext<'_>, args: Vec<CekValue>) -> BuiltinResult {
    let [d_val] = take_args(args);
    let data_const = unlift_data(d_val)?;
    let d = as_data(&data_const);
    charge_one(ctx, F::UnMapData, d)?;
    let PlutusData::Map(kvs) = d else {
        return Err(fail(F::UnMapData, "expected Map constructor"));
    };
    let entries: ConstantList = kvs
        .iter()
        .map(|(k, v)| {
            Constant::Pair(
                Arc::new(Constant::Data(k.clone())),
                Arc::new(Constant::Data(v.clone())),
            )
        })
        .collect();
    Ok(CekValue::constant(Constant::List(pair_data_ty(), entries)))
}

pub(super) fn un_list_data(ctx: &mut BuiltinContext<'_>, args: Vec<CekValue>) -> BuiltinResult {
    let [d_val] = take_args(args);
    let data_const = unlift_data(d_val)?;
    let d = as_data(&data_const);
    charge_one(ctx, F::UnListData, d)?;
    let PlutusData::Array(xs) = d else {
        return Err(fail(F::UnListData, "expected List constructor"));
    };
    let items: ConstantList = xs.iter().cloned().map(Constant::Data).collect();
    Ok(CekValue::constant(Constant::List(data_ty(), items)))
}

pub(super) fn un_i_data(ctx: &mut BuiltinContext<'_>, args: Vec<CekValue>) -> BuiltinResult {
    let [d_val] = take_args(args);
    let data_const = unlift_data(d_val)?;
    let d = as_data(&data_const);
    charge_one(ctx, F::UnIData, d)?;
    let PlutusData::BigInt(n) = d else {
        return Err(fail(F::UnIData, "expected I constructor"));
    };
    Ok(CekValue::constant(Constant::Integer(
        plutus_bigint_to_ibig(n),
    )))
}

pub(super) fn un_b_data(ctx: &mut BuiltinContext<'_>, args: Vec<CekValue>) -> BuiltinResult {
    let [d_val] = take_args(args);
    let data_const = unlift_data(d_val)?;
    let d = as_data(&data_const);
    charge_one(ctx, F::UnBData, d)?;
    let PlutusData::BoundedBytes(bs) = d else {
        return Err(fail(F::UnBData, "expected B constructor"));
    };
    Ok(CekValue::constant(Constant::ByteString(
        bs.as_slice().to_vec(),
    )))
}

pub(super) fn equals_data(ctx: &mut BuiltinContext<'_>, args: Vec<CekValue>) -> BuiltinResult {
    let [a_val, b_val] = take_args(args);
    let a = unlift_data(a_val)?;
    let b = unlift_data(b_val)?;
    let (da, db) = (as_data(&a), as_data(&b));
    charge_two(ctx, F::EqualsData, da, db)?;
    Ok(CekValue::constant(Constant::Bool(plutus_data_eq(da, db))))
}

pub(super) fn mk_pair_data(ctx: &mut BuiltinContext<'_>, args: Vec<CekValue>) -> BuiltinResult {
    let [a_val, b_val] = take_args(args);
    let a = unlift_data(a_val)?;
    let b = unlift_data(b_val)?;
    charge_two(ctx, F::MkPairData, as_data(&a), as_data(&b))?;
    Ok(CekValue::constant(Constant::Pair(a, b)))
}

pub(super) fn mk_nil_data(ctx: &mut BuiltinContext<'_>, args: Vec<CekValue>) -> BuiltinResult {
    let [u] = take_args(args);
    unlift_unit(u)?;
    charge_one(ctx, F::MkNilData, ())?;
    Ok(CekValue::constant(Constant::List(
        data_ty(),
        ConstantList::new(),
    )))
}

pub(super) fn mk_nil_pair_data(ctx: &mut BuiltinContext<'_>, args: Vec<CekValue>) -> BuiltinResult {
    let [u] = take_args(args);
    unlift_unit(u)?;
    charge_one(ctx, F::MkNilPairData, ())?;
    Ok(CekValue::constant(Constant::List(
        pair_data_ty(),
        ConstantList::new(),
    )))
}

pub(super) fn serialise_data(ctx: &mut BuiltinContext<'_>, args: Vec<CekValue>) -> BuiltinResult {
    let [d_val] = take_args(args);
    let data_const = unlift_data(d_val)?;
    let d = as_data(&data_const);
    charge_one(ctx, F::SerialiseData, d)?;
    let mut buf = Vec::new();
    let mut enc = minicbor::Encoder::new(&mut buf);
    d.encode_canonical(&mut enc)
        .map_err(|err| fail(F::SerialiseData, err.to_string()))?;
    Ok(CekValue::constant(Constant::ByteString(buf)))
}
