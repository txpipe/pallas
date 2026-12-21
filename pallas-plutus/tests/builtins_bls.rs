mod common;

use std::str::FromStr;
use std::sync::Arc;

use common::default_cost_model_for_testing;
use dashu_int::IBig;
use pallas_codec::flat::en::Encoder;
use pallas_crypto::bls12_381;
use pallas_plutus::uplc::flat::{DecodeError, decode_program_unrestricted};
use pallas_plutus::uplc::{
    Bls12_381G1Element, Bls12_381G2Element, Bls12_381MlResult, Constant, ConstantList, CostModel,
    DefaultFunction, EvalOutcome, ExBudget, MachineError, ParseBlsElementError, Program,
    SemanticsVariant, Term, Type,
};
use proptest::prelude::*;

const ALL_VARIANTS: [SemanticsVariant; 7] = [
    SemanticsVariant::A,
    SemanticsVariant::B,
    SemanticsVariant::C,
    SemanticsVariant::D,
    SemanticsVariant::E,
    SemanticsVariant::F,
    SemanticsVariant::G,
];

const UNGUARDED_VARIANTS: [SemanticsVariant; 3] = [
    SemanticsVariant::A,
    SemanticsVariant::B,
    SemanticsVariant::C,
];

const GUARDED_VARIANTS: [SemanticsVariant; 4] = [
    SemanticsVariant::D,
    SemanticsVariant::E,
    SemanticsVariant::F,
    SemanticsVariant::G,
];

fn app(function: Term, argument: Term) -> Term {
    Term::Apply {
        function: Arc::new(function),
        argument: Arc::new(argument),
    }
}

fn con(c: Constant) -> Term {
    Term::Constant(Arc::new(c))
}

fn eval_builtin(
    costs: &CostModel,
    budget: ExBudget,
    fun: DefaultFunction,
    args: Vec<Term>,
) -> EvalOutcome {
    let term = args.into_iter().fold(Term::Builtin(fun), app);
    Program {
        version: (1, 0, 0),
        term,
    }
    .eval(costs, budget)
}

fn machine_overhead_for_builtin(costs: &CostModel, arity: usize) -> ExBudget {
    let mut overhead = costs.machine.startup;
    overhead = overhead.saturating_add(costs.machine.builtin);
    for _ in 0..arity {
        overhead = overhead.saturating_add(costs.machine.apply);
        overhead = overhead.saturating_add(costs.machine.constant);
    }
    overhead
}

fn expected_builtin_cost(costs: &CostModel, fun: DefaultFunction, args: &[i64]) -> ExBudget {
    match args {
        [x] => costs.builtins.eval_one(fun, *x).expect("cost entry"),
        [x, y] => costs.builtins.eval_two(fun, *x, *y).expect("cost entry"),
        _ => panic!("unexpected arity"),
    }
}

fn g1_con(p: Bls12_381G1Element) -> Term {
    con(Constant::Bls12_381G1Element(p))
}

fn g2_con(p: Bls12_381G2Element) -> Term {
    con(Constant::Bls12_381G2Element(p))
}

fn ml_con(m: Bls12_381MlResult) -> Term {
    con(Constant::Bls12_381MlResult(m))
}

fn int_con(n: IBig) -> Term {
    con(Constant::Integer(n))
}

fn bs_con(b: Vec<u8>) -> Term {
    con(Constant::ByteString(b))
}

fn list_int_con(items: Vec<IBig>) -> Term {
    con(Constant::List(
        Arc::new(Type::Integer),
        items.into_iter().map(Constant::Integer).collect(),
    ))
}

fn list_g1_con(items: Vec<Bls12_381G1Element>) -> Term {
    con(Constant::List(
        Arc::new(Type::Bls12_381G1Element),
        items
            .into_iter()
            .map(Constant::Bls12_381G1Element)
            .collect(),
    ))
}

fn list_g2_con(items: Vec<Bls12_381G2Element>) -> Term {
    con(Constant::List(
        Arc::new(Type::Bls12_381G2Element),
        items
            .into_iter()
            .map(Constant::Bls12_381G2Element)
            .collect(),
    ))
}

fn expect_bool(outcome: EvalOutcome) -> bool {
    let val = outcome.result.expect("expected Ok outcome");
    match val.as_constant().expect("expected Constant") {
        Constant::Bool(b) => *b,
        other => panic!("expected Bool, got {other:?}"),
    }
}

fn expect_bytes(outcome: EvalOutcome) -> Vec<u8> {
    let val = outcome.result.expect("expected Ok outcome");
    match val.as_constant().expect("expected Constant") {
        Constant::ByteString(b) => b.clone(),
        other => panic!("expected ByteString, got {other:?}"),
    }
}

fn expect_g1(outcome: EvalOutcome) -> Bls12_381G1Element {
    let val = outcome.result.expect("expected Ok outcome");
    match val.as_constant().expect("expected Constant") {
        Constant::Bls12_381G1Element(p) => p.clone(),
        other => panic!("expected G1, got {other:?}"),
    }
}

fn expect_g2(outcome: EvalOutcome) -> Bls12_381G2Element {
    let val = outcome.result.expect("expected Ok outcome");
    match val.as_constant().expect("expected Constant") {
        Constant::Bls12_381G2Element(p) => p.clone(),
        other => panic!("expected G2, got {other:?}"),
    }
}

fn expect_ml(outcome: EvalOutcome) -> Bls12_381MlResult {
    let val = outcome.result.expect("expected Ok outcome");
    match val.as_constant().expect("expected Constant") {
        Constant::Bls12_381MlResult(m) => m.clone(),
        other => panic!("expected MlResult, got {other:?}"),
    }
}

fn write_type_header(enc: &mut Encoder, tags: &[u8]) {
    for &tag in tags {
        enc.bool(true);
        enc.bits(4, tag);
    }
    enc.bool(false);
}

fn encode_flat_constant(tags: &[u8], payload: impl FnOnce(&mut Encoder)) -> Vec<u8> {
    let mut enc = Encoder::new();
    enc.bits(8, 1);
    enc.bits(8, 0);
    enc.bits(8, 0);
    enc.bits(4, 4); // Term::Constant
    write_type_header(&mut enc, tags);
    payload(&mut enc);
    enc.encode(pallas_codec::flat::filler::Filler::FillerEnd)
        .expect("encode filler");
    enc.buffer
}

fn msm_lb() -> IBig {
    -(IBig::ONE << 4095)
}

fn msm_ub() -> IBig {
    (IBig::ONE << 4095) - IBig::ONE
}

fn scalar_period() -> IBig {
    IBig::from(dashu_int::UBig::from_be_bytes(&bls12_381::SCALAR_PERIOD))
}

