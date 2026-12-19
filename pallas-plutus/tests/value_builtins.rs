mod common;

use std::collections::BTreeMap;
use std::sync::Arc;

use common::default_cost_model_for_testing;
use dashu_int::IBig;
use pallas_codec::minicbor;
use pallas_codec::utils::{KeyValuePairs, MaybeIndefArray};
use pallas_plutus::uplc::{
    Constant, ConstantList, CostModel, DefaultFunction, ExBudget, MachineError, Program, Term,
    Type, Value,
};
use pallas_primitives::{BigInt, BoundedBytes, Int, PlutusData};
use proptest::prelude::*;

type ValueEntry<'a> = (&'a [u8], &'a [(&'a [u8], i128)]);

fn test_costs() -> CostModel {
    default_cost_model_for_testing()
}

fn con(c: Constant) -> Arc<Term> {
    Arc::new(Term::Constant(Arc::new(c)))
}

fn apply_builtin(fun: DefaultFunction, args: Vec<Constant>) -> Program {
    let mut term = Arc::new(Term::Builtin(fun));
    for arg in args {
        term = Arc::new(Term::Apply {
            function: term,
            argument: con(arg),
        });
    }
    Program {
        version: (1, 1, 0),
        term: (*term).clone(),
    }
}

fn eval_ok(costs: &CostModel, fun: DefaultFunction, args: Vec<Constant>) -> Constant {
    let outcome = apply_builtin(fun, args).eval(costs, ExBudget::MAX);
    let value = outcome
        .result
        .unwrap_or_else(|e| panic!("{fun} failed unexpectedly: {e}"));
    value
        .as_constant()
        .cloned()
        .unwrap_or_else(|| panic!("{fun} returned non-constant: {value:?}"))
}

fn eval_err(costs: &CostModel, fun: DefaultFunction, args: Vec<Constant>) -> MachineError {
    let outcome = apply_builtin(fun, args).eval(costs, ExBudget::MAX);
    outcome
        .result
        .expect_err(&format!("{fun} succeeded unexpectedly"))
}

fn expect_value(c: Constant) -> Value {
    match &c {
        Constant::Value(v) => {
            assert_value_invariants(v);
            v.clone()
        }
        other => panic!("expected Value, got {other:?}"),
    }
}

fn assert_value_invariants(v: &Value) {
    let mut total = 0usize;
    let mut max_inner = 0usize;
    let mut negs = 0usize;
    let mut prev_c: Option<&[u8]> = None;

    for (c, inner) in v.as_map() {
        assert!(c.len() <= Value::MAX_KEY_LEN);
        if let Some(prev) = prev_c {
            assert!(prev < c.as_slice());
        }
        prev_c = Some(c.as_slice());
        assert!(!inner.is_empty());
        total += inner.len();
        max_inner = max_inner.max(inner.len());

        let mut prev_t: Option<&[u8]> = None;
        for (t, &qty) in inner {
            assert!(t.len() <= Value::MAX_KEY_LEN);
            if let Some(prev) = prev_t {
                assert!(prev < t.as_slice());
            }
            prev_t = Some(t.as_slice());
            assert_ne!(qty, 0);
            if qty < 0 {
                negs += 1;
            }
        }
    }
    assert_eq!(v.total_size(), total);
    assert_eq!(v.max_inner_size(), max_inner);
    assert_eq!(v.negative_count(), negs);
    assert_eq!(v.is_empty(), total == 0);
}

