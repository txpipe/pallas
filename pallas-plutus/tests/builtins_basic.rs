use std::sync::Arc;

use dashu_int::IBig;
use dashu_int::ops::Abs;
use pallas_plutus::uplc::cost::function::{
    ConstantOrLinear, CostingFun, ModelOneArgument, ModelTwoArguments, OneVariableLinear,
};
use pallas_plutus::uplc::cost::{BuiltinCostingFun, CostModelVariant};
use pallas_plutus::uplc::{
    BuiltinCosts, CostModel, DefaultFunction, EvalOutcome, ExBudget, MachineCosts, MachineError,
    Program, SemanticsVariant, Term,
};
use pallas_plutus::uplc::{Constant, Language, ProtocolVersion};
use proptest::prelude::*;

const ALL_SEMANTICS: [SemanticsVariant; 7] = [
    SemanticsVariant::A,
    SemanticsVariant::B,
    SemanticsVariant::C,
    SemanticsVariant::D,
    SemanticsVariant::E,
    SemanticsVariant::F,
    SemanticsVariant::G,
];

fn zero_machine_costs() -> MachineCosts {
    MachineCosts {
        startup: ExBudget::ZERO,
        var: ExBudget::ZERO,
        constant: ExBudget::ZERO,
        lam: ExBudget::ZERO,
        delay: ExBudget::ZERO,
        force: ExBudget::ZERO,
        apply: ExBudget::ZERO,
        builtin: ExBudget::ZERO,
        constr: ExBudget::ZERO,
        case: ExBudget::ZERO,
    }
}

fn model_for(sem: SemanticsVariant, builtins: BuiltinCosts) -> CostModel {
    CostModel::new(zero_machine_costs(), builtins).with_semantics(sem)
}

fn mainnet_model_for(sem: SemanticsVariant) -> CostModel {
    let (lang, major) = match sem {
        SemanticsVariant::A => (Language::V2, 8),
        SemanticsVariant::B => (Language::V2, 9),
        SemanticsVariant::C => (Language::V3, 9),
        SemanticsVariant::D => (Language::V2, 11),
        SemanticsVariant::E => (Language::V3, 11),
        SemanticsVariant::F => (Language::V2, 12),
        SemanticsVariant::G => (Language::V3, 12),
    };
    let model = CostModel::mainnet_default(lang, ProtocolVersion::new(major, 0));
    assert_eq!(model.semantics, sem);
    CostModel::new(zero_machine_costs(), model.builtins).with_semantics(sem)
}

fn app(f: Term, a: Term) -> Term {
    Term::Apply {
        function: Arc::new(f),
        argument: Arc::new(a),
    }
}

fn call_builtin(fun: DefaultFunction, args: Vec<Term>) -> Program {
    let mut term = Term::Builtin(fun);
    for _ in 0..fun.force_count() {
        term = Term::Force(Arc::new(term));
    }
    for arg in args {
        term = app(term, arg);
    }
    Program {
        version: (1, 1, 0),
        term,
    }
}

fn eval_builtin(
    sem: SemanticsVariant,
    fun: DefaultFunction,
    args: Vec<Term>,
    builtins: BuiltinCosts,
    budget: ExBudget,
) -> EvalOutcome {
    call_builtin(fun, args).eval(&model_for(sem, builtins), budget)
}

fn eval_unit(sem: SemanticsVariant, fun: DefaultFunction, args: Vec<Term>) -> EvalOutcome {
    eval_builtin(sem, fun, args, BuiltinCosts::unit(), ExBudget::MAX)
}

fn int_term(n: IBig) -> Term {
    Term::Constant(Arc::new(Constant::Integer(n)))
}

fn bs_term(bytes: Vec<u8>) -> Term {
    Term::Constant(Arc::new(Constant::ByteString(bytes)))
}

fn str_term(s: String) -> Term {
    Term::Constant(Arc::new(Constant::String(s)))
}

fn bool_term(b: bool) -> Term {
    Term::Constant(Arc::new(Constant::Bool(b)))
}

fn unit_term() -> Term {
    Term::Constant(Arc::new(Constant::Unit))
}

fn expect_const(outcome: EvalOutcome) -> Constant {
    match outcome.result {
        Ok(val) => val.as_constant().expect("expected constant result").clone(),
        Err(err) => panic!("expected Ok constant, got Err({err:?})"),
    }
}

fn reference_div_mod(a: &IBig, b: &IBig) -> (IBig, IBig) {
    let (mut q, mut r) = (a / b, a % b);
    if r != IBig::ZERO && r.sign() != b.sign() {
        q -= 1;
        r += b;
    }
    (q, r)
}

fn arb_ibig() -> impl Strategy<Value = IBig> {
    prop_oneof![
        (-1000i64..=1000).prop_map(IBig::from),
        any::<i64>().prop_map(IBig::from),
        any::<i128>().prop_map(IBig::from),
        (any::<bool>(), prop::collection::vec(any::<u8>(), 0..=40)).prop_map(|(neg, bytes)| {
            let mut n = IBig::ZERO;
            for b in bytes {
                n = (n << 8) + IBig::from(b);
            }
            if neg { -n } else { n }
        }),
    ]
}

