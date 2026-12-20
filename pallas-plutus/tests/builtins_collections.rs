mod common;

use std::sync::Arc;

use common::default_cost_model_for_testing;
use dashu_int::IBig;
use pallas_codec::minicbor;
use pallas_codec::utils::{Int, KeyValuePairs, MaybeIndefArray};
use pallas_plutus::uplc::cost::size::{
    SizeStream, integer_literally, uplc_data_node_count, uplc_data_size,
};
use pallas_plutus::uplc::{
    Constant, ConstantList, CostModel, Data, DefaultFunction, EvalOutcome, ExBudget, MachineError,
    Program, SemanticsVariant, Term, Type,
};
use pallas_primitives::{BigInt, BoundedBytes, Constr, PlutusData};
use proptest::prelude::*;

fn apply_all(fun: DefaultFunction, args: Vec<Term>) -> Program {
    let mut term = Term::Builtin(fun);
    for _ in 0..fun.force_count() {
        term = Term::Force(Arc::new(term));
    }
    for arg in args {
        term = Term::Apply {
            function: Arc::new(term),
            argument: Arc::new(arg),
        };
    }
    Program {
        version: (1, 1, 0),
        term,
    }
}

fn con(c: Constant) -> Term {
    Term::Constant(Arc::new(c))
}

fn eval_ok(costs: &CostModel, fun: DefaultFunction, args: Vec<Term>) -> (Constant, ExBudget) {
    let outcome = apply_all(fun, args).eval(costs, ExBudget::MAX);
    let val = outcome.result.expect("expected Ok");
    let c = val.as_constant().expect("expected constant result").clone();
    (c, outcome.spent)
}

fn eval_err(costs: &CostModel, fun: DefaultFunction, args: Vec<Term>) -> EvalOutcome {
    apply_all(fun, args).eval(costs, ExBudget::MAX)
}

fn d_int(n: i64) -> PlutusData {
    PlutusData::BigInt(BigInt::Int(Int::from(n)))
}

fn d_bytes(bs: &[u8]) -> PlutusData {
    PlutusData::BoundedBytes(BoundedBytes::from(bs.to_vec()))
}

fn d_biguint(bs: &[u8]) -> PlutusData {
    PlutusData::BigInt(BigInt::BigUInt(BoundedBytes::from(bs.to_vec())))
}

fn d_bignint(bs: &[u8]) -> PlutusData {
    PlutusData::BigInt(BigInt::BigNInt(BoundedBytes::from(bs.to_vec())))
}

fn d_list(xs: Vec<PlutusData>) -> PlutusData {
    PlutusData::Array(MaybeIndefArray::Def(xs))
}

fn d_list_indef(xs: Vec<PlutusData>) -> PlutusData {
    PlutusData::Array(MaybeIndefArray::Indef(xs))
}

fn d_map(kvs: Vec<(PlutusData, PlutusData)>) -> PlutusData {
    PlutusData::Map(KeyValuePairs::Def(kvs))
}

fn d_map_indef(kvs: Vec<(PlutusData, PlutusData)>) -> PlutusData {
    PlutusData::Map(KeyValuePairs::Indef(kvs))
}

fn d_constr(tag: u64, any_constructor: Option<u64>, fields: Vec<PlutusData>) -> PlutusData {
    PlutusData::Constr(Constr {
        tag,
        any_constructor,
        fields: MaybeIndefArray::Def(fields),
    })
}

fn to_data(pd: &PlutusData) -> Data {
    Data::try_from(pd).expect("valid PlutusData")
}

fn serialise_hex(costs: &CostModel, data: Data) -> (String, ExBudget) {
    let (res, spent) = eval_ok(
        costs,
        DefaultFunction::SerialiseData,
        vec![con(Constant::Data(data))],
    );
    match &res {
        Constant::ByteString(bs) => (hex::encode(bs), spent),
        other => panic!("expected ByteString, got {other:?}"),
    }
}

fn assert_cbor_chunks_le_64(bytes: &[u8]) {
    let mut pos = 0usize;
    while pos < bytes.len() {
        let first = bytes[pos];
        let major = first >> 5;
        let ai = first & 0x1f;
        let (arg, head_len) = match ai {
            0..=23 => (u64::from(ai), 1usize),
            24 => (u64::from(bytes[pos + 1]), 2),
            25 => (
                u64::from(u16::from_be_bytes(
                    bytes[pos + 1..pos + 3].try_into().unwrap(),
                )),
                3,
            ),
            26 => (
                u64::from(u32::from_be_bytes(
                    bytes[pos + 1..pos + 5].try_into().unwrap(),
                )),
                5,
            ),
            27 => (
                u64::from_be_bytes(bytes[pos + 1..pos + 9].try_into().unwrap()),
                9,
            ),
            31 => (0, 1),
            _ => panic!("invalid CBOR additional info {ai} at {pos}"),
        };
        match major {
            2 if ai != 31 => {
                assert!(arg <= 64, "byte string chunk length {arg} exceeds 64 bytes");
                pos += head_len + arg as usize;
            }
            _ => pos += head_len,
        }
    }
}

fn step_overhead(costs: &CostModel, fun: DefaultFunction, arg_count: usize) -> ExBudget {
    // 1 builtin + force_count forces + arg_count applies + arg_count constants.
    let m = costs.machine;
    m.startup
        .saturating_add(m.builtin)
        .saturating_add(m.force.saturating_mul(fun.force_count() as i64))
        .saturating_add(m.apply.saturating_mul(arg_count as i64))
        .saturating_add(m.constant.saturating_mul(arg_count as i64))
}

