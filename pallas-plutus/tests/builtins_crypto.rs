mod common;

use std::sync::Arc;

use dashu_int::IBig;
use pallas_crypto::hash::{Hasher, digest};
use pallas_plutus::uplc::cost::function::{CostingFun, ModelOneArgument, ModelThreeArguments};
use pallas_plutus::uplc::cost::size::bytestring_size;
use pallas_plutus::uplc::cost::{BuiltinCostingFun, CostModelVariant};
use pallas_plutus::uplc::flat::decode_program_unrestricted;
use pallas_plutus::uplc::{
    BuiltinCosts, Constant, CostModel, DefaultFunction, EvalOutcome, ExBudget, MachineCosts,
    MachineError, Program, SemanticsVariant, Term,
};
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

const HASH_BUILTINS: [(DefaultFunction, usize); 6] = [
    (DefaultFunction::Sha2_256, 32),
    (DefaultFunction::Sha3_256, 32),
    (DefaultFunction::Blake2b224, 28),
    (DefaultFunction::Blake2b256, 32),
    (DefaultFunction::Keccak256, 32),
    (DefaultFunction::Ripemd160, 20),
];

const SIG_BUILTINS: [DefaultFunction; 3] = [
    DefaultFunction::VerifyEd25519Signature,
    DefaultFunction::VerifyEcdsaSecp256k1Signature,
    DefaultFunction::VerifySchnorrSecp256k1Signature,
];

fn app(function: Arc<Term>, argument: Arc<Term>) -> Arc<Term> {
    Arc::new(Term::Apply { function, argument })
}

fn bs_term(bytes: Vec<u8>) -> Arc<Term> {
    Arc::new(Term::Constant(Arc::new(Constant::ByteString(bytes))))
}

fn eval_hash_term(costs: &CostModel, fun: DefaultFunction, input: Vec<u8>) -> EvalOutcome {
    let term = app(Arc::new(Term::Builtin(fun)), bs_term(input));
    let program = Program {
        version: (1, 1, 0),
        term: Arc::unwrap_or_clone(term),
    };
    program.eval(costs, ExBudget::MAX)
}

fn eval_sig_term(
    costs: &CostModel,
    fun: DefaultFunction,
    pk: Vec<u8>,
    msg: Vec<u8>,
    sig: Vec<u8>,
) -> EvalOutcome {
    eval_sig_args(
        costs,
        ExBudget::MAX,
        fun,
        bs_term(pk),
        bs_term(msg),
        bs_term(sig),
    )
}

fn eval_sig_args(
    costs: &CostModel,
    budget: ExBudget,
    fun: DefaultFunction,
    pk: Arc<Term>,
    msg: Arc<Term>,
    sig: Arc<Term>,
) -> EvalOutcome {
    let term = app(app(app(Arc::new(Term::Builtin(fun)), pk), msg), sig);
    let program = Program {
        version: (1, 1, 0),
        term: Arc::unwrap_or_clone(term),
    };
    program.eval(costs, budget)
}

fn expected_hash(fun: DefaultFunction, input: &[u8]) -> Vec<u8> {
    match fun {
        DefaultFunction::Sha2_256 => digest::sha2_256(input).to_vec(),
        DefaultFunction::Sha3_256 => digest::sha3_256(input).to_vec(),
        DefaultFunction::Blake2b224 => Hasher::<224>::hash(input).to_vec(),
        DefaultFunction::Blake2b256 => Hasher::<256>::hash(input).to_vec(),
        DefaultFunction::Keccak256 => digest::keccak_256(input).to_vec(),
        DefaultFunction::Ripemd160 => digest::ripemd_160(input).to_vec(),
        other => unreachable!("not a hash builtin: {other}"),
    }
}