fn arb_sem() -> impl Strategy<Value = SemanticsVariant> {
    prop::sample::select(&ALL_SEMANTICS[..])
}

fn arb_opaque_term() -> impl Strategy<Value = Term> {
    prop_oneof![
        arb_ibig().prop_map(int_term),
        prop::collection::vec(any::<u8>(), 0..=16).prop_map(bs_term),
        ".{0,16}".prop_map(str_term),
        any::<bool>().prop_map(bool_term),
        Just(unit_term()),
        Just(Term::Delay(Arc::new(Term::Error))),
        Just(Term::Lambda(Arc::new(Term::Var(1)))),
        Just(Term::Constr {
            tag: 3,
            fields: vec![Arc::new(int_term(IBig::from(7)))],
        }),
    ]
}

fn ensures_integer(sem: SemanticsVariant) -> bool {
    matches!(sem, SemanticsVariant::D | SemanticsVariant::E)
}

fn cons_strict(sem: SemanticsVariant) -> bool {
    matches!(
        sem,
        SemanticsVariant::C | SemanticsVariant::E | SemanticsVariant::G
    )
}

proptest! {
    #[test]
    fn prop_integer_arithmetic_and_comparisons(
        sem in arb_sem(),
        x in arb_ibig(),
        y in arb_ibig(),
    ) {
        use DefaultFunction::*;

        let add = expect_const(eval_unit(sem, AddInteger, vec![int_term(x.clone()), int_term(y.clone())]));
        prop_assert_eq!(add, Constant::Integer(&x + &y));

        let sub = expect_const(eval_unit(sem, SubtractInteger, vec![int_term(x.clone()), int_term(y.clone())]));
        prop_assert_eq!(sub, Constant::Integer(&x - &y));

        let mul = expect_const(eval_unit(sem, MultiplyInteger, vec![int_term(x.clone()), int_term(y.clone())]));
        prop_assert_eq!(mul, Constant::Integer(&x * &y));

        let eq = expect_const(eval_unit(sem, EqualsInteger, vec![int_term(x.clone()), int_term(y.clone())]));
        prop_assert_eq!(eq, Constant::Bool(x == y));

        let lt = expect_const(eval_unit(sem, LessThanInteger, vec![int_term(x.clone()), int_term(y.clone())]));
        prop_assert_eq!(lt, Constant::Bool(x < y));

        let le = expect_const(eval_unit(sem, LessThanEqualsInteger, vec![int_term(x.clone()), int_term(y.clone())]));
        prop_assert_eq!(le, Constant::Bool(x <= y));

        if y == IBig::ZERO {
            for fun in [DivideInteger, QuotientInteger, RemainderInteger, ModInteger] {
                let outcome = eval_unit(sem, fun, vec![int_term(x.clone()), int_term(y.clone())]);
                let is_builtin_fail = matches!(
                    outcome.result,
                    Err(MachineError::BuiltinFailure { builtin, .. }) if builtin == fun
                );
                prop_assert!(is_builtin_fail);
            }
        } else {
            let Constant::Integer(ref d) = expect_const(eval_unit(sem, DivideInteger, vec![int_term(x.clone()), int_term(y.clone())])) else {
                panic!("expected integer");
            };
            let Constant::Integer(ref m) = expect_const(eval_unit(sem, ModInteger, vec![int_term(x.clone()), int_term(y.clone())])) else {
                panic!("expected integer");
            };
            let (exp_d, exp_m) = reference_div_mod(&x, &y);
            prop_assert_eq!(d, &exp_d);
            prop_assert_eq!(m, &exp_m);
            prop_assert_eq!(d * &y + m, x.clone());
            prop_assert!(m.clone().abs() < y.clone().abs());
            prop_assert!(*m == IBig::ZERO || m.sign() == y.sign());

            let Constant::Integer(ref q) = expect_const(eval_unit(sem, QuotientInteger, vec![int_term(x.clone()), int_term(y.clone())])) else {
                panic!("expected integer");
            };
            let Constant::Integer(ref r) = expect_const(eval_unit(sem, RemainderInteger, vec![int_term(x.clone()), int_term(y.clone())])) else {
                panic!("expected integer");
            };
            prop_assert_eq!(q * &y + r, x.clone());
            prop_assert!(r.clone().abs() < y.clone().abs());
            prop_assert!(*r == IBig::ZERO || r.sign() == x.sign());
        }
    }

    #[test]
    fn prop_bytestring_operations(
        sem in arb_sem(),
        x in prop::collection::vec(any::<u8>(), 0..=64),
        y in prop::collection::vec(any::<u8>(), 0..=64),
        n in arb_ibig(),
        start in arb_ibig(),
        len in arb_ibig(),
        idx in arb_ibig(),
    ) {
        use DefaultFunction::*;

        let mut expected_append = x.clone();
        expected_append.extend_from_slice(&y);
        prop_assert_eq!(
            expect_const(eval_unit(sem, AppendByteString, vec![bs_term(x.clone()), bs_term(y.clone())])),
            Constant::ByteString(expected_append)
        );

        let cons_out = eval_unit(sem, ConsByteString, vec![int_term(n.clone()), bs_term(x.clone())]);
        if cons_strict(sem) {
            match u8::try_from(&n) {
                Ok(b) => {
                    let mut expected = vec![b];
                    expected.extend_from_slice(&x);
                    prop_assert_eq!(expect_const(cons_out), Constant::ByteString(expected));
                }
                Err(_) => {
                    prop_assert!(matches!(cons_out.result, Err(MachineError::UnliftingError(_))));
                }
            }
        } else {
            let (_, rem) = reference_div_mod(&n, &IBig::from(256));
            let b = u8::try_from(&rem).unwrap();
            let mut expected = vec![b];
            expected.extend_from_slice(&x);
            prop_assert_eq!(expect_const(cons_out), Constant::ByteString(expected));
        }

        let slice_out = eval_unit(
            sem,
            SliceByteString,
            vec![int_term(start.clone()), int_term(len.clone()), bs_term(x.clone())],
        );
        match (i64::try_from(&start), i64::try_from(&len)) {
            (Ok(s), Ok(l)) => {
                let expected = if l <= 0 {
                    Vec::new()
                } else {
                    let drop = usize::try_from(s.max(0)).unwrap_or(usize::MAX);
                    let take = usize::try_from(l).unwrap_or(usize::MAX);
                    let dropped = x.get(drop..).unwrap_or(&[]);
                    dropped[..take.min(dropped.len())].to_vec()
                };
                prop_assert_eq!(expect_const(slice_out), Constant::ByteString(expected));
            }
            _ => prop_assert!(matches!(slice_out.result, Err(MachineError::UnliftingError(_)))),
        }

        prop_assert_eq!(
            expect_const(eval_unit(sem, LengthOfByteString, vec![bs_term(x.clone())])),
            Constant::Integer(IBig::from(x.len()))
        );

        let index_out = eval_unit(sem, IndexByteString, vec![bs_term(x.clone()), int_term(idx.clone())]);
        match i64::try_from(&idx) {
            Ok(i) => match usize::try_from(i).ok().and_then(|pos| x.get(pos).copied()) {
                Some(b) => prop_assert_eq!(expect_const(index_out), Constant::Integer(IBig::from(b))),
                None => {
                    let is_oob = matches!(
                        index_out.result,
                        Err(MachineError::BuiltinFailure {
                            builtin: IndexByteString,
                            ..
                        })
                    );
                    prop_assert!(is_oob);
                }
            },
            Err(_) => prop_assert!(matches!(index_out.result, Err(MachineError::UnliftingError(_)))),
        }

        prop_assert_eq!(
            expect_const(eval_unit(sem, EqualsByteString, vec![bs_term(x.clone()), bs_term(y.clone())])),
            Constant::Bool(x == y)
        );
        prop_assert_eq!(
            expect_const(eval_unit(sem, LessThanByteString, vec![bs_term(x.clone()), bs_term(y.clone())])),
            Constant::Bool(x < y)
        );
        prop_assert_eq!(
            expect_const(eval_unit(sem, LessThanEqualsByteString, vec![bs_term(x.clone()), bs_term(y.clone())])),
            Constant::Bool(x <= y)
        );
    }

    #[test]
    fn prop_string_operations(
        sem in arb_sem(),
        a in ".{0,64}",
        b in ".{0,64}",
        raw in prop::collection::vec(any::<u8>(), 0..=64),
    ) {
        use DefaultFunction::*;

        prop_assert_eq!(
            expect_const(eval_unit(sem, AppendString, vec![str_term(a.clone()), str_term(b.clone())])),
            Constant::String(format!("{a}{b}"))
        );
        prop_assert_eq!(
            expect_const(eval_unit(sem, EqualsString, vec![str_term(a.clone()), str_term(b.clone())])),
            Constant::Bool(a == b)
        );

        let encoded = expect_const(eval_unit(sem, EncodeUtf8, vec![str_term(a.clone())]));
        prop_assert_eq!(encoded.clone(), Constant::ByteString(a.as_bytes().to_vec()));
        let Constant::ByteString(ref encoded_bytes) = encoded else { unreachable!() };
        prop_assert_eq!(
            expect_const(eval_unit(sem, DecodeUtf8, vec![bs_term(encoded_bytes.clone())])),
            Constant::String(a)
        );

        let decoded = eval_unit(sem, DecodeUtf8, vec![bs_term(raw.clone())]);
        match std::str::from_utf8(&raw) {
            Ok(s) => prop_assert_eq!(expect_const(decoded), Constant::String(s.to_owned())),
            Err(_) => {
                let is_bad_utf8 = matches!(
                    decoded.result,
                    Err(MachineError::BuiltinFailure {
                        builtin: DecodeUtf8,
                        ..
                    })
                );
                prop_assert!(is_bad_utf8);
            }
        }
    }

    #[test]
    fn prop_control_operations(
        sem in arb_sem(),
        cond in any::<bool>(),
        msg in ".{0,32}",
        then_t in arb_opaque_term(),
        else_t in arb_opaque_term(),
    ) {
        use DefaultFunction::*;

        let expected_branch = if cond { &then_t } else { &else_t };
        let ite = eval_unit(sem, IfThenElse, vec![bool_term(cond), then_t.clone(), else_t.clone()]);
        let expected_val = Program {
            version: (1, 1, 0),
            term: expected_branch.clone(),
        }
        .eval(&model_for(sem, BuiltinCosts::unit()), ExBudget::MAX)
        .result
        .unwrap()
        .discharge();
        prop_assert_eq!(ite.result.unwrap().discharge(), expected_val.clone());

        let chosen = eval_unit(sem, ChooseUnit, vec![unit_term(), expected_branch.clone()]);
        prop_assert_eq!(chosen.result.unwrap().discharge(), expected_val.clone());

        let traced = eval_unit(sem, Trace, vec![str_term(msg.clone()), expected_branch.clone()]);
        prop_assert_eq!(traced.logs, vec![msg]);
        prop_assert_eq!(traced.result.unwrap().discharge(), expected_val);
    }
}