fn build_value(entries: &[ValueEntry<'_>]) -> Value {
    let costs = test_costs();
    let mut acc = Value::empty();
    for &(c, tokens) in entries {
        for &(t, q) in tokens {
            acc = expect_value(eval_ok(
                &costs,
                DefaultFunction::InsertCoin,
                vec![
                    Constant::ByteString(c.to_vec()),
                    Constant::ByteString(t.to_vec()),
                    Constant::Integer(IBig::from(q)),
                    Constant::Value(acc),
                ],
            ));
        }
    }
    acc
}

fn bytes_list(items: Vec<Vec<u8>>) -> Constant {
    let list: ConstantList = items.into_iter().map(Constant::ByteString).collect();
    Constant::List(Arc::new(Type::ByteString), list)
}

fn data_bigint(v: i128) -> PlutusData {
    if let Ok(n) = minicbor::data::Int::try_from(v) {
        PlutusData::BigInt(BigInt::Int(Int(n)))
    } else if v >= 0 {
        let be = (v as u128).to_be_bytes();
        let s = be
            .iter()
            .position(|&b| b != 0)
            .map_or(&[][..], |i| &be[i..]);
        PlutusData::BigInt(BigInt::BigUInt(BoundedBytes::from(s.to_vec())))
    } else {
        let be = (v.unsigned_abs() - 1).to_be_bytes();
        let s = be
            .iter()
            .position(|&b| b != 0)
            .map_or(&[][..], |i| &be[i..]);
        PlutusData::BigInt(BigInt::BigNInt(BoundedBytes::from(s.to_vec())))
    }
}

fn make_nested_data(entries: BTreeMap<Vec<u8>, BTreeMap<Vec<u8>, i128>>) -> PlutusData {
    PlutusData::Map(KeyValuePairs::Def(
        entries
            .into_iter()
            .map(|(c, inner)| {
                (
                    PlutusData::BoundedBytes(BoundedBytes::from(c)),
                    PlutusData::Map(KeyValuePairs::Def(
                        inner
                            .into_iter()
                            .map(|(t, q)| {
                                (
                                    PlutusData::BoundedBytes(BoundedBytes::from(t)),
                                    data_bigint(q),
                                )
                            })
                            .collect(),
                    )),
                )
            })
            .collect(),
    ))
}

fn arb_key() -> impl Strategy<Value = Vec<u8>> {
    prop::collection::vec(any::<u8>(), 0..=32)
}

fn arb_any_key() -> impl Strategy<Value = Vec<u8>> {
    prop::collection::vec(any::<u8>(), 0..=40)
}

fn arb_nonzero_qty() -> impl Strategy<Value = i128> {
    prop_oneof![
        Just(i128::MIN),
        Just(i128::MAX),
        Just(-1i128),
        Just(1i128),
        (-1_000_000i128..=-1),
        (1i128..=1_000_000i128),
        any::<i128>().prop_filter("non-zero", |&q| q != 0),
    ]
}

fn arb_value_map() -> impl Strategy<Value = BTreeMap<Vec<u8>, BTreeMap<Vec<u8>, i128>>> {
    prop::collection::btree_map(
        arb_key(),
        prop::collection::btree_map(arb_key(), arb_nonzero_qty(), 1..=5),
        0..=5,
    )
}

fn arb_value() -> impl Strategy<Value = Value> {
    arb_value_map().prop_map(|m| {
        let costs = test_costs();
        let data = make_nested_data(m);
        expect_value(eval_ok(
            &costs,
            DefaultFunction::UnValueData,
            vec![Constant::Data(data)],
        ))
    })
}

fn arb_nonneg_value() -> impl Strategy<Value = Value> {
    prop::collection::btree_map(
        arb_key(),
        prop::collection::btree_map(arb_key(), 1i128..=1_000_000i128, 1..=4),
        0..=4,
    )
    .prop_map(|m| {
        let costs = test_costs();
        expect_value(eval_ok(
            &costs,
            DefaultFunction::UnValueData,
            vec![Constant::Data(make_nested_data(m))],
        ))
    })
}

fn arb_ibig() -> impl Strategy<Value = IBig> {
    prop_oneof![
        Just(IBig::from(0)),
        Just(IBig::from(1)),
        Just(IBig::from(-1)),
        Just(IBig::from(i128::MIN)),
        Just(IBig::from(i128::MAX)),
        Just(IBig::from(1u8) << 127),
        Just(-(IBig::from(1u8) << 127) - 1),
        any::<i128>().prop_map(IBig::from),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    #[test]
    fn insert_and_lookup_laws(v in arb_value(), c in arb_any_key(), t in arb_any_key(), amt in arb_ibig()) {
        let costs = test_costs();
        let res = apply_builtin(
            DefaultFunction::InsertCoin,
            vec![
                Constant::ByteString(c.clone()),
                Constant::ByteString(t.clone()),
                Constant::Integer(amt.clone()),
                Constant::Value(v.clone()),
            ],
        )
        .eval(&costs, ExBudget::MAX)
        .result;

        match res {
            Ok(val) => {
                let out = expect_value(val.as_constant().cloned().unwrap());
                let looked = eval_ok(
                    &costs,
                    DefaultFunction::LookupCoin,
                    vec![
                        Constant::ByteString(c),
                        Constant::ByteString(t),
                        Constant::Value(out),
                    ],
                );
                assert_eq!(looked, Constant::Integer(amt));
            }
            Err(_) => {
                assert!(
                    !amt.is_zero()
                        && (c.len() > Value::MAX_KEY_LEN
                            || t.len() > Value::MAX_KEY_LEN
                            || i128::try_from(&amt).is_err())
                );
            }
        }
    }

    #[test]
    fn union_value_commutative_and_identity(a in arb_value(), b in arb_value()) {
        let costs = test_costs();
        let empty = Value::empty();
        assert_eq!(
            expect_value(eval_ok(&costs, DefaultFunction::UnionValue, vec![Constant::Value(a.clone()), Constant::Value(empty.clone())])),
            a
        );
        assert_eq!(
            expect_value(eval_ok(&costs, DefaultFunction::UnionValue, vec![Constant::Value(empty), Constant::Value(a.clone())])),
            a
        );
        let ab = apply_builtin(
            DefaultFunction::UnionValue,
            vec![Constant::Value(a.clone()), Constant::Value(b.clone())],
        )
        .eval(&costs, ExBudget::MAX)
        .result;
        let ba = apply_builtin(
            DefaultFunction::UnionValue,
            vec![Constant::Value(b), Constant::Value(a)],
        )
        .eval(&costs, ExBudget::MAX)
        .result;
        match (ab, ba) {
            (Ok(x), Ok(y)) => {
                assert_eq!(expect_value(x.as_constant().cloned().unwrap()), expect_value(y.as_constant().cloned().unwrap()));
            }
            (Err(_), Err(_)) => {}
            (l, r) => panic!("commutativity mismatch: {l:?} vs {r:?}"),
        }
    }

    #[test]
    fn value_data_roundtrip_and_counts(v in arb_value()) {
        let costs = test_costs();
        let data = eval_ok(&costs, DefaultFunction::ValueData, vec![Constant::Value(v.clone())]);
        let round = expect_value(eval_ok(&costs, DefaultFunction::UnValueData, vec![data]));
        assert_eq!(round, v);

        let count = eval_ok(&costs, DefaultFunction::AssetCount, vec![Constant::Value(v.clone())]);
        assert_eq!(count, Constant::Integer(IBig::from(v.total_size())));

        let pols = eval_ok(&costs, DefaultFunction::Policies, vec![Constant::Value(v.clone())]);
        let expected_pols = bytes_list(v.as_map().keys().cloned().collect());
        assert_eq!(pols, expected_pols);
    }

    #[test]
    fn scale_value_laws(v in arb_value(), s in arb_ibig()) {
        let costs = test_costs();
        assert_eq!(
            expect_value(eval_ok(&costs, DefaultFunction::ScaleValue, vec![Constant::Integer(IBig::from(0)), Constant::Value(v.clone())])),
            Value::empty()
        );
        assert_eq!(
            expect_value(eval_ok(&costs, DefaultFunction::ScaleValue, vec![Constant::Integer(IBig::from(1)), Constant::Value(v.clone())])),
            v
        );
        let res = apply_builtin(
            DefaultFunction::ScaleValue,
            vec![Constant::Integer(s), Constant::Value(v)],
        )
        .eval(&costs, ExBudget::MAX)
        .result;
        if let Ok(val) = res {
            let _ = expect_value(val.as_constant().cloned().unwrap());
        }
    }

    #[test]
    fn value_contains_reflexive_for_nonneg(a in arb_nonneg_value(), b in arb_nonneg_value()) {
        let costs = test_costs();
        assert_eq!(
            eval_ok(&costs, DefaultFunction::ValueContains, vec![Constant::Value(a.clone()), Constant::Value(a.clone())]),
            Constant::Bool(true)
        );
        let _ = eval_ok(&costs, DefaultFunction::ValueContains, vec![Constant::Value(a), Constant::Value(b)]);
    }

    #[test]
    fn policy_filters_dual_law(v in arb_value(), ps in prop::collection::vec(arb_any_key(), 0..=30)) {
        let costs = test_costs();
        let kept = expect_value(eval_ok(
            &costs,
            DefaultFunction::KeepPolicies,
            vec![bytes_list(ps.clone()), Constant::Value(v.clone())],
        ));
        let dropped = expect_value(eval_ok(
            &costs,
            DefaultFunction::DropPolicies,
            vec![bytes_list(ps), Constant::Value(v.clone())],
        ));
        let rejoined = expect_value(eval_ok(
            &costs,
            DefaultFunction::UnionValue,
            vec![Constant::Value(kept), Constant::Value(dropped)],
        ));
        assert_eq!(rejoined, v);
    }

    #[test]
    fn arbitrary_data_never_panics_un_value_data(
        raw in prop::collection::vec(
            (arb_any_key(), prop::collection::vec((arb_any_key(), arb_ibig()), 0..=4)),
            0..=4
        )
    ) {
        let costs = test_costs();
        let data = PlutusData::Map(KeyValuePairs::Def(
            raw.into_iter()
                .map(|(c, inner)| {
                    (
                        PlutusData::BoundedBytes(BoundedBytes::from(c)),
                        PlutusData::Map(KeyValuePairs::Def(
                            inner
                                .into_iter()
                                .map(|(t, q)| {
                                    let q_data = i128::try_from(&q).map(data_bigint).unwrap_or_else(|_| {
                                        PlutusData::BigInt(BigInt::BigUInt(BoundedBytes::from(vec![1; 17])))
                                    });
                                    (PlutusData::BoundedBytes(BoundedBytes::from(t)), q_data)
                                })
                                .collect(),
                        )),
                    )
                })
                .collect(),
        ));
        if let Ok(val) = apply_builtin(DefaultFunction::UnValueData, vec![Constant::Data(data)])
            .eval(&costs, ExBudget::MAX)
            .result
        {
            let _ = expect_value(val.as_constant().cloned().unwrap());
        }
    }
}

#[test]
fn insert_coin_zero_deletes_and_ignores_oversize_keys() {
    let costs = test_costs();
    let v = build_value(&[(b"a", &[(b"t", 10), (b"u", -5)])]);
    let deleted = expect_value(eval_ok(
        &costs,
        DefaultFunction::InsertCoin,
        vec![
            Constant::ByteString(b"a".to_vec()),
            Constant::ByteString(b"t".to_vec()),
            Constant::Integer(IBig::from(0)),
            Constant::Value(v.clone()),
        ],
    ));
    assert_eq!(deleted.total_size(), 1);
    assert_eq!(deleted.negative_count(), 1);

    // Oversize currency/token with amount 0 succeeds without modifying value.
    let unchanged = expect_value(eval_ok(
        &costs,
        DefaultFunction::InsertCoin,
        vec![
            Constant::ByteString(vec![0xaa; 33]),
            Constant::ByteString(vec![0xbb; 40]),
            Constant::Integer(IBig::from(0)),
            Constant::Value(deleted.clone()),
        ],
    ));
    assert_eq!(unchanged, deleted);

    // Non-zero insert rejects oversize keys and out-of-range quantities.
    for (c, t, q) in [
        (vec![1; 33], vec![], IBig::from(1)),
        (vec![], vec![1; 33], IBig::from(1)),
        (vec![], vec![], IBig::from(i128::MAX) + 1),
        (vec![], vec![], IBig::from(i128::MIN) - 1),
    ] {
        assert!(matches!(
            eval_err(
                &costs,
                DefaultFunction::InsertCoin,
                vec![
                    Constant::ByteString(c),
                    Constant::ByteString(t),
                    Constant::Integer(q),
                    Constant::Value(Value::empty()),
                ],
            ),
            MachineError::BuiltinFailure {
                builtin: DefaultFunction::InsertCoin,
                ..
            }
        ));
    }

    // Exact i128::MIN and i128::MAX succeed.
    let bounds = build_value(&[(b"", &[(b"min", i128::MIN), (b"max", i128::MAX)])]);
    assert_eq!(bounds.total_size(), 2);
    assert_eq!(bounds.negative_count(), 1);
}

#[test]
fn scale_value_handles_two_pow_127_and_empty_value() {
    let costs = test_costs();
    let pow127 = IBig::from(1u8) << 127;

    let neg_one = build_value(&[(b"p", &[(b"t", -1)])]);
    let scaled = expect_value(eval_ok(
        &costs,
        DefaultFunction::ScaleValue,
        vec![Constant::Integer(pow127.clone()), Constant::Value(neg_one)],
    ));
    assert_eq!(scaled.as_map()[b"p".as_slice()][b"t".as_slice()], i128::MIN);
    assert_eq!(scaled.negative_count(), 1);

    let pos_one = build_value(&[(b"p", &[(b"t", 1)])]);
    assert!(matches!(
        eval_err(
            &costs,
            DefaultFunction::ScaleValue,
            vec![Constant::Integer(pow127), Constant::Value(pos_one)],
        ),
        MachineError::BuiltinFailure {
            builtin: DefaultFunction::ScaleValue,
            ..
        }
    ));

    let huge = IBig::from(1u8) << 500;
    assert_eq!(
        expect_value(eval_ok(
            &costs,
            DefaultFunction::ScaleValue,
            vec![Constant::Integer(huge), Constant::Value(Value::empty())],
        )),
        Value::empty()
    );

    // Flipping signs updates negative_count and negatives_by_policy.
    let mixed = build_value(&[(b"p", &[(b"a", -2), (b"b", 3), (b"c", 4)])]);
    let flipped = expect_value(eval_ok(
        &costs,
        DefaultFunction::ScaleValue,
        vec![Constant::Integer(IBig::from(-1)), Constant::Value(mixed)],
    ));
    assert_eq!(flipped.negative_count(), 2);
}

#[test]
fn value_data_size_limit_and_cbor_bigint_boundaries() {
    let costs = test_costs();
    let boundary_vals: &[i128] = &[
        i128::MIN,
        i128::MIN + 1,
        -(1i128 << 64) - 1,
        -(1i128 << 64),
        -(1i128 << 64) + 1,
        -1,
        1,
        (1i128 << 64) - 1,
        1i128 << 64,
        (1i128 << 64) + 1,
        i128::MAX - 1,
        i128::MAX,
    ];
    let entries: BTreeMap<_, _> = boundary_vals
        .iter()
        .enumerate()
        .map(|(i, &q)| (vec![i as u8], q))
        .collect();
    let data = make_nested_data(BTreeMap::from([(b"pol".to_vec(), entries)]));
    let val = expect_value(eval_ok(
        &costs,
        DefaultFunction::UnValueData,
        vec![Constant::Data(data)],
    ));
    let out_data = eval_ok(
        &costs,
        DefaultFunction::ValueData,
        vec![Constant::Value(val.clone())],
    );
    assert_eq!(
        expect_value(eval_ok(
            &costs,
            DefaultFunction::UnValueData,
            vec![out_data]
        )),
        val
    );

    // Build exactly 40,000 entries -> ok; 40,001 -> error.
    let make_large = |total: usize| -> Value {
        let mut outer = BTreeMap::new();
        let mut remaining = total;
        let mut p = 0u16;
        while remaining > 0 {
            let take = remaining.min(1000);
            let mut inner = BTreeMap::new();
            for t in 0..take {
                inner.insert((t as u16).to_be_bytes().to_vec(), 1i128);
            }
            outer.insert(p.to_be_bytes().to_vec(), inner);
            remaining -= take;
            p += 1;
        }
        expect_value(eval_ok(
            &costs,
            DefaultFunction::UnValueData,
            vec![Constant::Data(make_nested_data(outer))],
        ))
    };

    let v40k = make_large(Value::VALUE_DATA_MAX_SIZE);
    let _ = eval_ok(
        &costs,
        DefaultFunction::ValueData,
        vec![Constant::Value(v40k)],
    );

    let v40k1 = make_large(Value::VALUE_DATA_MAX_SIZE + 1);
    assert!(matches!(
        eval_err(
            &costs,
            DefaultFunction::ValueData,
            vec![Constant::Value(v40k1)],
        ),
        MachineError::BuiltinFailure {
            builtin: DefaultFunction::ValueData,
            ..
        }
    ));
}

#[test]
fn un_value_data_edge_cases() {
    let costs = test_costs();
    let wrap = |c: &[u8], t: &[u8], q: PlutusData| {
        PlutusData::Map(KeyValuePairs::Indef(vec![(
            PlutusData::BoundedBytes(BoundedBytes::from(c.to_vec())),
            PlutusData::Map(KeyValuePairs::Indef(vec![(
                PlutusData::BoundedBytes(BoundedBytes::from(t.to_vec())),
                q,
            )])),
        )]))
    };

    // Leading zeros in BigUInt/BigNInt and empty BigNInt ([] => -1) decode cleanly.
    let v_neg1 = expect_value(eval_ok(
        &costs,
        DefaultFunction::UnValueData,
        vec![Constant::Data(wrap(
            b"p",
            b"t",
            PlutusData::BigInt(BigInt::BigNInt(BoundedBytes::from(vec![]))),
        ))],
    ));
    assert_eq!(v_neg1.as_map()[b"p".as_slice()][b"t".as_slice()], -1);

    let v_pos1 = expect_value(eval_ok(
        &costs,
        DefaultFunction::UnValueData,
        vec![Constant::Data(wrap(
            b"p",
            b"t",
            PlutusData::BigInt(BigInt::BigUInt(BoundedBytes::from(vec![0, 0, 1]))),
        ))],
    ));
    assert_eq!(v_pos1.as_map()[b"p".as_slice()][b"t".as_slice()], 1);

    let bad_cases = vec![
        PlutusData::Array(MaybeIndefArray::Def(vec![])),
        // Empty inner map
        PlutusData::Map(KeyValuePairs::Def(vec![(
            PlutusData::BoundedBytes(BoundedBytes::from(vec![])),
            PlutusData::Map(KeyValuePairs::Def(vec![])),
        )])),
        // Zero quantity
        wrap(b"p", b"t", PlutusData::BigInt(BigInt::Int(Int::from(0)))),
        // Key > 32 bytes
        wrap(
            &[1; 33],
            b"t",
            PlutusData::BigInt(BigInt::Int(Int::from(1))),
        ),
        // Quantity == 2^127 (out of i128 bounds)
        wrap(
            b"p",
            b"t",
            PlutusData::BigInt(BigInt::BigUInt(BoundedBytes::from({
                let mut b = vec![0; 16];
                b[0] = 0x80;
                b
            }))),
        ),
        // Unsorted outer keys
        PlutusData::Map(KeyValuePairs::Def(vec![
            (
                PlutusData::BoundedBytes(BoundedBytes::from(vec![2])),
                PlutusData::Map(KeyValuePairs::Def(vec![(
                    PlutusData::BoundedBytes(BoundedBytes::from(vec![])),
                    data_bigint(1),
                )])),
            ),
            (
                PlutusData::BoundedBytes(BoundedBytes::from(vec![1])),
                PlutusData::Map(KeyValuePairs::Def(vec![(
                    PlutusData::BoundedBytes(BoundedBytes::from(vec![])),
                    data_bigint(1),
                )])),
            ),
        ])),
    ];

    for bad in bad_cases {
        assert!(matches!(
            eval_err(
                &costs,
                DefaultFunction::UnValueData,
                vec![Constant::Data(bad)]
            ),
            MachineError::BuiltinFailure {
                builtin: DefaultFunction::UnValueData,
                ..
            }
        ));
    }
}

#[test]
fn value_contains_rejects_negatives_before_size_check() {
    let costs = test_costs();
    let neg = build_value(&[(b"a", &[(b"t", -1)])]);
    let big = build_value(&[(b"a", &[(b"t", 1), (b"u", 1)])]);
    let empty = Value::empty();

    for (l, r) in [
        (neg.clone(), big.clone()),
        (empty.clone(), neg.clone()),
        (big, neg.clone()),
        (neg, empty),
    ] {
        assert!(matches!(
            eval_err(
                &costs,
                DefaultFunction::ValueContains,
                vec![Constant::Value(l), Constant::Value(r)],
            ),
            MachineError::BuiltinFailure {
                builtin: DefaultFunction::ValueContains,
                ..
            }
        ));
    }
}

#[test]
fn policy_filters_limits_unlifting_and_dual_law_cases() {
    let costs = test_costs();
    let v = build_value(&[
        (b"", &[(b"", 1_000_000)]),
        (b"\xaa", &[(b"\x01", 5), (b"\x02", -7)]),
        (b"\xbb", &[(b"", -2), (b"\xff", 9)]),
        (b"\xcc", &[(b"\x01", 1)]),
    ]);

    // Mirrors conformance dropPolicies-25 (duplicates, absent, and > 32-byte IDs).
    let ps25 = vec![vec![0xbb], vec![], vec![0xdd], vec![0xbb], vec![0xff; 33]];
    let kept25 = expect_value(eval_ok(
        &costs,
        DefaultFunction::KeepPolicies,
        vec![bytes_list(ps25.clone()), Constant::Value(v.clone())],
    ));
    let dropped25 = expect_value(eval_ok(
        &costs,
        DefaultFunction::DropPolicies,
        vec![bytes_list(ps25), Constant::Value(v.clone())],
    ));
    let union25 = expect_value(eval_ok(
        &costs,
        DefaultFunction::UnionValue,
        vec![Constant::Value(kept25), Constant::Value(dropped25)],
    ));
    assert_eq!(
        eval_ok(
            &costs,
            DefaultFunction::ValueData,
            vec![Constant::Value(union25)]
        ),
        eval_ok(
            &costs,
            DefaultFunction::ValueData,
            vec![Constant::Value(v.clone())]
        )
    );

    // Mirrors conformance dropPolicies-26 (dual law at exactly 256 policy IDs).
    let mut ps26 = vec![vec![0xbb], vec![]];
    ps26.resize(256, vec![0xdd]);
    let kept26 = expect_value(eval_ok(
        &costs,
        DefaultFunction::KeepPolicies,
        vec![bytes_list(ps26.clone()), Constant::Value(v.clone())],
    ));
    let dropped26 = expect_value(eval_ok(
        &costs,
        DefaultFunction::DropPolicies,
        vec![bytes_list(ps26.clone()), Constant::Value(v.clone())],
    ));
    let union26 = expect_value(eval_ok(
        &costs,
        DefaultFunction::UnionValue,
        vec![Constant::Value(kept26), Constant::Value(dropped26)],
    ));
    assert_eq!(
        eval_ok(
            &costs,
            DefaultFunction::ValueData,
            vec![Constant::Value(union26)]
        ),
        eval_ok(&costs, DefaultFunction::ValueData, vec![Constant::Value(v)])
    );

    // 257 policy IDs fail even when value is empty.
    let mut ps257 = ps26;
    ps257.push(vec![0xee]);
    for fun in [DefaultFunction::KeepPolicies, DefaultFunction::DropPolicies] {
        assert!(matches!(
            eval_err(
                &costs,
                fun,
                vec![bytes_list(ps257.clone()), Constant::Value(Value::empty())],
            ),
            MachineError::BuiltinFailure { builtin, .. } if builtin == fun
        ));
    }

    // Empty List(Integer) fails unlifting for policy filters.
    let empty_int_list = Constant::List(Arc::new(Type::Integer), ConstantList::new());
    for fun in [DefaultFunction::KeepPolicies, DefaultFunction::DropPolicies] {
        assert!(matches!(
            eval_err(
                &costs,
                fun,
                vec![empty_int_list.clone(), Constant::Value(Value::empty())]
            ),
            MachineError::UnliftingError(_)
        ));
    }

    // Charging runs before operational work: tight budget produces OutOfBudget.
    let outcome = apply_builtin(
        DefaultFunction::KeepPolicies,
        vec![bytes_list(ps257), Constant::Value(Value::empty())],
    )
    .eval(&costs, ExBudget::new(100_000, 100_000));
    assert_eq!(outcome.result.unwrap_err(), MachineError::OutOfBudget);
}