fn sentinel_cost_model(semantics: SemanticsVariant, builtin_budget: ExBudget) -> CostModel {
    let mut builtins = BuiltinCosts::empty();
    for (fun, _) in HASH_BUILTINS {
        builtins
            .set(
                fun,
                Some(BuiltinCostingFun::One(CostingFun::new(
                    ModelOneArgument::ConstantCost(builtin_budget.cpu),
                    ModelOneArgument::ConstantCost(builtin_budget.mem),
                ))),
            )
            .unwrap();
    }
    for fun in SIG_BUILTINS {
        builtins
            .set(
                fun,
                Some(BuiltinCostingFun::Three(CostingFun::new(
                    ModelThreeArguments::ConstantCost(builtin_budget.cpu),
                    ModelThreeArguments::ConstantCost(builtin_budget.mem),
                ))),
            )
            .unwrap();
    }
    CostModel::new(MachineCosts::unit(), builtins).with_semantics(semantics)
}

fn assert_is_bool_or_builtin_failure(fun: DefaultFunction, outcome: &EvalOutcome) {
    match &outcome.result {
        Ok(val) => assert!(
            matches!(val.as_constant(), Some(Constant::Bool(_))),
            "{fun} returned non-bool value: {val:?}"
        ),
        Err(MachineError::BuiltinFailure { builtin, .. }) => {
            assert_eq!(*builtin, fun);
        }
        Err(other) => panic!("{fun} returned unexpected error: {other:?}"),
    }
}

proptest! {
    #[test]
    fn hash_builtins_never_panic_and_match_pallas_crypto(input in prop::collection::vec(any::<u8>(), 0..512)) {
        let costs = CostModel::unit();
        for (fun, expected_len) in HASH_BUILTINS {
            let outcome = eval_hash_term(&costs, fun, input.clone());
            let val = outcome.result.expect("hash builtin must succeed on valid bytestring");
            match val.as_constant() {
                Some(Constant::ByteString(out)) => {
                    prop_assert_eq!(out.len(), expected_len);
                    prop_assert_eq!(out, &expected_hash(fun, &input));
                }
                other => return Err(TestCaseError::fail(format!("{fun} returned {other:?}"))),
            }
        }
    }

    #[test]
    fn signature_builtins_never_panic_on_arbitrary_bytestrings(
        pk in prop::collection::vec(any::<u8>(), 0..96),
        msg in prop::collection::vec(any::<u8>(), 0..128),
        sig in prop::collection::vec(any::<u8>(), 0..96),
    ) {
        let costs = CostModel::unit();
        for fun in SIG_BUILTINS {
            let outcome = eval_sig_term(&costs, fun, pk.clone(), msg.clone(), sig.clone());
            assert_is_bool_or_builtin_failure(fun, &outcome);
        }
    }

    #[test]
    fn signature_builtins_never_panic_on_expected_lengths(
        pk32 in prop::collection::vec(any::<u8>(), 32..=32),
        pk33 in prop::collection::vec(any::<u8>(), 33..=33),
        msg32 in prop::collection::vec(any::<u8>(), 32..=32),
        msg_var in prop::collection::vec(any::<u8>(), 0..256),
        sig64 in prop::collection::vec(any::<u8>(), 64..=64),
    ) {
        let costs = CostModel::unit();

        let ed = eval_sig_term(
            &costs,
            DefaultFunction::VerifyEd25519Signature,
            pk32.clone(),
            msg_var.clone(),
            sig64.clone(),
        );
        assert_is_bool_or_builtin_failure(DefaultFunction::VerifyEd25519Signature, &ed);

        let ecdsa = eval_sig_term(
            &costs,
            DefaultFunction::VerifyEcdsaSecp256k1Signature,
            pk33,
            msg32,
            sig64.clone(),
        );
        assert_is_bool_or_builtin_failure(DefaultFunction::VerifyEcdsaSecp256k1Signature, &ecdsa);

        let schnorr = eval_sig_term(
            &costs,
            DefaultFunction::VerifySchnorrSecp256k1Signature,
            pk32,
            msg_var,
            sig64,
        );
        assert_is_bool_or_builtin_failure(DefaultFunction::VerifySchnorrSecp256k1Signature, &schnorr);
    }
}