#[test]
fn cardano_integer_bounds_enforced_only_in_d_and_e_and_never_on_equals_or_outputs() {
    use DefaultFunction::*;

    let max_ok = (IBig::from(1u8) << 262_143) - IBig::from(1u8);
    let too_high = IBig::from(1u8) << 262_143;
    let min_ok = -(IBig::from(1u8) << 262_143);
    let too_low = &min_ok - IBig::from(1u8);

    let checked_binops = [
        AddInteger,
        SubtractInteger,
        MultiplyInteger,
        DivideInteger,
        QuotientInteger,
        RemainderInteger,
        ModInteger,
        LessThanInteger,
        LessThanEqualsInteger,
    ];

    for sem in ALL_SEMANTICS {
        let model = mainnet_model_for(sem);
        let expect_reject = ensures_integer(sem);

        for fun in checked_binops {
            for (side, val) in [("max_ok", &max_ok), ("min_ok", &min_ok)] {
                let ok_lhs =
                    call_builtin(fun, vec![int_term(val.clone()), int_term(IBig::from(1))])
                        .eval(&model, ExBudget::MAX);
                assert!(ok_lhs.result.is_ok(), "{sem:?} {fun} lhs {side}");

                let ok_rhs =
                    call_builtin(fun, vec![int_term(IBig::from(1)), int_term(val.clone())])
                        .eval(&model, ExBudget::MAX);
                assert!(ok_rhs.result.is_ok(), "{sem:?} {fun} rhs {side}");
            }

            for bad in [&too_high, &too_low] {
                for (side, args) in [
                    ("lhs", vec![int_term(bad.clone()), int_term(IBig::from(1))]),
                    ("rhs", vec![int_term(IBig::from(1)), int_term(bad.clone())]),
                ] {
                    let res = call_builtin(fun, args).eval(&model, ExBudget::MAX);
                    if expect_reject {
                        assert_eq!(
                            res.result.err(),
                            Some(MachineError::UnliftingError("Integer out of bounds".into())),
                            "{sem:?} {fun} {side} should reject out-of-bounds integer"
                        );
                        assert_eq!(
                            res.spent,
                            ExBudget::ZERO,
                            "{sem:?} {fun} {side} must not charge"
                        );
                    } else {
                        assert!(
                            res.result.is_ok(),
                            "{sem:?} {fun} {side} should allow large integer"
                        );
                    }
                }
            }
        }

        // consByteString enforces CInteger only in D (E/G use Word8, A/B/F allow arbitrary Integer).
        let cons_big = call_builtin(
            ConsByteString,
            vec![int_term(too_high.clone()), bs_term(vec![1])],
        )
        .eval(&model, ExBudget::MAX);
        match sem {
            SemanticsVariant::D => assert_eq!(
                cons_big.result.err(),
                Some(MachineError::UnliftingError("Integer out of bounds".into()))
            ),
            SemanticsVariant::C | SemanticsVariant::E | SemanticsVariant::G => {
                assert!(matches!(
                    cons_big.result,
                    Err(MachineError::UnliftingError(_))
                ))
            }
            SemanticsVariant::A | SemanticsVariant::B | SemanticsVariant::F => {
                assert!(cons_big.result.is_ok())
            }
        }

        // equalsInteger never enforces CInteger bounds in any variant.
        for bad in [&too_high, &too_low] {
            let eq = call_builtin(
                EqualsInteger,
                vec![int_term(bad.clone()), int_term(bad.clone())],
            )
            .eval(&model, ExBudget::MAX);
            assert_eq!(
                expect_const(eq),
                Constant::Bool(true),
                "{sem:?} equalsInteger"
            );

            let eq_rhs = call_builtin(
                EqualsInteger,
                vec![int_term(IBig::from(1)), int_term(bad.clone())],
            )
            .eval(&model, ExBudget::MAX);
            assert_eq!(
                expect_const(eq_rhs),
                Constant::Bool(false),
                "{sem:?} equalsInteger rhs"
            );

            let eq_lhs = call_builtin(
                EqualsInteger,
                vec![int_term(bad.clone()), int_term(IBig::from(1))],
            )
            .eval(&model, ExBudget::MAX);
            assert_eq!(
                expect_const(eq_lhs),
                Constant::Bool(false),
                "{sem:?} equalsInteger lhs"
            );
        }

        // Outputs exceeding 2^262143 - 1 are never rejected in any variant.
        let add_out = call_builtin(
            AddInteger,
            vec![int_term(max_ok.clone()), int_term(IBig::from(1))],
        )
        .eval(&model, ExBudget::MAX);
        assert_eq!(expect_const(add_out), Constant::Integer(too_high.clone()));

        let sub_out = call_builtin(
            SubtractInteger,
            vec![int_term(min_ok.clone()), int_term(IBig::from(1))],
        )
        .eval(&model, ExBudget::MAX);
        assert_eq!(expect_const(sub_out), Constant::Integer(too_low.clone()));

        let mul_out = call_builtin(
            MultiplyInteger,
            vec![int_term(max_ok.clone()), int_term(IBig::from(2))],
        )
        .eval(&model, ExBudget::MAX);
        assert_eq!(
            expect_const(mul_out),
            Constant::Integer(&max_ok * IBig::from(2))
        );
    }
}