#[test]
fn textual_forms_roundtrip_and_reject_invalid_literals() {
    let g1_zero = Bls12_381G1Element::zero();
    let g1_gen = Bls12_381G1Element::generator();
    let g1_sign_set = Bls12_381G1Element::from_str(
        "0xa1e9a0c68985059bd25a5ef05b351ca22f7d7c19e37928583ae12a1f4939440ff754cfd85b23df4a54f66c7089db6deb",
    )
    .expect("valid G1 with sign bit set");
    for p in [&g1_zero, &g1_gen, &g1_sign_set] {
        let s = p.to_string();
        assert!(s.starts_with("0x") && s.len() == 2 + 96);
        assert_eq!(Bls12_381G1Element::from_str(&s).unwrap(), *p);
        let upper = format!("0x{}", s[2..].to_ascii_uppercase());
        assert_eq!(Bls12_381G1Element::from_str(&upper).unwrap(), *p);
        assert_eq!(format!("{p:?}"), format!("Bls12_381G1Element({s})"));
    }

    let g2_zero = Bls12_381G2Element::zero();
    let g2_gen = Bls12_381G2Element::generator();
    for p in [&g2_zero, &g2_gen] {
        let s = p.to_string();
        assert!(s.starts_with("0x") && s.len() == 2 + 192);
        assert_eq!(Bls12_381G2Element::from_str(&s).unwrap(), *p);
        let upper = format!("0x{}", s[2..].to_ascii_uppercase());
        assert_eq!(Bls12_381G2Element::from_str(&upper).unwrap(), *p);
        assert_eq!(format!("{p:?}"), format!("Bls12_381G2Element({s})"));
    }

    // Prefix and hex syntax rejections.
    let g1_hex = &g1_zero.to_string()[2..];
    assert_eq!(
        Bls12_381G1Element::from_str(g1_hex),
        Err(ParseBlsElementError::MissingPrefix)
    );
    assert_eq!(
        Bls12_381G1Element::from_str(&format!("#{g1_hex}")),
        Err(ParseBlsElementError::MissingPrefix)
    );
    assert_eq!(
        Bls12_381G1Element::from_str(&format!("0X{g1_hex}")),
        Err(ParseBlsElementError::MissingPrefix)
    );
    assert!(matches!(
        Bls12_381G1Element::from_str("0xabc"),
        Err(ParseBlsElementError::InvalidHex(_))
    ));
    assert!(matches!(
        Bls12_381G1Element::from_str("0xzzzz"),
        Err(ParseBlsElementError::InvalidHex(_))
    ));

    // Too short / too long.
    assert!(matches!(
        Bls12_381G1Element::from_str(&format!("0x{}", "00".repeat(47))),
        Err(ParseBlsElementError::InvalidPoint(
            bls12_381::Error::InvalidLength {
                expected: 48,
                actual: 47
            }
        ))
    ));
    assert!(matches!(
        Bls12_381G1Element::from_str(&format!("0x{}", "00".repeat(49))),
        Err(ParseBlsElementError::InvalidPoint(
            bls12_381::Error::InvalidLength {
                expected: 48,
                actual: 49
            }
        ))
    ));
    assert!(matches!(
        Bls12_381G2Element::from_str(&format!("0x{}", "00".repeat(95))),
        Err(ParseBlsElementError::InvalidPoint(
            bls12_381::Error::InvalidLength {
                expected: 96,
                actual: 95
            }
        ))
    ));

    // Bad flags, bad zeros, off-curve, out-of-subgroup.
    let mut bad_zero = [0u8; 48];
    bad_zero[0] = 0xe0; // infinity + sign bit set
    assert!(Bls12_381G1Element::from_str(&format!("0x{}", hex::encode(bad_zero))).is_err());

    let mut bad_zero_tail = [0u8; 48];
    bad_zero_tail[0] = 0xc0;
    bad_zero_tail[47] = 1;
    assert!(Bls12_381G1Element::from_str(&format!("0x{}", hex::encode(bad_zero_tail))).is_err());

    let mut uncompressed_flag = [0u8; 48];
    uncompressed_flag[0] = 0x40;
    assert!(
        Bls12_381G1Element::from_str(&format!("0x{}", hex::encode(uncompressed_flag))).is_err()
    );

    assert!(Bls12_381G1Element::from_str(
        "0x864cc4f64b12ca99ecdd1962572e6add609d9c619aab678b3fc298bc2f0f81feb4f0d3ebad7e850a8bcb52ca467e19bb"
    )
    .is_err());
    assert!(Bls12_381G1Element::from_str(
        "0x9483141c933166b61990a706aca07f467d22bc34c6552f5bba91cb1fc21db51d03dfff6523a5e1b4285d54c47660e39e"
    )
    .is_err());

    // MlResult has opaque Display and Debug.
    let ml = Bls12_381MlResult::from(bls12_381::miller_loop(g1_gen.as_point(), g2_gen.as_point()));
    assert_eq!(ml.to_string(), "<opaque>");
    assert_eq!(format!("{ml:?}"), "Bls12_381MlResult(<opaque>)");
}

#[test]
fn flat_decoding_rejects_bls_constants_in_containers_except_empty_seq() {
    for (tag, ty) in [
        (9u8, Type::Bls12_381G1Element),
        (10u8, Type::Bls12_381G2Element),
        (11u8, Type::Bls12_381MlResult),
    ] {
        // Bare constant.
        let bare = encode_flat_constant(&[tag], |_| {});
        assert_eq!(
            decode_program_unrestricted(&bare),
            Err(DecodeError::UnserialisableConstantType(ty.clone()))
        );

        // Empty list and empty array decode cleanly.
        let empty_list = encode_flat_constant(&[7, 5, tag], |e| {
            e.bool(false);
        });
        assert!(decode_program_unrestricted(&empty_list).is_ok());

        let empty_array = encode_flat_constant(&[7, 12, tag], |e| {
            e.bool(false);
        });
        assert!(decode_program_unrestricted(&empty_array).is_ok());

        // Non-empty list and array are rejected.
        let nonempty_list = encode_flat_constant(&[7, 5, tag], |e| {
            e.bool(true);
        });
        assert_eq!(
            decode_program_unrestricted(&nonempty_list),
            Err(DecodeError::UnserialisableConstantType(ty.clone()))
        );
        let nonempty_array = encode_flat_constant(&[7, 12, tag], |e| {
            e.bool(true);
        });
        assert_eq!(
            decode_program_unrestricted(&nonempty_array),
            Err(DecodeError::UnserialisableConstantType(ty.clone()))
        );

        // Pairs containing a BLS element are rejected.
        let pair_fst = encode_flat_constant(&[7, 7, 6, tag, 3], |_| {});
        assert_eq!(
            decode_program_unrestricted(&pair_fst),
            Err(DecodeError::UnserialisableConstantType(ty.clone()))
        );
        let pair_snd = encode_flat_constant(&[7, 7, 6, 3, tag], |_| {});
        assert_eq!(
            decode_program_unrestricted(&pair_snd),
            Err(DecodeError::UnserialisableConstantType(ty.clone()))
        );
    }
}