#[test]
fn cbytestring_65536_bound_follows_semantics_variant() {
    let builtin_budget = ExBudget::new(10_000, 500);
    let at_limit = vec![0xabu8; 65_536];
    let over_limit = vec![0xabu8; 65_537];
    let zero_pk32 = vec![0u8; 32];
    let zero_pk33 =
        hex::decode("032e433589dce61863199171f4d1e3fa946a5832621fcd29559940a0950f96fb6f").unwrap();
    let zero_sig64 = vec![0u8; 64];

    for semantics in ALL_SEMANTICS {
        let costs = sentinel_cost_model(semantics, builtin_budget);
        let enforces_bound = matches!(
            semantics,
            SemanticsVariant::D | SemanticsVariant::E | SemanticsVariant::F | SemanticsVariant::G
        );

        // Hashes: 65_536 always succeeds; 65_537 overflows only in D..=G without charging cost.
        for (fun, _) in HASH_BUILTINS {
            let ok = eval_hash_term(&costs, fun, at_limit.clone());
            assert!(ok.result.is_ok(), "{fun} {semantics:?} at 65536");

            let over = eval_hash_term(&costs, fun, over_limit.clone());
            if enforces_bound {
                assert_eq!(
                    over.result.unwrap_err(),
                    MachineError::UnliftingError("ByteString overflow".into()),
                    "{fun} {semantics:?}"
                );
                assert_eq!(over.logs, vec!["ByteString overflow".to_owned()]);
                assert_eq!(over.spent, ExBudget::ZERO);
            } else {
                assert!(over.result.is_ok(), "{fun} {semantics:?} at 65537");
                assert!(over.logs.is_empty());
            }
        }

        // Ed25519 and Schnorr: msg is CByteString in D..=G.
        for fun in [
            DefaultFunction::VerifyEd25519Signature,
            DefaultFunction::VerifySchnorrSecp256k1Signature,
        ] {
            let ok = eval_sig_term(
                &costs,
                fun,
                zero_pk32.clone(),
                at_limit.clone(),
                zero_sig64.clone(),
            );
            assert_is_bool_or_builtin_failure(fun, &ok);

            let over = eval_sig_term(
                &costs,
                fun,
                zero_pk32.clone(),
                over_limit.clone(),
                zero_sig64.clone(),
            );
            if enforces_bound {
                assert_eq!(
                    over.result.unwrap_err(),
                    MachineError::UnliftingError("ByteString overflow".into()),
                    "{fun} {semantics:?}"
                );
                assert_eq!(over.logs, vec!["ByteString overflow".to_owned()]);
                assert_eq!(over.spent, ExBudget::ZERO);
            } else {
                assert_is_bool_or_builtin_failure(fun, &over);
            }
        }

        // ECDSA: msg is plain ByteString in EVERY semantics variant, so 65_537 charges cost
        // and fails operationally with "Invalid message hash." rather than ByteString overflow.
        let ecdsa = eval_sig_term(
            &costs,
            DefaultFunction::VerifyEcdsaSecp256k1Signature,
            zero_pk33.clone(),
            over_limit.clone(),
            zero_sig64.clone(),
        );
        assert_eq!(
            ecdsa.result.unwrap_err(),
            MachineError::BuiltinFailure {
                builtin: DefaultFunction::VerifyEcdsaSecp256k1Signature,
                message: "Invalid message hash.".into(),
            },
            "ECDSA {semantics:?}"
        );
        assert_eq!(
            ecdsa.logs,
            vec!["ECDSA SECP256k1 signature verification: Invalid message hash.".to_owned()]
        );
        assert_eq!(ecdsa.spent, builtin_budget);
    }
}

