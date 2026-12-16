use std::sync::Arc;

use dashu_int::IBig;
use pallas_codec::utils::MaybeIndefArray;
use pallas_primitives::{BigInt, BoundedBytes, Constr, Int, PlutusData};

use super::*;
use crate::uplc::{BuiltinCosts, Language, ProtocolVersion};

fn run_on_2mib_stack(f: impl FnOnce() + Send + 'static) {
    std::thread::Builder::new()
        .stack_size(2 * 1024 * 1024)
        .spawn(f)
        .expect("spawn 2 MiB test thread")
        .join()
        .expect("2 MiB stack test panicked");
}

fn prog(version: (u32, u32, u32), term: Term) -> Program {
    Program { version, term }
}

fn int_term(n: i64) -> Arc<Term> {
    Arc::new(Term::Constant(Arc::new(Constant::Integer(IBig::from(n)))))
}

fn bool_term(b: bool) -> Arc<Term> {
    Arc::new(Term::Constant(Arc::new(Constant::Bool(b))))
}

fn app(f: Arc<Term>, a: Arc<Term>) -> Arc<Term> {
    Arc::new(Term::Apply {
        function: f,
        argument: a,
    })
}

fn lam(body: Arc<Term>) -> Arc<Term> {
    Arc::new(Term::Lambda(body))
}

fn delay(body: Arc<Term>) -> Arc<Term> {
    Arc::new(Term::Delay(body))
}

fn force(body: Arc<Term>) -> Arc<Term> {
    Arc::new(Term::Force(body))
}

fn var(i: usize) -> Arc<Term> {
    Arc::new(Term::Var(i))
}

#[test]
fn env_skew_binary_cons_lookup_and_persistence() {
    let mut env = Env::empty();
    assert!(env.is_empty());
    assert!(env.get(0).is_none());
    assert!(env.get(1).is_none());

    let mut snapshots = Vec::new();
    for i in 1..=257i64 {
        env = env.cons(CekValue::constant(Constant::Integer(IBig::from(i))));
        snapshots.push((i, env.clone()));
        assert!(!env.is_empty());
        assert!(env.get(0).is_none());
        assert!(env.get(i as usize + 1).is_none());
        for idx in 1..=(i as usize) {
            let expected = IBig::from(i - (idx as i64) + 1);
            assert_eq!(
                env.get(idx).and_then(CekValue::as_constant),
                Some(&Constant::Integer(expected)),
                "len={i} idx={idx}"
            );
        }
    }

    // Earlier snapshots remain intact after further consing.
    for (len, snap) in snapshots.into_iter().step_by(17) {
        assert_eq!(
            snap.get(1).and_then(CekValue::as_constant),
            Some(&Constant::Integer(IBig::from(len)))
        );
        assert_eq!(
            snap.get(len as usize).and_then(CekValue::as_constant),
            Some(&Constant::Integer(IBig::from(1)))
        );
        assert!(snap.get(len as usize + 1).is_none());
    }
}

#[test]
fn machine_types_are_send_and_sync() {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<EvalOutcome>();
    assert_send_sync::<MachineError>();
    assert_send_sync::<CekValue>();
    assert_send_sync::<Env>();
    assert_send_sync::<ExBudget>();
    assert_send_sync::<MachineCosts>();
    assert_send_sync::<BuiltinCosts>();
    assert_send_sync::<SemanticsVariant>();
    assert_send_sync::<CostModel>();
}