#[test]
fn point_equality_compares_curve_points_across_representations() {
    let costs = default_cost_model_for_testing();
    let g1 = Bls12_381G1Element::generator();
    let g1_proj = expect_g1(eval_builtin(
        &costs,
        ExBudget::MAX,
        DefaultFunction::Bls12_381G1Add,
        vec![g1_con(g1.clone()), g1_con(g1.clone())],
    ));
    let g1_affine = Bls12_381G1Element::from_compressed(&g1_proj.to_compressed()).unwrap();
    assert_eq!(g1_proj, g1_affine);
    assert!(expect_bool(eval_builtin(
        &costs,
        ExBudget::MAX,
        DefaultFunction::Bls12_381G1Equal,
        vec![g1_con(g1_proj), g1_con(g1_affine)],
    )));

    let g2 = Bls12_381G2Element::generator();
    let g2_proj = expect_g2(eval_builtin(
        &costs,
        ExBudget::MAX,
        DefaultFunction::Bls12_381G2Add,
        vec![g2_con(g2.clone()), g2_con(g2.clone())],
    ));
    let g2_affine = Bls12_381G2Element::from_compressed(&g2_proj.to_compressed()).unwrap();
    assert_eq!(g2_proj, g2_affine);
    assert!(expect_bool(eval_builtin(
        &costs,
        ExBudget::MAX,
        DefaultFunction::Bls12_381G2Equal,
        vec![g2_con(g2_proj), g2_con(g2_affine)],
    )));
}

#[test]
fn scalar_mul_bounds_depend_on_semantics_variant() {
    let base_costs = default_cost_model_for_testing();
    let g1 = Bls12_381G1Element::generator();
    let g2 = Bls12_381G2Element::generator();
    let lb = msm_lb();
    let ub = msm_ub();
    let lb_minus_1 = &lb - IBig::ONE;
    let ub_plus_1 = &ub + IBig::ONE;
    let huge = IBig::ONE << 5000;

    for variant in UNGUARDED_VARIANTS {
        let costs = base_costs.clone().with_semantics(variant);
        for s in [&lb_minus_1, &ub_plus_1, &huge] {
            let r1 = eval_builtin(
                &costs,
                ExBudget::MAX,
                DefaultFunction::Bls12_381G1ScalarMul,
                vec![int_con(s.clone()), g1_con(g1.clone())],
            );
            assert!(
                r1.result.is_ok(),
                "G1 scalarMul should accept huge scalar in {variant:?}"
            );
            let r2 = eval_builtin(
                &costs,
                ExBudget::MAX,
                DefaultFunction::Bls12_381G2ScalarMul,
                vec![int_con(s.clone()), g2_con(g2.clone())],
            );
            assert!(
                r2.result.is_ok(),
                "G2 scalarMul should accept huge scalar in {variant:?}"
            );
        }
    }

    for variant in GUARDED_VARIANTS {
        let costs = base_costs.clone().with_semantics(variant);
        for s in [&lb, &ub] {
            assert!(
                eval_builtin(
                    &costs,
                    ExBudget::MAX,
                    DefaultFunction::Bls12_381G1ScalarMul,
                    vec![int_con(s.clone()), g1_con(g1.clone())],
                )
                .result
                .is_ok(),
                "G1 scalarMul boundary should succeed in {variant:?}"
            );
            assert!(
                eval_builtin(
                    &costs,
                    ExBudget::MAX,
                    DefaultFunction::Bls12_381G2ScalarMul,
                    vec![int_con(s.clone()), g2_con(g2.clone())],
                )
                .result
                .is_ok(),
                "G2 scalarMul boundary should succeed in {variant:?}"
            );
        }

        for s in [&lb_minus_1, &ub_plus_1] {
            let r1 = eval_builtin(
                &costs,
                ExBudget::MAX,
                DefaultFunction::Bls12_381G1ScalarMul,
                vec![int_con(s.clone()), g1_con(g1.clone())],
            );
            assert!(matches!(
                r1.result,
                Err(MachineError::BuiltinFailure {
                    builtin: DefaultFunction::Bls12_381G1ScalarMul,
                    ..
                })
            ));
            let s_words = pallas_plutus::uplc::cost::size::integer_size(s);
            let expected_spent = costs.machine.startup.saturating_add(expected_builtin_cost(
                &costs,
                DefaultFunction::Bls12_381G1ScalarMul,
                &[s_words, 18],
            ));
            assert_eq!(r1.spent, expected_spent);

            let r2 = eval_builtin(
                &costs,
                ExBudget::MAX,
                DefaultFunction::Bls12_381G2ScalarMul,
                vec![int_con(s.clone()), g2_con(g2.clone())],
            );
            assert!(matches!(
                r2.result,
                Err(MachineError::BuiltinFailure {
                    builtin: DefaultFunction::Bls12_381G2ScalarMul,
                    ..
                })
            ));
            let expected_spent_g2 = costs.machine.startup.saturating_add(expected_builtin_cost(
                &costs,
                DefaultFunction::Bls12_381G2ScalarMul,
                &[s_words, 36],
            ));
            assert_eq!(r2.spent, expected_spent_g2);
        }
    }
}