#[test]
fn serialise_data_golden_vectors_and_budget() {
    let costs = default_cost_model_for_testing();
    let b64 = vec![0xab; 64];
    let b65 = vec![0xab; 65];
    let b128 = vec![0xab; 128];
    let b129 = vec![0xab; 129];

    let pow64 = [1u8, 0, 0, 0, 0, 0, 0, 0, 0];
    let neg_pow64 = minicbor::data::Int::try_from(-(1i128 << 64)).unwrap();

    let cases: Vec<(PlutusData, String)> = vec![
        // Constr ranges and empty vs non-empty fields.
        (d_constr(121, None, vec![]), "d87980".into()),
        (d_constr(127, None, vec![]), "d87f80".into()),
        (d_constr(121, None, vec![d_int(1)]), "d8799f01ff".into()),
        (d_constr(1280, None, vec![]), "d9050080".into()),
        (d_constr(1400, None, vec![]), "d9057880".into()),
        (d_constr(102, Some(128), vec![]), "d86682188080".into()),
        (
            d_constr(102, Some(u64::MAX), vec![d_int(0)]),
            "d866821bffffffffffffffff9f00ff".into(),
        ),
        // Non-canonical tag 102 normalized.
        (d_constr(102, Some(0), vec![]), "d87980".into()),
        (d_constr(102, Some(7), vec![]), "d9050080".into()),
        // Lists and maps.
        (d_list(vec![]), "80".into()),
        (d_list_indef(vec![]), "80".into()),
        (d_list(vec![d_int(1), d_int(2)]), "9f0102ff".into()),
        (d_map_indef(vec![]), "a0".into()),
        (
            d_map_indef(vec![(d_int(1), d_bytes(&[0xaa]))]),
            "a10141aa".into(),
        ),
        // Integer boundaries.
        (d_int(0), "00".into()),
        (d_int(23), "17".into()),
        (d_int(24), "1818".into()),
        (
            PlutusData::BigInt(BigInt::Int(Int(minicbor::data::Int::from(u64::MAX)))),
            "1bffffffffffffffff".into(),
        ),
        (d_biguint(&pow64), "c249010000000000000000".into()),
        (d_int(-1), "20".into()),
        (d_int(-24), "37".into()),
        (d_int(-25), "3818".into()),
        (
            PlutusData::BigInt(BigInt::Int(Int(neg_pow64))),
            "3bffffffffffffffff".into(),
        ),
        (d_bignint(&pow64), "c349010000000000000000".into()),
        // Non-canonical bignums.
        (d_biguint(&[0, 5]), "05".into()),
        (d_bignint(&[]), "20".into()),
        // 64/65/128/129-byte chunking for bytes and bignums.
        (d_bytes(&[]), "40".into()),
        (d_bytes(&b64), format!("5840{}", hex::encode(&b64))),
        (d_bytes(&b65), format!("5f5840{}41abff", hex::encode(&b64))),
        (
            d_bytes(&b128),
            format!("5f5840{}5840{}ff", hex::encode(&b64), hex::encode(&b64)),
        ),
        (
            d_bytes(&b129),
            format!("5f5840{}5840{}41abff", hex::encode(&b64), hex::encode(&b64)),
        ),
        (d_biguint(&b64), format!("c25840{}", hex::encode(&b64))),
        (
            d_biguint(&b65),
            format!("c25f5840{}41abff", hex::encode(&b64)),
        ),
        (
            d_bignint(&b129),
            format!(
                "c35f5840{}5840{}41abff",
                hex::encode(&b64),
                hex::encode(&b64)
            ),
        ),
    ];

    for (plutus_data, expected_hex) in cases {
        let data = to_data(&plutus_data);
        let size = uplc_data_size(&data);
        let (actual_hex, spent) = serialise_hex(&costs, data);
        assert_eq!(actual_hex, expected_hex);
        let expected_budget = step_overhead(&costs, DefaultFunction::SerialiseData, 1)
            .saturating_add(
                costs
                    .builtins
                    .eval_one(DefaultFunction::SerialiseData, size)
                    .unwrap(),
            );
        assert_eq!(spent, expected_budget);
    }

    // CBOR/DataStability.hs vectors.
    let auction = Data::constr(
        0,
        vec![
            Data::bytes(
                hex::decode("bd99a373075d42fe4ac9109515e46303d0940cb9620bf058b87986a9").unwrap(),
            ),
            Data::constr(0, vec![]),
        ],
    );
    assert_eq!(
        serialise_hex(&costs, auction).0,
        "d8799f581cbd99a373075d42fe4ac9109515e46303d0940cb9620bf058b87986a9d87980ff"
    );

    let future = Data::constr(
        0,
        vec![Data::constr(
            0,
            vec![
                Data::list(vec![Data::constr(
                    0,
                    vec![
                        Data::bytes(vec![]),
                        Data::list(vec![Data::constr(
                            0,
                            vec![Data::bytes(vec![]), Data::integer(2123)],
                        )]),
                    ],
                )]),
                Data::list(vec![Data::constr(
                    0,
                    vec![
                        Data::bytes(vec![]),
                        Data::list(vec![Data::constr(
                            0,
                            vec![Data::bytes(vec![]), Data::integer(2223)],
                        )]),
                    ],
                )]),
            ],
        )],
    );
    assert_eq!(
        serialise_hex(&costs, future).0,
        "d8799fd8799f9fd8799f409fd8799f4019084bffffffff9fd8799f409fd8799f401908afffffffffffff"
    );
}

#[test]
fn equals_data_semantics_and_lazy_min_size_budget() {
    let costs = default_cost_model_for_testing();
    let eq = |a: Data, b: Data| {
        eval_ok(
            &costs,
            DefaultFunction::EqualsData,
            vec![con(Constant::Data(a)), con(Constant::Data(b))],
        )
    };

    // Def vs Indef ignored.
    assert_eq!(
        eq(
            to_data(&d_list(vec![d_int(1)])),
            to_data(&d_list_indef(vec![d_int(1)]))
        )
        .0,
        Constant::Bool(true)
    );
    assert_eq!(
        eq(
            to_data(&d_map(vec![(d_int(1), d_int(2))])),
            to_data(&d_map_indef(vec![(d_int(1), d_int(2))]))
        )
        .0,
        Constant::Bool(true)
    );
    // Tag 121 == tag 102 with index 0.
    assert_eq!(
        eq(
            to_data(&d_constr(121, None, vec![])),
            to_data(&d_constr(102, Some(0), vec![]))
        )
        .0,
        Constant::Bool(true)
    );
    // Exact integer equality across representations.
    assert_eq!(
        eq(to_data(&d_int(0)), to_data(&d_biguint(&[]))).0,
        Constant::Bool(true)
    );
    assert_eq!(
        eq(to_data(&d_int(0)), to_data(&d_bignint(&[]))).0,
        Constant::Bool(false)
    );
    assert_eq!(
        eq(to_data(&d_int(-1)), to_data(&d_bignint(&[]))).0,
        Constant::Bool(true)
    );
    let neg_pow64 = PlutusData::BigInt(BigInt::Int(Int(minicbor::data::Int::try_from(
        -(1i128 << 64),
    )
    .unwrap())));
    assert_eq!(
        eq(to_data(&neg_pow64), to_data(&d_bignint(&[0xff; 8]))).0,
        Constant::Bool(true)
    );
    // Map entry order is significant.
    let m1 = Data::map(vec![
        (Data::integer(1), Data::integer(2)),
        (Data::integer(3), Data::integer(4)),
    ]);
    let m2 = Data::map(vec![
        (Data::integer(3), Data::integer(4)),
        (Data::integer(1), Data::integer(2)),
    ]);
    assert_eq!(eq(m1, m2).0, Constant::Bool(false));

    // Verify MinSize budget uses min(data_size(a), data_size(b)).
    let small = Data::integer(0);
    let big = Data::list(vec![Data::integer(1); 200]);
    let (_, spent) = eq(small.clone(), big);
    let expected = step_overhead(&costs, DefaultFunction::EqualsData, 2).saturating_add(
        costs
            .builtins
            .eval_two(DefaultFunction::EqualsData, uplc_data_size(&small), 99999)
            .unwrap(),
    );
    assert_eq!(spent, expected);
}