#[test]
fn million_deep_application_chains_evaluate_on_2mib_stack() {
    const DEPTH: usize = 1_000_000;

    // Right-nested: [id [id ... [id (con integer 42)] ...]]
    run_on_2mib_stack(|| {
        let id = lam(var(1));
        let mut term = int_term(42);
        for _ in 0..DEPTH {
            term = app(Arc::clone(&id), term);
        }
        let program = prog((1, 0, 0), Arc::try_unwrap(term).unwrap());
        let outcome = program.eval(&CostModel::unit(), ExBudget::MAX);
        assert_eq!(
            outcome.result,
            Ok(Term::Constant(Arc::new(Constant::Integer(IBig::from(42)))))
        );
        // Per layer: 1 Apply + 1 Lam + 1 Var = 3 steps, plus 1 Const at the bottom.
        assert_eq!(outcome.spent, ExBudget::new(3 * DEPTH as i64 + 1, 0));
        assert!(outcome.logs.is_empty());
    });

    // Left-nested: [[... [(lam x (lam y x)) (con integer 7)] (con unit ()) ...] (con unit ())]
    // Using Z-like self-returning closure: let r = (lam f (lam x [f f])) in [[...[ [r r] () ] () ] ...]
    // Applying [r r] returns (lam x [r r]), which discards every argument and returns itself!
    run_on_2mib_stack(|| {
        let r = lam(lam(app(var(2), var(2))));
        let mut term = app(Arc::clone(&r), r);
        let unit = Arc::new(Term::Constant(Arc::new(Constant::Unit)));
        for _ in 0..DEPTH {
            term = app(term, Arc::clone(&unit));
        }
        let program = prog((1, 0, 0), Arc::try_unwrap(term).unwrap());
        let outcome = program.eval(&CostModel::unit(), ExBudget::MAX);
        assert!(
            outcome.result.is_ok(),
            "unexpected error: {:?}",
            outcome.result
        );
    });
}

#[test]
fn deep_discharge_and_deep_value_drop_succeed_on_2mib_stack() {
    run_on_2mib_stack(|| {
        // Build a 100,000-deep closure chain where discharging substitutes through a captured env.
        // [(lam x (delay (delay ... x ...))) (con integer 99)]
        const DEPTH: usize = 100_000;
        let mut body = var(1);
        for _ in 0..DEPTH {
            body = delay(body);
        }
        let term = app(lam(body), int_term(99));
        let program = prog((1, 0, 0), Arc::try_unwrap(term).unwrap());
        let outcome = program.eval(&CostModel::unit(), ExBudget::MAX);
        let discharged = outcome.result.expect("deep discharge succeeds");

        // Verify the innermost node is Constant(Integer(99)) iteratively.
        let mut cursor = &discharged;
        let mut delays = 0usize;
        while let Term::Delay(inner) = cursor {
            delays += 1;
            cursor = inner;
        }
        assert_eq!(delays, DEPTH);
        assert_eq!(
            *cursor,
            Term::Constant(Arc::new(Constant::Integer(IBig::from(99))))
        );

        // Deeply nested CekValue::Constr, Builtin, and closure Env drop + Debug on 2 MiB stack.
        let mut env = Env::empty();
        let mut val = CekValue::constant(Constant::Unit);
        for _ in 0..100_000 {
            env = env.cons(val);
            val = CekValue::Lambda {
                body: var(1),
                env: env.clone(),
            };
        }
        drop(val);
        drop(env);

        let mut nested_constr = CekValue::constant(Constant::Unit);
        for _ in 0..100_000 {
            nested_constr = CekValue::Constr {
                tag: 0,
                fields: vec![nested_constr],
            };
        }
        drop(nested_constr);

        let mut nested_builtin = CekValue::constant(Constant::Unit);
        for _ in 0..100_000 {
            nested_builtin = CekValue::Builtin {
                fun: DefaultFunction::AddInteger,
                forces: 0,
                args: vec![nested_builtin],
            };
        }
        let dbg = format!("{nested_builtin:?}");
        assert!(dbg.starts_with("Builtin { fun: AddInteger"));
        drop(nested_builtin);
    });
}