#[test]
fn hash_to_group_cbytestring_and_dst_bounds() {
    let base_costs = default_cost_model_for_testing();
    let msg_65536 = vec![0x11u8; 65_536];
    let msg_65537 = vec![0x11u8; 65_537];
    let dst_255 = vec![0x22u8; 255];
    let dst_256 = vec![0x22u8; 256];
    let dst_70000 = vec![0x22u8; 70_000];

    for variant in UNGUARDED_VARIANTS {
        let costs = base_costs.clone().with_semantics(variant);
        for fun in [
            DefaultFunction::Bls12_381G1HashToGroup,
            DefaultFunction::Bls12_381G2HashToGroup,
        ] {
            assert!(
                eval_builtin(
                    &costs,
                    ExBudget::MAX,
                    fun,
                    vec![bs_con(msg_65537.clone()), bs_con(dst_255.clone())],
                )
                .result
                .is_ok(),
                "{fun} should allow >65536-byte msg in {variant:?}"
            );
        }
    }

    for variant in GUARDED_VARIANTS {
        let costs = base_costs.clone().with_semantics(variant);
        for fun in [
            DefaultFunction::Bls12_381G1HashToGroup,
            DefaultFunction::Bls12_381G2HashToGroup,
        ] {
            // 65536-byte message succeeds.
            assert!(
                eval_builtin(
                    &costs,
                    ExBudget::MAX,
                    fun,
                    vec![bs_con(msg_65536.clone()), bs_con(dst_255.clone())],
                )
                .result
                .is_ok()
            );

            // 65537-byte message fails unlifting with zero builtin cost charged.
            let over = eval_builtin(
                &costs,
                ExBudget::MAX,
                fun,
                vec![bs_con(msg_65537.clone()), bs_con(dst_255.clone())],
            );
            assert!(matches!(over.result, Err(MachineError::UnliftingError(_))));
            assert_eq!(over.spent, costs.machine.startup);

            // 256-byte and 70000-byte DSTs fail operationally after charging builtin cost.
            for bad_dst in [&dst_256, &dst_70000] {
                let res = eval_builtin(
                    &costs,
                    ExBudget::MAX,
                    fun,
                    vec![bs_con(b"msg".to_vec()), bs_con(bad_dst.clone())],
                );
                assert!(matches!(
                    res.result,
                    Err(MachineError::BuiltinFailure { builtin, .. }) if builtin == fun
                ));
                let msg_words = pallas_plutus::uplc::cost::size::bytestring_size(b"msg");
                let dst_words = pallas_plutus::uplc::cost::size::bytestring_size(bad_dst);
                let expected_spent = costs.machine.startup.saturating_add(expected_builtin_cost(
                    &costs,
                    fun,
                    &[msg_words, dst_words],
                ));
                assert_eq!(res.spent, expected_spent);
            }
        }
    }
}

#[test]
fn uncompress_charges_cost_before_failing() {
    let costs = default_cost_model_for_testing();
    for fun in [
        DefaultFunction::Bls12_381G1Uncompress,
        DefaultFunction::Bls12_381G2Uncompress,
    ] {
        let res = eval_builtin(&costs, ExBudget::MAX, fun, vec![bs_con(vec![0x01; 10])]);
        assert!(matches!(
            res.result,
            Err(MachineError::BuiltinFailure { builtin, .. }) if builtin == fun
        ));
        let expected_spent =
            costs
                .machine
                .startup
                .saturating_add(expected_builtin_cost(&costs, fun, &[2]));
        assert_eq!(res.spent, expected_spent);
    }
}

#[test]
fn multi_scalar_mul_matches_conformance_vectors_and_bounds() {
    let base_costs = default_cost_model_for_testing();

    // Vectors from `bls12_381_G1_multiScalarMul/multiScalarMul-13a` and `13c`.
    let scalars_prefix = vec![
        "-7843724524521392138901923801823923123123454352157"
            .parse::<IBig>()
            .unwrap(),
        IBig::from(34527457238i64),
        "941957124591735785278457826354751745783452348102412301239547134528453782352345235423452345234523452345234512341423412341234"
            .parse::<IBig>()
            .unwrap(),
        IBig::from(-7i64),
    ];
    let points_13: Vec<Bls12_381G1Element> = [
        "0xab5d1d67b495361c3297c721cf3c9dc510fc5055bdf92fefc1e67d91a00a765520150428eb4c2fb01902d41d5ca62d85",
        "0xc00000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000",
        "0xb1cdc04561c6bd93294fc05a3a27170ffdca767965cdd7f2ba6065d6805e9c3afbb64e68604ddce26401566a74b35fb4",
        "0x8b9120083e12fe72d41e1488078a84a6629c2d90e00c238152b4cba64c20994196a1f4de9132f44597b566c80f17d64a",
        "0x84a8c4b64514db1bedfab0baa53fbed998672626b4c715652583a504df9c44ad3fe106cb421694cc86b2f2371eacd28a",
        "0x8b9120083e12fe72d41e1488078a84a6629c2d90e00c238152b4cba64c20994196a1f4de9132f44597b566c80f17d64a",
    ]
    .into_iter()
    .map(|s| Bls12_381G1Element::from_str(s).unwrap())
    .collect();

    let mut scalars_13a = scalars_prefix.clone();
    scalars_13a.push(msm_ub());
    scalars_13a.push(IBig::from(123i64));
    let out_13a = expect_g1(eval_builtin(
        &base_costs,
        ExBudget::MAX,
        DefaultFunction::Bls12_381G1MultiScalarMul,
        vec![list_int_con(scalars_13a), list_g1_con(points_13.clone())],
    ));
    assert_eq!(
        out_13a.to_string(),
        "0x8e08657a52d6d3b029f078f927065f3261aed25076b3b632a80647b2aa76b4db2b3b1be62ddfe383fb59f8f561ebb94c"
    );

    let mut scalars_13c = scalars_prefix;
    scalars_13c.push(msm_lb());
    scalars_13c.push(IBig::from(123i64));
    let out_13c = expect_g1(eval_builtin(
        &base_costs,
        ExBudget::MAX,
        DefaultFunction::Bls12_381G1MultiScalarMul,
        vec![list_int_con(scalars_13c), list_g1_con(points_13.clone())],
    ));
    assert_eq!(
        out_13c.to_string(),
        "0xaa98bfdb0e78966cc3529435fcc393ed5afac8d43d008dff8bf2f6f77529978d9716e0a03d69ff812c827147d052d4ad"
    );

    // Out-of-bounds scalars fail in ALL semantics variants, even past `points.len()`.
    for variant in ALL_VARIANTS {
        let costs = base_costs.clone().with_semantics(variant);
        for bad in [msm_lb() - IBig::ONE, msm_ub() + IBig::ONE] {
            let r1 = eval_builtin(
                &costs,
                ExBudget::MAX,
                DefaultFunction::Bls12_381G1MultiScalarMul,
                vec![list_int_con(vec![bad.clone()]), list_g1_con(vec![])],
            );
            assert!(matches!(
                r1.result,
                Err(MachineError::BuiltinFailure {
                    builtin: DefaultFunction::Bls12_381G1MultiScalarMul,
                    ..
                })
            ));
            let r2 = eval_builtin(
                &costs,
                ExBudget::MAX,
                DefaultFunction::Bls12_381G2MultiScalarMul,
                vec![list_int_con(vec![bad.clone()]), list_g2_con(vec![])],
            );
            assert!(matches!(
                r2.result,
                Err(MachineError::BuiltinFailure {
                    builtin: DefaultFunction::Bls12_381G2MultiScalarMul,
                    ..
                })
            ));
        }
    }

    // Mismatched lengths: cost is LinearInX on scalars.len() and extra points are ignored.
    let g1 = Bls12_381G1Element::generator();
    let res = eval_builtin(
        &base_costs,
        ExBudget::MAX,
        DefaultFunction::Bls12_381G1MultiScalarMul,
        vec![
            list_int_con(vec![IBig::from(2i64)]),
            list_g1_con(vec![g1.clone(), g1.clone(), g1.clone(), g1.clone()]),
        ],
    );
    let expected_spent =
        machine_overhead_for_builtin(&base_costs, 2).saturating_add(expected_builtin_cost(
            &base_costs,
            DefaultFunction::Bls12_381G1MultiScalarMul,
            &[1, 4],
        ));
    assert_eq!(res.spent, expected_spent);
    assert_eq!(expect_g1(res).as_point(), &g1.as_point().scalar_mul(&[2]));

    // Malformed point element past `min(scalars.len(), points.len())` is ignored.
    let bad_tail = Constant::List(
        Arc::new(Type::Bls12_381G1Element),
        ConstantList::from(vec![
            Constant::Bls12_381G1Element(g1.clone()),
            Constant::Integer(IBig::from(99i64)),
        ]),
    );
    assert_eq!(
        expect_g1(eval_builtin(
            &base_costs,
            ExBudget::MAX,
            DefaultFunction::Bls12_381G1MultiScalarMul,
            vec![list_int_con(vec![IBig::from(1i64)]), con(bad_tail)],
        )),
        g1
    );
}