#[test]
fn cardano_bytestring_bounds_enforced_in_d_through_g_and_never_on_length_or_outputs() {
    use DefaultFunction::*;

    let max_ok = vec![0xabu8; 65_536];
    let too_long = vec![0xabu8; 65_537];

    for sem in ALL_SEMANTICS {
        let model = mainnet_model_for(sem);
        let expect_reject = matches!(
            sem,
            SemanticsVariant::D | SemanticsVariant::E | SemanticsVariant::F | SemanticsVariant::G
        );

        for fun in [
            AppendByteString,
            EqualsByteString,
            LessThanByteString,
            LessThanEqualsByteString,
        ] {
            let ok_lhs = call_builtin(fun, vec![bs_term(max_ok.clone()), bs_term(vec![])])
                .eval(&model, ExBudget::MAX);
            assert!(ok_lhs.result.is_ok(), "{sem:?} {fun} lhs max_ok");

            let ok_rhs = call_builtin(fun, vec![bs_term(vec![]), bs_term(max_ok.clone())])
                .eval(&model, ExBudget::MAX);
            assert!(ok_rhs.result.is_ok(), "{sem:?} {fun} rhs max_ok");
        }

        let checks: Vec<(DefaultFunction, Vec<Term>)> = vec![
            (
                AppendByteString,
                vec![bs_term(too_long.clone()), bs_term(vec![])],
            ),
            (
                AppendByteString,
                vec![bs_term(vec![]), bs_term(too_long.clone())],
            ),
            (
                ConsByteString,
                vec![int_term(IBig::from(1)), bs_term(too_long.clone())],
            ),
            (
                SliceByteString,
                vec![
                    int_term(IBig::from(0)),
                    int_term(IBig::from(1)),
                    bs_term(too_long.clone()),
                ],
            ),
            (
                IndexByteString,
                vec![bs_term(too_long.clone()), int_term(IBig::from(0))],
            ),
            (
                EqualsByteString,
                vec![bs_term(too_long.clone()), bs_term(too_long.clone())],
            ),
            (
                EqualsByteString,
                vec![bs_term(vec![]), bs_term(too_long.clone())],
            ),
            (
                LessThanByteString,
                vec![bs_term(too_long.clone()), bs_term(vec![])],
            ),
            (
                LessThanByteString,
                vec![bs_term(vec![]), bs_term(too_long.clone())],
            ),
            (
                LessThanEqualsByteString,
                vec![bs_term(too_long.clone()), bs_term(vec![])],
            ),
            (
                LessThanEqualsByteString,
                vec![bs_term(vec![]), bs_term(too_long.clone())],
            ),
            (DecodeUtf8, vec![bs_term(vec![b'a'; 65_537])]),
        ];

        for (fun, args) in checks {
            let res = call_builtin(fun, args).eval(&model, ExBudget::MAX);
            if expect_reject {
                assert_eq!(
                    res.result.err(),
                    Some(MachineError::UnliftingError("ByteString overflow".into())),
                    "{sem:?} {fun}"
                );
                assert_eq!(res.spent, ExBudget::ZERO, "{sem:?} {fun} must not charge");
            } else {
                assert!(
                    res.result.is_ok(),
                    "{sem:?} {fun} should accept 65537 bytes"
                );
            }
        }

        // lengthOfByteString never enforces CByteString bounds.
        let len_res = call_builtin(LengthOfByteString, vec![bs_term(too_long.clone())])
            .eval(&model, ExBudget::MAX);
        assert_eq!(expect_const(len_res), Constant::Integer(IBig::from(65_537)));

        // Outputs exceeding 65536 bytes are never rejected.
        let append_out = call_builtin(
            AppendByteString,
            vec![bs_term(max_ok.clone()), bs_term(vec![1])],
        )
        .eval(&model, ExBudget::MAX);
        assert_eq!(
            expect_const(append_out),
            Constant::ByteString([max_ok.as_slice(), &[1u8]].concat())
        );

        let cons_out = call_builtin(
            ConsByteString,
            vec![int_term(IBig::from(1)), bs_term(max_ok.clone())],
        )
        .eval(&model, ExBudget::MAX);
        assert_eq!(
            expect_const(cons_out),
            Constant::ByteString([&[1u8], max_ok.as_slice()].concat())
        );

        let encode_out = call_builtin(EncodeUtf8, vec![str_term("a".repeat(65_537))])
            .eval(&model, ExBudget::MAX);
        assert_eq!(
            expect_const(encode_out),
            Constant::ByteString(vec![b'a'; 65_537])
        );
    }
}