#[test]
fn equals_and_serialise_handle_deep_nesting_on_2mib_stack() {
    std::thread::Builder::new()
        .stack_size(2 * 1024 * 1024)
        .spawn(|| {
            let costs = default_cost_model_for_testing();
            let depth = 10_000usize;
            let build = |leaf: Data| {
                let mut cur = leaf;
                for _ in 0..depth {
                    cur = Data::list(vec![cur]);
                }
                Constant::Data(cur)
            };
            let a = build(Data::integer(1));
            let b = build(Data::integer(1));
            let c = build(Data::integer(2));

            let (eq_true, _) = eval_ok(
                &costs,
                DefaultFunction::EqualsData,
                vec![con(a.clone()), con(b)],
            );
            assert_eq!(eq_true, Constant::Bool(true));
            let (eq_false, _) = eval_ok(
                &costs,
                DefaultFunction::EqualsData,
                vec![con(a.clone()), con(c.clone())],
            );
            assert_eq!(eq_false, Constant::Bool(false));
            let (ser, _) = eval_ok(&costs, DefaultFunction::SerialiseData, vec![con(a.clone())]);
            match &ser {
                Constant::ByteString(bs) => assert_eq!(bs.len(), depth * 2 + 1),
                other => panic!("expected ByteString, got {other:?}"),
            }
            drop((a, c));
        })
        .unwrap()
        .join()
        .unwrap();
}

#[test]
fn legacy_constr_data_accepts_arbitrary_integer_indices() {
    let base_costs = default_cost_model_for_testing();
    let fields = ConstantList::new().cons(Arc::new(Constant::Data(Data::integer(99))));
    let fields_term = con(Constant::List(Arc::new(Type::Data), fields.clone()));

    let cases: Vec<(IBig, String)> = vec![
        (IBig::from(-1), "d86682209f1863ff".into()),
        (
            IBig::from(1u128 << 64),
            "d86682c2490100000000000000009f1863ff".into(),
        ),
        (
            IBig::from(-(1i128 << 64)),
            "d866823bffffffffffffffff9f1863ff".into(),
        ),
        (
            IBig::from(-(1i128 << 64) - 1),
            "d86682c3490100000000000000009f1863ff".into(),
        ),
        (IBig::from(1) << (65 * 8), {
            let mut s = String::from("d86682c2584201");
            s.push_str(&"00".repeat(65));
            s.push_str("9f1863ff");
            s
        }),
    ];

    for v in [
        SemanticsVariant::A,
        SemanticsVariant::B,
        SemanticsVariant::C,
    ] {
        let costs = base_costs.clone().with_semantics(v);
        for (tag, expected_hex) in &cases {
            let (constructed, _) = eval_ok(
                &costs,
                DefaultFunction::ConstrData,
                vec![con(Constant::Integer(tag.clone())), fields_term.clone()],
            );
            let (unpacked, _) = eval_ok(
                &costs,
                DefaultFunction::UnConstrData,
                vec![con(constructed.clone())],
            );
            assert_eq!(
                unpacked,
                Constant::Pair(
                    Arc::new(Constant::Integer(tag.clone())),
                    Arc::new(Constant::List(Arc::new(Type::Data), fields.clone())),
                ),
                "{v:?}, tag={tag}"
            );
            let (branch, _) = eval_ok(
                &costs,
                DefaultFunction::ChooseData,
                vec![
                    con(constructed.clone()),
                    con(Constant::Integer(IBig::from(0))),
                    con(Constant::Integer(IBig::from(1))),
                    con(Constant::Integer(IBig::from(2))),
                    con(Constant::Integer(IBig::from(3))),
                    con(Constant::Integer(IBig::from(4))),
                ],
            );
            assert_eq!(branch, Constant::Integer(IBig::from(0)));

            let (same, _) = eval_ok(
                &costs,
                DefaultFunction::EqualsData,
                vec![con(constructed.clone()), con(constructed.clone())],
            );
            assert_eq!(same, Constant::Bool(true));

            let (diff, _) = eval_ok(
                &costs,
                DefaultFunction::EqualsData,
                vec![
                    con(constructed.clone()),
                    con(Constant::Data(Data::constr(
                        tag + IBig::from(1),
                        vec![Data::integer(99)],
                    ))),
                ],
            );
            assert_eq!(diff, Constant::Bool(false));

            let (ser, _) = eval_ok(
                &costs,
                DefaultFunction::SerialiseData,
                vec![con(constructed)],
            );
            let Constant::ByteString(ref bytes) = ser else {
                panic!("expected ByteString");
            };
            assert_eq!(&hex::encode(bytes), expected_hex, "{v:?}, tag={tag}");
        }
    }
}

#[test]
fn multi_index_array_logs_and_precedence_match_reference() {
    let costs = default_cost_model_for_testing();
    let arr = con(Constant::Array(
        Arc::new(Type::Integer),
        vec![Constant::Integer(IBig::from(42))].into(),
    ));
    let idx_list = |xs: Vec<i64>| {
        con(Constant::List(
            Arc::new(Type::Integer),
            xs.into_iter()
                .map(|i| Constant::Integer(IBig::from(i)))
                .collect(),
        ))
    };

    let bounds = |i: i64| {
        vec![
            "multiIndexArray: array index out of bounds".to_string(),
            format!("Index: {i}"),
        ]
    };
    let count_limit = vec!["multiIndexArray: too many indices (maximum is 1024)".to_string()];

    // Single out-of-bounds indices (-1 and len).
    for bad in [-1i64, 1] {
        let out = eval_err(
            &costs,
            DefaultFunction::MultiIndexArray,
            vec![arr.clone(), idx_list(vec![bad])],
        );
        assert!(matches!(
            out.result,
            Err(MachineError::BuiltinFailure {
                builtin: DefaultFunction::MultiIndexArray,
                ..
            })
        ));
        assert_eq!(out.logs, bounds(bad));
    }

    // 1025 valid indices trigger the count-limit trace.
    let out = eval_err(
        &costs,
        DefaultFunction::MultiIndexArray,
        vec![arr.clone(), idx_list(vec![0; 1025])],
    );
    assert!(matches!(
        out.result,
        Err(MachineError::BuiltinFailure {
            builtin: DefaultFunction::MultiIndexArray,
            ..
        })
    ));
    assert_eq!(out.logs, count_limit);

    // Invalid index before position 1024 fails with bounds before reaching count limit.
    let mut early_bad = vec![0i64; 1025];
    early_bad[0] = -1;
    let out = eval_err(
        &costs,
        DefaultFunction::MultiIndexArray,
        vec![arr.clone(), idx_list(early_bad)],
    );
    assert_eq!(out.logs, bounds(-1));

    let mut bad_at_1023 = vec![0i64; 1025];
    bad_at_1023[1023] = -2;
    let out = eval_err(
        &costs,
        DefaultFunction::MultiIndexArray,
        vec![arr.clone(), idx_list(bad_at_1023)],
    );
    assert_eq!(out.logs, bounds(-2));

    // Invalid index at position 1024 is preceded by the count-limit guard.
    let mut bad_at_1024 = vec![0i64; 1025];
    bad_at_1024[1024] = -1;
    let out = eval_err(
        &costs,
        DefaultFunction::MultiIndexArray,
        vec![arr.clone(), idx_list(bad_at_1024)],
    );
    assert_eq!(out.logs, count_limit);

    // Exactly 1024 valid indices succeed with no logs.
    let ok = apply_all(
        DefaultFunction::MultiIndexArray,
        vec![arr, idx_list(vec![0; 1024])],
    )
    .eval(&costs, ExBudget::MAX);
    assert!(ok.result.is_ok());
    assert!(ok.logs.is_empty());
}

