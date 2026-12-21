mod common;

use std::sync::Arc;

use dashu_int::ops::RemEuclid;
use dashu_int::{IBig, UBig};
use pallas_plutus::uplc::cost::size::{IntegerCostedLiterally, NumBytesCostedAsNumWords};
use pallas_plutus::uplc::{
    Constant, CostModel, DefaultFunction, EvalOutcome, ExBudget, MachineError, Program,
    SemanticsVariant, Term, Type,
};
use proptest::prelude::*;

use common::default_cost_model_for_testing;

fn call(
    fun: DefaultFunction,
    args: Vec<Constant>,
    costs: &CostModel,
    budget: ExBudget,
) -> EvalOutcome {
    let mut term = Arc::new(Term::Builtin(fun));
    for arg in args {
        term = Arc::new(Term::Apply {
            function: term,
            argument: Arc::new(Term::Constant(Arc::new(arg))),
        });
    }
    let program = Program {
        version: (1, 1, 0),
        term: Arc::unwrap_or_clone(term),
    };
    program.eval(costs, budget)
}

fn eval_const(
    fun: DefaultFunction,
    args: Vec<Constant>,
    costs: &CostModel,
) -> Result<Constant, MachineError> {
    match call(fun, args, costs, ExBudget::MAX).result {
        Ok(value) => match value.discharge() {
            Term::Constant(ref c) => Ok(Arc::unwrap_or_clone(Arc::clone(c))),
            other => panic!("expected constant result from {fun}, got {other:?}"),
        },
        Err(err) => Err(err),
    }
}

fn unit_model(sem: SemanticsVariant) -> CostModel {
    CostModel::unit().with_semantics(sem)
}

fn int(n: i64) -> Constant {
    Constant::Integer(IBig::from(n))
}

fn bs(bytes: impl Into<Vec<u8>>) -> Constant {
    Constant::ByteString(bytes.into())
}

fn int_list(xs: impl IntoIterator<Item = IBig>) -> Constant {
    Constant::List(
        Arc::new(Type::Integer),
        xs.into_iter().map(Constant::Integer).collect(),
    )
}

fn pow2(n: usize) -> IBig {
    IBig::from(UBig::ONE << n)
}

fn expect_bs(c: Constant) -> Vec<u8> {
    match c {
        Constant::ByteString(ref bytes) => bytes.clone(),
        other => panic!("expected ByteString, got {other:?}"),
    }
}

fn expect_int(c: Constant) -> IBig {
    match c {
        Constant::Integer(ref n) => n.clone(),
        other => panic!("expected Integer, got {other:?}"),
    }
}

fn expect_bool(c: Constant) -> bool {
    match c {
        Constant::Bool(b) => b,
        other => panic!("expected Bool, got {other:?}"),
    }
}

fn assert_unlifting_err_logs(outcome: &EvalOutcome, expected_logs: &[&str]) {
    assert!(
        matches!(outcome.result, Err(MachineError::UnliftingError(_))),
        "expected UnliftingError, got {:?}",
        outcome.result
    );
    assert_eq!(outcome.logs, expected_logs);
}

fn assert_builtin_failure_logs(
    outcome: &EvalOutcome,
    expected_fun: DefaultFunction,
    expected_logs: &[&str],
) {
    assert!(
        matches!(
            &outcome.result,
            Err(MachineError::BuiltinFailure { builtin, .. }) if *builtin == expected_fun
        ),
        "expected BuiltinFailure({expected_fun}), got {:?}",
        outcome.result
    );
    assert_eq!(outcome.logs, expected_logs);
}