#[test]
fn verify_ed25519_costing_uses_sig_in_variant_a_and_msg_in_variants_b_through_e() {
    let params = [
        ("verifyEd25519Signature-cpu-arguments-intercept", 100),
        ("verifyEd25519Signature-cpu-arguments-slope", 10),
        ("verifyEd25519Signature-memory-arguments", 7),
    ];
    let pk = vec![0u8; 32];
    let msg = vec![0u8; 40]; // 5 words
    let sig = vec![0u8; 64]; // 8 words
    assert_eq!(bytestring_size(&msg), 5);
    assert_eq!(bytestring_size(&sig), 8);

    // 3 Apply + 1 Builtin + 3 Constant = 7 unit machine steps (7 CPU, 0 mem).
    let step_cpu = 7;

    for (variant, expected_builtin_cpu) in [
        (CostModelVariant::A, 100 + 10 * 8), // LinearInZ (signature)
        (CostModelVariant::B, 100 + 10 * 5), // LinearInY (message)
        (CostModelVariant::C, 100 + 10 * 5),
        (CostModelVariant::D, 100 + 10 * 5),
        (CostModelVariant::E, 100 + 10 * 5),
    ] {
        let builtins = BuiltinCosts::from_named_params(variant, params).unwrap();
        let semantics = match variant {
            CostModelVariant::A => SemanticsVariant::A,
            CostModelVariant::B => SemanticsVariant::B,
            CostModelVariant::C => SemanticsVariant::C,
            CostModelVariant::D => SemanticsVariant::D,
            CostModelVariant::E => SemanticsVariant::E,
        };
        let costs = CostModel::new(MachineCosts::unit(), builtins).with_semantics(semantics);
        let outcome = eval_sig_term(
            &costs,
            DefaultFunction::VerifyEd25519Signature,
            pk.clone(),
            msg.clone(),
            sig.clone(),
        );
        assert!(outcome.result.is_ok(), "variant {variant:?}");
        assert_eq!(
            outcome.spent,
            ExBudget::new(step_cpu + expected_builtin_cpu, 7),
            "variant {variant:?}"
        );
    }
}

#[test]
fn unlifting_errors_charge_no_builtin_cost_and_emit_no_logs() {
    let builtin_budget = ExBudget::new(50_000, 1_000);
    let costs = sentinel_cost_model(SemanticsVariant::G, builtin_budget);
    let wrong_const = Arc::new(Term::Constant(Arc::new(Constant::Unit)));
    let non_const = Arc::new(Term::Lambda(Arc::new(Term::Var(1))));
    let valid_bs = bs_term(vec![1, 2, 3]);

    for (fun, _) in HASH_BUILTINS {
        for bad in [Arc::clone(&wrong_const), Arc::clone(&non_const)] {
            let program = Program {
                version: (1, 1, 0),
                term: Arc::unwrap_or_clone(app(Arc::new(Term::Builtin(fun)), bad)),
            };
            let outcome = program.eval(&costs, ExBudget::MAX);
            assert!(
                matches!(outcome.result, Err(MachineError::UnliftingError(_))),
                "{fun}: {:?}",
                outcome.result
            );
            assert_eq!(outcome.spent, ExBudget::ZERO);
            assert!(outcome.logs.is_empty());
        }
    }

    for fun in SIG_BUILTINS {
        for bad in [Arc::clone(&wrong_const), Arc::clone(&non_const)] {
            for pos in 0..3 {
                let mut args = [
                    Arc::clone(&valid_bs),
                    Arc::clone(&valid_bs),
                    Arc::clone(&valid_bs),
                ];
                args[pos] = Arc::clone(&bad);
                let outcome = eval_sig_args(
                    &costs,
                    ExBudget::MAX,
                    fun,
                    Arc::clone(&args[0]),
                    Arc::clone(&args[1]),
                    Arc::clone(&args[2]),
                );
                assert!(
                    matches!(outcome.result, Err(MachineError::UnliftingError(_))),
                    "{fun} arg {pos}: {:?}",
                    outcome.result
                );
                assert_eq!(outcome.spent, ExBudget::ZERO);
                assert!(outcome.logs.is_empty());
            }
        }
    }
}