#[test]
fn collection_and_data_wrapping_scales_without_deep_copying() {
    let costs = default_cost_model_for_testing();
    let d_ty = Arc::new(Type::Data);
    let pd_ty = Arc::new(Type::Pair(Arc::clone(&d_ty), Arc::clone(&d_ty)));

    // Repeated singleton wrapping: each step shares the growing tree instead of copying it.
    let mut cur = Constant::Data(Data::bytes(vec![0xaa; 1024]));
    for _ in 0..2_000 {
        let single = con(Constant::List(
            Arc::clone(&d_ty),
            ConstantList::new().cons(Arc::new(cur)),
        ));
        let (wrapped, spent) = eval_ok(&costs, DefaultFunction::ListData, vec![single]);
        let expected = step_overhead(&costs, DefaultFunction::ListData, 1).saturating_add(
            costs
                .builtins
                .eval_one(DefaultFunction::ListData, 1)
                .unwrap(),
        );
        assert_eq!(spent, expected);
        cur = wrapped;
    }

    // Wrap the deep value via constrData and mapData in constant-charge steps too.
    let fields = con(Constant::List(
        Arc::clone(&d_ty),
        ConstantList::new().cons(Arc::new(cur.clone())),
    ));
    let (constr_wrapped, constr_spent) = eval_ok(
        &costs,
        DefaultFunction::ConstrData,
        vec![con(Constant::Integer(IBig::from(0))), fields],
    );
    assert_eq!(
        constr_spent,
        step_overhead(&costs, DefaultFunction::ConstrData, 2).saturating_add(
            costs
                .builtins
                .eval_two(DefaultFunction::ConstrData, 1, 1)
                .unwrap()
        )
    );
    let pair = Arc::new(Constant::Pair(Arc::new(cur.clone()), Arc::new(cur.clone())));
    let entries = con(Constant::List(
        Arc::clone(&pd_ty),
        ConstantList::new().cons(pair),
    ));
    let (map_wrapped, _) = eval_ok(&costs, DefaultFunction::MapData, vec![entries]);

    // Convert to array, index repeatedly, and multi-index 1024 copies of the deep payload.
    let big_list = ConstantList::new().cons(Arc::new(cur));
    let (arr, _) = eval_ok(
        &costs,
        DefaultFunction::ListToArray,
        vec![con(Constant::List(Arc::clone(&d_ty), big_list))],
    );
    let (indexed, idx_spent) = eval_ok(
        &costs,
        DefaultFunction::IndexArray,
        vec![con(arr.clone()), con(Constant::Integer(IBig::from(0)))],
    );
    assert_eq!(
        idx_spent,
        step_overhead(&costs, DefaultFunction::IndexArray, 2).saturating_add(
            costs
                .builtins
                .eval_two(DefaultFunction::IndexArray, 1, 1)
                .unwrap()
        )
    );
    let idxs = con(Constant::List(
        Arc::new(Type::Integer),
        vec![Constant::Integer(IBig::from(0)); 1024].into(),
    ));
    let (multi, _) = eval_ok(
        &costs,
        DefaultFunction::MultiIndexArray,
        vec![con(arr), idxs],
    );
    assert!(matches!(&multi, Constant::List(_, items) if items.len() == 1024));

    drop((multi, indexed, map_wrapped, constr_wrapped));
}