#[test]
fn cbytestring_length_bound_varies_by_semantics_variant() {
    let at_limit = vec![0x5au8; 65_536];
    let over_limit = vec![0x5au8; 65_537];
    let testing = default_cost_model_for_testing();

    type ArgBuilder = fn(Vec<u8>) -> Vec<Constant>;
    let cases: &[(DefaultFunction, ArgBuilder)] = &[
        (DefaultFunction::ByteStringToInteger, |b| {
            vec![Constant::Bool(false), bs(b)]
        }),
        (DefaultFunction::AndByteString, |b| {
            vec![Constant::Bool(false), bs(b), bs(vec![0xff])]
        }),
        (DefaultFunction::OrByteString, |b| {
            vec![Constant::Bool(false), bs(b), bs(vec![0x00])]
        }),
        (DefaultFunction::XorByteString, |b| {
            vec![Constant::Bool(false), bs(b), bs(vec![0x00])]
        }),
        (DefaultFunction::ComplementByteString, |b| vec![bs(b)]),
        (DefaultFunction::ReadBit, |b| vec![bs(b), int(0)]),
        (DefaultFunction::CountSetBits, |b| vec![bs(b)]),
        (DefaultFunction::FindFirstSetBit, |b| vec![bs(b)]),
    ];

    for (fun, mk_args) in cases {
        for sem in [
            SemanticsVariant::A,
            SemanticsVariant::B,
            SemanticsVariant::C,
        ] {
            let model = unit_model(sem);
            assert!(
                eval_const(*fun, mk_args(over_limit.clone()), &model).is_ok(),
                "{fun} should accept >65536 bytes in {sem:?}"
            );
        }
        for sem in [
            SemanticsVariant::D,
            SemanticsVariant::E,
            SemanticsVariant::F,
            SemanticsVariant::G,
        ] {
            let model = unit_model(sem);
            assert!(
                eval_const(*fun, mk_args(at_limit.clone()), &model).is_ok(),
                "{fun} should accept 65536 bytes in {sem:?}"
            );
            let outcome = call(*fun, mk_args(over_limit.clone()), &model, ExBudget::MAX);
            assert_unlifting_err_logs(&outcome, &["ByteString overflow"]);
        }

        // Unlifting failure happens before charging builtin cost.
        let overhead_args = mk_args(over_limit.clone());
        let step_only = call(
            DefaultFunction::ComplementByteString,
            vec![bs(vec![])],
            &testing,
            ExBudget::MAX,
        );
        let arg_count = overhead_args.len() as i64;
        let expected_fail_cpu = testing.machine.startup.cpu
            + testing.machine.builtin.cpu
            + arg_count * (testing.machine.apply.cpu + testing.machine.constant.cpu);
        let _ = overhead_args.len();
        let outcome = call(*fun, overhead_args, &testing, ExBudget::MAX);
        assert_unlifting_err_logs(&outcome, &["ByteString overflow"]);
        // Slippage leaves incomplete step batches uncharged on error, so spent <= expected_fail_cpu.
        assert!(outcome.spent.cpu <= expected_fail_cpu);
        assert!(step_only.result.is_ok());
    }
}

#[test]
fn write_bits_input_length_and_list_unlifting() {
    let at_limit = vec![0u8; 4096];
    let over_limit = vec![0u8; 4097];

    for sem in [
        SemanticsVariant::A,
        SemanticsVariant::B,
        SemanticsVariant::C,
    ] {
        let model = unit_model(sem);
        assert_eq!(
            expect_bs(
                eval_const(
                    DefaultFunction::WriteBits,
                    vec![bs(over_limit.clone()), int_list([]), Constant::Bool(true)],
                    &model,
                )
                .unwrap()
            )
            .len(),
            4097
        );
    }

    for sem in [
        SemanticsVariant::D,
        SemanticsVariant::E,
        SemanticsVariant::F,
        SemanticsVariant::G,
    ] {
        let model = unit_model(sem);
        assert_eq!(
            expect_bs(
                eval_const(
                    DefaultFunction::WriteBits,
                    vec![
                        bs(at_limit.clone()),
                        int_list([IBig::from(0)]),
                        Constant::Bool(true)
                    ],
                    &model,
                )
                .unwrap()
            )[4095],
            1
        );
        // Operational bound applies even when the index list is empty.
        let outcome = call(
            DefaultFunction::WriteBits,
            vec![bs(over_limit.clone()), int_list([]), Constant::Bool(true)],
            &model,
            ExBudget::MAX,
        );
        assert_builtin_failure_logs(
            &outcome,
            DefaultFunction::WriteBits,
            &[
                "writeBits: input too long (maximum is 4096 bytes)",
                "Length: 4097",
            ],
        );
    }

    // Out-of-bounds indices emit reference failure traces.
    let huge_ix = pow2(100);
    for (bytes, ix) in [
        (vec![0u8], IBig::from(-1)),
        (vec![0u8], IBig::from(8)),
        (vec![], IBig::ZERO),
        (vec![0u8], huge_ix),
    ] {
        let ix_str = format!("Index: {ix}");
        let outcome = call(
            DefaultFunction::WriteBits,
            vec![bs(bytes), int_list([ix]), Constant::Bool(true)],
            &unit_model(SemanticsVariant::G),
            ExBudget::MAX,
        );
        assert_builtin_failure_logs(
            &outcome,
            DefaultFunction::WriteBits,
            &["writeBits: index out of bounds", &ix_str],
        );
    }

    // Wrong list element type fails structural unlifting before execution with no trace log.
    let bad_list = Constant::List(Arc::new(Type::Bool), vec![].into());
    let outcome = call(
        DefaultFunction::WriteBits,
        vec![bs([0u8]), bad_list, Constant::Bool(true)],
        &unit_model(SemanticsVariant::G),
        ExBudget::MAX,
    );
    assert_unlifting_err_logs(&outcome, &[]);

    // Operational failure is charged against budget before returning BuiltinFailure.
    let testing = default_cost_model_for_testing();
    let empty_list = Constant::List(Arc::new(Type::Integer), Default::default());
    let base_cost = testing
        .builtins
        .eval_three_lazy(
            DefaultFunction::WriteBits,
            over_limit.as_slice(),
            &empty_list,
            true,
        )
        .unwrap();
    let tight = ExBudget::new(base_cost.cpu - 1, ExBudget::MAX.mem);
    let outcome = call(
        DefaultFunction::WriteBits,
        vec![bs(over_limit), int_list([]), Constant::Bool(true)],
        &testing,
        tight,
    );
    assert_eq!(outcome.result.err(), Some(MachineError::OutOfBudget));
}