#[test]
fn budget_is_charged_before_validation_and_malformed_inputs_log_reference_messages() {
    let builtin_budget = ExBudget::new(10_000, 500);
    let costs = sentinel_cost_model(SemanticsVariant::G, builtin_budget);
    let valid_ecdsa_pk =
        hex::decode("032e433589dce61863199171f4d1e3fa946a5832621fcd29559940a0950f96fb6f").unwrap();
    let valid_schnorr_pk =
        hex::decode("f9308a019258c31049344f85f89d5229b531c845836f99b08601f113bce036f9").unwrap();

    // Tight budget (1 CPU or 1 mem short) fails with OutOfBudget before validation logs anything.
    for short in [
        ExBudget::new(builtin_budget.cpu - 1, builtin_budget.mem),
        ExBudget::new(builtin_budget.cpu, builtin_budget.mem - 1),
    ] {
        for fun in SIG_BUILTINS {
            let outcome = eval_sig_args(
                &costs,
                short,
                fun,
                bs_term(vec![]),
                bs_term(vec![]),
                bs_term(vec![]),
            );
            assert_eq!(outcome.result.unwrap_err(), MachineError::OutOfBudget);
            assert!(outcome.logs.is_empty(), "{fun} leaked logs on OutOfBudget");
        }
    }

    let cases = [
        (
            DefaultFunction::VerifyEd25519Signature,
            vec![],
            vec![],
            vec![0u8; 64],
            "Invalid verification key.",
            "Ed25519 signature verification: Invalid verification key.",
        ),
        (
            DefaultFunction::VerifyEd25519Signature,
            vec![0u8; 32],
            vec![],
            vec![0u8; 63],
            "Invalid signature.",
            "Ed25519 signature verification: Invalid signature.",
        ),
        (
            DefaultFunction::VerifyEcdsaSecp256k1Signature,
            vec![],
            vec![0u8; 32],
            vec![0u8; 64],
            "Invalid verification key.",
            "ECDSA SECP256k1 signature verification: Invalid verification key.",
        ),
        (
            DefaultFunction::VerifyEcdsaSecp256k1Signature,
            valid_ecdsa_pk.clone(),
            vec![0u8; 31],
            vec![0u8; 64],
            "Invalid message hash.",
            "ECDSA SECP256k1 signature verification: Invalid message hash.",
        ),
        (
            DefaultFunction::VerifyEcdsaSecp256k1Signature,
            valid_ecdsa_pk,
            vec![0u8; 32],
            vec![0u8; 63],
            "Invalid signature.",
            "ECDSA SECP256k1 signature verification: Invalid signature.",
        ),
        (
            DefaultFunction::VerifySchnorrSecp256k1Signature,
            vec![],
            vec![],
            vec![0u8; 64],
            "Invalid verification key.",
            "Schnorr SECP256k1 signature verification: Invalid verification key.",
        ),
        (
            DefaultFunction::VerifySchnorrSecp256k1Signature,
            valid_schnorr_pk,
            vec![],
            vec![0u8; 63],
            "Invalid signature.",
            "Schnorr SECP256k1 signature verification: Invalid signature.",
        ),
    ];

    for (fun, pk, msg, sig, expected_msg, expected_log) in cases {
        let outcome = eval_sig_term(&costs, fun, pk, msg, sig);
        assert_eq!(
            outcome.result.unwrap_err(),
            MachineError::BuiltinFailure {
                builtin: fun,
                message: expected_msg.into(),
            }
        );
        assert_eq!(outcome.logs, vec![expected_log.to_owned()]);
        assert_eq!(outcome.spent, builtin_budget);
    }
}

#[test]
fn ed25519_strictness_and_off_curve_keys_match_reference() {
    // Small-order identity key and R with zero S (rejected under libsodium / verify_strict).
    let id_msg = hex::decode("70616c6c6173206564323535313920726570726f").unwrap();
    let id_pk =
        hex::decode("0100000000000000000000000000000000000000000000000000000000000000").unwrap();
    let id_sig = hex::decode(
        "0100000000000000000000000000000000000000000000000000000000000000\
         0000000000000000000000000000000000000000000000000000000000000000",
    )
    .unwrap();
    // 32-byte off-curve encoding (y = 2): returns Bool(false), not BuiltinFailure.
    let off_curve_pk =
        hex::decode("0200000000000000000000000000000000000000000000000000000000000000").unwrap();

    for semantics in ALL_SEMANTICS {
        let costs = CostModel::unit().with_semantics(semantics);
        let id_out = eval_sig_term(
            &costs,
            DefaultFunction::VerifyEd25519Signature,
            id_pk.clone(),
            id_msg.clone(),
            id_sig.clone(),
        );
        assert_eq!(
            id_out.result.unwrap().as_constant(),
            Some(&Constant::Bool(false)),
            "semantics {semantics:?}"
        );

        let off_out = eval_sig_term(
            &costs,
            DefaultFunction::VerifyEd25519Signature,
            off_curve_pk.clone(),
            Vec::new(),
            id_sig.clone(),
        );
        assert_eq!(
            off_out.result.unwrap().as_constant(),
            Some(&Constant::Bool(false)),
            "off-curve semantics {semantics:?}"
        );
    }
}