#[test]
fn discharge_substitutes_all_term_forms_and_preserves_bound_shadowing() {
    let costs = CostModel::unit();
    // [(lam x (delay (lam y (case (constr 3 x y (force (delay x)) [x y] (builtin addInteger) (error))
    //                             (lam z x) (case y))))) (con integer 7)]
    let x_outer = var(2); // inside inner `lam y`
    let y_inner = var(1);
    let inner_body = Arc::new(Term::Case {
        scrutinee: Arc::new(Term::Constr {
            tag: 3,
            fields: vec![
                Arc::clone(&x_outer),
                Arc::clone(&y_inner),
                force(delay(Arc::clone(&x_outer))),
                app(Arc::clone(&x_outer), Arc::clone(&y_inner)),
                Arc::new(Term::Builtin(DefaultFunction::AddInteger)),
                Arc::new(Term::Error),
            ],
        }),
        branches: vec![
            lam(var(3)), // refers to x_outer across two inner lambdas
            Arc::new(Term::Case {
                scrutinee: Arc::clone(&y_inner),
                branches: vec![],
            }),
        ],
    });
    let term = app(lam(delay(lam(inner_body))), int_term(7));
    let outcome = prog((1, 1, 0), Arc::try_unwrap(term).unwrap()).eval(&costs, ExBudget::MAX);

    let seven = int_term(7);
    let expected = Term::Delay(lam(Arc::new(Term::Case {
        scrutinee: Arc::new(Term::Constr {
            tag: 3,
            fields: vec![
                Arc::clone(&seven),
                var(1),
                force(delay(Arc::clone(&seven))),
                app(Arc::clone(&seven), var(1)),
                Arc::new(Term::Builtin(DefaultFunction::AddInteger)),
                Arc::new(Term::Error),
            ],
        }),
        branches: vec![
            lam(Arc::clone(&seven)),
            Arc::new(Term::Case {
                scrutinee: var(1),
                branches: vec![],
            }),
        ],
    })));
    assert_eq!(outcome.result, Ok(expected));

    // Partial polymorphic builtin discharge keeps forces and discharges captured closure args.
    let partial = app(
        lam(app(
            force(Arc::new(Term::Builtin(DefaultFunction::IfThenElse))),
            lam(var(2)),
        )),
        int_term(9),
    );
    let partial_outcome =
        prog((1, 0, 0), Arc::try_unwrap(partial).unwrap()).eval(&costs, ExBudget::MAX);
    assert_eq!(
        partial_outcome.result,
        Ok(Term::Apply {
            function: force(Arc::new(Term::Builtin(DefaultFunction::IfThenElse))),
            argument: lam(int_term(9)),
        })
    );
}