#[test]
fn shift_and_rotate_semantics_variants_and_bounds() {
    let big_pos = IBig::from(i64::MAX) + IBig::from(1);
    let big_neg = IBig::from(i64::MIN) - IBig::from(1);
    let large_bs = vec![0xabu8; 65_537];

    for fun in [
        DefaultFunction::ShiftByteString,
        DefaultFunction::RotateByteString,
    ] {
        // Both A..C and D..G allow bytestrings larger than 65,536 bytes.
        for sem in [SemanticsVariant::C, SemanticsVariant::G] {
            let model = unit_model(sem);
            assert_eq!(
                expect_bs(eval_const(fun, vec![bs(large_bs.clone()), int(0)], &model).unwrap())
                    .len(),
                65_537
            );
        }

        // Shift outside i64 fails unlifting in D..G but succeeds in A..C.
        for sem in [
            SemanticsVariant::A,
            SemanticsVariant::B,
            SemanticsVariant::C,
        ] {
            let model = unit_model(sem);
            assert!(
                eval_const(
                    fun,
                    vec![bs([0x81]), Constant::Integer(big_pos.clone())],
                    &model
                )
                .is_ok()
            );
            assert!(
                eval_const(
                    fun,
                    vec![bs([0x81]), Constant::Integer(big_neg.clone())],
                    &model
                )
                .is_ok()
            );
        }
        for sem in [
            SemanticsVariant::D,
            SemanticsVariant::E,
            SemanticsVariant::F,
            SemanticsVariant::G,
        ] {
            let model = unit_model(sem);
            let pos_log = format!("{big_pos} is not within the bounds of Int64");
            let neg_log = format!("{big_neg} is not within the bounds of Int64");
            assert_unlifting_err_logs(
                &call(
                    fun,
                    vec![bs([0x81]), Constant::Integer(big_pos.clone())],
                    &model,
                    ExBudget::MAX,
                ),
                &[&pos_log],
            );
            assert_unlifting_err_logs(
                &call(
                    fun,
                    vec![bs([0x81]), Constant::Integer(big_neg.clone())],
                    &model,
                    ExBudget::MAX,
                ),
                &[&neg_log],
            );
            // i64::MIN and i64::MAX must succeed without overflow or panic.
            assert!(eval_const(fun, vec![bs([0x81, 0x24]), int(i64::MIN)], &model).is_ok());
            assert!(eval_const(fun, vec![bs([0x81, 0x24]), int(i64::MAX)], &model).is_ok());
        }
    }

    // Verify A..C costs the shift argument with IntegerCostedLiterally while D..G costs it as Int (size 1).
    let mut custom = CostModel::unit();
    custom
        .builtins
        .set(
            DefaultFunction::ShiftByteString,
            Some(pallas_plutus::uplc::cost::BuiltinCostingFun::Two(
                pallas_plutus::uplc::cost::function::CostingFun::new(
                    pallas_plutus::uplc::cost::function::ModelTwoArguments::LinearInY(
                        pallas_plutus::uplc::cost::function::OneVariableLinear {
                            intercept: 10,
                            slope: 3,
                        },
                    ),
                    pallas_plutus::uplc::cost::function::ModelTwoArguments::ConstantCost(0),
                ),
            )),
        )
        .unwrap();
    let shift_n = IBig::from(100_000i64);
    let cost_c = custom
        .builtins
        .eval_two_lazy(
            DefaultFunction::ShiftByteString,
            &[0x11u8][..],
            IntegerCostedLiterally(&shift_n),
        )
        .unwrap();
    let cost_g = custom
        .builtins
        .eval_two_lazy(DefaultFunction::ShiftByteString, &[0x11u8][..], 1u64)
        .unwrap();
    assert_eq!(cost_c, ExBudget::new(300_010, 0));
    assert_eq!(cost_g, ExBudget::new(13, 0));
    let out_c = call(
        DefaultFunction::ShiftByteString,
        vec![bs([0x11]), Constant::Integer(shift_n.clone())],
        &custom.clone().with_semantics(SemanticsVariant::C),
        ExBudget::MAX,
    );
    let out_g = call(
        DefaultFunction::ShiftByteString,
        vec![bs([0x11]), Constant::Integer(shift_n)],
        &custom.with_semantics(SemanticsVariant::G),
        ExBudget::MAX,
    );
    assert!(out_c.result.is_ok() && out_g.result.is_ok());
    assert_eq!(out_c.spent.cpu - out_g.spent.cpu, cost_c.cpu - cost_g.cpu);
}