#[test]
fn cons_bytestring_v1_uses_integer_size_and_mod_256_edges() {
    let mut table = BuiltinCosts::unit();
    table
        .set(
            DefaultFunction::ConsByteString,
            Some(BuiltinCostingFun::Two(CostingFun::new(
                ModelTwoArguments::LinearInY(OneVariableLinear {
                    intercept: 0,
                    slope: 1,
                }),
                ModelTwoArguments::AddedSizes(OneVariableLinear {
                    intercept: 0,
                    slope: 1,
                }),
            ))),
        )
        .unwrap();

    // 2^64 has integer_size = 2; [0u8; 8] has bytestring_size = 1.
    // V1 (A, B, D, F) charges mem = 2 + 1 = 3.
    let big = IBig::from(1u8) << 64;
    for sem in [
        SemanticsVariant::A,
        SemanticsVariant::B,
        SemanticsVariant::D,
        SemanticsVariant::F,
    ] {
        let out = eval_builtin(
            sem,
            DefaultFunction::ConsByteString,
            vec![int_term(big.clone()), bs_term(vec![0u8; 8])],
            table.clone(),
            ExBudget::MAX,
        );
        assert_eq!(out.spent, ExBudget::new(1, 3), "{sem:?}");
        assert_eq!(
            expect_const(out),
            Constant::ByteString(vec![0, 0, 0, 0, 0, 0, 0, 0, 0])
        );
    }

    // V2 (C, E, G) charges Word8 size = 1, so mem = 1 + 1 = 2, and rejects 256 / -1.
    for sem in [
        SemanticsVariant::C,
        SemanticsVariant::E,
        SemanticsVariant::G,
    ] {
        let ok = eval_builtin(
            sem,
            DefaultFunction::ConsByteString,
            vec![int_term(IBig::from(255)), bs_term(vec![0u8; 8])],
            table.clone(),
            ExBudget::MAX,
        );
        assert_eq!(ok.spent, ExBudget::new(1, 2), "{sem:?}");

        for bad in [IBig::from(-1), IBig::from(256)] {
            let err = eval_builtin(
                sem,
                DefaultFunction::ConsByteString,
                vec![int_term(bad), bs_term(vec![])],
                table.clone(),
                ExBudget::MAX,
            );
            assert!(matches!(err.result, Err(MachineError::UnliftingError(_))));
            assert_eq!(err.spent, ExBudget::ZERO);
        }
    }

    // Exact mod-256 sign/boundary table in V1.
    let edges: &[(IBig, u8)] = &[
        (IBig::from(0), 0),
        (IBig::from(1), 1),
        (IBig::from(255), 255),
        (IBig::from(256), 0),
        (IBig::from(-1), 255),
        (IBig::from(-2), 254),
        (IBig::from(-255), 1),
        (IBig::from(-256), 0),
        (IBig::from(-257), 255),
        ((IBig::from(1u8) << 128) + IBig::from(5u8), 5),
        (-((IBig::from(1u8) << 128) + IBig::from(5u8)), 251),
    ];
    for (input, expected) in edges {
        let out = eval_unit(
            SemanticsVariant::B,
            DefaultFunction::ConsByteString,
            vec![int_term(input.clone()), bs_term(vec![0xaa])],
        );
        assert_eq!(
            expect_const(out),
            Constant::ByteString(vec![*expected, 0xaa])
        );
    }
}

