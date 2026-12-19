//! Built-in functions operating on CIP-153 multi-asset `value` constants.

use std::sync::Arc;

use dashu_int::IBig;
use pallas_primitives::PlutusData;

use crate::uplc::cost::size::{
    DataNodeCount, ValueMaxDepth, ValueOuterDepth, ValueOuterSize, ValueTotalSize,
};
use crate::uplc::{Constant, ConstantList, DefaultFunction, Type, Value};

use super::{BuiltinContext, CekValue, MachineError};

fn unlift_err(expected: &str) -> MachineError {
    MachineError::UnliftingError(format!("expected {expected}"))
}

fn fail(fun: DefaultFunction, message: String) -> MachineError {
    MachineError::BuiltinFailure {
        builtin: fun,
        message,
    }
}

fn as_bytes(v: &CekValue) -> Result<&[u8], MachineError> {
    match v.as_constant() {
        Some(Constant::ByteString(b)) => Ok(b),
        _ => Err(unlift_err("bytestring")),
    }
}

fn as_int(v: &CekValue) -> Result<&IBig, MachineError> {
    match v.as_constant() {
        Some(Constant::Integer(i)) => Ok(i),
        _ => Err(unlift_err("integer")),
    }
}

fn as_value(v: &CekValue) -> Result<&Value, MachineError> {
    match v.as_constant() {
        Some(Constant::Value(val)) => Ok(val),
        _ => Err(unlift_err("value")),
    }
}

fn as_data(v: &CekValue) -> Result<&PlutusData, MachineError> {
    match v.as_constant() {
        Some(Constant::Data(d)) => Ok(d),
        _ => Err(unlift_err("data")),
    }
}

fn as_bytes_list(v: &CekValue) -> Result<&ConstantList, MachineError> {
    match v.as_constant() {
        Some(Constant::List(ty, xs)) if **ty == Type::ByteString => Ok(xs),
        _ => Err(unlift_err("list of bytestrings")),
    }
}

fn val_out(res: Result<Value, String>, fun: DefaultFunction) -> Result<CekValue, MachineError> {
    res.map(|v| CekValue::constant(Constant::Value(v)))
        .map_err(|m| fail(fun, m))
}

macro_rules! value_builtin {
    ($fn_name:ident, $fun:ident, [$($arg:ident : $unlift:ident),+], |$ctx:ident, $f:ident| $cost:expr => $body:expr) => {
        pub(super) fn $fn_name(
            $ctx: &mut BuiltinContext<'_>,
            args: Vec<CekValue>,
        ) -> Result<CekValue, MachineError> {
            let [$($arg),+] = args.as_slice() else {
                return Err(MachineError::UnliftingError(
                    concat!("wrong arity for ", stringify!($fn_name)).into(),
                ));
            };
            $(let $arg = $unlift($arg)?;)+
            let $f = DefaultFunction::$fun;
            let cost = $cost.ok_or(MachineError::MissingBuiltinCost($f))?;
            $ctx.spend(cost)?;
            $body
        }
    };
}

value_builtin!(insert_coin, InsertCoin, [c: as_bytes, t: as_bytes, amt: as_int, v: as_value],
    |ctx, f| ctx.builtin_costs().eval_four_lazy(f, c, t, amt, ValueMaxDepth(v))
    => val_out(v.insert_coin(c, t, amt), f));
value_builtin!(lookup_coin, LookupCoin, [c: as_bytes, t: as_bytes, v: as_value],
    |ctx, f| ctx.builtin_costs().eval_three_lazy(f, c, t, ValueMaxDepth(v))
    => Ok(CekValue::constant(Constant::Integer(IBig::from(v.lookup_coin(c, t))))));
value_builtin!(union_value, UnionValue, [a: as_value, b: as_value],
    |ctx, f| ctx.builtin_costs().eval_two_lazy(f, ValueTotalSize(a), ValueTotalSize(b))
    => val_out(a.union_value(b), f));
value_builtin!(value_contains, ValueContains, [a: as_value, b: as_value],
    |ctx, f| ctx.builtin_costs().eval_two_lazy(f, ValueTotalSize(a), ValueTotalSize(b))
    => a.contains(b).map(|r| CekValue::constant(Constant::Bool(r))).map_err(|m| fail(f, m)));
value_builtin!(value_data, ValueData, [v: as_value],
    |ctx, f| ctx.builtin_costs().eval_one_lazy(f, ValueTotalSize(v))
    => v.to_data().map(|d| CekValue::constant(Constant::Data(d))).map_err(|m| fail(f, m)));
value_builtin!(un_value_data, UnValueData, [d: as_data],
    |ctx, f| ctx.builtin_costs().eval_one_lazy(f, DataNodeCount(d))
    => val_out(Value::from_data(d), f));
value_builtin!(scale_value, ScaleValue, [s: as_int, v: as_value],
    |ctx, f| ctx.builtin_costs().eval_two_lazy(f, s, ValueTotalSize(v))
    => val_out(v.scale(s), f));
value_builtin!(policies, Policies, [v: as_value],
|ctx, f| ctx.builtin_costs().eval_one_lazy(f, ValueOuterSize(v))
=> {
    let list = v.policies().map(|p| Constant::ByteString(p.to_vec())).collect();
    Ok(CekValue::constant(Constant::List(Arc::new(Type::ByteString), list)))
});
value_builtin!(asset_count, AssetCount, [v: as_value],
    |ctx, f| ctx.builtin_costs().eval_one_lazy(f, v)
    => Ok(CekValue::constant(Constant::Integer(IBig::from(v.total_size())))));
value_builtin!(keep_policies, KeepPolicies, [ps: as_bytes_list, v: as_value],
    |ctx, f| ctx.builtin_costs().eval_two_lazy(f, ps, ValueOuterDepth(v))
    => policy_filter(ps, v, f, Value::keep_policies));
value_builtin!(drop_policies, DropPolicies, [ps: as_bytes_list, v: as_value],
    |ctx, f| ctx.builtin_costs().eval_two_lazy(f, ps, ValueOuterDepth(v))
    => policy_filter(ps, v, f, Value::drop_policies));

fn policy_filter(
    ps: &ConstantList,
    v: &Value,
    fun: DefaultFunction,
    op: fn(&Value, &[&[u8]]) -> Result<Value, String>,
) -> Result<CekValue, MachineError> {
    let ids: Vec<&[u8]> = ps
        .iter()
        .map(|item| match item {
            Constant::ByteString(b) => Ok(b.as_slice()),
            _ => Err(unlift_err("bytestring list element")),
        })
        .collect::<Result<_, _>>()?;
    val_out(op(v, &ids), fun)
}
