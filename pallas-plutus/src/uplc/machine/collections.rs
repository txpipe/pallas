//! Pair, list, array, and `Data` built-in functions.

use std::sync::Arc;

use dashu_int::IBig;
use pallas_codec::minicbor;

use crate::uplc::cost::ExBudget;
use crate::uplc::cost::size::{ExMemoryUsage, IntegerCostedLiterally};
use crate::uplc::{
    Constant, ConstantArray, ConstantList, Data, DataList, DataPairList, DataView,
    DefaultFunction as F, SemanticsVariant, Type,
};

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
    let limit = ctx.restricting_remaining();
    charge(
        ctx,
        fun,
        ctx.builtin_costs().eval_one_lazy_bounded(fun, x, limit),
    )
}

fn charge_two(
    ctx: &mut BuiltinContext<'_>,
    fun: F,
    x: impl ExMemoryUsage,
    y: impl ExMemoryUsage,
) -> Result<(), MachineError> {
    let limit = ctx.restricting_remaining();
    charge(
        ctx,
        fun,
        ctx.builtin_costs().eval_two_lazy_bounded(fun, x, y, limit),
    )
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
    items_ok: impl Fn(&ConstantList) -> bool,
) -> Result<Arc<Constant>, MachineError> {
    let c = unlift_const(v)?;
    match c.as_ref() {
        Constant::List(ty, items) if ty_ok(ty) && items_ok(items) => Ok(c),
        _ => Err(unlift_err(msg)),
    }
}

fn unlift_data_list(v: CekValue) -> Result<Arc<Constant>, MachineError> {
    unlift_list_matching(
        v,
        "expected list of data",
        |t| *t == Type::Data,
        ConstantList::all_data,
    )
}

fn unlift_pair_data_list(v: CekValue) -> Result<Arc<Constant>, MachineError> {
    unlift_list_matching(
        v,
        "expected list of data pairs",
        |t| matches!(t, Type::Pair(a, b) if **a == Type::Data && **b == Type::Data),
        ConstantList::all_data_pairs,
    )
}

fn unlift_int_list(v: CekValue) -> Result<Arc<Constant>, MachineError> {
    unlift_list_matching(
        v,
        "expected list of integers",
        |t| *t == Type::Integer,
        ConstantList::all_integers,
    )
}

fn as_int(c: &Constant) -> &IBig {
    match c {
        Constant::Integer(n) => n,
        _ => unreachable!("unlifted integer"),
    }
}