#[test]
fn string_builtins_switch_between_scalar_count_and_byte_length_costing() {
    use DefaultFunction::*;

    let mut table = BuiltinCosts::unit();
    table
        .set(
            AppendString,
            Some(BuiltinCostingFun::Two(CostingFun::new(
                ModelTwoArguments::AddedSizes(OneVariableLinear {
                    intercept: 0,
                    slope: 1,
                }),
                ModelTwoArguments::AddedSizes(OneVariableLinear {
                    intercept: 0,
                    slope: 1,
                }),
            ))),
        )
        .unwrap();
    table
        .set(
            EqualsString,
            Some(BuiltinCostingFun::Two(CostingFun::new(
                ModelTwoArguments::LinearOnDiagonal(ConstantOrLinear {
                    constant: 5,
                    intercept: 0,
                    slope: 10,
                }),
                ModelTwoArguments::ConstantCost(1),
            ))),
        )
        .unwrap();
    table
        .set(
            EncodeUtf8,
            Some(BuiltinCostingFun::One(CostingFun::new(
                ModelOneArgument::LinearInX(OneVariableLinear {
                    intercept: 0,
                    slope: 1,
                }),
                ModelOneArgument::LinearInX(OneVariableLinear {
                    intercept: 0,
                    slope: 1,
                }),
            ))),
        )
        .unwrap();

    // 8 ASCII chars: 8 bytes -> scalar=8, byte_len/4=2.
    let ascii = "abcdefgh".to_owned();
    // 4 emoji (4 bytes each = 16 bytes): scalar=4, byte_len/4=4.
    let emoji = "😀😀😀😀".to_owned();
    // 4 2-byte chars (8 bytes): scalar=4, byte_len/4=2.
    let latin = "éééé".to_owned();
    // 4 3-byte chars (12 bytes): scalar=4, byte_len/4=3.
    let cjk = "漢漢漢漢".to_owned();

    for sem in ALL_SEMANTICS {
        let byte_costed = matches!(
            sem,
            SemanticsVariant::D | SemanticsVariant::E | SemanticsVariant::F | SemanticsVariant::G
        );

        let app_cost = if byte_costed { 2 + 2 } else { 8 + 4 };
        let res = eval_builtin(
            sem,
            AppendString,
            vec![str_term(ascii.clone()), str_term(latin.clone())],
            table.clone(),
            ExBudget::MAX,
        );
        assert_eq!(
            res.spent,
            ExBudget::new(app_cost, app_cost),
            "{sem:?} append"
        );

        // 4 emoji scalars * 4 UTF-8 bytes = 16 bytes -> 16/4 == 4 in both V1 and V2.
        let eq_cpu = 4 * 10;
        let res_eq_emoji = eval_builtin(
            sem,
            EqualsString,
            vec![str_term(emoji.clone()), str_term(emoji.clone())],
            table.clone(),
            ExBudget::MAX,
        );
        assert_eq!(
            res_eq_emoji.spent,
            ExBudget::new(eq_cpu, 1),
            "{sem:?} eq emoji"
        );

        let eq_cjk_cpu = if byte_costed { 3 * 10 } else { 4 * 10 };
        let res_eq_cjk = eval_builtin(
            sem,
            EqualsString,
            vec![str_term(cjk.clone()), str_term(cjk.clone())],
            table.clone(),
            ExBudget::MAX,
        );
        assert_eq!(
            res_eq_cjk.spent,
            ExBudget::new(eq_cjk_cpu, 1),
            "{sem:?} eq cjk"
        );

        let enc_cost = if byte_costed { 3 } else { 4 };
        let res_enc = eval_builtin(
            sem,
            EncodeUtf8,
            vec![str_term(cjk.clone())],
            table.clone(),
            ExBudget::MAX,
        );
        assert_eq!(
            res_enc.spent,
            ExBudget::new(enc_cost, enc_cost),
            "{sem:?} encode"
        );
    }
}