#[test]
fn ecdsa_rejects_high_s_and_fails_on_out_of_range_scalars_or_uncompressed_key() {
    let builtin_budget = ExBudget::new(10_000, 500);
    let costs = sentinel_cost_model(SemanticsVariant::G, builtin_budget);
    let pk =
        hex::decode("032e433589dce61863199171f4d1e3fa946a5832621fcd29559940a0950f96fb6f").unwrap();
    let msg = digest::sha2_256(b"").to_vec();
    let valid_sig = hex::decode(
        "4941155e2303988a1be97a021fbaf9fe6064d05ea694bc5e89328f297154e5c6\
         3a2f3e7b5f509294a4c2e22feb697a16b792fabfebe9d0f38403b1c929836b5a",
    )
    .unwrap();

    // Baseline valid low-S signature returns true.
    let valid_out = eval_sig_term(
        &costs,
        DefaultFunction::VerifyEcdsaSecp256k1Signature,
        pk.clone(),
        msg.clone(),
        valid_sig.clone(),
    );
    assert_eq!(
        valid_out.result.unwrap().as_constant(),
        Some(&Constant::Bool(true))
    );

    // Replace s with n - s to produce the valid high-S counterpart; BIP-146 requires false.
    let n_bytes =
        hex::decode("fffffffffffffffffffffffffffffffebaaedce6af48a03bbfd25e8cd0364141").unwrap();
    let n = IBig::from_be_bytes(&n_bytes);
    let s = IBig::from_be_bytes(&valid_sig[32..]);
    let high_s_be = (n - s).to_be_bytes();
    assert_eq!(high_s_be.len(), 32);
    let mut high_s_sig = valid_sig.clone();
    high_s_sig[32..].copy_from_slice(&high_s_be);

    let high_s_out = eval_sig_term(
        &costs,
        DefaultFunction::VerifyEcdsaSecp256k1Signature,
        pk.clone(),
        msg.clone(),
        high_s_sig,
    );
    assert_eq!(
        high_s_out.result.unwrap().as_constant(),
        Some(&Constant::Bool(false))
    );

    // r >= n and s >= n return BuiltinFailure.
    let mut r_overflow = valid_sig.clone();
    r_overflow[..32].copy_from_slice(&n_bytes);
    assert_eq!(
        eval_sig_term(
            &costs,
            DefaultFunction::VerifyEcdsaSecp256k1Signature,
            pk.clone(),
            msg.clone(),
            r_overflow,
        )
        .result
        .unwrap_err(),
        MachineError::BuiltinFailure {
            builtin: DefaultFunction::VerifyEcdsaSecp256k1Signature,
            message: "Invalid signature.".into(),
        }
    );

    let mut s_overflow = valid_sig.clone();
    s_overflow[32..].copy_from_slice(&n_bytes);
    assert_eq!(
        eval_sig_term(
            &costs,
            DefaultFunction::VerifyEcdsaSecp256k1Signature,
            pk,
            msg.clone(),
            s_overflow,
        )
        .result
        .unwrap_err(),
        MachineError::BuiltinFailure {
            builtin: DefaultFunction::VerifyEcdsaSecp256k1Signature,
            message: "Invalid signature.".into(),
        }
    );

    // 65-byte uncompressed generator point returns BuiltinFailure.
    let uncompressed = hex::decode(
        "0479be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798\
         483ada7726a3c4655da4fbfc0e1108a8fd17b448a68554199c47d08ffb10d4b8",
    )
    .unwrap();
    assert_eq!(
        eval_sig_term(
            &costs,
            DefaultFunction::VerifyEcdsaSecp256k1Signature,
            uncompressed,
            msg,
            valid_sig,
        )
        .result
        .unwrap_err(),
        MachineError::BuiltinFailure {
            builtin: DefaultFunction::VerifyEcdsaSecp256k1Signature,
            message: "Invalid verification key.".into(),
        }
    );
}