#[test]
fn machine_error_variants_and_strict_evaluation_order() {
    let costs = CostModel::unit();

    // NonPolymorphicInstantiation: force on a constant or lambda.
    assert_eq!(
        prog((1, 0, 0), Term::Force(int_term(1)))
            .eval(&costs, ExBudget::MAX)
            .result,
        Err(MachineError::NonPolymorphicInstantiation)
    );
    assert_eq!(
        prog((1, 0, 0), Term::Force(lam(var(1))))
            .eval(&costs, ExBudget::MAX)
            .result,
        Err(MachineError::NonPolymorphicInstantiation)
    );

    // NonFunctionalApplication: apply on a constant or delay.
    assert_eq!(
        prog(
            (1, 0, 0),
            Arc::try_unwrap(app(int_term(1), int_term(2))).unwrap()
        )
        .eval(&costs, ExBudget::MAX)
        .result,
        Err(MachineError::NonFunctionalApplication)
    );
    // Strict CBV: argument evaluates to Error before NonFunctionalApplication is raised.
    assert_eq!(
        prog(
            (1, 0, 0),
            Arc::try_unwrap(app(int_term(1), Arc::new(Term::Error))).unwrap()
        )
        .eval(&costs, ExBudget::MAX)
        .result,
        Err(MachineError::EvaluationFailure)
    );

    // BuiltinTermArgumentExpected vs UnexpectedBuiltinTermArgument.
    assert_eq!(
        prog(
            (1, 0, 0),
            Term::Force(Arc::new(Term::Builtin(DefaultFunction::AddInteger)))
        )
        .eval(&costs, ExBudget::MAX)
        .result,
        Err(MachineError::BuiltinTermArgumentExpected(
            DefaultFunction::AddInteger
        ))
    );
    assert_eq!(
        prog(
            (1, 0, 0),
            Arc::try_unwrap(app(
                Arc::new(Term::Builtin(DefaultFunction::IfThenElse)),
                bool_term(true),
            ))
            .unwrap()
        )
        .eval(&costs, ExBudget::MAX)
        .result,
        Err(MachineError::UnexpectedBuiltinTermArgument(
            DefaultFunction::IfThenElse
        ))
    );

    // NonConstrScrutinized and MissingCaseBranch (including u64::MAX tag).
    assert_eq!(
        prog(
            (1, 1, 0),
            Term::Case {
                scrutinee: delay(int_term(1)),
                branches: vec![int_term(0)],
            }
        )
        .eval(&costs, ExBudget::MAX)
        .result,
        Err(MachineError::NonConstrScrutinized)
    );
    assert_eq!(
        prog(
            (1, 1, 0),
            Term::Case {
                scrutinee: Arc::new(Term::Constr {
                    tag: u64::MAX,
                    fields: vec![],
                }),
                branches: vec![int_term(0)],
            }
        )
        .eval(&costs, ExBudget::MAX)
        .result,
        Err(MachineError::MissingCaseBranch {
            tag: u64::MAX,
            branch_count: 1,
        })
    );

    // Case on Data::Constr supports compact (121..=127), extended (1280..=1400), and tag 102.
    let branches: Vec<Arc<Term>> = (0..=10).map(|i| lam(int_term(i))).collect();
    for (cbor_tag, any_constructor, expected_idx) in [
        (121u64, None, 0i64),
        (127, None, 6),
        (1280, None, 7),
        (1282, None, 9),
        (102, Some(10), 10),
    ] {
        let data = PlutusData::Constr(Constr {
            tag: cbor_tag,
            any_constructor,
            fields: MaybeIndefArray::Def(vec![]),
        });
        let p = prog(
            (1, 2, 0),
            Term::Case {
                scrutinee: Arc::new(Term::Constant(Arc::new(Constant::Data(data)))),
                branches: branches.clone(),
            },
        );
        assert_eq!(
            p.eval(&costs, ExBudget::MAX).result,
            Ok(Term::Constant(Arc::new(Constant::Integer(IBig::from(
                expected_idx
            )))))
        );
    }

    // CekValue constant helpers.
    let c = CekValue::constant(Constant::Bool(true));
    assert_eq!(c.as_constant(), Some(&Constant::Bool(true)));
    assert_eq!(c.into_constant().unwrap().as_ref(), &Constant::Bool(true));
    let non_c = CekValue::Constr {
        tag: 0,
        fields: vec![],
    };
    assert_eq!(non_c.as_constant(), None);
    assert!(non_c.into_constant().is_err());
}

#[test]
fn exact_per_step_machine_costs_charge_each_step_kind() {
    let machine_costs = MachineCosts {
        startup: ExBudget::new(1, 2),
        var: ExBudget::new(3, 5),
        constant: ExBudget::new(7, 11),
        lam: ExBudget::new(13, 17),
        delay: ExBudget::new(19, 23),
        force: ExBudget::new(29, 31),
        apply: ExBudget::new(37, 41),
        builtin: ExBudget::new(43, 47),
        constr: ExBudget::new(53, 59),
        case: ExBudget::new(61, 67),
    };
    let costs = CostModel::new(machine_costs, BuiltinCosts::unit());

    // Exercise every single StepKind exactly once:
    // (case (constr 0 (force (delay [(lam x x) (con integer 1)]))) (lam a (builtin addInteger)))
    // Steps:
    //   startup:  1
    //   case:     1
    //   constr:   1
    //   force:    1
    //   delay:    1
    //   apply:    1
    //   lam:      2 (outer arg lam + case branch lam)
    //   constant: 1
    //   var:      1
    //   builtin:  1
    let scrut = Arc::new(Term::Constr {
        tag: 0,
        fields: vec![force(delay(app(lam(var(1)), int_term(1))))],
    });
    let branch = lam(Arc::new(Term::Builtin(DefaultFunction::AddInteger)));
    let root = Term::Case {
        scrutinee: scrut,
        branches: vec![branch],
    };
    let program = prog((1, 1, 0), root);

    let outcome_batched = eval_with_config(
        &program,
        &costs,
        ExBudget::MAX,
        DEFAULT_SLIPPAGE,
        &BUILTIN_TABLE,
    );
    let outcome_per_step = eval_with_config(&program, &costs, ExBudget::MAX, 1, &BUILTIN_TABLE);

    let expected_spent = ExBudget::ZERO
        .saturating_add(machine_costs.startup)
        .saturating_add(machine_costs.case)
        .saturating_add(machine_costs.constr)
        .saturating_add(machine_costs.force)
        .saturating_add(machine_costs.delay)
        .saturating_add(machine_costs.apply)
        .saturating_add(machine_costs.lam)
        .saturating_add(machine_costs.lam)
        .saturating_add(machine_costs.constant)
        .saturating_add(machine_costs.var)
        .saturating_add(machine_costs.builtin);

    assert_eq!(
        outcome_batched.result,
        Ok(Term::Builtin(DefaultFunction::AddInteger))
    );
    assert_eq!(outcome_batched.spent, expected_spent);
    assert_eq!(outcome_batched, outcome_per_step);
}