#[test]
fn integer_to_byte_string_and_replicate_byte_limits_and_budget() {
    let testing = default_cost_model_for_testing();
    let huge = IBig::from(10u8).pow(100);
    let two_pow_65536 = pow2(65_536);

    // integerToByteString limits and reference failure traces.
    let huge_req_log = format!("Length requested: {huge}");
    let neg_big_input = -&two_pow_65536;
    let neg_big_log = format!("Input: {neg_big_input}");
    for (endian, width, value, expected_logs) in [
        (
            false,
            IBig::from(-1),
            IBig::from(0),
            vec![
                "integerToByteString: negative length argument",
                "Length requested: -1",
            ],
        ),
        (
            true,
            IBig::from(8193),
            IBig::from(0),
            vec![
                "integerToByteString: requested length is too long (maximum is 8192 bytes)",
                "Length requested: 8193",
            ],
        ),
        (
            false,
            huge.clone(),
            IBig::from(0),
            vec![
                "integerToByteString: requested length is too long (maximum is 8192 bytes)",
                &huge_req_log,
            ],
        ),
        (
            true,
            IBig::from(0),
            two_pow_65536.clone(),
            vec![
                "integerToByteString: input too long (maximum is 2^65536-1)",
                "Length required: 8193",
            ],
        ),
        (
            false,
            IBig::from(0),
            IBig::from(-1),
            vec![
                "integerToByteString: cannot convert negative Integer",
                "Input: -1",
            ],
        ),
        (
            false,
            IBig::from(0),
            neg_big_input.clone(),
            vec![
                "integerToByteString: cannot convert negative Integer",
                &neg_big_log,
            ],
        ),
        (
            true,
            IBig::from(2),
            IBig::from(0x01_00_00),
            vec![
                "integerToByteString: cannot represent Integer in given number of bytes",
                "Input: 65536",
                "Bytes requested: 2",
            ],
        ),
    ] {
        let outcome = call(
            DefaultFunction::IntegerToByteString,
            vec![
                Constant::Bool(endian),
                Constant::Integer(width),
                Constant::Integer(value),
            ],
            &unit_model(SemanticsVariant::G),
            ExBudget::MAX,
        );
        assert_builtin_failure_logs(
            &outcome,
            DefaultFunction::IntegerToByteString,
            &expected_logs,
        );
    }

    assert_eq!(
        expect_bs(
            eval_const(
                DefaultFunction::IntegerToByteString,
                vec![Constant::Bool(false), int(0), int(0)],
                &testing,
            )
            .unwrap()
        ),
        Vec::<u8>::new()
    );
    assert_eq!(
        expect_bs(
            eval_const(
                DefaultFunction::IntegerToByteString,
                vec![Constant::Bool(true), int(5), int(0)],
                &testing,
            )
            .unwrap()
        ),
        vec![0; 5]
    );
    assert_eq!(
        expect_bs(
            eval_const(
                DefaultFunction::IntegerToByteString,
                vec![
                    Constant::Bool(false),
                    int(0),
                    Constant::Integer(&two_pow_65536 - IBig::ONE)
                ],
                &testing,
            )
            .unwrap()
        ),
        vec![0xff; 8192]
    );

    // replicateByte limits, reference failure traces, and Word8 unlifting.
    let huge_rep_log = format!("Length requested: {huge}");
    for (len, expected_logs) in [
        (
            IBig::from(-1),
            vec!["replicateByte: negative length requested"],
        ),
        (
            IBig::from(8193),
            vec![
                "replicateByte: requested length is too long (maximum is 8192 bytes)",
                "Length requested: 8193",
            ],
        ),
        (
            huge.clone(),
            vec![
                "replicateByte: requested length is too long (maximum is 8192 bytes)",
                &huge_rep_log,
            ],
        ),
    ] {
        let outcome = call(
            DefaultFunction::ReplicateByte,
            vec![Constant::Integer(len), int(0xaa)],
            &unit_model(SemanticsVariant::G),
            ExBudget::MAX,
        );
        assert_builtin_failure_logs(&outcome, DefaultFunction::ReplicateByte, &expected_logs);
    }
    for bad_byte in [-1i64, 256] {
        let expected_log = format!("{bad_byte} is not within the bounds of Word8");
        let outcome = call(
            DefaultFunction::ReplicateByte,
            vec![int(4), int(bad_byte)],
            &unit_model(SemanticsVariant::G),
            ExBudget::MAX,
        );
        assert_unlifting_err_logs(&outcome, &[&expected_log]);
    }

    // Tight budget below NumBytesCostedAsNumWords cost fails with OutOfBudget before allocation.
    let rep_len = IBig::from(8192);
    let rep_cost = testing
        .builtins
        .eval_two_lazy(
            DefaultFunction::ReplicateByte,
            NumBytesCostedAsNumWords(&rep_len),
            0u8,
        )
        .unwrap();
    let outcome = call(
        DefaultFunction::ReplicateByte,
        vec![Constant::Integer(rep_len), int(0)],
        &testing,
        ExBudget::new(ExBudget::MAX.cpu, rep_cost.mem - 1),
    );
    assert_eq!(outcome.result.err(), Some(MachineError::OutOfBudget));
}