fn parse_expected_budget(text: &str) -> ExBudget {
    let trimmed = text.trim();
    let inner = trimmed
        .strip_prefix("({")
        .and_then(|s| s.strip_suffix("})"))
        .unwrap_or_else(|| panic!("malformed budget: {trimmed:?}"));
    let (cpu_part, mem_part) = inner
        .split_once('|')
        .unwrap_or_else(|| panic!("malformed budget: {trimmed:?}"));
    let cpu = cpu_part
        .trim()
        .strip_prefix("cpu:")
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    let mem = mem_part
        .trim()
        .strip_prefix("mem:")
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    ExBudget::new(cpu, mem)
}

#[test]
fn hash_conformance_cases_match_exact_digest_and_budget() {
    const HASH_PREFIXES: [&str; 6] = [
        "builtin/semantics/blake2b_224/",
        "builtin/semantics/blake2b_256/",
        "builtin/semantics/keccak_256/",
        "builtin/semantics/ripemd_160/",
        "builtin/semantics/sha2_256/",
        "builtin/semantics/sha3_256/",
    ];

    let costs = common::default_cost_model_for_testing();
    let cases = common::load_conformance_cases();
    let mut matched = 0usize;

    for case in &cases {
        if !HASH_PREFIXES.iter().any(|p| case.name.starts_with(p)) {
            continue;
        }
        matched += 1;

        let prog = decode_program_unrestricted(&case.input_flat)
            .unwrap_or_else(|err| panic!("{}: decode failed: {err}", case.name));
        let (hash_app, expected_bytes) = match &prog.term {
            Term::Apply {
                function: outer_fn,
                argument: expected_term,
            } => match (outer_fn.as_ref(), expected_term.as_ref()) {
                (
                    Term::Apply {
                        function: eq_fn,
                        argument: hash_app,
                    },
                    Term::Constant(expected_const),
                ) if **eq_fn == Term::Builtin(DefaultFunction::EqualsByteString) => {
                    match expected_const.as_ref() {
                        Constant::ByteString(bs) => (hash_app, bs.as_slice()),
                        other => {
                            panic!("{}: expected bytestring constant, got {other:?}", case.name)
                        }
                    }
                }
                _ => panic!("{}: unexpected wrapper term: {:?}", case.name, prog.term),
            },
            _ => panic!("{}: unexpected root term: {:?}", case.name, prog.term),
        };

        let outcome = Program {
            version: prog.version,
            term: Arc::unwrap_or_clone(Arc::clone(hash_app)),
        }
        .eval(&costs, ExBudget::MAX);
        let value = outcome
            .result
            .unwrap_or_else(|err| panic!("{}: evaluation failed: {err}", case.name));
        match value.as_constant() {
            Some(Constant::ByteString(actual)) => {
                assert_eq!(
                    actual.as_slice(),
                    expected_bytes,
                    "{}: digest mismatch",
                    case.name
                );
            }
            other => panic!("{}: expected bytestring output, got {other:?}", case.name),
        }

        let expected_budget = parse_expected_budget(
            case.expected_budget
                .as_deref()
                .unwrap_or_else(|| panic!("{}: missing budget fixture", case.name)),
        );
        let size = bytestring_size(expected_bytes);
        let eq_cost = costs
            .builtins
            .eval_two(DefaultFunction::EqualsByteString, size, size)
            .expect("testing cost model includes equalsByteString");
        let total_budget = outcome
            .spent
            .saturating_add(costs.machine.apply.saturating_mul(2))
            .saturating_add(costs.machine.builtin)
            .saturating_add(costs.machine.constant)
            .saturating_add(eq_cost);
        assert_eq!(
            total_budget, expected_budget,
            "{}: budget mismatch",
            case.name
        );
    }

    assert_eq!(matched, 12, "expected all 12 hash conformance cases");
}