#[test]
fn slippage_batches_match_per_step_totals_and_out_of_budget_verdict() {
    let machine_costs = MachineCosts {
        startup: ExBudget::new(100, 100),
        var: ExBudget::new(16_000, 100),
        constant: ExBudget::new(16_000, 100),
        lam: ExBudget::new(16_000, 100),
        delay: ExBudget::new(16_000, 100),
        force: ExBudget::new(16_000, 100),
        apply: ExBudget::new(16_000, 100),
        builtin: ExBudget::new(16_000, 100),
        constr: ExBudget::new(16_000, 100),
        case: ExBudget::new(16_000, 100),
    };
    let costs = CostModel::new(machine_costs, BuiltinCosts::unit());

    // Build programs with step counts around and well past slippage = 200 (e.g. 1, 199, 200, 201, 550).
    for layers in [0usize, 1, 66, 67, 180] {
        let id = lam(var(1));
        let mut term = int_term(7);
        for _ in 0..layers {
            term = app(Arc::clone(&id), term);
        }
        let program = prog((1, 0, 0), Arc::try_unwrap(term).unwrap());

        let full_per_step = eval_with_config(&program, &costs, ExBudget::MAX, 1, &BUILTIN_TABLE);
        let full_batched = eval_with_config(
            &program,
            &costs,
            ExBudget::MAX,
            DEFAULT_SLIPPAGE,
            &BUILTIN_TABLE,
        );
        assert_eq!(full_batched, full_per_step);
        let exact = full_per_step.spent;

        // Exact budget succeeds identically in both modes.
        let exact_per_step = eval_with_config(&program, &costs, exact, 1, &BUILTIN_TABLE);
        let exact_batched =
            eval_with_config(&program, &costs, exact, DEFAULT_SLIPPAGE, &BUILTIN_TABLE);
        assert_eq!(exact_batched, exact_per_step);
        assert!(exact_batched.result.is_ok());

        // 1 CPU short fails with OutOfBudget in both modes.
        let short_cpu = ExBudget::new(exact.cpu - 1, exact.mem);
        assert_eq!(
            eval_with_config(&program, &costs, short_cpu, 1, &BUILTIN_TABLE).result,
            Err(MachineError::OutOfBudget)
        );
        assert_eq!(
            eval_with_config(
                &program,
                &costs,
                short_cpu,
                DEFAULT_SLIPPAGE,
                &BUILTIN_TABLE
            )
            .result,
            Err(MachineError::OutOfBudget)
        );

        // 1 memory unit short fails with OutOfBudget in both modes.
        let short_mem = ExBudget::new(exact.cpu, exact.mem - 1);
        assert_eq!(
            eval_with_config(&program, &costs, short_mem, 1, &BUILTIN_TABLE).result,
            Err(MachineError::OutOfBudget)
        );
        assert_eq!(
            eval_with_config(
                &program,
                &costs,
                short_mem,
                DEFAULT_SLIPPAGE,
                &BUILTIN_TABLE
            )
            .result,
            Err(MachineError::OutOfBudget)
        );
    }

    // Even when a short script hits `Term::Error`, tight budget yields OutOfBudget in both modes.
    let short_err = prog(
        (1, 0, 0),
        Arc::try_unwrap(app(lam(Arc::new(Term::Error)), int_term(1))).unwrap(),
    );
    let tight = ExBudget::new(16_100, 10_000); // startup + 1 step, not enough for 3 steps
    assert_eq!(
        eval_with_config(&short_err, &costs, tight, 1, &BUILTIN_TABLE).result,
        Err(MachineError::OutOfBudget)
    );
    assert_eq!(
        eval_with_config(&short_err, &costs, tight, DEFAULT_SLIPPAGE, &BUILTIN_TABLE).result,
        Err(MachineError::OutOfBudget)
    );

    // Saturation check: two steps costing i64::MAX must exhaust ExBudget::MAX in both modes.
    let max_costs = CostModel::new(
        MachineCosts {
            startup: ExBudget::ZERO,
            ..MachineCosts::default()
        },
        BuiltinCosts::unit(),
    );
    let two_steps = prog(
        (1, 0, 0),
        Arc::try_unwrap(force(delay(int_term(1)))).unwrap(),
    );
    assert_eq!(
        eval_with_config(&two_steps, &max_costs, ExBudget::MAX, 1, &BUILTIN_TABLE).result,
        Err(MachineError::OutOfBudget)
    );
    assert_eq!(
        eval_with_config(
            &two_steps,
            &max_costs,
            ExBudget::MAX,
            DEFAULT_SLIPPAGE,
            &BUILTIN_TABLE
        )
        .result,
        Err(MachineError::OutOfBudget)
    );

    // Negative initial budget fails immediately on startup even with zero startup cost.
    let outcome = prog((1, 0, 0), Term::Error).eval(&CostModel::unit(), ExBudget::new(-1, 0));
    assert_eq!(outcome.result, Err(MachineError::OutOfBudget));
    assert_eq!(outcome.spent, ExBudget::ZERO);
}