#[test]
fn costing_happens_before_operational_errors_and_logs_but_after_unlifting() {
    use DefaultFunction::*;

    let mut table = BuiltinCosts::unit();
    for fun in [
        DivideInteger,
        QuotientInteger,
        RemainderInteger,
        ModInteger,
        IndexByteString,
        Trace,
    ] {
        table
            .set(
                fun,
                Some(BuiltinCostingFun::Two(CostingFun::new(
                    ModelTwoArguments::ConstantCost(100),
                    ModelTwoArguments::ConstantCost(10),
                ))),
            )
            .unwrap();
    }
    table
        .set(
            DecodeUtf8,
            Some(BuiltinCostingFun::One(CostingFun::new(
                ModelOneArgument::ConstantCost(100),
                ModelOneArgument::ConstantCost(10),
            ))),
        )
        .unwrap();

    let tight = ExBudget::new(99, 10);

    for fun in [DivideInteger, QuotientInteger, RemainderInteger, ModInteger] {
        let out = eval_builtin(
            SemanticsVariant::G,
            fun,
            vec![int_term(IBig::from(10)), int_term(IBig::ZERO)],
            table.clone(),
            tight,
        );
        assert_eq!(out.result.err(), Some(MachineError::OutOfBudget), "{fun}");
    }

    let oob = eval_builtin(
        SemanticsVariant::G,
        IndexByteString,
        vec![bs_term(vec![1]), int_term(IBig::from(5))],
        table.clone(),
        tight,
    );
    assert_eq!(oob.result.err(), Some(MachineError::OutOfBudget));

    let bad_utf8 = eval_builtin(
        SemanticsVariant::G,
        DecodeUtf8,
        vec![bs_term(vec![0xff])],
        table.clone(),
        tight,
    );
    assert_eq!(bad_utf8.result.err(), Some(MachineError::OutOfBudget));

    let traced = eval_builtin(
        SemanticsVariant::G,
        Trace,
        vec![str_term("should not log".into()), unit_term()],
        table.clone(),
        tight,
    );
    assert_eq!(traced.result.err(), Some(MachineError::OutOfBudget));
    assert!(traced.logs.is_empty());

    // Unlifting errors fail before spending builtin cost.
    let unlift_cases: Vec<(DefaultFunction, Vec<Term>)> = vec![
        (DivideInteger, vec![unit_term(), int_term(IBig::from(1))]),
        (
            IndexByteString,
            vec![bs_term(vec![1]), int_term(IBig::from(i64::MAX) + 1)],
        ),
        (Trace, vec![int_term(IBig::from(1)), unit_term()]),
        (DecodeUtf8, vec![unit_term()]),
    ];
    for (fun, args) in unlift_cases {
        let out = eval_builtin(
            SemanticsVariant::G,
            fun,
            args,
            table.clone(),
            ExBudget::ZERO,
        );
        assert!(
            matches!(out.result, Err(MachineError::UnliftingError(_))),
            "{fun}"
        );
        assert_eq!(out.spent, ExBudget::ZERO, "{fun}");
    }
}