#[test]
fn g2_multi_scalar_mul_nonempty_expected_values_and_mismatched_lengths() {
    let base_costs = default_cost_model_for_testing();
    let g2 = Bls12_381G2Element::generator();
    let g2_2 = Bls12_381G2Element::from(g2.as_point().scalar_mul(&[2]));
    let g2_4 = Bls12_381G2Element::from(g2.as_point().scalar_mul(&[4]));

    // Nonempty identity/generator regression.
    let out_id = expect_g2(eval_builtin(
        &base_costs,
        ExBudget::MAX,
        DefaultFunction::Bls12_381G2MultiScalarMul,
        vec![
            list_int_con(vec![IBig::from(1i64)]),
            list_g2_con(vec![g2.clone()]),
        ],
    ));
    assert_eq!(out_id, g2);
    assert_ne!(out_id, Bls12_381G2Element::zero());

    // Nonempty signed-scalar regression: 2*G2 - 5*(2*G2) + 3*(4*G2) = 4*G2.
    let signed_scalars = vec![IBig::from(2i64), IBig::from(-5i64), IBig::from(3i64)];
    let signed_points = vec![g2.clone(), g2_2.clone(), g2_4.clone()];
    let out_signed = expect_g2(eval_builtin(
        &base_costs,
        ExBudget::MAX,
        DefaultFunction::Bls12_381G2MultiScalarMul,
        vec![
            list_int_con(signed_scalars.clone()),
            list_g2_con(signed_points.clone()),
        ],
    ));
    assert_eq!(out_signed, g2_4);
    let mut naive_signed = Bls12_381G2Element::zero();
    for (sc, pt) in signed_scalars.into_iter().zip(signed_points) {
        let term = expect_g2(eval_builtin(
            &base_costs,
            ExBudget::MAX,
            DefaultFunction::Bls12_381G2ScalarMul,
            vec![int_con(sc), g2_con(pt)],
        ));
        naive_signed = expect_g2(eval_builtin(
            &base_costs,
            ExBudget::MAX,
            DefaultFunction::Bls12_381G2Add,
            vec![g2_con(naive_signed), g2_con(term)],
        ));
    }
    assert_eq!(out_signed, naive_signed);

    // Nonempty signed 512-byte boundary scalars.
    let bound_scalars = vec![msm_ub(), msm_lb()];
    let bound_points = vec![g2.clone(), g2_2.clone()];
    let out_bound = expect_g2(eval_builtin(
        &base_costs,
        ExBudget::MAX,
        DefaultFunction::Bls12_381G2MultiScalarMul,
        vec![
            list_int_con(bound_scalars.clone()),
            list_g2_con(bound_points.clone()),
        ],
    ));
    let mut naive_bound = Bls12_381G2Element::zero();
    for (sc, pt) in bound_scalars.into_iter().zip(bound_points) {
        let term = expect_g2(eval_builtin(
            &base_costs,
            ExBudget::MAX,
            DefaultFunction::Bls12_381G2ScalarMul,
            vec![int_con(sc), g2_con(pt)],
        ));
        naive_bound = expect_g2(eval_builtin(
            &base_costs,
            ExBudget::MAX,
            DefaultFunction::Bls12_381G2Add,
            vec![g2_con(naive_bound), g2_con(term)],
        ));
    }
    assert_eq!(out_bound, naive_bound);
    assert_ne!(out_bound, Bls12_381G2Element::zero());

    // Differing list lengths: scalars.len() < points.len(); extra points are ignored.
    let res_fewer_scalars = eval_builtin(
        &base_costs,
        ExBudget::MAX,
        DefaultFunction::Bls12_381G2MultiScalarMul,
        vec![
            list_int_con(vec![IBig::from(2i64)]),
            list_g2_con(vec![g2.clone(), g2.clone(), g2.clone(), g2.clone()]),
        ],
    );
    let expected_spent_fewer =
        machine_overhead_for_builtin(&base_costs, 2).saturating_add(expected_builtin_cost(
            &base_costs,
            DefaultFunction::Bls12_381G2MultiScalarMul,
            &[1, 4],
        ));
    assert_eq!(res_fewer_scalars.spent, expected_spent_fewer);
    assert_eq!(
        expect_g2(res_fewer_scalars).as_point(),
        &g2.as_point().scalar_mul(&[2])
    );

    // Differing list lengths: scalars.len() > points.len() with signed scalars; extra scalars are ignored.
    let res_more_scalars = eval_builtin(
        &base_costs,
        ExBudget::MAX,
        DefaultFunction::Bls12_381G2MultiScalarMul,
        vec![
            list_int_con(vec![IBig::from(-3i64), IBig::from(7i64), IBig::from(11i64)]),
            list_g2_con(vec![g2.clone(), g2_2]),
        ],
    );
    let expected_spent_more =
        machine_overhead_for_builtin(&base_costs, 2).saturating_add(expected_builtin_cost(
            &base_costs,
            DefaultFunction::Bls12_381G2MultiScalarMul,
            &[3, 2],
        ));
    assert_eq!(res_more_scalars.spent, expected_spent_more);
    assert_eq!(
        expect_g2(res_more_scalars).as_point(),
        &g2.as_point().scalar_mul(&[11])
    );

    // Malformed point element past `min(scalars.len(), points.len())` is ignored.
    let bad_tail = Constant::List(
        Arc::new(Type::Bls12_381G2Element),
        ConstantList::from(vec![
            Constant::Bls12_381G2Element(g2.clone()),
            Constant::Integer(IBig::from(99i64)),
        ]),
    );
    assert_eq!(
        expect_g2(eval_builtin(
            &base_costs,
            ExBudget::MAX,
            DefaultFunction::Bls12_381G2MultiScalarMul,
            vec![list_int_con(vec![IBig::from(1i64)]), con(bad_tail)],
        )),
        g2
    );
}