#[test]
fn semantics_variants_bounds_and_failure_cases() {
    let base_costs = default_cost_model_for_testing();
    let empty_data = con(Constant::List(Arc::new(Type::Data), ConstantList::new()));

    // constrData with negative and >= 2^64 tags across D..G fails before charging.
    let neg = con(Constant::Integer(IBig::from(-1)));
    let over = con(Constant::Integer(IBig::from(1u128 << 64)));
    for v in [
        SemanticsVariant::D,
        SemanticsVariant::E,
        SemanticsVariant::F,
        SemanticsVariant::G,
    ] {
        let costs = base_costs.clone().with_semantics(v);
        for bad in [&neg, &over] {
            let out = eval_err(
                &costs,
                DefaultFunction::ConstrData,
                vec![bad.clone(), empty_data.clone()],
            );
            assert!(
                matches!(out.result, Err(MachineError::UnliftingError(_))),
                "{v:?}"
            );
            assert_eq!(out.spent, costs.machine.startup);
        }
    }

    // indexArray: outside i64 fails with UnliftingError before charging; -1/len fails with BuiltinFailure.
    let arr = con(Constant::Array(
        Arc::new(Type::Integer),
        vec![Constant::Integer(IBig::from(42))].into(),
    ));
    for bad in [IBig::from(i64::MAX) + 1u8, IBig::from(i64::MIN) - 1u8] {
        let out = eval_err(
            &base_costs,
            DefaultFunction::IndexArray,
            vec![arr.clone(), con(Constant::Integer(bad))],
        );
        assert!(matches!(out.result, Err(MachineError::UnliftingError(_))));
        assert_eq!(out.spent, base_costs.machine.startup);
    }
    for bad in [-1i64, 1] {
        let out = eval_err(
            &base_costs,
            DefaultFunction::IndexArray,
            vec![arr.clone(), con(Constant::Integer(IBig::from(bad)))],
        );
        assert!(matches!(
            out.result,
            Err(MachineError::BuiltinFailure {
                builtin: DefaultFunction::IndexArray,
                ..
            })
        ));
    }

    // multiIndexArray: empty on empty ok, order/duplicates preserved.
    let idx_list = |xs: Vec<i64>| {
        con(Constant::List(
            Arc::new(Type::Integer),
            xs.into_iter()
                .map(|n| Constant::Integer(IBig::from(n)))
                .collect(),
        ))
    };
    let empty_arr = con(Constant::Array(
        Arc::new(Type::Bool),
        pallas_plutus::uplc::ConstantArray::new(),
    ));
    let (ok_empty, _) = eval_ok(
        &base_costs,
        DefaultFunction::MultiIndexArray,
        vec![empty_arr, idx_list(vec![])],
    );
    assert_eq!(
        ok_empty,
        Constant::List(Arc::new(Type::Bool), ConstantList::new())
    );
    let arr3 = con(Constant::Array(
        Arc::new(Type::Integer),
        [10, 20, 30]
            .into_iter()
            .map(|n| Constant::Integer(IBig::from(n)))
            .collect(),
    ));
    let (dup, _) = eval_ok(
        &base_costs,
        DefaultFunction::MultiIndexArray,
        vec![arr3, idx_list(vec![2, 0, 2, 1])],
    );
    assert_eq!(
        dup,
        Constant::List(
            Arc::new(Type::Integer),
            [30, 10, 30, 20]
                .into_iter()
                .map(|n| Constant::Integer(IBig::from(n)))
                .collect(),
        )
    );

    // dropList restricting vs counting mode on huge count.
    let list = con(Constant::List(
        Arc::new(Type::Integer),
        [1, 2, 3]
            .into_iter()
            .map(|n| Constant::Integer(IBig::from(n)))
            .collect(),
    ));
    let huge = "10000000000000000000".parse::<IBig>().unwrap();
    let drop_prog = apply_all(
        DefaultFunction::DropList,
        vec![con(Constant::Integer(huge.clone())), list.clone()],
    );
    assert_eq!(
        drop_prog
            .eval(&base_costs, ExBudget::MAX)
            .result
            .unwrap_err(),
        MachineError::OutOfBudget
    );
    let counting = drop_prog.eval_counting(&base_costs);
    assert_eq!(counting.spent.cpu, i64::MAX);
    assert_eq!(
        counting.result.unwrap().as_constant().unwrap(),
        &Constant::List(Arc::new(Type::Integer), ConstantList::new())
    );

    // dropList budget follows IntegerCostedLiterally (abs(n)) for negative counts.
    let (dropped_neg, neg_spent) = eval_ok(
        &base_costs,
        DefaultFunction::DropList,
        vec![con(Constant::Integer(IBig::from(-5))), list.clone()],
    );
    assert_eq!(
        dropped_neg,
        Constant::List(
            Arc::new(Type::Integer),
            [1, 2, 3]
                .into_iter()
                .map(|n| Constant::Integer(IBig::from(n)))
                .collect()
        )
    );
    assert_eq!(
        neg_spent,
        step_overhead(&base_costs, DefaultFunction::DropList, 2).saturating_add(
            base_costs
                .builtins
                .eval_two(
                    DefaultFunction::DropList,
                    integer_literally(&IBig::from(-5)),
                    3
                )
                .unwrap()
        )
    );

    // Tight budget rejects before denotation.
    let tiny = ExBudget::new(100, 100);
    for (fun, args) in [
        (DefaultFunction::ListToArray, vec![list.clone()]),
        (
            DefaultFunction::MultiIndexArray,
            vec![arr.clone(), idx_list(vec![0])],
        ),
        (
            DefaultFunction::SerialiseData,
            vec![con(Constant::Data(Data::integer(1)))],
        ),
        (
            DefaultFunction::EqualsData,
            vec![
                con(Constant::Data(Data::integer(1))),
                con(Constant::Data(Data::integer(1))),
            ],
        ),
        (
            DefaultFunction::DropList,
            vec![con(Constant::Integer(IBig::from(1))), list.clone()],
        ),
    ] {
        assert_eq!(
            apply_all(fun, args)
                .eval(&base_costs, tiny)
                .result
                .unwrap_err(),
            MachineError::OutOfBudget
        );
    }

    // Wrong types, non-constants, mkCons mismatch.
    assert!(matches!(
        eval_err(
            &base_costs,
            DefaultFunction::MkCons,
            vec![con(Constant::Bool(true)), list]
        )
        .result,
        Err(MachineError::UnliftingError(_))
    ));
    assert!(matches!(
        eval_err(&base_costs, DefaultFunction::FstPair, vec![Term::Error]).result,
        Err(MachineError::EvaluationFailure)
    ));
    assert!(matches!(
        eval_err(
            &base_costs,
            DefaultFunction::FstPair,
            vec![Term::Lambda(Arc::new(Term::Var(1)))]
        )
        .result,
        Err(MachineError::UnliftingError(_))
    ));
    assert!(matches!(
        eval_err(
            &base_costs,
            DefaultFunction::UnConstrData,
            vec![con(Constant::Data(Data::integer(0)))]
        )
        .result,
        Err(MachineError::BuiltinFailure { .. })
    ));
    assert!(matches!(
        eval_err(
            &base_costs,
            DefaultFunction::UnMapData,
            vec![con(Constant::Data(Data::integer(0)))]
        )
        .result,
        Err(MachineError::BuiltinFailure { .. })
    ));
    assert!(matches!(
        eval_err(
            &base_costs,
            DefaultFunction::UnListData,
            vec![con(Constant::Data(Data::integer(0)))]
        )
        .result,
        Err(MachineError::BuiltinFailure { .. })
    ));
    assert!(matches!(
        eval_err(
            &base_costs,
            DefaultFunction::UnIData,
            vec![con(Constant::Data(Data::bytes(vec![])))]
        )
        .result,
        Err(MachineError::BuiltinFailure { .. })
    ));
    assert!(matches!(
        eval_err(
            &base_costs,
            DefaultFunction::UnBData,
            vec![con(Constant::Data(Data::integer(0)))]
        )
        .result,
        Err(MachineError::BuiltinFailure { .. })
    ));
}

fn arb_big_int() -> impl Strategy<Value = IBig> {
    prop_oneof![
        any::<i128>().prop_map(IBig::from),
        prop::collection::vec(any::<u8>(), 0..90).prop_map(|bs| {
            let mut v = IBig::from(0);
            for b in bs {
                v = (v << 8) + IBig::from(b);
            }
            v
        }),
        prop::collection::vec(any::<u8>(), 0..90).prop_map(|bs| {
            let mut v = IBig::from(0);
            for b in bs {
                v = (v << 8) + IBig::from(b);
            }
            -IBig::from(1) - v
        }),
    ]
}