#[test]
fn every_basic_builtin_rejects_ill_typed_arguments_without_panicking() {
    use DefaultFunction::*;

    let u = unit_term();
    let i = int_term(IBig::from(1));
    let b = bs_term(vec![1, 2]);
    let s = str_term("ok".into());
    let bo = bool_term(true);

    let bad_calls: Vec<(DefaultFunction, Vec<Term>)> = vec![
        (AddInteger, vec![u.clone(), i.clone()]),
        (SubtractInteger, vec![i.clone(), u.clone()]),
        (MultiplyInteger, vec![b.clone(), i.clone()]),
        (DivideInteger, vec![s.clone(), i.clone()]),
        (QuotientInteger, vec![i.clone(), bo.clone()]),
        (RemainderInteger, vec![u.clone(), u.clone()]),
        (ModInteger, vec![i.clone(), b.clone()]),
        (EqualsInteger, vec![u.clone(), i.clone()]),
        (LessThanInteger, vec![i.clone(), s.clone()]),
        (LessThanEqualsInteger, vec![bo.clone(), i.clone()]),
        (AppendByteString, vec![u.clone(), b.clone()]),
        (ConsByteString, vec![u.clone(), b.clone()]),
        (ConsByteString, vec![i.clone(), u.clone()]),
        (SliceByteString, vec![u.clone(), i.clone(), b.clone()]),
        (SliceByteString, vec![i.clone(), u.clone(), b.clone()]),
        (SliceByteString, vec![i.clone(), i.clone(), u.clone()]),
        (LengthOfByteString, vec![i.clone()]),
        (IndexByteString, vec![u.clone(), i.clone()]),
        (IndexByteString, vec![b.clone(), u.clone()]),
        (EqualsByteString, vec![b.clone(), s.clone()]),
        (LessThanByteString, vec![s.clone(), b.clone()]),
        (LessThanEqualsByteString, vec![bo.clone(), b.clone()]),
        (AppendString, vec![s.clone(), b.clone()]),
        (EqualsString, vec![u.clone(), s.clone()]),
        (EncodeUtf8, vec![b.clone()]),
        (DecodeUtf8, vec![s.clone()]),
        (IfThenElse, vec![i.clone(), u.clone(), u.clone()]),
        (ChooseUnit, vec![i.clone(), u.clone()]),
        (Trace, vec![b.clone(), u.clone()]),
    ];

    for (fun, args) in bad_calls {
        let out = eval_unit(SemanticsVariant::G, fun, args);
        assert!(
            matches!(out.result, Err(MachineError::UnliftingError(_))),
            "expected UnliftingError for {fun}, got {:?}",
            out.result
        );
    }

    // Smoke-check variant E cost model loading stays complete.
    let _ = CostModelVariant::E;
}