fn as_data(c: &Constant) -> &Data {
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
        Constant::List(elem_ty, items) => {
            let array: ConstantArray = items.iter_arcs().map(Arc::clone).collect();
            Ok(CekValue::constant(Constant::Array(
                Arc::clone(elem_ty),
                array,
            )))
        }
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
            .map(|item| CekValue::Constant(Arc::clone(item)))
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
    let mut out = Vec::with_capacity(indices.len().min(MAX_MULTI_INDEX_COUNT));
    for (n, entry) in indices.iter().enumerate() {
        if n >= MAX_MULTI_INDEX_COUNT {
            let msg = format!("too many indices (maximum is {MAX_MULTI_INDEX_COUNT})");
            ctx.log(format!("multiIndexArray: {msg}"));
            return Err(fail(F::MultiIndexArray, msg));
        }
        let i = as_int(entry);
        let Some(elem) = usize::try_from(i).ok().and_then(|k| items.get(k)) else {
            ctx.log("multiIndexArray: array index out of bounds");
            ctx.log(format!("Index: {i}"));
            return Err(fail(
                F::MultiIndexArray,
                format!("array index out of bounds: {i}"),
            ));
        };
        out.push(Arc::clone(elem));
    }
    Ok(CekValue::constant(Constant::List(
        Arc::clone(elem_ty),
        out.into_iter().collect(),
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
    Ok(match as_data(&data).view() {
        DataView::Constr(_, _) => c_br,
        DataView::Map(_) => m_br,
        DataView::List(_) => l_br,
        DataView::I(_) => i_br,
        DataView::B(_) => b_br,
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
    let fields =
        DataList::from_constant_list(as_list(&fields_const).clone()).expect("unlifted data list");
    Ok(CekValue::constant(Constant::Data(Data::from_constr_parts(
        tag_const, fields,
    ))))
}

pub(super) fn map_data(ctx: &mut BuiltinContext<'_>, args: Vec<CekValue>) -> BuiltinResult {
    let [e] = take_args(args);
    let entries_const = unlift_pair_data_list(e)?;
    charge_one(ctx, F::MapData, entries_const.as_ref())?;
    let entries = DataPairList::from_constant_list(as_list(&entries_const).clone())
        .expect("unlifted list of data pairs");
    Ok(CekValue::constant(Constant::Data(Data::map(entries))))
}

pub(super) fn list_data(ctx: &mut BuiltinContext<'_>, args: Vec<CekValue>) -> BuiltinResult {
    let [l] = take_args(args);
    let items_const = unlift_data_list(l)?;
    charge_one(ctx, F::ListData, items_const.as_ref())?;
    let items =
        DataList::from_constant_list(as_list(&items_const).clone()).expect("unlifted data list");
    Ok(CekValue::constant(Constant::Data(Data::list(items))))
}

pub(super) fn i_data(ctx: &mut BuiltinContext<'_>, args: Vec<CekValue>) -> BuiltinResult {
    let [i] = take_args(args);
    let int_const = unlift_int(i)?;
    charge_one(ctx, F::IData, as_int(&int_const))?;
    Ok(CekValue::constant(Constant::Data(Data::from_int_constant(
        int_const,
    ))))
}

pub(super) fn b_data(ctx: &mut BuiltinContext<'_>, args: Vec<CekValue>) -> BuiltinResult {
    let [b] = take_args(args);
    let bs_const = unlift_bs(b)?;
    let Constant::ByteString(bs) = bs_const.as_ref() else {
        unreachable!("unlifted bytestring")
    };
    charge_one(ctx, F::BData, bs.as_slice())?;
    Ok(CekValue::constant(Constant::Data(Data::from_bs_constant(
        bs_const,
    ))))
}

pub(super) fn un_constr_data(ctx: &mut BuiltinContext<'_>, args: Vec<CekValue>) -> BuiltinResult {
    let [d_val] = take_args(args);
    let data_const = unlift_data(d_val)?;
    let d = as_data(&data_const);
    charge_one(ctx, F::UnConstrData, d)?;
    let Some((tag, fields)) = d.constr_parts() else {
        return Err(fail(F::UnConstrData, "expected Constr constructor"));
    };
    Ok(CekValue::constant(Constant::Pair(
        Arc::clone(tag),
        Arc::new(Constant::List(data_ty(), fields.as_constant_list().clone())),
    )))
}

pub(super) fn un_map_data(ctx: &mut BuiltinContext<'_>, args: Vec<CekValue>) -> BuiltinResult {
    let [d_val] = take_args(args);
    let data_const = unlift_data(d_val)?;
    let d = as_data(&data_const);
    charge_one(ctx, F::UnMapData, d)?;
    let DataView::Map(entries) = d.view() else {
        return Err(fail(F::UnMapData, "expected Map constructor"));
    };
    Ok(CekValue::constant(Constant::List(
        pair_data_ty(),
        entries.as_constant_list().clone(),
    )))
}

pub(super) fn un_list_data(ctx: &mut BuiltinContext<'_>, args: Vec<CekValue>) -> BuiltinResult {
    let [d_val] = take_args(args);
    let data_const = unlift_data(d_val)?;
    let d = as_data(&data_const);
    charge_one(ctx, F::UnListData, d)?;
    let DataView::List(items) = d.view() else {
        return Err(fail(F::UnListData, "expected List constructor"));
    };
    Ok(CekValue::constant(Constant::List(
        data_ty(),
        items.as_constant_list().clone(),
    )))
}

pub(super) fn un_i_data(ctx: &mut BuiltinContext<'_>, args: Vec<CekValue>) -> BuiltinResult {
    let [d_val] = take_args(args);
    let data_const = unlift_data(d_val)?;
    let d = as_data(&data_const);
    charge_one(ctx, F::UnIData, d)?;
    let Some(int_const) = d.int_constant() else {
        return Err(fail(F::UnIData, "expected I constructor"));
    };
    Ok(CekValue::Constant(Arc::clone(int_const)))
}

pub(super) fn un_b_data(ctx: &mut BuiltinContext<'_>, args: Vec<CekValue>) -> BuiltinResult {
    let [d_val] = take_args(args);
    let data_const = unlift_data(d_val)?;
    let d = as_data(&data_const);
    charge_one(ctx, F::UnBData, d)?;
    let Some(bs_const) = d.bs_constant() else {
        return Err(fail(F::UnBData, "expected B constructor"));
    };
    Ok(CekValue::Constant(Arc::clone(bs_const)))
}

pub(super) fn equals_data(ctx: &mut BuiltinContext<'_>, args: Vec<CekValue>) -> BuiltinResult {
    let [a_val, b_val] = take_args(args);
    let a = unlift_data(a_val)?;
    let b = unlift_data(b_val)?;
    let (da, db) = (as_data(&a), as_data(&b));
    charge_two(ctx, F::EqualsData, da, db)?;
    Ok(CekValue::constant(Constant::Bool(da == db)))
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::uplc::cost::CostModel;
    use crate::uplc::machine::BudgetTracker;

    #[test]
    fn collection_and_data_builtins_share_payloads_by_pointer() {
        let costs = CostModel::unit();
        let mut budget = BudgetTracker::counting(&costs.machine, 200);
        let mut logs = Vec::new();
        let mut ctx = BuiltinContext::new(&costs, &mut budget, &mut logs);

        let big_int = Arc::new(Constant::Integer(IBig::from(123_456)));
        let big_bs = Arc::new(Constant::ByteString(vec![0xab; 128]));
        let data_i = i_data(&mut ctx, vec![CekValue::Constant(Arc::clone(&big_int))])
            .unwrap()
            .into_constant()
            .unwrap();
        let data_b = b_data(&mut ctx, vec![CekValue::Constant(Arc::clone(&big_bs))])
            .unwrap()
            .into_constant()
            .unwrap();

        let un_i = un_i_data(&mut ctx, vec![CekValue::Constant(Arc::clone(&data_i))])
            .unwrap()
            .into_constant()
            .unwrap();
        let un_b = un_b_data(&mut ctx, vec![CekValue::Constant(Arc::clone(&data_b))])
            .unwrap()
            .into_constant()
            .unwrap();
        assert!(Arc::ptr_eq(&un_i, &big_int));
        assert!(Arc::ptr_eq(&un_b, &big_bs));

        let data_list = ConstantList::new()
            .cons(Arc::clone(&data_b))
            .cons(Arc::clone(&data_i));
        let data_list_const = Arc::new(Constant::List(data_ty(), data_list.clone()));

        let wrapped_list = list_data(
            &mut ctx,
            vec![CekValue::Constant(Arc::clone(&data_list_const))],
        )
        .unwrap()
        .into_constant()
        .unwrap();
        let unwrapped_list = un_list_data(&mut ctx, vec![CekValue::Constant(wrapped_list)])
            .unwrap()
            .into_constant()
            .unwrap();
        assert!(as_list(&unwrapped_list).ptr_eq(&data_list));

        let wrapped_constr = constr_data(
            &mut ctx,
            vec![
                CekValue::Constant(Arc::clone(&big_int)),
                CekValue::Constant(Arc::clone(&data_list_const)),
            ],
        )
        .unwrap()
        .into_constant()
        .unwrap();
        let unwrapped_constr = un_constr_data(&mut ctx, vec![CekValue::Constant(wrapped_constr)])
            .unwrap()
            .into_constant()
            .unwrap();
        let Constant::Pair(out_tag, out_fields) = unwrapped_constr.as_ref() else {
            panic!("expected pair");
        };
        assert!(Arc::ptr_eq(out_tag, &big_int));
        assert!(as_list(out_fields).ptr_eq(&data_list));

        let pair_list = ConstantList::new().cons(Arc::new(Constant::Pair(
            Arc::clone(&data_i),
            Arc::clone(&data_b),
        )));
        let pair_list_const = Arc::new(Constant::List(pair_data_ty(), pair_list.clone()));
        let wrapped_map = map_data(&mut ctx, vec![CekValue::Constant(pair_list_const)])
            .unwrap()
            .into_constant()
            .unwrap();
        let unwrapped_map = un_map_data(&mut ctx, vec![CekValue::Constant(wrapped_map)])
            .unwrap()
            .into_constant()
            .unwrap();
        assert!(as_list(&unwrapped_map).ptr_eq(&pair_list));

        let arr = list_to_array(&mut ctx, vec![CekValue::Constant(data_list_const)])
            .unwrap()
            .into_constant()
            .unwrap();
        let idx0 = index_array(
            &mut ctx,
            vec![
                CekValue::Constant(Arc::clone(&arr)),
                CekValue::constant(Constant::Integer(IBig::from(0))),
            ],
        )
        .unwrap()
        .into_constant()
        .unwrap();
        assert!(Arc::ptr_eq(&idx0, &data_i));

        let multi = multi_index_array(
            &mut ctx,
            vec![
                CekValue::Constant(arr),
                CekValue::constant(Constant::List(
                    Arc::new(Type::Integer),
                    vec![
                        Constant::Integer(IBig::from(1)),
                        Constant::Integer(IBig::from(0)),
                    ]
                    .into(),
                )),
            ],
        )
        .unwrap()
        .into_constant()
        .unwrap();
        let arcs: Vec<&Arc<Constant>> = as_list(&multi).iter_arcs().collect();
        assert_eq!(arcs.len(), 2);
        assert!(Arc::ptr_eq(arcs[0], &data_b));
        assert!(Arc::ptr_eq(arcs[1], &data_i));
    }

    fn build_shared_dags(levels: usize) -> [Data; 3] {
        let mut list_dag = Data::integer(0);
        let mut constr_dag = Data::integer(0);
        let mut map_dag = Data::integer(0);
        for _ in 0..levels {
            let l_arc = Arc::new(Constant::Data(list_dag));
            let l_pair = ConstantList::new().cons(Arc::clone(&l_arc)).cons(l_arc);
            list_dag = Data::list(crate::uplc::DataList::from_constant_list(l_pair).expect("data"));

            let c_arc = Arc::new(Constant::Data(constr_dag));
            let c_pair = ConstantList::new().cons(Arc::clone(&c_arc)).cons(c_arc);
            constr_dag = Data::from_constr_parts(
                Arc::new(Constant::Integer(IBig::from(0))),
                crate::uplc::DataList::from_constant_list(c_pair).expect("data"),
            );

            let m_arc = Arc::new(Constant::Data(map_dag));
            let m_entry = Arc::new(Constant::Pair(Arc::clone(&m_arc), m_arc));
            let m_pair = ConstantList::new().cons(Arc::clone(&m_entry)).cons(m_entry);
            map_dag =
                Data::map(crate::uplc::DataPairList::from_constant_list(m_pair).expect("pairs"));
        }
        [list_dag, constr_dag, map_dag]
    }

    fn apply_builtin(fun: F, args: Vec<Constant>) -> crate::uplc::Program {
        let mut term = crate::uplc::Term::Builtin(fun);
        for arg in args {
            term = crate::uplc::Term::Apply {
                function: Arc::new(term),
                argument: Arc::new(crate::uplc::Term::Constant(Arc::new(arg))),
            };
        }
        crate::uplc::Program {
            version: (1, 1, 0),
            term,
        }
    }

    #[test]
    fn cached_data_summaries_match_streams_across_variants() {
        use crate::uplc::cost::size::SizeStream;

        let leaf_i = Data::integer(IBig::from(-123_456_789_012_345_678_901i128));
        let leaf_b = Data::bytes(vec![0x5a; 73]);
        let list = Data::list(vec![leaf_i.clone(), leaf_b.clone()]);
        let constr = Data::constr(IBig::from(1u128 << 70), vec![list.clone(), leaf_i.clone()]);
        let map = Data::map(vec![
            (leaf_i.clone(), leaf_b.clone()),
            (constr.clone(), list.clone()),
        ]);

        for d in [&leaf_i, &leaf_b, &list, &constr, &map] {
            let expected_size = SizeStream::uplc_data(d).fold(0i64, i64::saturating_add);
            let expected_nodes = SizeStream::uplc_data_nodes(d).fold(0i64, i64::saturating_add);
            assert_eq!(d.cached_memory_usage(), expected_size);
            assert_eq!(d.cached_node_count(), expected_nodes);
        }
    }

    #[test]
    fn data_builtins_bound_admission_work_and_cache_zero_chunks_on_shared_dags() {
        use crate::uplc::cost::BuiltinCostingFun;
        use crate::uplc::cost::function::{
            CostingFun, ModelOneArgument, ModelTwoArguments, OneVariableLinear, chunks_cached,
            reset_chunk_cache_counter,
        };
        use crate::uplc::cost::size::{data_nodes_visited, reset_visit_counters};

        let mut costs = CostModel::unit();
        costs
            .builtins
            .set(
                F::SerialiseData,
                Some(BuiltinCostingFun::One(CostingFun::new(
                    ModelOneArgument::LinearInX(OneVariableLinear {
                        intercept: 955_506,
                        slope: 213_312,
                    }),
                    ModelOneArgument::LinearInX(OneVariableLinear {
                        intercept: 0,
                        slope: 2,
                    }),
                ))),
            )
            .unwrap();
        costs
            .builtins
            .set(
                F::EqualsData,
                Some(BuiltinCostingFun::Two(CostingFun::new(
                    ModelTwoArguments::MinSize(OneVariableLinear {
                        intercept: 898_148,
                        slope: 27_279,
                    }),
                    ModelTwoArguments::ConstantCost(1),
                ))),
            )
            .unwrap();

        let restricting = ExBudget::new(100_000_000, 100_000_000);
        let small = Data::integer(0);
        for dag in build_shared_dags(64) {
            // serialiseData rejects with OutOfBudget in O(1) with zero visits/caching.
            reset_visit_counters();
            reset_chunk_cache_counter();
            let out = apply_builtin(F::SerialiseData, vec![Constant::Data(dag.clone())])
                .eval(&costs, restricting);
            assert_eq!(out.result.unwrap_err(), MachineError::OutOfBudget);
            assert_eq!(data_nodes_visited(), 0);
            assert_eq!(chunks_cached(), 0);

            // equalsData(dag, dag) rejects with OutOfBudget in O(1) with zero visits/caching.
            reset_visit_counters();
            reset_chunk_cache_counter();
            let out = apply_builtin(
                F::EqualsData,
                vec![Constant::Data(dag.clone()), Constant::Data(dag.clone())],
            )
            .eval(&costs, restricting);
            assert_eq!(out.result.unwrap_err(), MachineError::OutOfBudget);
            assert_eq!(data_nodes_visited(), 0);
            assert_eq!(chunks_cached(), 0);

            // equalsData(dag, small) succeeds with exact budget and zero visits/caching.
            reset_visit_counters();
            reset_chunk_cache_counter();
            let ok = apply_builtin(
                F::EqualsData,
                vec![Constant::Data(dag), Constant::Data(small.clone())],
            )
            .eval(&costs, restricting);
            assert_eq!(
                ok.result.unwrap().as_constant().unwrap(),
                &Constant::Bool(false)
            );
            assert_eq!(data_nodes_visited(), 0);
            assert_eq!(chunks_cached(), 0);
            let expected_eq = costs.builtins.eval_two(F::EqualsData, 5, 5).unwrap();
            assert_eq!(
                ok.spent,
                costs
                    .machine
                    .startup
                    .saturating_add(costs.machine.builtin)
                    .saturating_add(costs.machine.apply)
                    .saturating_add(costs.machine.constant)
                    .saturating_add(costs.machine.apply)
                    .saturating_add(costs.machine.constant)
                    .saturating_add(expected_eq)
            );
        }

        // Custom negative-intercept monotone models still bound admission work via early abort.
        let mut neg_costs = CostModel::unit();
        neg_costs
            .builtins
            .set(
                F::SerialiseData,
                Some(BuiltinCostingFun::One(CostingFun::new(
                    ModelOneArgument::LinearInX(OneVariableLinear {
                        intercept: -1_000,
                        slope: 1_000_000,
                    }),
                    ModelOneArgument::LinearInX(OneVariableLinear {
                        intercept: 0,
                        slope: 2,
                    }),
                ))),
            )
            .unwrap();
        neg_costs
            .builtins
            .set(
                F::EqualsData,
                Some(BuiltinCostingFun::Two(CostingFun::new(
                    ModelTwoArguments::MinSize(OneVariableLinear {
                        intercept: -1_000,
                        slope: 1_000_000,
                    }),
                    ModelTwoArguments::ConstantCost(1),
                ))),
            )
            .unwrap();

        let tight = ExBudget::new(10_000_000, 10_000_000);
        for dag in build_shared_dags(64) {
            reset_visit_counters();
            reset_chunk_cache_counter();
            let out = apply_builtin(F::SerialiseData, vec![Constant::Data(dag.clone())])
                .eval(&neg_costs, tight);
            assert_eq!(out.result.unwrap_err(), MachineError::OutOfBudget);
            assert!(
                data_nodes_visited() <= 20,
                "serialiseData visited={}",
                data_nodes_visited()
            );
            assert_eq!(chunks_cached(), 0);

            reset_visit_counters();
            reset_chunk_cache_counter();
            let out = apply_builtin(
                F::EqualsData,
                vec![Constant::Data(dag.clone()), Constant::Data(dag)],
            )
            .eval(&neg_costs, tight);
            assert_eq!(out.result.unwrap_err(), MachineError::OutOfBudget);
            assert!(
                data_nodes_visited() <= 40,
                "equalsData visited={}",
                data_nodes_visited()
            );
            assert_eq!(chunks_cached(), 0);
        }

        // Normal valid serialiseData succeeds with exact budget and zero visits/caching.
        let normal = Data::list(vec![Data::integer(42), Data::bytes(vec![1, 2, 3])]);
        let normal_sz = normal.cached_memory_usage();
        reset_visit_counters();
        reset_chunk_cache_counter();
        let ok =
            apply_builtin(F::SerialiseData, vec![Constant::Data(normal)]).eval(&costs, restricting);
        assert!(ok.result.is_ok());
        assert_eq!(data_nodes_visited(), 0);
        assert_eq!(chunks_cached(), 0);
        let expected_ser = costs
            .builtins
            .eval_one(F::SerialiseData, normal_sz)
            .unwrap();
        assert_eq!(
            ok.spent,
            costs
                .machine
                .startup
                .saturating_add(costs.machine.builtin)
                .saturating_add(costs.machine.apply)
                .saturating_add(costs.machine.constant)
                .saturating_add(expected_ser)
        );
    }
}