#[test]
fn unlifting_and_out_of_budget_errors() {
    let costs = default_cost_model_for_testing();
    let wrong_const = con(Constant::Unit);
    let non_const = Term::Lambda(Arc::new(Term::Var(1)));

    for &fun in &[
        DefaultFunction::Bls12_381G1Add,
        DefaultFunction::Bls12_381G1Neg,
        DefaultFunction::Bls12_381G1ScalarMul,
        DefaultFunction::Bls12_381G1Equal,
        DefaultFunction::Bls12_381G1Compress,
        DefaultFunction::Bls12_381G1Uncompress,
        DefaultFunction::Bls12_381G1HashToGroup,
        DefaultFunction::Bls12_381G1MultiScalarMul,
        DefaultFunction::Bls12_381G2Add,
        DefaultFunction::Bls12_381G2Neg,
        DefaultFunction::Bls12_381G2ScalarMul,
        DefaultFunction::Bls12_381G2Equal,
        DefaultFunction::Bls12_381G2Compress,
        DefaultFunction::Bls12_381G2Uncompress,
        DefaultFunction::Bls12_381G2HashToGroup,
        DefaultFunction::Bls12_381G2MultiScalarMul,
        DefaultFunction::Bls12_381MillerLoop,
        DefaultFunction::Bls12_381MulMlResult,
        DefaultFunction::Bls12_381FinalVerify,
    ] {
        let args_wrong: Vec<Term> = (0..fun.arity()).map(|_| wrong_const.clone()).collect();
        assert!(
            matches!(
                eval_builtin(&costs, ExBudget::MAX, fun, args_wrong).result,
                Err(MachineError::UnliftingError(_))
            ),
            "{fun} should reject wrong constant type"
        );
        let args_non_const: Vec<Term> = (0..fun.arity()).map(|_| non_const.clone()).collect();
        assert!(
            matches!(
                eval_builtin(&costs, ExBudget::MAX, fun, args_non_const).result,
                Err(MachineError::UnliftingError(_))
            ),
            "{fun} should reject non-constant"
        );
    }

    // Wrong list element type on empty list fails unlifting.
    assert!(matches!(
        eval_builtin(
            &costs,
            ExBudget::MAX,
            DefaultFunction::Bls12_381G1MultiScalarMul,
            vec![list_int_con(vec![]), list_int_con(vec![])],
        )
        .result,
        Err(MachineError::UnliftingError(_))
    ));
    assert!(matches!(
        eval_builtin(
            &costs,
            ExBudget::MAX,
            DefaultFunction::Bls12_381G2MultiScalarMul,
            vec![
                con(Constant::List(Arc::new(Type::Bool), ConstantList::new())),
                list_g2_con(vec![]),
            ],
        )
        .result,
        Err(MachineError::UnliftingError(_))
    ));

    // Ill-typed element inside scalar list fails unlifting.
    let bad_scalars = Constant::List(
        Arc::new(Type::Integer),
        ConstantList::from(vec![Constant::Bool(true)]),
    );
    assert!(matches!(
        eval_builtin(
            &costs,
            ExBudget::MAX,
            DefaultFunction::Bls12_381G1MultiScalarMul,
            vec![con(bad_scalars), list_g1_con(vec![])],
        )
        .result,
        Err(MachineError::UnliftingError(_))
    ));

    // Out-of-budget fails before executing expensive pairing operation.
    let ml_out = eval_builtin(
        &costs,
        ExBudget::new(100, 100),
        DefaultFunction::Bls12_381MillerLoop,
        vec![
            g1_con(Bls12_381G1Element::generator()),
            g2_con(Bls12_381G2Element::generator()),
        ],
    );
    assert_eq!(ml_out.result.err(), Some(MachineError::OutOfBudget));
}

#[test]
fn pairing_bilinearity_via_machine_builtins() {
    let costs = default_cost_model_for_testing();
    let g1 = Bls12_381G1Element::generator();
    let g2 = Bls12_381G2Element::generator();
    let a = IBig::from(17i64);

    let p1 = expect_g1(eval_builtin(
        &costs,
        ExBudget::MAX,
        DefaultFunction::Bls12_381G1ScalarMul,
        vec![int_con(a.clone()), g1_con(g1.clone())],
    ));
    let p2 = expect_g1(eval_builtin(
        &costs,
        ExBudget::MAX,
        DefaultFunction::Bls12_381G1ScalarMul,
        vec![int_con(IBig::from(5i64)), g1_con(g1.clone())],
    ));
    let q_scaled = expect_g2(eval_builtin(
        &costs,
        ExBudget::MAX,
        DefaultFunction::Bls12_381G2ScalarMul,
        vec![int_con(a), g2_con(g2.clone())],
    ));

    // e(a*G1, G2) == e(G1, a*G2)
    let lhs = expect_ml(eval_builtin(
        &costs,
        ExBudget::MAX,
        DefaultFunction::Bls12_381MillerLoop,
        vec![g1_con(p1.clone()), g2_con(g2.clone())],
    ));
    let rhs = expect_ml(eval_builtin(
        &costs,
        ExBudget::MAX,
        DefaultFunction::Bls12_381MillerLoop,
        vec![g1_con(g1), g2_con(q_scaled)],
    ));
    assert!(expect_bool(eval_builtin(
        &costs,
        ExBudget::MAX,
        DefaultFunction::Bls12_381FinalVerify,
        vec![ml_con(lhs.clone()), ml_con(rhs)],
    )));

    // e(P1 + P2, G2) == e(P1, G2) * e(P2, G2)
    let sum = expect_g1(eval_builtin(
        &costs,
        ExBudget::MAX,
        DefaultFunction::Bls12_381G1Add,
        vec![g1_con(p1), g1_con(p2.clone())],
    ));
    let ml_sum = expect_ml(eval_builtin(
        &costs,
        ExBudget::MAX,
        DefaultFunction::Bls12_381MillerLoop,
        vec![g1_con(sum), g2_con(g2.clone())],
    ));
    let ml_p2 = expect_ml(eval_builtin(
        &costs,
        ExBudget::MAX,
        DefaultFunction::Bls12_381MillerLoop,
        vec![g1_con(p2), g2_con(g2)],
    ));
    let ml_prod = expect_ml(eval_builtin(
        &costs,
        ExBudget::MAX,
        DefaultFunction::Bls12_381MulMlResult,
        vec![ml_con(lhs), ml_con(ml_p2)],
    ));
    assert!(expect_bool(eval_builtin(
        &costs,
        ExBudget::MAX,
        DefaultFunction::Bls12_381FinalVerify,
        vec![ml_con(ml_sum), ml_con(ml_prod)],
    )));

    // Baseline cost check for `bls12_381_G1_add` and `bls12_381_G1_compress`.
    let add_out = eval_builtin(
        &costs,
        ExBudget::MAX,
        DefaultFunction::Bls12_381G1Add,
        vec![
            g1_con(Bls12_381G1Element::zero()),
            g1_con(Bls12_381G1Element::generator()),
        ],
    );
    let expected_add = machine_overhead_for_builtin(&costs, 2).saturating_add(
        expected_builtin_cost(&costs, DefaultFunction::Bls12_381G1Add, &[18, 18]),
    );
    assert_eq!(add_out.spent, expected_add);
    let compressed = expect_bytes(eval_builtin(
        &costs,
        ExBudget::MAX,
        DefaultFunction::Bls12_381G1Compress,
        vec![g1_con(expect_g1(add_out))],
    ));
    assert_eq!(
        compressed.as_slice(),
        Bls12_381G1Element::generator().to_compressed().as_slice()
    );
}