fn arb_plutus_data(depth: u32) -> BoxedStrategy<PlutusData> {
    let leaf = prop_oneof![
        any::<i64>().prop_map(d_int),
        prop::collection::vec(any::<u8>(), 0..80).prop_map(|bs| d_bytes(&bs)),
        prop::collection::vec(any::<u8>(), 0..80).prop_map(|bs| d_biguint(&bs)),
        prop::collection::vec(any::<u8>(), 0..80).prop_map(|bs| d_bignint(&bs)),
    ];
    if depth == 0 {
        return leaf.boxed();
    }
    let child = arb_plutus_data(depth - 1);
    prop_oneof![
        leaf,
        (any::<bool>(), prop::collection::vec(child.clone(), 0..4))
            .prop_map(|(indef, xs)| { if indef { d_list_indef(xs) } else { d_list(xs) } }),
        (
            any::<bool>(),
            prop::collection::vec((child.clone(), child.clone()), 0..4)
        )
            .prop_map(|(indef, kvs)| { if indef { d_map_indef(kvs) } else { d_map(kvs) } }),
        (
            prop_oneof![
                (121u64..=127).prop_map(|t| (t, None)),
                (1280u64..=1400).prop_map(|t| (t, None)),
                any::<u64>().prop_map(|i| (102, Some(i))),
            ],
            any::<bool>(),
            prop::collection::vec(child, 0..4),
        )
            .prop_map(
                |((tag, any_constructor), indef, xs)| PlutusData::Constr(Constr {
                    tag,
                    any_constructor,
                    fields: if indef {
                        MaybeIndefArray::Indef(xs)
                    } else {
                        MaybeIndefArray::Def(xs)
                    },
                })
            ),
    ]
    .boxed()
}