#[test]
fn case_on_constants_respects_protocol_version_and_plc_version() {
    let bool_case = prog(
        (1, 1, 0),
        Term::Case {
            scrutinee: bool_term(true),
            branches: vec![int_term(10), int_term(20)],
        },
    );
    let data_constr = PlutusData::Constr(Constr {
        tag: 121,
        any_constructor: None,
        fields: MaybeIndefArray::Def(vec![PlutusData::BigInt(BigInt::Int(Int::from(5)))]),
    });
    let data_case_110 = prog(
        (1, 1, 0),
        Term::Case {
            scrutinee: Arc::new(Term::Constant(Arc::new(Constant::Data(
                data_constr.clone(),
            )))),
            branches: vec![lam(var(1))],
        },
    );
    let data_case_120 = prog(
        (1, 2, 0),
        Term::Case {
            scrutinee: Arc::new(Term::Constant(Arc::new(Constant::Data(data_constr)))),
            branches: vec![lam(var(1))],
        },
    );

    // PV 9 & PV 10 (variants B, C): casing on constants is unavailable.
    for sem in [
        SemanticsVariant::for_language_and_protocol(Language::V1, ProtocolVersion::new(8, 0)),
        SemanticsVariant::for_language_and_protocol(Language::V2, ProtocolVersion::new(9, 0)),
        SemanticsVariant::for_language_and_protocol(Language::V3, ProtocolVersion::new(10, 0)),
    ] {
        let costs = CostModel::unit().with_semantics(sem);
        assert!(matches!(
            bool_case.eval(&costs, ExBudget::MAX).result,
            Err(MachineError::CaseBuiltinError(_))
        ));
        assert!(matches!(
            data_case_120.eval(&costs, ExBudget::MAX).result,
            Err(MachineError::CaseBuiltinError(_))
        ));
    }

    // PV 11 (variants D, E): bool/unit/int/list/pair allowed; data still rejected even in 1.2.0.
    for sem in [
        SemanticsVariant::for_language_and_protocol(Language::V1, ProtocolVersion::new(11, 0)),
        SemanticsVariant::for_language_and_protocol(Language::V3, ProtocolVersion::new(11, 0)),
    ] {
        let costs = CostModel::unit().with_semantics(sem);
        assert_eq!(
            bool_case.eval(&costs, ExBudget::MAX).result,
            Ok(Term::Constant(Arc::new(Constant::Integer(IBig::from(20)))))
        );
        assert!(matches!(
            data_case_110.eval(&costs, ExBudget::MAX).result,
            Err(MachineError::CaseBuiltinError(_))
        ));
        assert!(matches!(
            data_case_120.eval(&costs, ExBudget::MAX).result,
            Err(MachineError::CaseBuiltinError(_))
        ));
    }

    // PV 12 (variants F, G): data rejected in 1.1.0, allowed in 1.2.0.
    for sem in [
        SemanticsVariant::for_language_and_protocol(Language::V2, ProtocolVersion::new(12, 0)),
        SemanticsVariant::for_language_and_protocol(Language::V3, ProtocolVersion::new(12, 0)),
    ] {
        let costs = CostModel::unit().with_semantics(sem);
        assert_eq!(
            bool_case.eval(&costs, ExBudget::MAX).result,
            Ok(Term::Constant(Arc::new(Constant::Integer(IBig::from(20)))))
        );
        assert!(matches!(
            data_case_110.eval(&costs, ExBudget::MAX).result,
            Err(MachineError::CaseBuiltinError(_))
        ));
        assert_eq!(
            data_case_120.eval(&costs, ExBudget::MAX).result,
            Ok(Term::Constant(Arc::new(Constant::List(
                Arc::new(Type::Data),
                vec![Constant::Data(PlutusData::BigInt(BigInt::Int(Int::from(
                    5
                ))))],
            ))))
        );
    }

    // Unsupported constant type (bytestring) and malformed Data.Constr tag fail cleanly without panic.
    let bs_case = prog(
        (1, 2, 0),
        Term::Case {
            scrutinee: Arc::new(Term::Constant(Arc::new(Constant::ByteString(vec![1])))),
            branches: vec![int_term(0)],
        },
    );
    assert!(matches!(
        bs_case.eval(&CostModel::unit(), ExBudget::MAX).result,
        Err(MachineError::CaseBuiltinError(_))
    ));

    let bad_constr = PlutusData::Constr(Constr {
        tag: 102,
        any_constructor: None,
        fields: MaybeIndefArray::Def(vec![]),
    });
    let bad_constr_case = prog(
        (1, 2, 0),
        Term::Case {
            scrutinee: Arc::new(Term::Constant(Arc::new(Constant::Data(bad_constr)))),
            branches: vec![lam(var(1))],
        },
    );
    assert!(matches!(
        bad_constr_case
            .eval(&CostModel::unit(), ExBudget::MAX)
            .result,
        Err(MachineError::CaseBuiltinError(_))
    ));
}