#[test]
fn read_bit_bounds_and_unlifting() {
    let model = unit_model(SemanticsVariant::G);
    let over_i64 = IBig::from(i64::MAX) + IBig::ONE;
    let over_i64_log = format!("{over_i64} is not within the bounds of Int64");
    assert_unlifting_err_logs(
        &call(
            DefaultFunction::ReadBit,
            vec![bs([0xff]), Constant::Integer(over_i64)],
            &model,
            ExBudget::MAX,
        ),
        &[&over_i64_log],
    );
    assert_builtin_failure_logs(
        &call(
            DefaultFunction::ReadBit,
            vec![bs([0xff]), int(-1)],
            &model,
            ExBudget::MAX,
        ),
        DefaultFunction::ReadBit,
        &["readBit: index out of bounds", "Index: -1"],
    );
    assert_builtin_failure_logs(
        &call(
            DefaultFunction::ReadBit,
            vec![bs([0xff]), int(8)],
            &model,
            ExBudget::MAX,
        ),
        DefaultFunction::ReadBit,
        &["readBit: index out of bounds", "Index: 8"],
    );
    assert_builtin_failure_logs(
        &call(
            DefaultFunction::ReadBit,
            vec![bs([]), int(0)],
            &model,
            ExBudget::MAX,
        ),
        DefaultFunction::ReadBit,
        &["readBit: index out of bounds", "Index: 0"],
    );
}