fn arb_semantics() -> impl Strategy<Value = SemanticsVariant> {
    prop_oneof![
        Just(SemanticsVariant::A),
        Just(SemanticsVariant::C),
        Just(SemanticsVariant::D),
        Just(SemanticsVariant::G),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    #[test]
    fn prop_all_28_builtins_never_panic_and_satisfy_identities(
        sem in arb_semantics(),
        pd1 in arb_plutus_data(2),
        pd2 in arb_plutus_data(2),
        n in arb_big_int(),
        bs in prop::collection::vec(any::<u8>(), 0..140),
        ints in prop::collection::vec(any::<i16>().prop_map(IBig::from), 0..10),
        idxs in prop::collection::vec(-2i64..12, 0..10),
    ) {
        let costs = default_cost_model_for_testing().with_semantics(sem);
        let d_ty = Arc::new(Type::Data);
        let pd_ty = Arc::new(Type::Pair(Arc::clone(&d_ty), Arc::clone(&d_ty)));
        let i_ty = Arc::new(Type::Integer);
        let d1 = to_data(&pd1);
        let d2 = to_data(&pd2);

        // Cached Data summaries match full stream sums.
        prop_assert_eq!(
            uplc_data_size(&d1),
            SizeStream::uplc_data(&d1).fold(0i64, i64::saturating_add)
        );
        prop_assert_eq!(
            uplc_data_node_count(&d1),
            SizeStream::uplc_data_nodes(&d1).fold(0i64, i64::saturating_add)
        );

        // Data::encode_canonical matches PlutusData::encode_canonical byte-for-byte.
        let mut expected_cbor = Vec::new();
        pd1.encode_canonical(&mut minicbor::Encoder::new(&mut expected_cbor)).unwrap();
        let mut actual_cbor = Vec::new();
        d1.encode_canonical(&mut minicbor::Encoder::new(&mut actual_cbor)).unwrap();
        prop_assert_eq!(actual_cbor, expected_cbor);

        // Pairs & Lists
        let pair_c = Constant::Pair(Arc::new(Constant::Data(d1.clone())), Arc::new(Constant::Data(d2.clone())));
        assert_eq!(eval_ok(&costs, DefaultFunction::FstPair, vec![con(pair_c.clone())]).0, Constant::Data(d1.clone()));
        assert_eq!(eval_ok(&costs, DefaultFunction::SndPair, vec![con(pair_c)]).0, Constant::Data(d2.clone()));

        let list_c = Constant::List(
            Arc::clone(&i_ty),
            ints.iter().cloned().map(Constant::Integer).collect(),
        );
        let (is_null, _) = eval_ok(&costs, DefaultFunction::NullList, vec![con(list_c.clone())]);
        assert_eq!(is_null, Constant::Bool(ints.is_empty()));
        let (chosen, _) = eval_ok(
            &costs,
            DefaultFunction::ChooseList,
            vec![con(list_c.clone()), con(Constant::Bool(true)), con(Constant::Bool(false))],
        );
        assert_eq!(chosen, is_null);

        let (consed, _) = eval_ok(&costs, DefaultFunction::MkCons, vec![con(Constant::Integer(n.clone())), con(list_c.clone())]);
        assert_eq!(eval_ok(&costs, DefaultFunction::HeadList, vec![con(consed.clone())]).0, Constant::Integer(n.clone()));
        assert_eq!(eval_ok(&costs, DefaultFunction::TailList, vec![con(consed)]).0, list_c);
        let _ = apply_all(DefaultFunction::HeadList, vec![con(list_c.clone())]).eval_counting(&costs);
        let _ = apply_all(DefaultFunction::TailList, vec![con(list_c.clone())]).eval_counting(&costs);
        let _ = apply_all(DefaultFunction::DropList, vec![con(Constant::Integer(n.clone())), con(list_c.clone())]).eval_counting(&costs);

        // Arrays
        let (arr_c, _) = eval_ok(&costs, DefaultFunction::ListToArray, vec![con(list_c)]);
        assert_eq!(eval_ok(&costs, DefaultFunction::LengthOfArray, vec![con(arr_c.clone())]).0, Constant::Integer(IBig::from(ints.len())));
        let _ = apply_all(DefaultFunction::IndexArray, vec![con(arr_c.clone()), con(Constant::Integer(n.clone()))]).eval_counting(&costs);
        let idx_list = Constant::List(
            Arc::clone(&i_ty),
            idxs.iter().copied().map(|i| Constant::Integer(IBig::from(i))).collect(),
        );
        let _ = apply_all(DefaultFunction::MultiIndexArray, vec![con(arr_c), con(idx_list)]).eval_counting(&costs);

        // Data constructors / deconstructors / predicates
        let _ = eval_ok(
            &costs,
            DefaultFunction::ChooseData,
            vec![
                con(Constant::Data(d1.clone())),
                con(Constant::Integer(IBig::from(0))),
                con(Constant::Integer(IBig::from(1))),
                con(Constant::Integer(IBig::from(2))),
                con(Constant::Integer(IBig::from(3))),
                con(Constant::Integer(IBig::from(4))),
            ],
        );
        let (id, _) = eval_ok(&costs, DefaultFunction::IData, vec![con(Constant::Integer(n.clone()))]);
        assert_eq!(eval_ok(&costs, DefaultFunction::UnIData, vec![con(id)]).0, Constant::Integer(n.clone()));
        let (bd, _) = eval_ok(&costs, DefaultFunction::BData, vec![con(Constant::ByteString(bs.clone()))]);
        assert_eq!(eval_ok(&costs, DefaultFunction::UnBData, vec![con(bd)]).0, Constant::ByteString(bs));

        let (nil_d, _) = eval_ok(&costs, DefaultFunction::MkNilData, vec![con(Constant::Unit)]);
        assert_eq!(nil_d, Constant::List(Arc::clone(&d_ty), ConstantList::new()));
        let (nil_pd, _) = eval_ok(&costs, DefaultFunction::MkNilPairData, vec![con(Constant::Unit)]);
        assert_eq!(nil_pd, Constant::List(Arc::clone(&pd_ty), ConstantList::new()));
        let (p_d, _) = eval_ok(&costs, DefaultFunction::MkPairData, vec![con(Constant::Data(d1.clone())), con(Constant::Data(d2.clone()))]);
        let dl = Constant::List(Arc::clone(&d_ty), vec![Constant::Data(d1.clone()), Constant::Data(d2.clone())].into());
        let (ld, _) = eval_ok(&costs, DefaultFunction::ListData, vec![con(dl.clone())]);
        assert_eq!(eval_ok(&costs, DefaultFunction::UnListData, vec![con(ld)]).0, dl);
        let ml = Constant::List(pd_ty, vec![p_d].into());
        let (md, _) = eval_ok(&costs, DefaultFunction::MapData, vec![con(ml.clone())]);
        assert_eq!(eval_ok(&costs, DefaultFunction::UnMapData, vec![con(md)]).0, ml);

        // constrData: A..C accept any Integer and round-trip; D..G enforce Word64.
        let constr_res = apply_all(
            DefaultFunction::ConstrData,
            vec![con(Constant::Integer(n.clone())), con(dl.clone())],
        )
        .eval_counting(&costs);
        let enforces_u64 = matches!(sem, SemanticsVariant::D | SemanticsVariant::G);
        if !enforces_u64 || u64::try_from(&n).is_ok() {
            let constructed = constr_res.result.expect("constrData succeeds").as_constant().unwrap().clone();
            let (unpacked, _) = eval_ok(&costs, DefaultFunction::UnConstrData, vec![con(constructed)]);
            assert_eq!(
                unpacked,
                Constant::Pair(Arc::new(Constant::Integer(n)), Arc::new(dl))
            );
        } else {
            assert!(matches!(constr_res.result, Err(MachineError::UnliftingError(_))));
        }

        for un in [
            DefaultFunction::UnConstrData,
            DefaultFunction::UnMapData,
            DefaultFunction::UnListData,
            DefaultFunction::UnIData,
            DefaultFunction::UnBData,
        ] {
            let _ = apply_all(un, vec![con(Constant::Data(d1.clone()))]).eval_counting(&costs);
        }

        // equalsData reflexivity & symmetry
        assert_eq!(
            eval_ok(&costs, DefaultFunction::EqualsData, vec![con(Constant::Data(d1.clone())), con(Constant::Data(d1.clone()))]).0,
            Constant::Bool(true)
        );
        let ab = eval_ok(&costs, DefaultFunction::EqualsData, vec![con(Constant::Data(d1.clone())), con(Constant::Data(d2.clone()))]).0;
        let ba = eval_ok(&costs, DefaultFunction::EqualsData, vec![con(Constant::Data(d2)), con(Constant::Data(d1.clone()))]).0;
        assert_eq!(ab, ba);

        // serialiseData round-trips through minicbor::decode and obeys 64-byte chunks.
        let (ser, _) = eval_ok(&costs, DefaultFunction::SerialiseData, vec![con(Constant::Data(d1.clone()))]);
        let Constant::ByteString(ref encoded) = ser else { panic!("expected ByteString") };
        assert_cbor_chunks_le_64(encoded);
        let decoded: PlutusData = minicbor::decode(encoded).expect("valid CBOR");
        assert_eq!(
            eval_ok(&costs, DefaultFunction::EqualsData, vec![con(Constant::Data(to_data(&decoded))), con(Constant::Data(d1))]).0,
            Constant::Bool(true)
        );
    }
}

#[test]
fn shared_data_dag_costing_rejects_under_restricting_budget() {
    let costs = default_cost_model_for_testing();
    let app = |f: Term, a: Term| Term::Apply {
        function: Arc::new(f),
        argument: Arc::new(a),
    };
    let app_b = |fun: DefaultFunction, args: Vec<Term>| {
        let mut t = Term::Builtin(fun);
        for _ in 0..fun.force_count() {
            t = Term::Force(Arc::new(t));
        }
        args.into_iter().fold(t, app)
    };
    let let_in = |body: Term, val: Term| app(Term::Lambda(Arc::new(body)), val);

    // Build a 64-level shared Data DAG via UPLC builtins:
    // listData(mkCons(d, mkCons(d, mkNilData(())))), constrData, and mapData.
    let make_dag = |wrap: fn(Term) -> Term| {
        let nil = app_b(DefaultFunction::MkNilData, vec![con(Constant::Unit)]);
        let mut term = wrap(Term::Var(1));
        for _ in 0..64 {
            let pair = app_b(
                DefaultFunction::MkCons,
                vec![
                    Term::Var(1),
                    app_b(DefaultFunction::MkCons, vec![Term::Var(1), nil.clone()]),
                ],
            );
            term = let_in(term, app_b(DefaultFunction::ListData, vec![pair]));
        }
        let_in(
            term,
            app_b(
                DefaultFunction::IData,
                vec![con(Constant::Integer(IBig::from(0)))],
            ),
        )
    };

    // Also build a 64-level constrData and mapData DAG.
    let make_constr_dag = |wrap: fn(Term) -> Term| {
        let nil = app_b(DefaultFunction::MkNilData, vec![con(Constant::Unit)]);
        let mut term = wrap(Term::Var(1));
        for _ in 0..64 {
            let fields = app_b(
                DefaultFunction::MkCons,
                vec![
                    Term::Var(1),
                    app_b(DefaultFunction::MkCons, vec![Term::Var(1), nil.clone()]),
                ],
            );
            term = let_in(
                term,
                app_b(
                    DefaultFunction::ConstrData,
                    vec![con(Constant::Integer(IBig::from(0))), fields],
                ),
            );
        }
        let_in(
            term,
            app_b(
                DefaultFunction::IData,
                vec![con(Constant::Integer(IBig::from(0)))],
            ),
        )
    };

    let make_map_dag = |wrap: fn(Term) -> Term| {
        let nil = app_b(DefaultFunction::MkNilPairData, vec![con(Constant::Unit)]);
        let mut term = wrap(Term::Var(1));
        for _ in 0..64 {
            let entry = app_b(
                DefaultFunction::MkPairData,
                vec![Term::Var(1), Term::Var(1)],
            );
            let entries = app_b(
                DefaultFunction::MkCons,
                vec![
                    entry.clone(),
                    app_b(DefaultFunction::MkCons, vec![entry, nil.clone()]),
                ],
            );
            term = let_in(term, app_b(DefaultFunction::MapData, vec![entries]));
        }
        let_in(
            term,
            app_b(
                DefaultFunction::IData,
                vec![con(Constant::Integer(IBig::from(0)))],
            ),
        )
    };

    let budget = ExBudget::new(10_000_000_000, 10_000_000);
    let ser_wrap = |d: Term| Term::Apply {
        function: Arc::new(Term::Builtin(DefaultFunction::SerialiseData)),
        argument: Arc::new(d),
    };
    let eq_self_wrap = |d: Term| Term::Apply {
        function: Arc::new(Term::Apply {
            function: Arc::new(Term::Builtin(DefaultFunction::EqualsData)),
            argument: Arc::new(d.clone()),
        }),
        argument: Arc::new(d),
    };
    let eq_small_wrap = |d: Term| Term::Apply {
        function: Arc::new(Term::Apply {
            function: Arc::new(Term::Builtin(DefaultFunction::EqualsData)),
            argument: Arc::new(d),
        }),
        argument: Arc::new(con(Constant::Data(Data::integer(0)))),
    };

    type WrapFn = fn(Term) -> Term;
    type DagBuilder<'a> = &'a dyn Fn(WrapFn) -> Term;
    let builders: [DagBuilder<'_>; 3] = [&make_dag, &make_constr_dag, &make_map_dag];
    for builder in builders {
        for wrap in [ser_wrap as WrapFn, eq_self_wrap] {
            let prog = Program {
                version: (1, 1, 0),
                term: builder(wrap),
            };
            let out = prog.eval(&costs, budget);
            assert_eq!(out.result.unwrap_err(), MachineError::OutOfBudget);
        }

        let prog = Program {
            version: (1, 1, 0),
            term: builder(eq_small_wrap),
        };
        let out = prog.eval(&costs, budget);
        assert_eq!(
            out.result.unwrap().as_constant().unwrap(),
            &Constant::Bool(false)
        );
        // Check exact EqualsData budget matches MinSize(5, 5) via a reference single-step run.
        let ref_costs = costs
            .builtins
            .eval_two(DefaultFunction::EqualsData, 5, 5)
            .unwrap();
        assert!(out.spent.cpu >= ref_costs.cpu && out.spent.cpu < budget.cpu);
        assert!(out.spent.mem >= ref_costs.mem && out.spent.mem < budget.mem);
    }
}

#[test]
fn early_memory_denial_records_full_known_builtin_cost() {
    let costs = default_cost_model_for_testing();
    let mem_only = ExBudget::new(10_000_000_000, costs.machine.startup.mem);
    let cpu_only = ExBudget::new(costs.machine.startup.cpu, 10_000_000_000);

    // equalsData(I(0), I(0)) under memory-only denial records full CPU and memory charge.
    let eq_prog = apply_all(
        DefaultFunction::EqualsData,
        vec![
            con(Constant::Data(Data::integer(0))),
            con(Constant::Data(Data::integer(0))),
        ],
    );
    let out = eq_prog.eval(&costs, mem_only);
    assert_eq!(out.result.unwrap_err(), MachineError::OutOfBudget);
    assert_eq!(
        out.spent,
        costs.machine.startup.saturating_add(
            costs
                .builtins
                .eval_two(DefaultFunction::EqualsData, 5, 5)
                .unwrap()
        )
    );

    // Constant-cost 2-arg builtins preserve CPU charge under memory-only denial.
    let nil_data = con(Constant::List(Arc::new(Type::Data), ConstantList::new()));
    let d0 = con(Constant::Data(Data::integer(0)));
    let arr3 = con(Constant::Array(
        Arc::new(Type::Integer),
        [10, 20, 30]
            .into_iter()
            .map(|n| Constant::Integer(IBig::from(n)))
            .collect(),
    ));
    for (fun, args, x_sz, y_sz) in [
        (
            DefaultFunction::MkCons,
            vec![d0.clone(), nil_data.clone()],
            5,
            0,
        ),
        (
            DefaultFunction::ConstrData,
            vec![con(Constant::Integer(IBig::from(0))), nil_data],
            1,
            0,
        ),
        (
            DefaultFunction::MkPairData,
            vec![d0.clone(), d0.clone()],
            5,
            5,
        ),
        (
            DefaultFunction::IndexArray,
            vec![arr3.clone(), con(Constant::Integer(IBig::from(0)))],
            3,
            1,
        ),
    ] {
        let out = apply_all(fun, args).eval(&costs, mem_only);
        assert_eq!(out.result.unwrap_err(), MachineError::OutOfBudget);
        assert_eq!(
            out.spent,
            costs
                .machine
                .startup
                .saturating_add(costs.builtins.eval_two(fun, x_sz, y_sz).unwrap())
        );
    }

    // dropList with count 10 preserves exact CPU charge under memory-only denial.
    let int_list = con(Constant::List(
        Arc::new(Type::Integer),
        [1, 2, 3]
            .into_iter()
            .map(|n| Constant::Integer(IBig::from(n)))
            .collect(),
    ));
    let out = apply_all(
        DefaultFunction::DropList,
        vec![con(Constant::Integer(IBig::from(10))), int_list],
    )
    .eval(&costs, mem_only);
    assert_eq!(out.result.unwrap_err(), MachineError::OutOfBudget);
    assert_eq!(
        out.spent,
        costs.machine.startup.saturating_add(
            costs
                .builtins
                .eval_two(DefaultFunction::DropList, 10, 3)
                .unwrap()
        )
    );

    // serialiseData(I(0)) preserves full charge under both memory-only and CPU-only denial.
    for budget in [mem_only, cpu_only] {
        let out = apply_all(DefaultFunction::SerialiseData, vec![d0.clone()]).eval(&costs, budget);
        assert_eq!(out.result.unwrap_err(), MachineError::OutOfBudget);
        assert_eq!(
            out.spent,
            costs.machine.startup.saturating_add(
                costs
                    .builtins
                    .eval_one(DefaultFunction::SerialiseData, 5)
                    .unwrap()
            )
        );
    }

    // multiIndexArray preserves exact charge under memory-only denial.
    let idx_list = con(Constant::List(
        Arc::new(Type::Integer),
        [0, 2]
            .into_iter()
            .map(|n| Constant::Integer(IBig::from(n)))
            .collect(),
    ));
    let out =
        apply_all(DefaultFunction::MultiIndexArray, vec![arr3, idx_list]).eval(&costs, mem_only);
    assert_eq!(out.result.unwrap_err(), MachineError::OutOfBudget);
    assert_eq!(
        out.spent,
        costs.machine.startup.saturating_add(
            costs
                .builtins
                .eval_two(DefaultFunction::MultiIndexArray, 3, 2)
                .unwrap()
        )
    );
}