fn arb_scalar() -> impl Strategy<Value = IBig> {
    prop_oneof![
        any::<i64>().prop_map(IBig::from),
        prop::collection::vec(any::<u8>(), 0..64)
            .prop_map(|bs| IBig::from(dashu_int::UBig::from_be_bytes(&bs))),
        prop::collection::vec(any::<u8>(), 0..64)
            .prop_map(|bs| -IBig::from(dashu_int::UBig::from_be_bytes(&bs))),
        Just(msm_lb()),
        Just(msm_ub()),
        Just(msm_lb() - IBig::ONE),
        Just(msm_ub() + IBig::ONE),
    ]
}

fn arb_g1() -> impl Strategy<Value = Bls12_381G1Element> {
    any::<i64>().prop_map(|k| {
        let mut s = [0u8; 32];
        s[24..32].copy_from_slice(&k.unsigned_abs().to_be_bytes());
        let p = bls12_381::G1::generator().scalar_mul(&s);
        Bls12_381G1Element::from(if k < 0 { p.neg() } else { p })
    })
}

fn arb_g2() -> impl Strategy<Value = Bls12_381G2Element> {
    any::<i64>().prop_map(|k| {
        let mut s = [0u8; 32];
        s[24..32].copy_from_slice(&k.unsigned_abs().to_be_bytes());
        let p = bls12_381::G2::generator().scalar_mul(&s);
        Bls12_381G2Element::from(if k < 0 { p.neg() } else { p })
    })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(32))]

    #[test]
    fn no_bls_builtin_panics_on_arbitrary_well_typed_inputs(
        variant_idx in 0usize..7,
        s in arb_scalar(),
        g1a in arb_g1(),
        g1b in arb_g1(),
        g2a in arb_g2(),
        g2b in arb_g2(),
        msg in prop::collection::vec(any::<u8>(), 0..300),
        dst in prop::collection::vec(any::<u8>(), 0..300),
        raw_bytes in prop::collection::vec(any::<u8>(), 0..120),
        msm_scalars in prop::collection::vec(arb_scalar(), 0..5),
        msm_g1 in prop::collection::vec(arb_g1(), 0..5),
        msm_g2 in prop::collection::vec(arb_g2(), 0..5),
    ) {
        let costs = default_cost_model_for_testing().with_semantics(ALL_VARIANTS[variant_idx]);

        let _ = eval_builtin(&costs, ExBudget::MAX, DefaultFunction::Bls12_381G1Add, vec![g1_con(g1a.clone()), g1_con(g1b.clone())]);
        let _ = eval_builtin(&costs, ExBudget::MAX, DefaultFunction::Bls12_381G1Neg, vec![g1_con(g1a.clone())]);
        let _ = eval_builtin(&costs, ExBudget::MAX, DefaultFunction::Bls12_381G1ScalarMul, vec![int_con(s.clone()), g1_con(g1a.clone())]);
        let _ = eval_builtin(&costs, ExBudget::MAX, DefaultFunction::Bls12_381G1Equal, vec![g1_con(g1a.clone()), g1_con(g1b.clone())]);
        let _ = eval_builtin(&costs, ExBudget::MAX, DefaultFunction::Bls12_381G1Compress, vec![g1_con(g1a.clone())]);
        let _ = eval_builtin(&costs, ExBudget::MAX, DefaultFunction::Bls12_381G1Uncompress, vec![bs_con(raw_bytes.clone())]);
        let _ = eval_builtin(&costs, ExBudget::MAX, DefaultFunction::Bls12_381G1HashToGroup, vec![bs_con(msg.clone()), bs_con(dst.clone())]);
        let _ = eval_builtin(&costs, ExBudget::MAX, DefaultFunction::Bls12_381G1MultiScalarMul, vec![list_int_con(msm_scalars.clone()), list_g1_con(msm_g1)]);

        let _ = eval_builtin(&costs, ExBudget::MAX, DefaultFunction::Bls12_381G2Add, vec![g2_con(g2a.clone()), g2_con(g2b.clone())]);
        let _ = eval_builtin(&costs, ExBudget::MAX, DefaultFunction::Bls12_381G2Neg, vec![g2_con(g2a.clone())]);
        let _ = eval_builtin(&costs, ExBudget::MAX, DefaultFunction::Bls12_381G2ScalarMul, vec![int_con(s), g2_con(g2a.clone())]);
        let _ = eval_builtin(&costs, ExBudget::MAX, DefaultFunction::Bls12_381G2Equal, vec![g2_con(g2a.clone()), g2_con(g2b.clone())]);
        let _ = eval_builtin(&costs, ExBudget::MAX, DefaultFunction::Bls12_381G2Compress, vec![g2_con(g2a.clone())]);
        let _ = eval_builtin(&costs, ExBudget::MAX, DefaultFunction::Bls12_381G2Uncompress, vec![bs_con(raw_bytes)]);
        let _ = eval_builtin(&costs, ExBudget::MAX, DefaultFunction::Bls12_381G2HashToGroup, vec![bs_con(msg), bs_con(dst)]);
        let _ = eval_builtin(&costs, ExBudget::MAX, DefaultFunction::Bls12_381G2MultiScalarMul, vec![list_int_con(msm_scalars), list_g2_con(msm_g2)]);

        let ml1 = expect_ml(eval_builtin(&costs, ExBudget::MAX, DefaultFunction::Bls12_381MillerLoop, vec![g1_con(g1a), g2_con(g2a)]));
        let ml2 = expect_ml(eval_builtin(&costs, ExBudget::MAX, DefaultFunction::Bls12_381MillerLoop, vec![g1_con(g1b), g2_con(g2b)]));
        let _ = eval_builtin(&costs, ExBudget::MAX, DefaultFunction::Bls12_381MulMlResult, vec![ml_con(ml1.clone()), ml_con(ml2.clone())]);
        let _ = eval_builtin(&costs, ExBudget::MAX, DefaultFunction::Bls12_381FinalVerify, vec![ml_con(ml1), ml_con(ml2)]);
    }

    #[test]
    fn group_laws_periodicity_and_msm_equivalence(
        g1a in arb_g1(),
        g1b in arb_g1(),
        g1c in arb_g1(),
        g2a in arb_g2(),
        g2b in arb_g2(),
        n in any::<i64>().prop_map(IBig::from),
        k in -100i64..=100i64,
        scalars in prop::collection::vec(-1000i64..=1000i64, 0..5),
        pts in prop::collection::vec(arb_g1(), 0..5),
        scalars_g2 in prop::collection::vec(-1000i64..=1000i64, 0..5),
        pts_g2 in prop::collection::vec(arb_g2(), 0..5),
    ) {
        let costs = default_cost_model_for_testing();
        let r = scalar_period();

        // Commutativity and associativity in G1.
        let ab = expect_g1(eval_builtin(&costs, ExBudget::MAX, DefaultFunction::Bls12_381G1Add, vec![g1_con(g1a.clone()), g1_con(g1b.clone())]));
        let ba = expect_g1(eval_builtin(&costs, ExBudget::MAX, DefaultFunction::Bls12_381G1Add, vec![g1_con(g1b.clone()), g1_con(g1a.clone())]));
        prop_assert_eq!(ab.clone(), ba);
        let ab_c = expect_g1(eval_builtin(&costs, ExBudget::MAX, DefaultFunction::Bls12_381G1Add, vec![g1_con(ab), g1_con(g1c.clone())]));
        let bc = expect_g1(eval_builtin(&costs, ExBudget::MAX, DefaultFunction::Bls12_381G1Add, vec![g1_con(g1b), g1_con(g1c)]));
        let a_bc = expect_g1(eval_builtin(&costs, ExBudget::MAX, DefaultFunction::Bls12_381G1Add, vec![g1_con(g1a.clone()), g1_con(bc)]));
        prop_assert_eq!(ab_c, a_bc);

        // Inverse and round-trip compression in G1 and G2.
        let neg_a = expect_g1(eval_builtin(&costs, ExBudget::MAX, DefaultFunction::Bls12_381G1Neg, vec![g1_con(g1a.clone())]));
        let sum_zero = expect_g1(eval_builtin(&costs, ExBudget::MAX, DefaultFunction::Bls12_381G1Add, vec![g1_con(g1a.clone()), g1_con(neg_a)]));
        prop_assert_eq!(sum_zero, Bls12_381G1Element::zero());
        let comp1 = expect_bytes(eval_builtin(&costs, ExBudget::MAX, DefaultFunction::Bls12_381G1Compress, vec![g1_con(g1a.clone())]));
        let uncomp1 = expect_g1(eval_builtin(&costs, ExBudget::MAX, DefaultFunction::Bls12_381G1Uncompress, vec![bs_con(comp1)]));
        prop_assert_eq!(uncomp1, g1a.clone());

        let comp2 = expect_bytes(eval_builtin(&costs, ExBudget::MAX, DefaultFunction::Bls12_381G2Compress, vec![g2_con(g2a.clone())]));
        let uncomp2 = expect_g2(eval_builtin(&costs, ExBudget::MAX, DefaultFunction::Bls12_381G2Uncompress, vec![bs_con(comp2)]));
        prop_assert_eq!(uncomp2, g2a.clone());

        // Scalar periodicity: n * P == (n + k * r) * P.
        let shifted = &n + IBig::from(k) * &r;
        let p_n = expect_g1(eval_builtin(&costs, ExBudget::MAX, DefaultFunction::Bls12_381G1ScalarMul, vec![int_con(n.clone()), g1_con(g1a.clone())]));
        let p_shifted = expect_g1(eval_builtin(&costs, ExBudget::MAX, DefaultFunction::Bls12_381G1ScalarMul, vec![int_con(shifted.clone()), g1_con(g1a)]));
        prop_assert_eq!(p_n, p_shifted);
        let q_n = expect_g2(eval_builtin(&costs, ExBudget::MAX, DefaultFunction::Bls12_381G2ScalarMul, vec![int_con(n), g2_con(g2a.clone())]));
        let q_shifted = expect_g2(eval_builtin(&costs, ExBudget::MAX, DefaultFunction::Bls12_381G2ScalarMul, vec![int_con(shifted), g2_con(g2a)]));
        prop_assert_eq!(q_n, q_shifted);

        // Multi-scalar multiplication equals naive sum.
        let ss: Vec<IBig> = scalars.iter().copied().map(IBig::from).collect();
        let msm = expect_g1(eval_builtin(
            &costs,
            ExBudget::MAX,
            DefaultFunction::Bls12_381G1MultiScalarMul,
            vec![list_int_con(ss.clone()), list_g1_con(pts.clone())],
        ));
        let mut naive = Bls12_381G1Element::zero();
        for (sc, pt) in ss.into_iter().zip(pts.into_iter()) {
            let term = expect_g1(eval_builtin(&costs, ExBudget::MAX, DefaultFunction::Bls12_381G1ScalarMul, vec![int_con(sc), g1_con(pt)]));
            naive = expect_g1(eval_builtin(&costs, ExBudget::MAX, DefaultFunction::Bls12_381G1Add, vec![g1_con(naive), g1_con(term)]));
        }
        prop_assert_eq!(msm, naive);

        // G2 multi-scalar multiplication equals naive sum (including differing lengths and signed scalars).
        let ss_g2: Vec<IBig> = scalars_g2.iter().copied().map(IBig::from).collect();
        let msm_g2 = expect_g2(eval_builtin(
            &costs,
            ExBudget::MAX,
            DefaultFunction::Bls12_381G2MultiScalarMul,
            vec![list_int_con(ss_g2.clone()), list_g2_con(pts_g2.clone())],
        ));
        let mut naive_g2 = Bls12_381G2Element::zero();
        for (sc, pt) in ss_g2.into_iter().zip(pts_g2.into_iter()) {
            let term = expect_g2(eval_builtin(&costs, ExBudget::MAX, DefaultFunction::Bls12_381G2ScalarMul, vec![int_con(sc), g2_con(pt)]));
            naive_g2 = expect_g2(eval_builtin(&costs, ExBudget::MAX, DefaultFunction::Bls12_381G2Add, vec![g2_con(naive_g2), g2_con(term)]));
        }
        prop_assert_eq!(msm_g2, naive_g2);

        // G2 commutativity check.
        let q_ab = expect_g2(eval_builtin(&costs, ExBudget::MAX, DefaultFunction::Bls12_381G2Add, vec![g2_con(g2b.clone()), g2_con(Bls12_381G2Element::zero())]));
        prop_assert_eq!(q_ab, g2b);
    }
}
