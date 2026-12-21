use std::sync::Arc;
use std::time::{Duration, Instant};

use dashu_int::IBig;

use super::*;
use crate::uplc::cost::CostModelVariant;
use crate::uplc::{BuiltinCosts, ConstantList, Language, ProtocolVersion, Type};

/// Upper bound for programs that take milliseconds when values are shared and would not
/// finish, or would take minutes, if each use copied them.
const SHARING_TIME_BOUND: Duration = Duration::from_secs(60);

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

fn unit_term() -> Arc<Term> {
    Arc::new(Term::Constant(Arc::new(Constant::Unit)))
}

fn constr(tag: u64, fields: Vec<Arc<Term>>) -> Arc<Term> {
    Arc::new(Term::Constr { tag, fields })
}

fn case(scrutinee: Arc<Term>, branches: Vec<Arc<Term>>) -> Arc<Term> {
    Arc::new(Term::Case {
        scrutinee,
        branches,
    })
}

fn builtin(fun: DefaultFunction) -> Arc<Term> {
    Arc::new(Term::Builtin(fun))
}

fn int_constant(n: i64) -> Constant {
    Constant::Integer(IBig::from(n))
}

fn program_of(version: (u32, u32, u32), term: Arc<Term>) -> Program {
    prog(version, Arc::unwrap_or_clone(term))
}

/// What the tests compare outcomes by. Machine values have no equality of their own.
trait Observed {
    /// The result, with a value discharged to its term.
    fn term(&self) -> Result<Term, MachineError>;

    /// The discharged result, the spend and the logs.
    fn observed(&self) -> (Result<Term, MachineError>, ExBudget, &[String]);
}

impl Observed for EvalOutcome {
    fn term(&self) -> Result<Term, MachineError> {
        match &self.result {
            Ok(value) => Ok(value.discharge()),
            Err(err) => Err(err.clone()),
        }
    }

    fn observed(&self) -> (Result<Term, MachineError>, ExBudget, &[String]) {
        (self.term(), self.spent, &self.logs)
    }
}

/// Call-by-value fixed-point combinator: `\f. (\x. f (\v. x x v)) (\x. f (\v. x x v))`.
fn fix() -> Arc<Term> {
    let half = lam(app(var(2), lam(app(app(var(2), var(2)), var(1)))));
    lam(app(Arc::clone(&half), half))
}

/// Step costs and transaction budget of the size mainnet uses.
fn ledger_sized_costs() -> (CostModel, ExBudget) {
    let step = ExBudget::new(16_000, 100);
    let machine = MachineCosts {
        startup: ExBudget::new(100, 100),
        var: step,
        constant: step,
        lam: step,
        delay: step,
        force: step,
        apply: step,
        builtin: step,
        constr: step,
        case: step,
    };
    (
        CostModel::new(machine, BuiltinCosts::unit()),
        ExBudget::new(10_000_000_000, 14_000_000),
    )
}

/// Church numeral `n`: `\f. \x. f (f ... (f x))`.
fn church(n: usize) -> Arc<Term> {
    let mut body = var(1);
    for _ in 0..n {
        body = app(var(2), body);
    }
    lam(lam(body))
}

/// `\x. constr 0 x x`: a constructor value that holds its argument twice.
fn double_constr() -> Arc<Term> {
    lam(constr(0, vec![var(1), var(1)]))
}

/// `\x. [[(force (builtin ifThenElse)) x] x]`: a partial builtin application that holds
/// its argument twice.
fn double_partial() -> Arc<Term> {
    lam(app(
        app(force(builtin(DefaultFunction::IfThenElse)), var(1)),
        var(1),
    ))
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
    assert_send_sync::<CekValues>();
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
            outcome.term(),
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
        let discharged = outcome.term().expect("deep discharge succeeds");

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
                fields: vec![nested_constr].into(),
            };
        }
        drop(nested_constr);

        let mut nested_builtin = CekValue::constant(Constant::Unit);
        for _ in 0..100_000 {
            nested_builtin = CekValue::Builtin {
                fun: DefaultFunction::AddInteger,
                forces: 0,
                args: vec![nested_builtin].into(),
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
    assert_eq!(outcome.term(), Ok(expected));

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
        partial_outcome.term(),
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
            .term(),
        Err(MachineError::NonPolymorphicInstantiation)
    );
    assert_eq!(
        prog((1, 0, 0), Term::Force(lam(var(1))))
            .eval(&costs, ExBudget::MAX)
            .term(),
        Err(MachineError::NonPolymorphicInstantiation)
    );

    // NonFunctionalApplication: apply on a constant or delay.
    assert_eq!(
        prog(
            (1, 0, 0),
            Arc::try_unwrap(app(int_term(1), int_term(2))).unwrap()
        )
        .eval(&costs, ExBudget::MAX)
        .term(),
        Err(MachineError::NonFunctionalApplication)
    );
    // Strict CBV: argument evaluates to Error before NonFunctionalApplication is raised.
    assert_eq!(
        prog(
            (1, 0, 0),
            Arc::try_unwrap(app(int_term(1), Arc::new(Term::Error))).unwrap()
        )
        .eval(&costs, ExBudget::MAX)
        .term(),
        Err(MachineError::EvaluationFailure)
    );

    // BuiltinTermArgumentExpected vs UnexpectedBuiltinTermArgument.
    assert_eq!(
        prog(
            (1, 0, 0),
            Term::Force(Arc::new(Term::Builtin(DefaultFunction::AddInteger)))
        )
        .eval(&costs, ExBudget::MAX)
        .term(),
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
        .term(),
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
        .term(),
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
        .term(),
        Err(MachineError::MissingCaseBranch {
            tag: u64::MAX,
            branch_count: 1,
        })
    );

    // Case on Data::Constr selects branches for compact, extended, and general indices.
    let branches: Vec<Arc<Term>> = (0..=10).map(|i| lam(int_term(i))).collect();
    for expected_idx in [0i64, 6, 7, 9, 10] {
        let data = Data::constr(expected_idx, vec![]);
        let p = prog(
            (1, 2, 0),
            Term::Case {
                scrutinee: Arc::new(Term::Constant(Arc::new(Constant::Data(data)))),
                branches: branches.clone(),
            },
        );
        assert_eq!(
            p.eval(&costs, ExBudget::MAX).term(),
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
        fields: CekValues::new(),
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
        outcome_batched.term(),
        Ok(Term::Builtin(DefaultFunction::AddInteger))
    );
    assert_eq!(outcome_batched.spent, expected_spent);
    assert_eq!(outcome_batched.observed(), outcome_per_step.observed());

    // Every step kind occurs a different number of times, so charging one kind at another
    // kind's cost changes the total. Fields of one `constr`, with the steps each adds:
    //   2 x (con integer 1)                         constant 2
    //   3 x (builtin addInteger)                    builtin 3
    //   4 x (lam x x)                               lam 4
    //   5 x (delay (con integer 1))                 delay 5
    //   6 x (force (delay (con integer 1)))         force 6, delay 6, constant 6
    //   1 x [(lam x (constr 0 x x x x x x x)) 1]    apply 1, lam 1, constant 1, constr 1, var 7
    //   7 x (case (constr 0) (con integer 1))       case 7, constr 7, constant 7
    //   9 x [(lam x x) (con integer 1)]             apply 9, lam 9, constant 9, var 9
    let one = || int_term(1);
    let mut fields = Vec::new();
    fields.extend((0..2).map(|_| one()));
    fields.extend((0..3).map(|_| builtin(DefaultFunction::AddInteger)));
    fields.extend((0..4).map(|_| lam(var(1))));
    fields.extend((0..5).map(|_| delay(one())));
    fields.extend((0..6).map(|_| force(delay(one()))));
    fields.push(app(lam(constr(0, vec![var(1); 7])), one()));
    fields.extend((0..7).map(|_| case(constr(0, vec![]), vec![one()])));
    fields.extend((0..9).map(|_| app(lam(var(1)), one())));
    let counted = program_of((1, 1, 0), constr(0, fields));

    let counts = [
        (machine_costs.var, 16),
        (machine_costs.constant, 25),
        (machine_costs.lam, 14),
        (machine_costs.delay, 11),
        (machine_costs.force, 6),
        (machine_costs.apply, 10),
        (machine_costs.builtin, 3),
        (machine_costs.constr, 9),
        (machine_costs.case, 7),
    ];
    let expected_counted = counts
        .iter()
        .fold(machine_costs.startup, |total, (cost, count)| {
            total.saturating_add(cost.saturating_mul(*count))
        });
    for slippage in [1, 7, DEFAULT_SLIPPAGE] {
        let outcome = eval_with_config(&counted, &costs, ExBudget::MAX, slippage, &BUILTIN_TABLE);
        assert!(outcome.result.is_ok(), "{:?}", outcome.result);
        assert_eq!(outcome.spent, expected_counted, "slippage {slippage}");
    }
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
        assert_eq!(full_batched.observed(), full_per_step.observed());
        let exact = full_per_step.spent;

        // Exact budget succeeds identically in both modes.
        let exact_per_step = eval_with_config(&program, &costs, exact, 1, &BUILTIN_TABLE);
        let exact_batched =
            eval_with_config(&program, &costs, exact, DEFAULT_SLIPPAGE, &BUILTIN_TABLE);
        assert_eq!(exact_batched.observed(), exact_per_step.observed());
        assert!(exact_batched.result.is_ok());

        // 1 CPU short fails with OutOfBudget in both modes.
        let short_cpu = ExBudget::new(exact.cpu - 1, exact.mem);
        assert_eq!(
            eval_with_config(&program, &costs, short_cpu, 1, &BUILTIN_TABLE).term(),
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
            .term(),
            Err(MachineError::OutOfBudget)
        );

        // 1 memory unit short fails with OutOfBudget in both modes.
        let short_mem = ExBudget::new(exact.cpu, exact.mem - 1);
        assert_eq!(
            eval_with_config(&program, &costs, short_mem, 1, &BUILTIN_TABLE).term(),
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
            .term(),
            Err(MachineError::OutOfBudget)
        );
    }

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
        eval_with_config(&two_steps, &max_costs, ExBudget::MAX, 1, &BUILTIN_TABLE).term(),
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
        .term(),
        Err(MachineError::OutOfBudget)
    );

    // Negative initial budget fails immediately on startup even with zero startup cost.
    let outcome = prog((1, 0, 0), Term::Error).eval(&CostModel::unit(), ExBudget::new(-1, 0));
    assert_eq!(outcome.term(), Err(MachineError::OutOfBudget));
    assert_eq!(outcome.spent, ExBudget::ZERO);
}