#[test]
fn apply_data_wraps_program_in_left_associative_applications() {
    let base = prog((1, 1, 0), Term::Lambda(lam(var(2))));
    let d1 = PlutusData::BigInt(BigInt::Int(Int::from(11)));
    let d2 = PlutusData::BoundedBytes(BoundedBytes::from(vec![0xaa, 0xbb]));
    let applied = base.apply_data(d1.clone()).apply_data(d2);
    assert_eq!(applied.version, (1, 1, 0));

    let outcome = applied.eval(&CostModel::unit(), ExBudget::MAX);
    assert_eq!(
        outcome.result,
        Ok(Term::Constant(Arc::new(Constant::Data(d1))))
    );
}

#[test]
fn builtin_table_covers_every_default_function_and_seam_supports_costs_logs_and_variants() {
    assert_eq!(BUILTIN_TABLE.len(), DefaultFunction::ALL.len());

    // Every default entry reports BuiltinNotImplemented for its exact DefaultFunction.
    let costs = CostModel::unit();
    for &fun in DefaultFunction::ALL {
        let mut tracker = BudgetTracker::new(&costs.machine, ExBudget::MAX, DEFAULT_SLIPPAGE);
        let mut logs = Vec::new();
        let mut ctx = BuiltinContext::new(&costs, &mut tracker, &mut logs);
        assert_eq!(
            lookup_builtin(fun)(&mut ctx, Vec::new()).unwrap_err(),
            MachineError::BuiltinNotImplemented(fun),
            "slot mismatch for {fun}"
        );
    }

    // Exercise the seam with custom mock implementations (logging, costing, semantics, out-of-budget).
    fn mock_trace(
        ctx: &mut BuiltinContext<'_>,
        mut args: Vec<CekValue>,
    ) -> Result<CekValue, MachineError> {
        let _ = ctx.builtin_costs();
        let sem = ctx.semantics();
        ctx.spend(ExBudget::new(50, 10))?;
        let msg = match args[0].as_constant() {
            Some(Constant::String(s)) => format!("{s}:{sem:?}"),
            _ => return Err(MachineError::UnliftingError("expected string".into())),
        };
        ctx.log(msg);
        Ok(args.swap_remove(1))
    }

    let mut table = BUILTIN_TABLE;
    table[DefaultFunction::Trace.tag() as usize] = mock_trace;

    let trace_prog = prog(
        (1, 0, 0),
        Arc::try_unwrap(app(
            app(
                force(Arc::new(Term::Builtin(DefaultFunction::Trace))),
                Arc::new(Term::Constant(Arc::new(Constant::String("hello".into())))),
            ),
            int_term(42),
        ))
        .unwrap(),
    );

    let costs_e = CostModel::unit().with_semantics(SemanticsVariant::E);
    let ok_outcome = eval_with_config(
        &trace_prog,
        &costs_e,
        ExBudget::new(100, 100),
        DEFAULT_SLIPPAGE,
        &table,
    );
    assert_eq!(
        ok_outcome.result,
        Ok(Term::Constant(Arc::new(Constant::Integer(IBig::from(42)))))
    );
    assert_eq!(ok_outcome.logs, vec!["hello:E".to_owned()]);
    // 2 Apply + 1 Force + 1 Builtin + 2 Const = 6 machine steps (6 cpu) + 50 cpu / 10 mem builtin.
    assert_eq!(ok_outcome.spent, ExBudget::new(56, 10));

    // When builtin spend exceeds budget, it aborts before logging.
    let oob_outcome = eval_with_config(
        &trace_prog,
        &costs_e,
        ExBudget::new(40, 100),
        DEFAULT_SLIPPAGE,
        &table,
    );
    assert_eq!(oob_outcome.result, Err(MachineError::OutOfBudget));
    assert!(oob_outcome.logs.is_empty());

    // Logs emitted before a subsequent `error` are preserved in EvalOutcome::logs.
    let trace_then_err = prog(
        (1, 0, 0),
        Arc::try_unwrap(app(
            lam(Arc::new(Term::Error)),
            app(
                app(
                    force(Arc::new(Term::Builtin(DefaultFunction::Trace))),
                    Arc::new(Term::Constant(Arc::new(Constant::String(
                        "before-err".into(),
                    )))),
                ),
                int_term(1),
            ),
        ))
        .unwrap(),
    );
    let err_outcome = eval_with_config(
        &trace_then_err,
        &costs_e,
        ExBudget::MAX,
        DEFAULT_SLIPPAGE,
        &table,
    );
    assert_eq!(err_outcome.result, Err(MachineError::EvaluationFailure));
    assert_eq!(err_outcome.logs, vec!["before-err:E".to_owned()]);
}

#[test]
fn open_term_errors_on_zero_and_out_of_range_de_bruijn_indices() {
    let costs = CostModel::unit();
    assert_eq!(
        prog((1, 0, 0), Term::Var(0))
            .eval(&costs, ExBudget::MAX)
            .result,
        Err(MachineError::OpenTermEvaluated { index: 0 })
    );
    assert_eq!(
        prog((1, 0, 0), Term::Var(1))
            .eval(&costs, ExBudget::MAX)
            .result,
        Err(MachineError::OpenTermEvaluated { index: 1 })
    );
    let body = app(lam(var(2)), int_term(1));
    assert_eq!(
        prog((1, 0, 0), Arc::try_unwrap(body).unwrap())
            .eval(&costs, ExBudget::MAX)
            .result,
        Err(MachineError::OpenTermEvaluated { index: 2 })
    );
}