#[test]
fn exp_mod_integer_guard_order_and_boundaries() {
    let model = unit_model(SemanticsVariant::G);
    let max_pos = pow2(8191) - IBig::ONE; // 2^8191 - 1
    let min_neg = -pow2(8191); // -2^8191
    let too_big = pow2(8191);
    let too_small = &min_neg - IBig::ONE;
    let huge = pow2(9000);

    // m <= 0 or m >= 2^8191 fails with exact reference trace.
    for (m, expected_log) in [
        (IBig::from(-1), "expModInteger: negative modulus"),
        (IBig::ZERO, "expMod: invalid modulus"),
        (too_big.clone(), "expMod: invalid modulus"),
    ] {
        let outcome = call(
            DefaultFunction::ExpModInteger,
            vec![int(2), int(3), Constant::Integer(m)],
            &model,
            ExBudget::MAX,
        );
        assert_builtin_failure_logs(&outcome, DefaultFunction::ExpModInteger, &[expected_log]);
    }

    // m == 1 returns 0 even when a/e are out of bounds or a == 0 && e < 0.
    for (a, e) in [
        (IBig::ZERO, IBig::from(-1)),
        (huge.clone(), IBig::ONE),
        (IBig::from(2), huge.clone()),
        (-huge.clone(), -huge),
    ] {
        let outcome = call(
            DefaultFunction::ExpModInteger,
            vec![Constant::Integer(a), Constant::Integer(e), int(1)],
            &model,
            ExBudget::MAX,
        );
        assert!(outcome.logs.is_empty());
        let val = match outcome.result.unwrap().discharge() {
            Term::Constant(ref c) => Arc::unwrap_or_clone(Arc::clone(c)),
            other => panic!("expected constant result from ExpModInteger, got {other:?}"),
        };
        assert_eq!(expect_int(val), IBig::ZERO);
    }

    // a == 0 && e < 0 && m > 1 fails.
    assert_builtin_failure_logs(
        &call(
            DefaultFunction::ExpModInteger,
            vec![int(0), int(-1), int(5)],
            &model,
            ExBudget::MAX,
        ),
        DefaultFunction::ExpModInteger,
        &["expMod: 0 is not invertible modulo 5"],
    );

    // a/e out of [-2^8191, 2^8191 - 1] fails (even when e == 0).
    for (a, e) in [
        (too_big.clone(), IBig::ZERO),
        (too_small.clone(), IBig::ZERO),
        (IBig::from(2), too_big),
        (IBig::from(2), too_small),
    ] {
        assert_builtin_failure_logs(
            &call(
                DefaultFunction::ExpModInteger,
                vec![Constant::Integer(a), Constant::Integer(e), int(7)],
                &model,
                ExBudget::MAX,
            ),
            DefaultFunction::ExpModInteger,
            &["expMod: out of bounds"],
        );
    }

    // Exact boundary values in bounds succeed.
    assert_eq!(
        expect_int(
            eval_const(
                DefaultFunction::ExpModInteger,
                vec![Constant::Integer(min_neg.clone()), int(0), int(7)],
                &model,
            )
            .unwrap()
        ),
        IBig::ONE
    );
    assert_eq!(
        expect_int(
            eval_const(
                DefaultFunction::ExpModInteger,
                vec![
                    Constant::Integer(max_pos.clone()),
                    int(1),
                    Constant::Integer(max_pos.clone())
                ],
                &model,
            )
            .unwrap()
        ),
        IBig::ZERO
    );
    assert_eq!(
        expect_int(
            eval_const(
                DefaultFunction::ExpModInteger,
                vec![int(2), Constant::Integer(min_neg), int(3)],
                &model,
            )
            .unwrap()
        ),
        IBig::ONE
    );
    assert_eq!(
        expect_int(
            eval_const(
                DefaultFunction::ExpModInteger,
                vec![int(2), Constant::Integer(max_pos), int(3)],
                &model,
            )
            .unwrap()
        ),
        IBig::from(2)
    );

    // Negative base & negative exponent across single-, double-, and multi-word moduli.
    let moduli = [
        IBig::from(17u64),
        pow2(100) + IBig::from(15),
        pow2(256) - IBig::from(189),
    ];
    for m in moduli {
        let a = IBig::from(-29);
        let e = IBig::from(-3);
        let res = expect_int(
            eval_const(
                DefaultFunction::ExpModInteger,
                vec![
                    Constant::Integer(a.clone()),
                    Constant::Integer(e.clone()),
                    Constant::Integer(m.clone()),
                ],
                &model,
            )
            .unwrap(),
        );
        assert!(res >= IBig::ZERO && res < m);
        // Verify res * (-29)^3 ≡ 1 (mod m).
        let lhs = (res * a.pow(3)).rem_euclid(&m);
        assert_eq!(lhs, UBig::ONE);
    }

    // Non-invertible bases fail for negative exponents with exact reference trace.
    for (a, m) in [(0i64, 5i64), (5, 5), (-5, 5), (6, 9)] {
        let expected_log = format!("expMod: {a} is not invertible modulo {m}");
        assert_builtin_failure_logs(
            &call(
                DefaultFunction::ExpModInteger,
                vec![int(a), int(-1), int(m)],
                &model,
                ExBudget::MAX,
            ),
            DefaultFunction::ExpModInteger,
            &[&expected_log],
        );
    }
}

#[test]
fn deferred_conformance_case_semantics_covered_directly() {
    let model = unit_model(SemanticsVariant::G);

    // byteStringToInteger: leading zeros (BE), trailing zeros (LE), both-endian equality.
    assert_eq!(
        expect_int(
            eval_const(
                DefaultFunction::ByteStringToInteger,
                vec![Constant::Bool(true), bs([0x00, 0x00, 0x01, 0x02])],
                &model,
            )
            .unwrap()
        ),
        expect_int(
            eval_const(
                DefaultFunction::ByteStringToInteger,
                vec![Constant::Bool(true), bs([0x01, 0x02])],
                &model,
            )
            .unwrap()
        )
    );
    assert_eq!(
        expect_int(
            eval_const(
                DefaultFunction::ByteStringToInteger,
                vec![Constant::Bool(false), bs([0x02, 0x01, 0x00, 0x00])],
                &model,
            )
            .unwrap()
        ),
        expect_int(
            eval_const(
                DefaultFunction::ByteStringToInteger,
                vec![Constant::Bool(false), bs([0x02, 0x01])],
                &model,
            )
            .unwrap()
        )
    );
    assert_eq!(
        expect_int(
            eval_const(
                DefaultFunction::ByteStringToInteger,
                vec![Constant::Bool(true), bs([0x01, 0x02, 0x03])],
                &model,
            )
            .unwrap()
        ),
        expect_int(
            eval_const(
                DefaultFunction::ByteStringToInteger,
                vec![Constant::Bool(false), bs([0x03, 0x02, 0x01])],
                &model,
            )
            .unwrap()
        )
    );

    // complementByteString involution.
    let input = vec![0x00, 0x5a, 0xa5, 0xff, 0x13];
    let once = expect_bs(
        eval_const(
            DefaultFunction::ComplementByteString,
            vec![bs(input.clone())],
            &model,
        )
        .unwrap(),
    );
    let twice = expect_bs(
        eval_const(
            DefaultFunction::ComplementByteString,
            vec![bs(once)],
            &model,
        )
        .unwrap(),
    );
    assert_eq!(twice, input);

    // expModInteger modular & inverse identities.
    let m = IBig::from(1_000_003);
    let a = IBig::from(12_345);
    let pos = expect_int(
        eval_const(
            DefaultFunction::ExpModInteger,
            vec![
                Constant::Integer(a.clone()),
                int(7),
                Constant::Integer(m.clone()),
            ],
            &model,
        )
        .unwrap(),
    );
    let neg = expect_int(
        eval_const(
            DefaultFunction::ExpModInteger,
            vec![Constant::Integer(a), int(-7), Constant::Integer(m.clone())],
            &model,
        )
        .unwrap(),
    );
    assert_eq!((pos * neg).rem_euclid(&m), UBig::ONE);
}