#[test]
fn a_failing_script_reports_its_own_error_and_is_not_charged_for_its_last_batch() {
    let (costs, _) = ledger_sized_costs();
    let startup = costs.machine.startup;
    let step = costs.machine.apply;
    let eval = |program: &Program, budget: ExBudget, slippage: u8| {
        eval_with_config(program, &costs, budget, slippage, &BUILTIN_TABLE)
    };

    // Each takes three steps and then fails. The tight budget covers the first of them.
    let tight = startup.saturating_add(step);
    for (term, error) in [
        (
            app(lam(Arc::new(Term::Error)), int_term(1)),
            MachineError::EvaluationFailure,
        ),
        (
            app(int_term(1), int_term(2)),
            MachineError::NonFunctionalApplication,
        ),
    ] {
        let program = program_of((1, 0, 0), term);
        for budget in [ExBudget::MAX, tight] {
            let batched = eval(&program, budget, DEFAULT_SLIPPAGE);
            assert_eq!(batched.term(), Err(error.clone()), "{budget:?}");
            assert_eq!(batched.spent, startup, "{budget:?}");
        }

        // Charged a step at a time, the tight budget runs out before the failure.
        let per_step = eval(&program, tight, 1);
        assert_eq!(per_step.term(), Err(MachineError::OutOfBudget));
        assert_eq!(
            per_step.spent,
            startup.saturating_add(step.saturating_mul(2))
        );
    }

    // [(lam x x) [(lam x x) .. error]] fails 250 steps in: one whole batch is charged.
    let mut term = Arc::new(Term::Error);
    for _ in 0..125 {
        term = app(lam(var(1)), term);
    }
    let late = eval(
        &program_of((1, 0, 0), term),
        ExBudget::MAX,
        DEFAULT_SLIPPAGE,
    );
    assert_eq!(late.term(), Err(MachineError::EvaluationFailure));
    assert_eq!(
        late.spent,
        startup.saturating_add(step.saturating_mul(i64::from(DEFAULT_SLIPPAGE)))
    );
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
    let data_constr = Data::constr(0, vec![Data::integer(5)]);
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
            bool_case.eval(&costs, ExBudget::MAX).term(),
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
            bool_case.eval(&costs, ExBudget::MAX).term(),
            Ok(Term::Constant(Arc::new(Constant::Integer(IBig::from(20)))))
        );
        assert!(matches!(
            data_case_110.eval(&costs, ExBudget::MAX).result,
            Err(MachineError::CaseBuiltinError(_))
        ));
        assert_eq!(
            data_case_120.eval(&costs, ExBudget::MAX).term(),
            Ok(Term::Constant(Arc::new(Constant::List(
                Arc::new(Type::Data),
                vec![Constant::Data(Data::integer(5))].into(),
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

    for bad_tag in [IBig::from(-1), IBig::from(1u128 << 64)] {
        let bad_constr = Data::constr(bad_tag, vec![]);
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
}

#[test]
fn apply_data_wraps_program_in_left_associative_applications() {
    let base = prog((1, 1, 0), Term::Lambda(lam(var(2))));
    let d1 = Data::integer(11);
    let d2 = Data::bytes(vec![0xaa, 0xbb]);
    let applied = base.apply_data(d1.clone()).apply_data(d2);
    assert_eq!(applied.version, (1, 1, 0));

    let outcome = applied.eval(&CostModel::unit(), ExBudget::MAX);
    assert_eq!(
        outcome.term(),
        Ok(Term::Constant(Arc::new(Constant::Data(d1))))
    );
}

#[test]
fn builtin_table_covers_every_default_function_and_seam_supports_costs_logs_and_variants() {
    assert_eq!(BUILTIN_TABLE.len(), DefaultFunction::ALL.len());

    // Implemented entries validate/dispatch rather than returning BuiltinNotImplemented
    // (bitwise/conversion/expMod slots reject ill-typed dummy arguments with UnliftingError);
    // remaining entries report BuiltinNotImplemented for their exact DefaultFunction.
    let costs = CostModel::unit();
    for &fun in DefaultFunction::ALL {
        if matches!(
            fun,
            DefaultFunction::FstPair
                | DefaultFunction::SndPair
                | DefaultFunction::ChooseList
                | DefaultFunction::MkCons
                | DefaultFunction::HeadList
                | DefaultFunction::TailList
                | DefaultFunction::NullList
                | DefaultFunction::DropList
                | DefaultFunction::LengthOfArray
                | DefaultFunction::ListToArray
                | DefaultFunction::IndexArray
                | DefaultFunction::MultiIndexArray
                | DefaultFunction::ChooseData
                | DefaultFunction::ConstrData
                | DefaultFunction::MapData
                | DefaultFunction::ListData
                | DefaultFunction::IData
                | DefaultFunction::BData
                | DefaultFunction::UnConstrData
                | DefaultFunction::UnMapData
                | DefaultFunction::UnListData
                | DefaultFunction::UnIData
                | DefaultFunction::UnBData
                | DefaultFunction::EqualsData
                | DefaultFunction::MkPairData
                | DefaultFunction::MkNilData
                | DefaultFunction::MkNilPairData
                | DefaultFunction::SerialiseData
        ) {
            continue;
        }
        let mut tracker = BudgetTracker::new(&costs.machine, ExBudget::MAX, DEFAULT_SLIPPAGE);
        let mut logs = Vec::new();
        let mut ctx = BuiltinContext::new(&costs, &mut tracker, &mut logs);
        let is_bitwise = matches!(
            fun,
            DefaultFunction::IntegerToByteString
                | DefaultFunction::ByteStringToInteger
                | DefaultFunction::AndByteString
                | DefaultFunction::OrByteString
                | DefaultFunction::XorByteString
                | DefaultFunction::ComplementByteString
                | DefaultFunction::ReadBit
                | DefaultFunction::WriteBits
                | DefaultFunction::ReplicateByte
                | DefaultFunction::ShiftByteString
                | DefaultFunction::RotateByteString
                | DefaultFunction::CountSetBits
                | DefaultFunction::FindFirstSetBit
                | DefaultFunction::ExpModInteger
        );
        if is_bitwise {
            let args = vec![CekValue::constant(Constant::Unit); fun.arity()];
            let err = lookup_builtin(fun)(&mut ctx, args).unwrap_err();
            assert!(
                matches!(err, MachineError::UnliftingError(_)),
                "expected UnliftingError for implemented builtin {fun}, got {err:?}"
            );
        } else {
            let err = lookup_builtin(fun)(&mut ctx, Vec::new()).unwrap_err();
            if matches!(fun.tag(), 54..=70 | 92..=93) {
                let noun = if fun.arity() == 1 {
                    "argument"
                } else {
                    "arguments"
                };
                assert_eq!(
                    err,
                    MachineError::UnliftingError(format!(
                        "{fun} expected {} {noun}, got 0",
                        fun.arity()
                    )),
                    "slot mismatch for {fun}"
                );
            } else if matches!(
                fun,
                DefaultFunction::Sha2_256
                    | DefaultFunction::Sha3_256
                    | DefaultFunction::Blake2b224
                    | DefaultFunction::Blake2b256
                    | DefaultFunction::Keccak256
                    | DefaultFunction::Ripemd160
                    | DefaultFunction::VerifyEd25519Signature
                    | DefaultFunction::VerifyEcdsaSecp256k1Signature
                    | DefaultFunction::VerifySchnorrSecp256k1Signature
            ) {
                match err {
                    MachineError::UnliftingError(msg) => assert!(
                        msg.contains(fun.name()),
                        "slot mismatch for {fun}: got {msg:?}"
                    ),
                    other => panic!("expected UnliftingError for {fun}, got {other:?}"),
                }
            } else if matches!(
                fun,
                DefaultFunction::InsertCoin
                    | DefaultFunction::LookupCoin
                    | DefaultFunction::UnionValue
                    | DefaultFunction::ValueContains
                    | DefaultFunction::ValueData
                    | DefaultFunction::UnValueData
                    | DefaultFunction::ScaleValue
                    | DefaultFunction::Policies
                    | DefaultFunction::AssetCount
                    | DefaultFunction::KeepPolicies
                    | DefaultFunction::DropPolicies
            ) {
                assert!(
                    matches!(err, MachineError::UnliftingError(_)),
                    "slot mismatch for {fun}: {err:?}"
                );
            } else if matches!(fun.tag(), 0..=17 | 22..=28) {
                assert_ne!(
                    err,
                    MachineError::BuiltinNotImplemented(fun),
                    "expected implemented slot for {fun}"
                );
            } else {
                assert_eq!(
                    err,
                    MachineError::BuiltinNotImplemented(fun),
                    "slot mismatch for {fun}"
                );
            }
        }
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
        ok_outcome.term(),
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
    assert_eq!(oob_outcome.term(), Err(MachineError::OutOfBudget));
    assert!(oob_outcome.logs.is_empty());
    // The six steps taken before the builtin wait in a batch that is never charged.
    assert_eq!(oob_outcome.spent, ExBudget::new(50, 10));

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
    assert_eq!(err_outcome.term(), Err(MachineError::EvaluationFailure));
    assert_eq!(err_outcome.logs, vec!["before-err:E".to_owned()]);
}

#[test]
fn open_term_errors_on_zero_and_out_of_range_de_bruijn_indices() {
    let costs = CostModel::unit();
    assert_eq!(
        prog((1, 0, 0), Term::Var(0))
            .eval(&costs, ExBudget::MAX)
            .term(),
        Err(MachineError::OpenTermEvaluated { index: 0 })
    );
    assert_eq!(
        prog((1, 0, 0), Term::Var(1))
            .eval(&costs, ExBudget::MAX)
            .term(),
        Err(MachineError::OpenTermEvaluated { index: 1 })
    );
    let body = app(lam(var(2)), int_term(1));
    assert_eq!(
        prog((1, 0, 0), Arc::try_unwrap(body).unwrap())
            .eval(&costs, ExBudget::MAX)
            .term(),
        Err(MachineError::OpenTermEvaluated { index: 2 })
    );
}

#[test]
fn cek_values_share_their_storage() {
    let empty = CekValues::new();
    assert!(empty.is_empty());
    assert_eq!(format!("{empty:?}"), "[]");
    assert!(CekValues::from(Vec::new()).is_empty());
    assert!(std::iter::empty().collect::<CekValues>().is_empty());
    assert!(CekValues::default().is_empty());

    let values: CekValues = vec![
        CekValue::constant(int_constant(1)),
        CekValue::constant(int_constant(2)),
    ]
    .into();
    let copy = values.clone();
    assert_eq!(copy.len(), 2);
    assert!(std::ptr::eq(values.as_ptr(), copy.as_ptr()));
    assert_eq!(copy[1].as_constant(), Some(&int_constant(2)));
    assert_eq!(
        format!("{copy:?}"),
        "[Constant(Integer(1)), Constant(Integer(2))]"
    );

    let collected: CekValues = values.iter().cloned().collect();
    assert_eq!(collected.len(), 2);
    assert!(!std::ptr::eq(values.as_ptr(), collected.as_ptr()));
}

#[test]
fn debug_text_of_machine_values_is_cut_at_a_size_limit() {
    // Under the limit a value prints in full, and so does what it holds twice.
    let held: CekValues = vec![CekValue::constant(int_constant(5))].into();
    let value = CekValue::Constr {
        tag: 0,
        fields: vec![
            CekValue::Constr {
                tag: 1,
                fields: held.clone(),
            },
            CekValue::Builtin {
                fun: DefaultFunction::AddInteger,
                forces: 0,
                args: held,
            },
            CekValue::Builtin {
                fun: DefaultFunction::IfThenElse,
                forces: 1,
                args: CekValues::new(),
            },
            CekValue::Lambda {
                body: var(1),
                env: Env::empty(),
            },
            CekValue::Delay {
                body: unit_term(),
                env: Env::empty().cons(CekValue::constant(Constant::Unit)),
            },
        ]
        .into(),
    };
    assert_eq!(
        format!("{value:?}"),
        "Constr { tag: 0, fields: [Constr { tag: 1, fields: [Constant(Integer(5))] }, \
         Builtin { fun: AddInteger, forces: 0, args: [Constant(Integer(5))] }, \
         Builtin { fun: IfThenElse, forces: 1, args: [] }, \
         Lambda { body: Var(1), env: Env([]) }, \
         Delay { body: Constant(Unit), env: Env(..) }] }"
    );

    // `Constant(String("..."))` is 20 bytes around the string. Text of exactly the limit
    // is whole, and a byte more is cut back to the limit.
    let text_of = |string: String| format!("{:?}", CekValue::constant(Constant::String(string)));
    let whole = text_of("a".repeat(DEBUG_LIMIT - 20));
    assert_eq!(whole.len(), DEBUG_LIMIT);
    assert!(whole.ends_with("a\"))"));
    let cut = text_of("a".repeat(DEBUG_LIMIT - 19));
    assert_eq!(cut.len(), DEBUG_LIMIT + 2);
    assert!(cut.ends_with("a\").."));
    // The limit falls inside a two-byte character, which is left out whole.
    let cut = text_of("é".repeat(DEBUG_LIMIT));
    assert_eq!(cut.len(), DEBUG_LIMIT - 1 + 2);
    assert!(cut.ends_with("é.."));

    // Once cut, the output takes nothing more, whatever goes on writing to it.
    struct WritesOn;
    impl fmt::Debug for WritesOn {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            use fmt::Write;
            let mut out = DebugOutput::new(f);
            assert!(out.write_str(&"a".repeat(DEBUG_LIMIT + 1)).is_err());
            assert!(out.write_str("b").is_err());
            out.write(Vec::new())
        }
    }
    assert_eq!(format!("{WritesOn:?}"), "a".repeat(DEBUG_LIMIT));

    // A value the machine returns that holds another twice at each of 40 levels: 2^40
    // leaves as text.
    let started = Instant::now();
    for (double, start) in [
        (double_constr(), constr(0, vec![])),
        (double_partial(), unit_term()),
    ] {
        let mut nested = start;
        for _ in 0..40 {
            nested = app(var(1), nested);
        }
        let outcome =
            program_of((1, 1, 0), app(lam(nested), double)).eval(&CostModel::unit(), ExBudget::MAX);
        let value = outcome.result.as_ref().expect("doubling evaluates");
        let text = format!("{value:?}");
        assert_eq!(text.len(), DEBUG_LIMIT + 2);
        assert!(text.ends_with(".."));
        assert_eq!(
            format!("{outcome:?}"),
            format!(
                "EvalOutcome {{ result: Ok({text}), spent: {:?}, logs: [] }}",
                outcome.spent
            )
        );

        let (CekValue::Constr { fields: held, .. } | CekValue::Builtin { args: held, .. }) = value
        else {
            panic!("expected a value that holds others");
        };
        let text = format!("{held:?}");
        assert!(text.starts_with('['));
        assert_eq!(text.len(), DEBUG_LIMIT + 2);
        assert!(text.ends_with(".."));
    }
    assert!(started.elapsed() < SHARING_TIME_BOUND);
}

#[test]
fn debug_text_of_closures_is_cut_at_the_size_limit() {
    // A body whose text alone passes the limit: one `Force(` for each of its levels.
    let mut body = unit_term();
    for _ in 0..DEBUG_LIMIT / "Force(".len() + 1 {
        body = force(body);
    }
    let closures = [
        CekValue::Delay {
            body: Arc::clone(&body),
            env: Env::empty(),
        },
        CekValue::Lambda {
            body,
            env: Env::empty(),
        },
    ];
    for closure in closures {
        let text = format!("{closure:?}");
        assert_eq!(text.len(), DEBUG_LIMIT + 2);
        assert!(text.ends_with(".."));

        // Held by another value, the closure is cut by that value's limit.
        let holder = CekValue::Constr {
            tag: 0,
            fields: vec![closure].into(),
        };
        let text = format!("{holder:?}");
        assert!(text.starts_with("Constr { tag: 0, fields: ["));
        assert_eq!(text.len(), DEBUG_LIMIT + 2);
        assert!(text.ends_with(".."));
    }
}

#[test]
fn deeply_nested_values_are_cloned_looked_up_and_discharged_on_2mib_stack() {
    const DEPTH: usize = 100_000;

    run_on_2mib_stack(|| {
        let mut value = CekValue::Constr {
            tag: 0,
            fields: CekValues::new(),
        };
        for _ in 0..DEPTH {
            value = CekValue::Constr {
                tag: 0,
                fields: vec![value].into(),
            };
        }
        let copy = value.clone();
        drop(value);
        let env = Env::empty().cons(copy);
        let looked_up = env.get(1).expect("bound").clone();
        drop(env);
        drop(looked_up);
    });

    // [(lam x [(lam y x) x]) NESTED]: `x` is looked up twice while bound to a value DEPTH
    // deep, which is then discharged.
    let twice = |nested: Arc<Term>| app(lam(app(lam(var(2)), var(1))), nested);

    run_on_2mib_stack(move || {
        let mut nested = constr(0, vec![]);
        for _ in 0..DEPTH {
            nested = constr(0, vec![nested]);
        }
        let outcome = program_of((1, 1, 0), twice(nested)).eval(&CostModel::unit(), ExBudget::MAX);
        let result = outcome.term().expect("nested constructor evaluates");
        let mut cursor = &result;
        let mut depth = 0usize;
        while let Term::Constr { tag: 0, fields } = cursor {
            let [inner] = fields.as_slice() else { break };
            depth += 1;
            cursor = inner;
        }
        assert_eq!(depth, DEPTH);
        assert_eq!(*cursor, *constr(0, vec![]));
    });

    run_on_2mib_stack(move || {
        let mut nested = unit_term();
        for _ in 0..DEPTH {
            nested = app(builtin(DefaultFunction::AddInteger), nested);
        }
        let outcome = program_of((1, 0, 0), twice(nested)).eval(&CostModel::unit(), ExBudget::MAX);
        let result = outcome
            .term()
            .expect("nested partial application evaluates");
        let mut cursor = &result;
        let mut depth = 0usize;
        while let Term::Apply { function, argument } = cursor {
            assert_eq!(**function, Term::Builtin(DefaultFunction::AddInteger));
            depth += 1;
            cursor = argument;
        }
        assert_eq!(depth, DEPTH);
        assert_eq!(*cursor, *unit_term());
    });

    // go acc = go (constr 0 acc), until the budget runs out: each round looks up a value
    // one level deeper than the last.
    run_on_2mib_stack(|| {
        let step = lam(lam(app(var(2), constr(0, vec![var(1)]))));
        let term = app(app(fix(), step), constr(0, vec![]));
        let outcome =
            program_of((1, 1, 0), term).eval(&CostModel::unit(), ExBudget::new(2_000_000, 0));
        assert_eq!(outcome.term(), Err(MachineError::OutOfBudget));
    });
}

#[test]
fn values_held_twice_at_every_level_are_dropped_on_2mib_stack() {
    const DEPTH: usize = 100_000;

    // Built directly: each level holds the one below twice, as one shared sequence.
    let wraps: [fn(CekValues) -> CekValue; 2] = [
        |fields| CekValue::Constr { tag: 0, fields },
        |args| CekValue::Builtin {
            fun: DefaultFunction::IfThenElse,
            forces: 1,
            args,
        },
    ];
    for wrap in wraps {
        run_on_2mib_stack(move || {
            let mut value = CekValue::constant(Constant::Unit);
            for _ in 0..DEPTH {
                value = wrap(vec![value.clone(), value].into());
            }
            let copy = value.clone();
            drop(value);
            drop(copy);
        });
    }

    // Built by a script: [[cN [cN double]] start] doubles `start` N * N times, which for
    // these N takes most of a transaction's budget.
    for (double, start, n) in [
        (double_constr(), constr(0, vec![]), 166),
        (double_partial(), unit_term(), 132),
    ] {
        run_on_2mib_stack(move || {
            let (costs, budget) = ledger_sized_costs();
            let doubled = |n: usize| {
                app(
                    app(church(n), app(church(n), Arc::clone(&double))),
                    Arc::clone(&start),
                )
            };

            // Returned: the outcome holds the value.
            let outcome = program_of((1, 1, 0), doubled(n)).eval(&costs, budget);
            let mut cursor = outcome
                .result
                .as_ref()
                .expect("the doubling fits the budget");
            let mut depth = 0usize;
            while let CekValue::Constr { fields: held, .. } | CekValue::Builtin { args: held, .. } =
                cursor
            {
                let [left, _] = &**held else { break };
                depth += 1;
                cursor = left;
            }
            assert_eq!(depth, n * n);
            drop(outcome);

            // Bound and never used: evaluation drops it.
            let unused = app(lam(unit_term()), doubled(n));
            let outcome = program_of((1, 1, 0), unused).eval(&costs, budget);
            assert_eq!(outcome.term(), Ok(Term::Constant(Arc::new(Constant::Unit))));

            // Twice as deep, it is still being built when the budget runs out.
            let outcome = program_of((1, 1, 0), doubled(2 * n)).eval(&costs, budget);
            assert_eq!(outcome.term(), Err(MachineError::OutOfBudget));
        });
    }
}

#[test]
fn closures_over_one_environment_at_every_level_are_dropped_on_2mib_stack() {
    const DEPTH: usize = 100_000;

    // Built directly: each level is two closures over one environment, which binds the
    // level below.
    let closures: [fn(Env) -> CekValue; 2] = [
        |env| CekValue::Delay { body: var(1), env },
        |env| CekValue::Lambda { body: var(1), env },
    ];
    for closure in closures {
        run_on_2mib_stack(move || {
            let mut value = CekValue::constant(Constant::Unit);
            for _ in 0..DEPTH {
                let env = Env::empty().cons(value);
                value = CekValue::Constr {
                    tag: 0,
                    fields: vec![closure(env.clone()), closure(env)].into(),
                };
            }
            let copy = value.clone();
            drop(value);
            drop(copy);
        });
    }

    // Built by a script: [[cN [cN (lam x (constr 0 (delay x) (delay x)))]] (constr 0)],
    // which for this N takes most of a transaction's budget.
    run_on_2mib_stack(|| {
        const N: usize = 166;
        let (costs, budget) = ledger_sized_costs();
        let double = lam(constr(0, vec![delay(var(1)), delay(var(1))]));
        let doubled = app(app(church(N), app(church(N), double)), constr(0, vec![]));

        // Returned: the outcome holds the value.
        let outcome = program_of((1, 1, 0), Arc::clone(&doubled)).eval(&costs, budget);
        let mut cursor = outcome
            .result
            .as_ref()
            .expect("the doubling fits the budget");
        let mut depth = 0usize;
        while let CekValue::Constr { fields, .. } = cursor {
            let [
                CekValue::Delay { env, .. },
                CekValue::Delay { env: other, .. },
            ] = &**fields
            else {
                break;
            };
            assert_eq!(env.id(), other.id());
            depth += 1;
            cursor = env.get(1).expect("the closure binds the level below");
        }
        assert_eq!(depth, N * N);
        drop(outcome);

        // Bound and never used: evaluation drops it.
        let unused = app(lam(unit_term()), doubled);
        let outcome = program_of((1, 1, 0), unused).eval(&costs, budget);
        assert_eq!(outcome.term(), Ok(Term::Constant(Arc::new(Constant::Unit))));
    });
}

#[test]
fn values_bound_behind_newer_bindings_at_every_level_are_dropped_on_2mib_stack() {
    const DEPTH: usize = 100_000;

    // Built directly: each level is a closure over four bindings, with the level below as
    // the oldest or the second oldest of them. The environment holds those two in the right
    // and the left child of the tree of its second node.
    for older in [0usize, 1] {
        run_on_2mib_stack(move || {
            let mut value = CekValue::constant(Constant::Unit);
            for _ in 0..DEPTH {
                let mut bindings = [(); 4].map(|()| CekValue::constant(Constant::Unit));
                bindings[older] = value;
                let env = bindings
                    .into_iter()
                    .fold(Env::empty(), |env, binding| env.cons(binding));
                value = CekValue::Lambda {
                    body: var(4 - older),
                    env,
                };
            }
            let copy = value.clone();
            drop(value);
            drop(copy);
        });
    }

    // Built by a script: [[cN [cN (lam x [(lam a [(lam b [(lam c (delay x)) ()]) ()]) ()])]]
    // (constr 0)], which for this N takes most of a transaction's budget.
    run_on_2mib_stack(|| {
        const N: usize = 100;
        let (costs, budget) = ledger_sized_costs();
        let bind = |body: Arc<Term>| app(lam(body), unit_term());
        let wrap = lam(bind(bind(bind(delay(var(4))))));
        let wrapped = app(app(church(N), app(church(N), wrap)), constr(0, vec![]));

        // Returned: the outcome holds the value.
        let outcome = program_of((1, 1, 0), Arc::clone(&wrapped)).eval(&costs, budget);
        let mut cursor = outcome
            .result
            .as_ref()
            .expect("the wrapping fits the budget");
        let mut depth = 0usize;
        while let CekValue::Delay { env, .. } = cursor {
            depth += 1;
            cursor = env.get(4).expect("the closure binds the level below");
        }
        assert_eq!(depth, N * N);
        drop(outcome);

        // Bound and never used: evaluation drops it.
        let unused = app(lam(unit_term()), wrapped);
        let outcome = program_of((1, 1, 0), unused).eval(&costs, budget);
        assert_eq!(outcome.term(), Ok(Term::Constant(Arc::new(Constant::Unit))));
    });
}

#[test]
fn values_used_twice_are_shared_instead_of_copied() {
    const LEVELS: usize = 40;
    let (costs, budget) = ledger_sized_costs();
    let started = Instant::now();

    // [(lam d [(lam v ()) [d [d ... (constr 0)]]]) (lam x (constr 0 x x))]: a value that
    // would have 2^LEVELS leaves if each use of `x` copied it.
    let chain = |levels: usize, innermost: Arc<Term>| {
        let mut nested = innermost;
        for _ in 0..levels {
            nested = app(var(1), nested);
        }
        nested
    };
    let discarded = app(
        lam(app(lam(unit_term()), chain(LEVELS, constr(0, vec![])))),
        double_constr(),
    );
    let outcome = program_of((1, 1, 0), discarded).eval(&costs, budget);
    assert_eq!(outcome.term(), Ok(Term::Constant(Arc::new(Constant::Unit))));
    // 5 steps per level, 7 around them.
    let steps = 5 * LEVELS as i64 + 7;
    assert_eq!(
        outcome.spent,
        ExBudget::new(100 + 16_000 * steps, 100 + 100 * steps)
    );

    // The same with a partial builtin application holding the value twice.
    let discarded = app(
        lam(app(lam(unit_term()), chain(LEVELS, unit_term()))),
        double_partial(),
    );
    let outcome = program_of((1, 0, 0), discarded).eval(&costs, budget);
    assert_eq!(outcome.term(), Ok(Term::Constant(Arc::new(Constant::Unit))));

    // Returned instead of discarded, each value discharges to a term that shares each
    // level. A few levels come first, so that a discharge that copies fails on them.
    for levels in [3, LEVELS] {
        let returned = app(lam(chain(levels, constr(0, vec![]))), double_constr());
        let outcome = program_of((1, 1, 0), returned).eval(&costs, budget);
        let result = outcome.term().expect("doubling evaluates");
        let mut cursor = &result;
        for level in 0..levels {
            let Term::Constr { tag: 0, fields } = cursor else {
                panic!("level {level}: expected a constructor");
            };
            let [left, right] = fields.as_slice() else {
                panic!("level {level}: expected two fields");
            };
            // The innermost level holds two empty constructors, which have nothing to share.
            assert!(
                level + 1 == levels || Arc::ptr_eq(left, right),
                "level {level} is not shared"
            );
            assert_eq!(**right, **left);
            cursor = left;
        }
        assert_eq!(*cursor, *constr(0, vec![]));

        let returned = app(lam(chain(levels, unit_term())), double_partial());
        let outcome = program_of((1, 0, 0), returned).eval(&costs, budget);
        let result = outcome.term().expect("doubling evaluates");
        let if_then_else = force(builtin(DefaultFunction::IfThenElse));
        let mut cursor = &result;
        for level in 0..levels {
            let Term::Apply { function, argument } = cursor else {
                panic!("level {level}: expected an application");
            };
            let right = argument;
            let Term::Apply { function, argument } = &**function else {
                panic!("level {level}: expected two arguments");
            };
            let left = argument;
            assert_eq!(*function, if_then_else);
            // The innermost level holds two unit constants, which have nothing to share.
            assert!(
                level + 1 == levels || Arc::ptr_eq(left, right),
                "level {level} is not shared"
            );
            assert_eq!(**right, **left);
            cursor = left;
        }
        assert_eq!(*cursor, *unit_term());
    }

    assert!(started.elapsed() < SHARING_TIME_BOUND);
}

#[test]
fn closures_captured_twice_discharge_to_shared_subterms() {
    const LEVELS: usize = 40;
    let started = Instant::now();

    // [(lam d [d [d ... (lam z z)]]) (lam x (lam y [x x]))], and the same with `delay`: the
    // result is a closure whose discharge would have 2^LEVELS nodes as a plain tree.
    for delayed in [false, true] {
        let mut nested = lam(var(1));
        for _ in 0..LEVELS {
            nested = app(var(1), nested);
        }
        let duplicate = if delayed {
            lam(delay(app(var(1), var(1))))
        } else {
            lam(lam(app(var(2), var(2))))
        };
        let outcome = program_of((1, 0, 0), app(lam(nested), duplicate))
            .eval(&CostModel::unit(), ExBudget::MAX);
        // 3 steps per level, 4 around them.
        assert_eq!(outcome.spent, ExBudget::new(3 * LEVELS as i64 + 4, 0));

        let result = outcome.term().expect("doubling closure evaluates");
        let mut cursor = &result;
        for level in 0..LEVELS {
            let body = match cursor {
                Term::Delay(body) if delayed => body,
                Term::Lambda(body) if !delayed => body,
                other => panic!("level {level}: unexpected {other:?}"),
            };
            let Term::Apply { function, argument } = &**body else {
                panic!("level {level}: expected an application");
            };
            assert!(
                Arc::ptr_eq(function, argument),
                "level {level} is not shared"
            );
            cursor = function;
        }
        assert_eq!(*cursor, Term::Lambda(var(1)));
    }

    assert!(started.elapsed() < SHARING_TIME_BOUND);
}

#[test]
fn evaluation_returns_the_value_it_holds_and_builds_no_term() {
    // go l acc = case l [(\h. \t. go t (\z. [acc [acc ... acc]])), acc], over `rounds` units
    // and with `uses` of `acc`: a chain of closures over one body, each capturing the last.
    let run = |rounds: usize, uses: usize| {
        let mut body = var(4);
        for _ in 1..uses {
            body = app(var(4), body);
        }
        let next = lam(lam(app(app(var(5), var(1)), lam(Arc::clone(&body)))));
        let go = lam(lam(lam(case(var(2), vec![next, var(1)]))));
        let units: ConstantList = (0..rounds).map(|_| Constant::Unit).collect();
        let list = Arc::new(Term::Constant(Arc::new(Constant::List(
            Arc::new(Type::Unit),
            units,
        ))));
        let term = app(app(app(fix(), go), list), lam(var(1)));
        let discharges = discharge::DISCHARGES.get();
        let outcome = program_of((1, 1, 0), term).eval(&CostModel::unit(), ExBudget::MAX);
        assert_eq!(
            discharge::DISCHARGES.get(),
            discharges,
            "evaluation built a term"
        );
        (outcome.result.expect("the walk evaluates"), body)
    };

    // Discharged, these closures are 2,000 copies of a body that uses `acc` 4,000 times. The
    // value is the last closure alone, over the program's own body.
    let (value, body) = run(2_000, 4_000);
    let CekValue::Lambda { body: held, env } = &value else {
        panic!("expected a closure, got {value:?}");
    };
    assert!(Arc::ptr_eq(held, &body));
    // Its `acc` is the closure of the round before, still a value.
    assert!(matches!(env.get(3), Some(CekValue::Lambda { .. })));

    // Asked for, the term has each closure's body with its `acc` filled in.
    let (value, _) = run(2, 2);
    let identity = lam(var(1));
    let first = lam(app(Arc::clone(&identity), identity));
    let discharges = discharge::DISCHARGES.get();
    assert_eq!(
        value.discharge(),
        Term::Lambda(app(Arc::clone(&first), first))
    );
    assert_eq!(discharge::DISCHARGES.get(), discharges + 1);
}

#[test]
fn discharge_substitutes_each_captured_variable_under_inner_binders() {
    // [[(lam a (lam b (lam c (constr 0 a b c (lam d (constr 0 a b c d)))))) 1] 2]: the result
    // closure captures `a` and `b`, used under one and under two binders.
    let inner = lam(constr(0, vec![var(4), var(3), var(2), var(1)]));
    let body = constr(0, vec![var(3), var(2), var(1), inner]);
    let term = app(app(lam(lam(lam(body))), int_term(1)), int_term(2));
    let outcome = program_of((1, 1, 0), term).eval(&CostModel::unit(), ExBudget::MAX);

    let expected = Term::Lambda(constr(
        0,
        vec![
            int_term(1),
            int_term(2),
            var(1),
            lam(constr(0, vec![int_term(1), int_term(2), var(2), var(1)])),
        ],
    ));
    assert_eq!(outcome.term(), Ok(expected));
}

#[test]
fn discharge_tells_apart_values_that_share_storage() {
    // [(lam f (constr 0 [f 1] [f 2])) (lam x (lam y x))]: two closures over one body, each
    // with its own environment.
    let term = app(
        lam(constr(
            0,
            vec![app(var(1), int_term(1)), app(var(1), int_term(2))],
        )),
        lam(lam(var(2))),
    );
    let outcome = program_of((1, 1, 0), term).eval(&CostModel::unit(), ExBudget::MAX);
    assert_eq!(
        outcome.term(),
        Ok(Term::Constr {
            tag: 0,
            fields: vec![lam(int_term(1)), lam(int_term(2))],
        })
    );

    // [(lam x (constr 0 (lam y x) (lam y y))) 1], and the same with `delay`: two closures
    // over one environment, each with its own body.
    for (term, expected) in [
        (
            constr(0, vec![lam(var(2)), lam(var(1))]),
            vec![lam(int_term(1)), lam(var(1))],
        ),
        (
            constr(0, vec![delay(var(1)), delay(constr(1, vec![var(1)]))]),
            vec![delay(int_term(1)), delay(constr(1, vec![int_term(1)]))],
        ),
    ] {
        let outcome = program_of((1, 1, 0), app(lam(term), int_term(1)))
            .eval(&CostModel::unit(), ExBudget::MAX);
        assert_eq!(
            outcome.term(),
            Ok(Term::Constr {
                tag: 0,
                fields: expected,
            })
        );
    }

    // Values built over the same fields, arguments, body and environment that differ only
    // in tag, function, forces or kind.
    let shared: CekValues = vec![CekValue::constant(int_constant(5))].into();
    let env = Env::empty()
        .cons(CekValue::constant(int_constant(6)))
        .cons(CekValue::constant(int_constant(7)));
    let body = var(2);
    let fields: CekValues = vec![
        CekValue::Constr {
            tag: 1,
            fields: shared.clone(),
        },
        CekValue::Constr {
            tag: 2,
            fields: shared.clone(),
        },
        CekValue::Builtin {
            fun: DefaultFunction::AddInteger,
            forces: 0,
            args: shared.clone(),
        },
        CekValue::Builtin {
            fun: DefaultFunction::SubtractInteger,
            forces: 0,
            args: shared.clone(),
        },
        CekValue::Builtin {
            fun: DefaultFunction::IfThenElse,
            forces: 0,
            args: shared.clone(),
        },
        CekValue::Builtin {
            fun: DefaultFunction::IfThenElse,
            forces: 1,
            args: shared,
        },
        CekValue::Lambda {
            body: Arc::clone(&body),
            env: env.clone(),
        },
        CekValue::Delay { body, env },
    ]
    .into();
    let five = int_term(5);
    let applied = |function: Arc<Term>| app(function, Arc::clone(&five));
    assert_eq!(
        CekValue::Constr { tag: 0, fields }.discharge(),
        Term::Constr {
            tag: 0,
            fields: vec![
                constr(1, vec![Arc::clone(&five)]),
                constr(2, vec![Arc::clone(&five)]),
                applied(builtin(DefaultFunction::AddInteger)),
                applied(builtin(DefaultFunction::SubtractInteger)),
                applied(builtin(DefaultFunction::IfThenElse)),
                applied(force(builtin(DefaultFunction::IfThenElse))),
                lam(int_term(7)),
                delay(int_term(6)),
            ],
        }
    );
}

#[test]
fn case_applies_constructor_fields_in_declaration_order() {
    // case (constr 1 10 20 30) [error, (lam a (lam b (lam c <one of them>)))]
    for (picked, expected) in [(3usize, 10i64), (2, 20), (1, 30)] {
        let scrutinee = constr(1, vec![int_term(10), int_term(20), int_term(30)]);
        let branches = vec![Arc::new(Term::Error), lam(lam(lam(var(picked))))];
        let outcome = program_of((1, 1, 0), case(scrutinee, branches))
            .eval(&CostModel::unit(), ExBudget::MAX);
        assert_eq!(
            outcome.term(),
            Ok(Term::Constant(Arc::new(int_constant(expected)))),
            "variable {picked}"
        );
    }
}

#[test]
fn case_on_a_constructor_holds_its_fields_in_one_frame() {
    let (costs, _) = ledger_sized_costs();
    // The outcome, and the most frames the machine's stack held.
    let eval = |term: Arc<Term>, budget: ExBudget| {
        PEAK_FRAMES.set(0);
        let outcome = program_of((1, 1, 0), term).eval(&costs, budget);
        (outcome, PEAK_FRAMES.get())
    };

    // case (constr 0 () .. ()) [(lam .. (lam ()))]
    for fields in [1usize, 2, 1_000] {
        let mut branch = unit_term();
        for _ in 0..fields {
            branch = lam(branch);
        }
        let term = case(constr(0, vec![unit_term(); fields]), vec![branch]);
        let (outcome, peak) = eval(term, ExBudget::MAX);
        assert_eq!(outcome.term(), Ok(Term::Constant(Arc::new(Constant::Unit))));
        // The `case` with the `constr` under it, and after them the fields alone.
        assert_eq!(peak, 2, "{fields} fields");
    }

    // [(lam x [(lam s [s s]) (lam s (case x [[s s]]))]) (constr 0 () .. ())] never returns:
    // each round takes five steps and leaves the fields of `x` waiting for their branch.
    let round = || app(var(1), var(1));
    let term = app(
        lam(app(lam(round()), lam(case(var(2), vec![round()])))),
        constr(0, vec![unit_term(); 1_000]),
    );
    let step = costs.machine.case;
    let (outcome, peak) = eval(term, step.saturating_mul(5_000));
    assert_eq!(outcome.term(), Err(MachineError::OutOfBudget));
    let rounds = usize::try_from(outcome.spent.mem / step.mem / 5).unwrap();
    // One frame for each round, and the one of the `case` being evaluated.
    assert!(peak <= rounds + 1, "{peak} frames in {rounds} rounds");
}

#[test]
fn case_shares_the_fields_it_is_still_to_pass_with_the_constructor_value() {
    // Logs how many references there are to the storage of its argument's fields.
    fn count_field_references(
        ctx: &mut BuiltinContext<'_>,
        args: Vec<CekValue>,
    ) -> Result<CekValue, MachineError> {
        let CekValue::Constr { fields, .. } = &args[0] else {
            return Err(MachineError::UnliftingError("expected constr".into()));
        };
        let references = fields.0.as_ref().map_or(0, Arc::strong_count);
        ctx.log(references.to_string());
        // (lam a (lam b ())), for the fields still to pass.
        Ok(CekValue::Lambda {
            body: lam(unit_term()),
            env: Env::empty(),
        })
    }

    let mut table = BUILTIN_TABLE;
    table[DefaultFunction::Sha2_256.tag() as usize] = count_field_references;

    // [(lam x <body>) (constr 0 () .. ())], returning what the builtin logged.
    let references = |fields: usize, body: Arc<Term>| {
        let term = app(lam(body), constr(0, vec![unit_term(); fields]));
        let outcome = eval_with_config(
            &program_of((1, 1, 0), term),
            &CostModel::unit(),
            ExBudget::MAX,
            DEFAULT_SLIPPAGE,
            &table,
        );
        assert!(outcome.result.is_ok(), "{:?}", outcome.result);
        outcome.logs
    };
    let probe = || app(builtin(DefaultFunction::Sha2_256), var(1));

    // [(builtin sha2_256) x]: the binding of `x` is gone, and the argument is the only one.
    assert_eq!(references(2, probe()), ["1"]);
    // (case x [[(builtin sha2_256) x]]): the branch is computed while the fields of `x` wait
    // to be passed to it, and they wait in the storage the value has.
    assert_eq!(references(2, case(var(1), vec![probe()])), ["2"]);

    // (case x [(lam a .. [(builtin sha2_256) x])]): the builtin is called once the branch has
    // been passed that many of the three fields of `x`.
    let probe_after = |passed: usize| {
        let mut branch = app(builtin(DefaultFunction::Sha2_256), var(passed + 1));
        for _ in 0..passed {
            branch = lam(branch);
        }
        case(var(1), vec![branch])
    };
    // The fields still to pass wait in the storage the value has.
    assert_eq!(references(3, probe_after(1)), ["2"]);
    assert_eq!(references(3, probe_after(2)), ["2"]);
    // After the last one nothing waits.
    assert_eq!(references(3, probe_after(3)), ["1"]);
}

#[test]
fn case_on_a_list_passes_its_head_and_its_tail() {
    let costs = CostModel::unit();
    let integers = Arc::new(Type::Integer);
    let items: ConstantList = vec![int_constant(1), int_constant(2), int_constant(3)].into();
    let list = Arc::new(Term::Constant(Arc::new(Constant::List(
        Arc::clone(&integers),
        items.clone(),
    ))));
    let eval = |term: Arc<Term>| {
        program_of((1, 1, 0), term)
            .eval(&costs, ExBudget::MAX)
            .term()
    };

    let take_head = lam(lam(var(2)));
    let take_tail = lam(lam(var(1)));
    for branches in [
        vec![Arc::clone(&take_head)],
        vec![Arc::clone(&take_head), unit_term()],
    ] {
        assert_eq!(
            eval(case(Arc::clone(&list), branches)),
            Ok(Term::Constant(Arc::new(int_constant(1))))
        );
    }

    // The head is the list's own first element, not a copy of it.
    let outcome = program_of(
        (1, 1, 0),
        case(Arc::clone(&list), vec![Arc::clone(&take_head)]),
    )
    .eval(&costs, ExBudget::MAX);
    let Ok(CekValue::Constant(head)) = &outcome.result else {
        panic!("expected a constant, got {:?}", outcome.result);
    };
    assert!(Arc::ptr_eq(head, items.first().unwrap()));

    let tail = eval(case(
        Arc::clone(&list),
        vec![Arc::clone(&take_tail), unit_term()],
    ))
    .expect("tail of a non-empty list");
    let Term::Constant(tail) = &tail else {
        panic!("expected a constant, got {tail:?}");
    };
    let Constant::List(tail_ty, tail_items) = tail.as_ref() else {
        panic!("expected a list, got {tail:?}");
    };
    assert_eq!(**tail_ty, Type::Integer);
    assert_eq!(*tail_items, vec![int_constant(2), int_constant(3)].into());
    // The tail is the list's own second cell, not a copy of it.
    let (_, expected_tail) = items.split_first().unwrap();
    assert!(Arc::ptr_eq(
        tail_items.first().unwrap(),
        expected_tail.first().unwrap()
    ));

    // The tail of a one-element list is the empty list of the same type.
    let single = Arc::new(Term::Constant(Arc::new(Constant::List(
        Arc::clone(&integers),
        vec![int_constant(7)].into(),
    ))));
    assert_eq!(
        eval(case(single, vec![Arc::clone(&take_tail)])),
        Ok(Term::Constant(Arc::new(Constant::List(
            Arc::clone(&integers),
            ConstantList::new()
        ))))
    );

    // An empty list takes the second branch, and fails when there is none.
    let empty = Arc::new(Term::Constant(Arc::new(Constant::List(
        integers,
        ConstantList::new(),
    ))));
    assert_eq!(
        eval(case(
            Arc::clone(&empty),
            vec![Arc::clone(&take_tail), int_term(5)]
        )),
        Ok(Term::Constant(Arc::new(int_constant(5))))
    );
    assert!(matches!(
        eval(case(Arc::clone(&empty), vec![Arc::clone(&take_tail)])),
        Err(MachineError::CaseBuiltinError(_))
    ));
    assert!(matches!(
        eval(case(empty, vec![take_head, take_tail, unit_term()])),
        Err(MachineError::CaseBuiltinError(_))
    ));
}

#[test]
fn case_on_a_pair_passes_its_two_parts() {
    let costs = CostModel::unit();
    let parts = [Arc::new(int_constant(1)), Arc::new(Constant::Bool(true))];
    let pair = Arc::new(Term::Constant(Arc::new(Constant::Pair(
        Arc::clone(&parts[0]),
        Arc::clone(&parts[1]),
    ))));

    // case (con (pair integer bool) (1, True)) [(lam a (lam b <one of them>))]
    for (picked, part) in [(2usize, &parts[0]), (1, &parts[1])] {
        let branches = vec![lam(lam(var(picked)))];
        let outcome =
            program_of((1, 1, 0), case(Arc::clone(&pair), branches)).eval(&costs, ExBudget::MAX);
        let Ok(CekValue::Constant(received)) = &outcome.result else {
            panic!(
                "variable {picked}: expected a constant, got {:?}",
                outcome.result
            );
        };
        // The part itself, not a copy of it.
        assert!(Arc::ptr_eq(received, part), "variable {picked}");
    }

    // A pair has one constructor, so a second branch is an error.
    let outcome = program_of((1, 1, 0), case(pair, vec![lam(lam(var(1))), unit_term()]))
        .eval(&costs, ExBudget::MAX);
    assert!(matches!(
        outcome.result,
        Err(MachineError::CaseBuiltinError(_))
    ));
}

#[test]
fn walking_a_long_list_with_case_does_not_copy_it_at_each_step() {
    const LEN: usize = 128_000;
    let started = Instant::now();

    // fix (\self. \l. case l [(\h. \t. self t), ()]) applied to LEN units.
    let items: ConstantList = (0..LEN).map(|_| Constant::Unit).collect();
    let list = Arc::new(Term::Constant(Arc::new(Constant::List(
        Arc::new(Type::Unit),
        items,
    ))));
    let walk = lam(lam(case(
        var(1),
        vec![lam(lam(app(var(4), var(1)))), unit_term()],
    )));
    let term = app(app(fix(), walk), list);

    let whole = program_of((1, 1, 0), Arc::clone(&term)).eval(&CostModel::unit(), ExBudget::MAX);
    assert_eq!(whole.term(), Ok(Term::Constant(Arc::new(Constant::Unit))));

    // Under ledger-sized costs the walk runs out of budget part of the way through.
    let (costs, budget) = ledger_sized_costs();
    let bounded = program_of((1, 1, 0), term).eval(&costs, budget);
    assert_eq!(bounded.term(), Err(MachineError::OutOfBudget));

    assert!(started.elapsed() < SHARING_TIME_BOUND);
}

#[test]
fn a_builtin_charge_is_checked_on_both_counters_as_soon_as_it_is_made() {
    // Charges its integer argument: as memory when positive, as CPU when negative.
    fn charge(
        ctx: &mut BuiltinContext<'_>,
        mut args: Vec<CekValue>,
    ) -> Result<CekValue, MachineError> {
        let amount = match args[0].as_constant() {
            Some(Constant::Integer(n)) => i64::try_from(n).expect("small integer"),
            _ => return Err(MachineError::UnliftingError("expected integer".into())),
        };
        ctx.spend(if amount >= 0 {
            ExBudget::new(0, amount)
        } else {
            ExBudget::new(-amount, 0)
        })?;
        Ok(args.swap_remove(0))
    }

    let mut table = BUILTIN_TABLE;
    table[DefaultFunction::Sha2_256.tag() as usize] = charge;
    let costs = CostModel::unit();
    // The charge is the last thing the program does: 3 steps of 1 CPU, then the builtin.
    let charging = |amount: i64| {
        program_of(
            (1, 0, 0),
            app(builtin(DefaultFunction::Sha2_256), int_term(amount)),
        )
    };

    for slippage in [1, DEFAULT_SLIPPAGE] {
        let eval = |amount: i64, budget: ExBudget| {
            eval_with_config(&charging(amount), &costs, budget, slippage, &table)
        };

        // Landing exactly on zero is within budget, for either counter.
        let exact_mem = eval(10, ExBudget::new(1_000, 10));
        assert_eq!(
            exact_mem.term(),
            Ok(Term::Constant(Arc::new(int_constant(10)))),
            "slippage {slippage}"
        );
        assert_eq!(exact_mem.spent, ExBudget::new(3, 10));
        let exact_cpu = eval(-7, ExBudget::new(10, 0));
        assert_eq!(
            exact_cpu.term(),
            Ok(Term::Constant(Arc::new(int_constant(-7)))),
            "slippage {slippage}"
        );
        assert_eq!(exact_cpu.spent, ExBudget::new(10, 0));

        // One unit past either counter fails, though the other has plenty left.
        assert_eq!(
            eval(11, ExBudget::new(1_000, 10)).term(),
            Err(MachineError::OutOfBudget),
            "slippage {slippage}"
        );
        assert_eq!(
            eval(-8, ExBudget::new(10, 1_000)).term(),
            Err(MachineError::OutOfBudget),
            "slippage {slippage}"
        );
    }
}

#[test]
fn from_named_params_starts_under_the_semantics_of_its_costing_shapes() {
    for (variant, semantics) in [
        (CostModelVariant::A, SemanticsVariant::A),
        (CostModelVariant::B, SemanticsVariant::B),
        (CostModelVariant::C, SemanticsVariant::C),
        (CostModelVariant::D, SemanticsVariant::D),
        (CostModelVariant::E, SemanticsVariant::E),
    ] {
        let model = CostModel::from_named_params(variant, []).expect("no parameters");
        assert_eq!(model.semantics, semantics);
        assert_eq!(model.semantics.cost_model_variant(), variant);
        assert_eq!(
            model.with_semantics(SemanticsVariant::G).semantics,
            SemanticsVariant::G
        );
    }
    assert_eq!(CostModel::unit().semantics, SemanticsVariant::G);
    assert_eq!(
        CostModel::new(MachineCosts::unit(), BuiltinCosts::unit()).semantics,
        SemanticsVariant::default()
    );
}

#[test]
fn calling_builtin_without_cost_fails_without_invoking_implementation() {
    use crate::uplc::cost::params;
    use crate::uplc::{Language, ProtocolVersion};

    fn should_not_run(
        ctx: &mut BuiltinContext<'_>,
        _args: Vec<CekValue>,
    ) -> Result<CekValue, MachineError> {
        ctx.log("ran");
        Ok(CekValue::constant(Constant::Integer(IBig::from(99))))
    }

    let mut table = BUILTIN_TABLE;
    table[DefaultFunction::AddInteger.tag() as usize] = should_not_run;
    table[DefaultFunction::SerialiseData.tag() as usize] = should_not_run;

    // 166-element V1 array covers batch 1 (including addInteger and original 8 machine costs)
    // but omits serialiseData (starts at index 166) and cekConstrCost/cekCaseCost.
    let v1_short = &params::MAINNET_EPOCH_661_V1[..166];
    let costs = CostModel::from_ledger(Language::V1, ProtocolVersion::new(11, 0), v1_short)
        .expect("short V1 array accepted");

    let budget = ExBudget::new(10_000_000_000, 14_000_000);

    // Partial application of an uncosted builtin does not fail.
    let partial_uncosted = program_of((1, 0, 0), builtin(DefaultFunction::SerialiseData));
    assert!(
        eval_with_config(&partial_uncosted, &costs, budget, DEFAULT_SLIPPAGE, &table)
            .result
            .is_ok()
    );

    // Saturating an uncosted builtin fails with MissingBuiltinCost before running it.
    let call_uncosted = program_of(
        (1, 0, 0),
        app(builtin(DefaultFunction::SerialiseData), int_term(0)),
    );
    let outcome = eval_with_config(&call_uncosted, &costs, budget, DEFAULT_SLIPPAGE, &table);
    assert_eq!(
        outcome.result.unwrap_err(),
        MachineError::MissingBuiltinCost(DefaultFunction::SerialiseData)
    );
    assert!(outcome.logs.is_empty());

    // Even with the default unimplemented table, a missing cost reports MissingBuiltinCost.
    let default_outcome = call_uncosted.eval(&costs, budget);
    assert_eq!(
        default_outcome.result.unwrap_err(),
        MachineError::MissingBuiltinCost(DefaultFunction::SerialiseData)
    );

    // A costed builtin (addInteger) still runs normally.
    let call_costed = program_of(
        (1, 0, 0),
        app(
            app(builtin(DefaultFunction::AddInteger), int_term(1)),
            int_term(2),
        ),
    );
    let ok = eval_with_config(&call_costed, &costs, budget, DEFAULT_SLIPPAGE, &table);
    assert!(ok.result.is_ok());
    assert_eq!(ok.logs, vec!["ran".to_owned()]);

    // Omitted cekConstrCost defaults to i64::MAX, so evaluating `constr` runs out of budget.
    let use_constr = program_of((1, 1, 0), constr(0, vec![]));
    let oob = eval_with_config(&use_constr, &costs, budget, DEFAULT_SLIPPAGE, &table);
    assert_eq!(oob.result.unwrap_err(), MachineError::OutOfBudget);

    // A plain term without `constr`/`case` succeeds with the provided machine costs.
    let plain = program_of((1, 0, 0), int_term(7));
    let plain_ok = eval_with_config(&plain, &costs, budget, DEFAULT_SLIPPAGE, &table);
    assert_eq!(
        plain_ok.term(),
        Ok(Term::Constant(Arc::new(int_constant(7))))
    );
    assert_eq!(plain_ok.spent, ExBudget::new(16_100, 200));
}

#[test]
fn case_on_constants_inside_owned_lambda_and_delay_selects_directly() {
    let costs = CostModel::unit();

    // Wraps a `case` body so it executes under `TermRef::Owned`, via lambda application
    // or forced delay.
    let in_owned_lambda = |scrutinee: Arc<Term>, branches: Vec<Arc<Term>>| {
        program_of((1, 1, 0), app(lam(case(var(1), branches)), scrutinee))
    };
    let in_owned_delay = |scrutinee: Arc<Term>, branches: Vec<Arc<Term>>| {
        program_of((1, 1, 0), force(delay(case(scrutinee, branches))))
    };

    // Integer case with many distinct `Arc<Term>` branches.
    const BRANCH_COUNT: usize = 2_048;
    let int_branches: Vec<Arc<Term>> = (0..BRANCH_COUNT).map(|i| int_term(i as i64)).collect();
    for idx in [0usize, 1_024, BRANCH_COUNT - 1] {
        let expected = Ok(Term::Constant(Arc::new(int_constant(idx as i64))));
        assert_eq!(
            in_owned_lambda(int_term(idx as i64), int_branches.clone())
                .eval(&costs, ExBudget::MAX)
                .term(),
            expected,
            "owned lambda integer index {idx}"
        );
        assert_eq!(
            in_owned_delay(int_term(idx as i64), int_branches.clone())
                .eval(&costs, ExBudget::MAX)
                .term(),
            expected,
            "owned delay integer index {idx}"
        );
    }
    for bad in [-1i64, BRANCH_COUNT as i64] {
        assert!(matches!(
            in_owned_lambda(int_term(bad), int_branches.clone())
                .eval(&costs, ExBudget::MAX)
                .result,
            Err(MachineError::CaseBuiltinError(_))
        ));
        assert!(matches!(
            in_owned_delay(int_term(bad), int_branches.clone())
                .eval(&costs, ExBudget::MAX)
                .result,
            Err(MachineError::CaseBuiltinError(_))
        ));
    }

    // Repeated application of an owned lambda selecting the last distinct branch.
    const ITERS: i64 = 1_000;
    let last_idx = (BRANCH_COUNT - 1) as i64;
    let switch = lam(case(var(1), int_branches));
    // let switch = \x. case x [0, ..., 2047]
    // in fix (\self. \n. \acc.
    //   case (equalsInteger n 0)
    //     [self (subtractInteger n 1) (addInteger acc (switch 2047)), acc]) 1000 0
    let loop_body = lam(lam(lam(case(
        app(
            app(builtin(DefaultFunction::EqualsInteger), var(2)),
            int_term(0),
        ),
        vec![
            app(
                app(
                    var(3),
                    app(
                        app(builtin(DefaultFunction::SubtractInteger), var(2)),
                        int_term(1),
                    ),
                ),
                app(
                    app(builtin(DefaultFunction::AddInteger), var(1)),
                    app(var(4), int_term(last_idx)),
                ),
            ),
            var(1),
        ],
    ))));
    let repeated = program_of(
        (1, 1, 0),
        app(
            lam(app(
                app(app(fix(), loop_body), int_term(ITERS)),
                int_term(0),
            )),
            switch,
        ),
    );
    let started = Instant::now();
    assert_eq!(
        repeated.eval(&costs, ExBudget::MAX).term(),
        Ok(Term::Constant(Arc::new(int_constant(ITERS * last_idx))))
    );
    assert!(started.elapsed() < SHARING_TIME_BOUND);

    // Unit (1 branch).
    assert_eq!(
        in_owned_lambda(unit_term(), vec![int_term(42)])
            .eval(&costs, ExBudget::MAX)
            .term(),
        Ok(Term::Constant(Arc::new(int_constant(42))))
    );
    assert_eq!(
        in_owned_delay(unit_term(), vec![int_term(42)])
            .eval(&costs, ExBudget::MAX)
            .term(),
        Ok(Term::Constant(Arc::new(int_constant(42))))
    );

    // Bool (2 branches).
    for (b, expected) in [(false, 10i64), (true, 20)] {
        let branches = vec![int_term(10), int_term(20)];
        let ok = Ok(Term::Constant(Arc::new(int_constant(expected))));
        assert_eq!(
            in_owned_lambda(bool_term(b), branches.clone())
                .eval(&costs, ExBudget::MAX)
                .term(),
            ok
        );
        assert_eq!(
            in_owned_delay(bool_term(b), branches)
                .eval(&costs, ExBudget::MAX)
                .term(),
            ok
        );
    }

    // List: non-empty preserves head/tail argument ordering and `Arc::ptr_eq` sharing;
    // empty selects the second branch.
    let integers = Arc::new(Type::Integer);
    let list_items: ConstantList =
        vec![int_constant(11), int_constant(22), int_constant(33)].into();
    let non_empty_list = Arc::new(Term::Constant(Arc::new(Constant::List(
        Arc::clone(&integers),
        list_items.clone(),
    ))));
    let empty_list = Arc::new(Term::Constant(Arc::new(Constant::List(
        Arc::clone(&integers),
        ConstantList::new(),
    ))));
    let take_head = lam(lam(var(2)));
    let take_tail = lam(lam(var(1)));
    let (_, expected_tail) = list_items.split_first().unwrap();
    for owned_list in [
        in_owned_lambda(
            Arc::clone(&non_empty_list),
            vec![Arc::clone(&take_head), int_term(0)],
        ),
        in_owned_delay(
            Arc::clone(&non_empty_list),
            vec![Arc::clone(&take_head), int_term(0)],
        ),
    ] {
        let outcome = owned_list.eval(&costs, ExBudget::MAX);
        let Ok(CekValue::Constant(head)) = &outcome.result else {
            panic!("expected constant head, got {:?}", outcome.result);
        };
        assert!(Arc::ptr_eq(head, list_items.first().unwrap()));
    }
    for owned_list in [
        in_owned_lambda(
            Arc::clone(&non_empty_list),
            vec![Arc::clone(&take_tail), int_term(0)],
        ),
        in_owned_delay(
            Arc::clone(&non_empty_list),
            vec![Arc::clone(&take_tail), int_term(0)],
        ),
    ] {
        let outcome = owned_list.eval(&costs, ExBudget::MAX);
        let Ok(CekValue::Constant(tail)) = &outcome.result else {
            panic!("expected constant tail, got {:?}", outcome.result);
        };
        let Constant::List(ty, items) = tail.as_ref() else {
            panic!("expected list tail, got {tail:?}");
        };
        assert_eq!(**ty, Type::Integer);
        assert_eq!(*items, expected_tail.clone());
        assert!(Arc::ptr_eq(
            items.first().unwrap(),
            expected_tail.first().unwrap()
        ));
    }
    for owned_empty in [
        in_owned_lambda(Arc::clone(&empty_list), vec![take_tail, int_term(99)]),
        in_owned_delay(empty_list, vec![take_head, int_term(99)]),
    ] {
        assert_eq!(
            owned_empty.eval(&costs, ExBudget::MAX).term(),
            Ok(Term::Constant(Arc::new(int_constant(99))))
        );
    }

    // Pair: preserves first/second argument ordering and `Arc::ptr_eq` sharing.
    let pair_parts = [Arc::new(int_constant(7)), Arc::new(Constant::Bool(false))];
    let pair = Arc::new(Term::Constant(Arc::new(Constant::Pair(
        Arc::clone(&pair_parts[0]),
        Arc::clone(&pair_parts[1]),
    ))));
    for (picked, expected_part) in [(2usize, &pair_parts[0]), (1, &pair_parts[1])] {
        let branches = vec![lam(lam(var(picked)))];
        for owned_pair in [
            in_owned_lambda(Arc::clone(&pair), branches.clone()),
            in_owned_delay(Arc::clone(&pair), branches),
        ] {
            let outcome = owned_pair.eval(&costs, ExBudget::MAX);
            let Ok(CekValue::Constant(received)) = &outcome.result else {
                panic!("expected constant pair part, got {:?}", outcome.result);
            };
            assert!(Arc::ptr_eq(received, expected_part));
        }
    }

    // Data::Constr at PLC (1, 2, 0): selects tag branch and passes fields list.
    let fields_data = vec![Data::integer(5), Data::integer(6)];
    let data_scrut = Arc::new(Term::Constant(Arc::new(Constant::Data(Data::constr(
        2,
        fields_data.clone(),
    )))));
    let data_branches = vec![int_term(0), int_term(1), lam(var(1))];
    let expected_fields = Term::Constant(Arc::new(Constant::List(
        Type::data_arc(),
        fields_data.into_iter().map(Constant::Data).collect(),
    )));
    for owned_data in [
        prog(
            (1, 2, 0),
            Arc::try_unwrap(app(
                lam(case(var(1), data_branches.clone())),
                Arc::clone(&data_scrut),
            ))
            .unwrap(),
        ),
        prog(
            (1, 2, 0),
            Arc::try_unwrap(force(delay(case(data_scrut, data_branches)))).unwrap(),
        ),
    ] {
        assert_eq!(
            owned_data.eval(&costs, ExBudget::MAX).term(),
            Ok(expected_fields.clone())
        );
    }

    // Exact CEK step charging for owned lambda and owned delay constant-case paths.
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
    let non_uniform = CostModel::new(machine_costs, BuiltinCosts::unit());

    let lam_prog = in_owned_lambda(int_term(2), vec![int_term(10), int_term(20), int_term(30)]);
    let expected_lam_spent = ExBudget::ZERO
        .saturating_add(machine_costs.startup)
        .saturating_add(machine_costs.apply)
        .saturating_add(machine_costs.lam)
        .saturating_add(machine_costs.constant)
        .saturating_add(machine_costs.case)
        .saturating_add(machine_costs.var)
        .saturating_add(machine_costs.constant);
    for slippage in [1, DEFAULT_SLIPPAGE] {
        let out = eval_with_config(
            &lam_prog,
            &non_uniform,
            ExBudget::MAX,
            slippage,
            &BUILTIN_TABLE,
        );
        assert_eq!(out.term(), Ok(Term::Constant(Arc::new(int_constant(30)))));
        assert_eq!(out.spent, expected_lam_spent, "lambda slippage {slippage}");
    }

    let delay_prog = in_owned_delay(bool_term(true), vec![int_term(10), int_term(20)]);
    let expected_delay_spent = ExBudget::ZERO
        .saturating_add(machine_costs.startup)
        .saturating_add(machine_costs.force)
        .saturating_add(machine_costs.delay)
        .saturating_add(machine_costs.case)
        .saturating_add(machine_costs.constant)
        .saturating_add(machine_costs.constant);
    for slippage in [1, DEFAULT_SLIPPAGE] {
        let out = eval_with_config(
            &delay_prog,
            &non_uniform,
            ExBudget::MAX,
            slippage,
            &BUILTIN_TABLE,
        );
        assert_eq!(out.term(), Ok(Term::Constant(Arc::new(int_constant(20)))));
        assert_eq!(out.spent, expected_delay_spent, "delay slippage {slippage}");
    }
}