fn arb_ibig() -> impl Strategy<Value = IBig> {
    prop_oneof![
        any::<i64>().prop_map(IBig::from),
        (any::<bool>(), prop::collection::vec(any::<u8>(), 0..32)).prop_map(|(neg, bytes)| {
            let u = UBig::from_be_bytes(&bytes);
            if neg { -IBig::from(u) } else { IBig::from(u) }
        }),
    ]
}

proptest! {
    #[test]
    fn prop_conversions_no_panic_and_roundtrip(
        endian in any::<bool>(),
        width in -4i64..40,
        bytes in prop::collection::vec(any::<u8>(), 0..32),
        arb_w in arb_ibig(),
        arb_n in arb_ibig(),
    ) {
        let model = unit_model(SemanticsVariant::G);
        let n = expect_int(
            eval_const(DefaultFunction::ByteStringToInteger, vec![Constant::Bool(endian), bs(bytes.clone())], &model).unwrap()
        );
        let min_rt = expect_bs(
            eval_const(DefaultFunction::IntegerToByteString, vec![Constant::Bool(endian), int(0), Constant::Integer(n.clone())], &model).unwrap()
        );
        let n2 = expect_int(
            eval_const(DefaultFunction::ByteStringToInteger, vec![Constant::Bool(endian), bs(min_rt)], &model).unwrap()
        );
        prop_assert_eq!(n, n2);

        let _ = eval_const(DefaultFunction::IntegerToByteString, vec![Constant::Bool(endian), int(width), Constant::Integer(arb_n.clone())], &model);
        let _ = eval_const(DefaultFunction::IntegerToByteString, vec![Constant::Bool(endian), Constant::Integer(arb_w), Constant::Integer(arb_n)], &model);
    }

    #[test]
    fn prop_logical_ops_no_panic_and_identities(
        pad in any::<bool>(),
        a in prop::collection::vec(any::<u8>(), 0..32),
        b in prop::collection::vec(any::<u8>(), 0..32),
    ) {
        let model = unit_model(SemanticsVariant::G);
        let and_ab = expect_bs(eval_const(DefaultFunction::AndByteString, vec![Constant::Bool(pad), bs(a.clone()), bs(b.clone())], &model).unwrap());
        let and_ba = expect_bs(eval_const(DefaultFunction::AndByteString, vec![Constant::Bool(pad), bs(b.clone()), bs(a.clone())], &model).unwrap());
        prop_assert_eq!(&and_ab, &and_ba);

        let or_ab = expect_bs(eval_const(DefaultFunction::OrByteString, vec![Constant::Bool(pad), bs(a.clone()), bs(b.clone())], &model).unwrap());
        let or_ba = expect_bs(eval_const(DefaultFunction::OrByteString, vec![Constant::Bool(pad), bs(b.clone()), bs(a.clone())], &model).unwrap());
        prop_assert_eq!(&or_ab, &or_ba);

        let xor_ab = expect_bs(eval_const(DefaultFunction::XorByteString, vec![Constant::Bool(pad), bs(a.clone()), bs(b.clone())], &model).unwrap());
        let xor_ba = expect_bs(eval_const(DefaultFunction::XorByteString, vec![Constant::Bool(pad), bs(b.clone()), bs(a.clone())], &model).unwrap());
        prop_assert_eq!(xor_ab, xor_ba);

        // Complement involution and De Morgan: !(a & b) == (!a) | (!b)
        let ca = expect_bs(eval_const(DefaultFunction::ComplementByteString, vec![bs(a.clone())], &model).unwrap());
        let cb = expect_bs(eval_const(DefaultFunction::ComplementByteString, vec![bs(b.clone())], &model).unwrap());
        let cca = expect_bs(eval_const(DefaultFunction::ComplementByteString, vec![bs(ca.clone())], &model).unwrap());
        prop_assert_eq!(cca, a);
        let not_and = expect_bs(eval_const(DefaultFunction::ComplementByteString, vec![bs(and_ab)], &model).unwrap());
        let or_not = expect_bs(eval_const(DefaultFunction::OrByteString, vec![Constant::Bool(pad), bs(ca), bs(cb)], &model).unwrap());
        prop_assert_eq!(not_and, or_not);
    }

    #[test]
    fn prop_bit_access_counts_and_replicate_no_panic(
        data in prop::collection::vec(any::<u8>(), 0..32),
        indices in prop::collection::vec(arb_ibig(), 0..16),
        bit in any::<bool>(),
        ix in any::<i64>(),
        rep_len in arb_ibig(),
        rep_byte in arb_ibig(),
    ) {
        let model = unit_model(SemanticsVariant::G);
        let count = expect_int(eval_const(DefaultFunction::CountSetBits, vec![bs(data.clone())], &model).unwrap());
        let ffs = expect_int(eval_const(DefaultFunction::FindFirstSetBit, vec![bs(data.clone())], &model).unwrap());
        let bit_len = IBig::from((data.len() * 8) as u64);
        prop_assert!(count >= IBig::ZERO && count <= bit_len);
        if count.is_zero() {
            prop_assert_eq!(ffs, IBig::from(-1));
        } else {
            prop_assert!(ffs >= IBig::ZERO && ffs < bit_len);
            prop_assert!(expect_bool(eval_const(DefaultFunction::ReadBit, vec![bs(data.clone()), Constant::Integer(ffs)], &model).unwrap()));
        }

        let _ = eval_const(DefaultFunction::ReadBit, vec![bs(data.clone()), int(ix)], &model);
        let _ = eval_const(DefaultFunction::WriteBits, vec![bs(data.clone()), int_list(indices), Constant::Bool(bit)], &model);
        if !data.is_empty() {
            let valid_ix = (ix.unsigned_abs() as usize) % (data.len() * 8);
            let written = expect_bs(
                eval_const(
                    DefaultFunction::WriteBits,
                    vec![bs(data), int_list([IBig::from(valid_ix)]), Constant::Bool(bit)],
                    &model,
                )
                .unwrap(),
            );
            let read = expect_bool(
                eval_const(DefaultFunction::ReadBit, vec![bs(written), int(valid_ix as i64)], &model).unwrap(),
            );
            prop_assert_eq!(read, bit);
        }

        let _ = eval_const(DefaultFunction::ReplicateByte, vec![Constant::Integer(rep_len), Constant::Integer(rep_byte)], &model);
    }

    #[test]
    fn prop_shift_and_rotate_no_panic_and_invariants(
        data in prop::collection::vec(any::<u8>(), 0..32),
        k in any::<i64>(),
        big_k in arb_ibig(),
    ) {
        let model_g = unit_model(SemanticsVariant::G);
        let model_c = unit_model(SemanticsVariant::C);

        let _ = eval_const(DefaultFunction::ShiftByteString, vec![bs(data.clone()), Constant::Integer(big_k.clone())], &model_c);
        let _ = eval_const(DefaultFunction::RotateByteString, vec![bs(data.clone()), Constant::Integer(big_k)], &model_c);

        let shifted = expect_bs(eval_const(DefaultFunction::ShiftByteString, vec![bs(data.clone()), int(k)], &model_g).unwrap());
        prop_assert_eq!(shifted.len(), data.len());
        if u128::from(k.unsigned_abs()) >= (data.len() as u128) * 8 {
            prop_assert!(shifted.iter().all(|&b| b == 0));
        }

        // Rotate by k then by -k returns the original bytestring (skip i64::MIN negation).
        let rot = expect_bs(eval_const(DefaultFunction::RotateByteString, vec![bs(data.clone()), int(k)], &model_g).unwrap());
        prop_assert_eq!(rot.len(), data.len());
        if k != i64::MIN {
            let unrot = expect_bs(eval_const(DefaultFunction::RotateByteString, vec![bs(rot), int(-k)], &model_g).unwrap());
            prop_assert_eq!(unrot, data);
        }
    }

    #[test]
    fn prop_exp_mod_no_panic_and_range(
        a in arb_ibig(),
        e in arb_ibig(),
        m in arb_ibig(),
    ) {
        let model = unit_model(SemanticsVariant::G);
        let res = eval_const(
            DefaultFunction::ExpModInteger,
            vec![Constant::Integer(a.clone()), Constant::Integer(e.clone()), Constant::Integer(m.clone())],
            &model,
        );
        if let Ok(Constant::Integer(ref val)) = res {
            prop_assert!(*val >= IBig::ZERO && *val < m);
            if e < IBig::ZERO && e >= IBig::from(-5) && m > IBig::ONE {
                let pos_e = (-e).try_into().unwrap_or(0usize);
                let check = (val.clone() * a.pow(pos_e)).rem_euclid(&m);
                prop_assert_eq!(check, UBig::ONE);
            }
        }
    }
}
