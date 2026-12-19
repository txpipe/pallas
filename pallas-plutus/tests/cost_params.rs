mod common;

use std::collections::BTreeSet;

use common::{
    CONFORMANCE_SEMANTICS_VARIANT, default_cost_model_for_testing,
    load_default_cost_model_params_for_testing,
};
use pallas_codec::minicbor;
use pallas_plutus::uplc::cost::{CostModelVariant, params};
use pallas_plutus::uplc::{
    BuiltinCosts, CostModel, DefaultFunction, ExBudget, Language, MachineCosts, ProtocolVersion,
    SemanticsVariant,
};
use pallas_primitives::conway::CostModels as LedgerCostModels;

const MAINNET_EPOCH_661_HEX: &str = include_str!("../../test_data/mainnet_epoch_661.cost_models");
const PREVIEW_EPOCH_1451_HEX: &str = include_str!("../../test_data/preview_epoch_1451.cost_models");
const V1_PARAM_NAMES_REF: &str = include_str!("data/param-names-v1-1.73.0.0.txt");
const V2_PARAM_NAMES_REF: &str = include_str!("data/param-names-v2-1.73.0.0.txt");
const V3_PARAM_NAMES_REF: &str = include_str!("data/param-names-v3-1.73.0.0.txt");

const BATCH_7: [DefaultFunction; 5] = [
    DefaultFunction::MultiIndexArray,
    DefaultFunction::Policies,
    DefaultFunction::AssetCount,
    DefaultFunction::KeepPolicies,
    DefaultFunction::DropPolicies,
];

fn decode_ledger_cost_models(hex_str: &str) -> LedgerCostModels {
    let bytes = hex::decode(hex_str.trim()).expect("valid hex fixture");
    minicbor::decode(&bytes).expect("valid CBOR CostModels fixture")
}

fn ledger_array(models: &LedgerCostModels, language: Language) -> &[i64] {
    match language {
        Language::V1 => models.plutus_v1.as_deref().expect("PlutusV1 cost model"),
        Language::V2 => models.plutus_v2.as_deref().expect("PlutusV2 cost model"),
        Language::V3 => models.plutus_v3.as_deref().expect("PlutusV3 cost model"),
    }
}

fn count_costed_builtins(costs: &BuiltinCosts) -> usize {
    DefaultFunction::ALL
        .iter()
        .filter(|&&fun| costs.get(fun).is_some())
        .count()
}

fn reference_param_names(language: Language) -> Vec<&'static str> {
    let text = match language {
        Language::V1 => V1_PARAM_NAMES_REF,
        Language::V2 => V2_PARAM_NAMES_REF,
        Language::V3 => V3_PARAM_NAMES_REF,
    };
    let mut seen = BTreeSet::new();
    let mut names = Vec::new();
    for raw_line in text.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        assert!(
            seen.insert(line),
            "duplicate reference parameter name `{line}` for {language:?}"
        );
        names.push(line);
    }
    names
}

#[test]
fn param_tables_match_reference_order() {
    for language in [Language::V1, Language::V2, Language::V3] {
        let expected = reference_param_names(language);
        let actual = params::param_names(language);
        assert_eq!(actual.len(), expected.len(), "{language:?} length mismatch");
        for (idx, (&got, &want)) in actual.iter().zip(expected.iter()).enumerate() {
            assert_eq!(got, want, "{language:?} parameter mismatch at index {idx}");
        }
    }
}

#[test]
fn param_tables_are_bijections_with_machine_and_builtin_names() {
    for (language, expected_len) in [
        (Language::V1, 351),
        (Language::V2, 351),
        (Language::V3, 369),
    ] {
        let table = params::param_names(language);
        assert_eq!(table.len(), expected_len, "{language:?}");
        let table_set: BTreeSet<&str> = table.iter().copied().collect();
        assert_eq!(table_set.len(), table.len(), "duplicate in {language:?}");

        for major in 0..=15 {
            let pv = ProtocolVersion::new(major, 0);
            let variant =
                SemanticsVariant::for_language_and_protocol(language, pv).cost_model_variant();
            let mut expected: BTreeSet<String> = MachineCosts::param_names()
                .iter()
                .map(|&name| name.to_owned())
                .collect();
            expected.extend(BuiltinCosts::param_names(variant));
            let actual: BTreeSet<String> = table.iter().map(|&name| name.to_owned()).collect();
            assert_eq!(actual, expected, "{language:?} at PV {pv}");
        }
    }
    assert_eq!(params::param_names(Language::V1), params::V1_PARAM_NAMES);
    assert_eq!(params::param_names(Language::V2), params::V2_PARAM_NAMES);
    assert_eq!(params::param_names(Language::V3), params::V3_PARAM_NAMES);
}

#[test]
fn param_table_key_positions_match_reference_ordering() {
    let v1 = params::V1_PARAM_NAMES;
    let v2 = params::V2_PARAM_NAMES;
    let v3 = params::V3_PARAM_NAMES;

    // V1 uses the canonical reference parameter names (not legacy Alonzo genesis names).
    assert_eq!(v1[14], "blake2b_256-cpu-arguments-intercept");
    assert_eq!(v1[163], "verifyEd25519Signature-cpu-arguments-intercept");

    // Batch 2/3/4/4b and cekConstr/cekCase differ in position across V1, V2, and V3.
    assert_eq!(v1[166], "serialiseData-cpu-arguments-intercept");
    assert_eq!(v1[170], "verifyEcdsaSecp256k1Signature-cpu-arguments");
    assert_eq!(v1[175], "cekConstrCost-exBudgetCPU");
    assert_eq!(v1[179], "bls12_381_G1_add-cpu-arguments");
    assert_eq!(v1[223], "integerToByteString-cpu-arguments-c0");
    assert_eq!(v1[233], "andByteString-cpu-arguments-intercept");
    assert_eq!(v1[279], "expModInteger-cpu-arguments-coefficient00");
    assert_eq!(v1[332], "multiIndexArray-cpu-arguments-c0");
    assert_eq!(v1[350], "dropPolicies-memory-arguments-slope");

    assert_eq!(v2[133], "serialiseData-cpu-arguments-intercept");
    assert_eq!(v2[167], "verifyEcdsaSecp256k1Signature-cpu-arguments");
    assert_eq!(v2[175], "integerToByteString-cpu-arguments-c0");
    assert_eq!(v2[185], "cekConstrCost-exBudgetCPU");
    assert_eq!(v2[189], "bls12_381_G1_add-cpu-arguments");
    assert_eq!(v2[233], "andByteString-cpu-arguments-intercept");
    assert_eq!(v2[279], "expModInteger-cpu-arguments-coefficient00");
    assert_eq!(v2[332], "multiIndexArray-cpu-arguments-c0");

    assert_eq!(v3[151], "serialiseData-cpu-arguments-intercept");
    assert_eq!(v3[193], "cekConstrCost-exBudgetCPU");
    assert_eq!(v3[197], "bls12_381_G1_add-cpu-arguments");
    assert_eq!(v3[241], "integerToByteString-cpu-arguments-c0");
    assert_eq!(v3[251], "andByteString-cpu-arguments-intercept");
    assert_eq!(v3[297], "expModInteger-cpu-arguments-coefficient00");
    assert_eq!(v3[350], "multiIndexArray-cpu-arguments-c0");
    assert_eq!(v3[368], "dropPolicies-memory-arguments-slope");

    // V1 and V2 share identical batch 5..7 layout starting at index 233.
    assert_eq!(&v1[233..], &v2[233..]);
    assert_eq!(&v1[233..], &v3[251..]);

    // `unionValue` lists `c10` before `c01` in all three ParamName definitions.
    assert_eq!(v1[309], "unionValue-cpu-arguments-c10");
    assert_eq!(v1[310], "unionValue-cpu-arguments-c01");
    assert_eq!(v3[327], "unionValue-cpu-arguments-c10");
    assert_eq!(v3[328], "unionValue-cpu-arguments-c01");

    // V3 omits the redundant `minimum` memory parameter on `modInteger` and `remainderInteger`.
    assert!(v1.contains(&"modInteger-memory-arguments-minimum"));
    assert!(v1.contains(&"remainderInteger-memory-arguments-minimum"));
    assert!(!v3.contains(&"modInteger-memory-arguments-minimum"));
    assert!(!v3.contains(&"remainderInteger-memory-arguments-minimum"));
}

#[test]
fn from_ledger_maps_every_position_and_handles_short_and_long_arrays() {
    let pv11 = ProtocolVersion::new(11, 0);

    for language in [Language::V1, Language::V2, Language::V3] {
        let names = reference_param_names(language);
        let full: Vec<i64> = (1..=names.len() as i64).map(|i| i * 7 - 500).collect();

        for major in [8, 9, 10, 11, 12] {
            let pv = ProtocolVersion::new(major, 0);
            let semantics = SemanticsVariant::for_language_and_protocol(language, pv);
            let from_ledger = CostModel::from_ledger(language, pv, &full).unwrap();
            let from_named = CostModel::from_named_params(
                semantics.cost_model_variant(),
                names.iter().copied().zip(full.iter().copied()),
            )
            .unwrap()
            .with_semantics(semantics);
            assert_eq!(from_ledger, from_named, "{language:?} at {pv}");
            assert!(from_ledger.builtins.is_complete(), "{language:?} at {pv}");
        }

        let from_ledger = CostModel::from_ledger(language, pv11, &full).unwrap();
        let semantics = SemanticsVariant::for_language_and_protocol(language, pv11);

        // Extra trailing values (including extreme i64s) are ignored.
        let mut extended = full.clone();
        extended.extend_from_slice(&[0, -1, 42, i64::MIN, i64::MAX]);
        let from_extended = CostModel::from_ledger(language, pv11, &extended).unwrap();
        assert_eq!(from_extended, from_ledger, "{language:?} extended");

        // Empty array yields MAX machine costs and no costed builtins.
        let empty = CostModel::from_ledger(language, pv11, &[]).unwrap();
        assert_eq!(empty.machine, MachineCosts::default());
        assert_eq!(empty.builtins, BuiltinCosts::empty());
        assert_eq!(empty.semantics, semantics);

        // Partial builtin (3 of 4 addInteger parameters) leaves that builtin absent.
        let partial = CostModel::from_ledger(language, pv11, &full[..3]).unwrap();
        assert_eq!(partial.builtins.get(DefaultFunction::AddInteger), None);

        // Supplying all 4 parameters populates addInteger and nothing else.
        let four = CostModel::from_ledger(language, pv11, &full[..4]).unwrap();
        assert!(four.builtins.get(DefaultFunction::AddInteger).is_some());
        assert_eq!(count_costed_builtins(&four.builtins), 1);

        // Partial machine parameter sets CPU and leaves memory at i64::MAX.
        let half_apply = CostModel::from_ledger(language, pv11, &full[..18]).unwrap();
        assert_eq!(half_apply.machine.apply.cpu, full[17]);
        assert_eq!(half_apply.machine.apply.mem, i64::MAX);
        assert_eq!(half_apply.machine.startup, ExBudget::MAX);
    }

    // Historical ledger array lengths leave later builtins absent and missing cek costs MAX.
    let v1_orig =
        CostModel::from_ledger(Language::V1, pv11, &params::MAINNET_EPOCH_661_V1[..166]).unwrap();
    assert_eq!(count_costed_builtins(&v1_orig.builtins), 51);
    assert!(
        v1_orig
            .builtins
            .get(DefaultFunction::SerialiseData)
            .is_none()
    );
    assert_eq!(v1_orig.machine.constr, ExBudget::MAX);
    assert_eq!(v1_orig.machine.case, ExBudget::MAX);

    let v2_orig =
        CostModel::from_ledger(Language::V2, pv11, &params::MAINNET_EPOCH_661_V2[..175]).unwrap();
    assert_eq!(count_costed_builtins(&v2_orig.builtins), 54);
    assert!(
        v2_orig
            .builtins
            .get(DefaultFunction::SerialiseData)
            .is_some()
    );
    assert!(
        v2_orig
            .builtins
            .get(DefaultFunction::IntegerToByteString)
            .is_none()
    );
    assert_eq!(v2_orig.machine.constr, ExBudget::MAX);

    let v2_plomin =
        CostModel::from_ledger(Language::V2, pv11, &params::MAINNET_EPOCH_661_V2[..185]).unwrap();
    assert_eq!(count_costed_builtins(&v2_plomin.builtins), 56);
    assert!(
        v2_plomin
            .builtins
            .get(DefaultFunction::ByteStringToInteger)
            .is_some()
    );
    assert_eq!(v2_plomin.machine.constr, ExBudget::MAX);

    let v3_chang =
        CostModel::from_ledger(Language::V3, pv11, &params::MAINNET_EPOCH_661_V3[..251]).unwrap();
    assert_eq!(count_costed_builtins(&v3_chang.builtins), 75);
    assert!(
        v3_chang
            .builtins
            .get(DefaultFunction::AndByteString)
            .is_none()
    );
    assert_eq!(v3_chang.machine.constr, ExBudget::new(16_000, 100));

    let v3_plomin =
        CostModel::from_ledger(Language::V3, pv11, &params::MAINNET_EPOCH_661_V3[..297]).unwrap();
    assert_eq!(count_costed_builtins(&v3_plomin.builtins), 87);
    assert!(
        v3_plomin
            .builtins
            .get(DefaultFunction::ExpModInteger)
            .is_none()
    );
}

#[test]
fn from_ledger_selects_semantics_and_costing_variant_by_protocol_major() {
    use SemanticsVariant::{A, B, C, D, E, F, G};

    let matrix = [
        (8, A, A, C),
        (9, B, B, C),
        (10, B, B, C),
        (11, D, D, E),
        (12, F, F, G),
        (13, F, F, G),
    ];
    for (major, v1_sem, v2_sem, v3_sem) in matrix {
        for minor in [0, 1, 5] {
            let pv = ProtocolVersion::new(major, minor);
            for (language, expected_sem) in [
                (Language::V1, v1_sem),
                (Language::V2, v2_sem),
                (Language::V3, v3_sem),
            ] {
                let model = CostModel::mainnet_default(language, pv);
                assert_eq!(model.semantics, expected_sem, "{language:?} at {pv}");
            }
        }
    }

    // Verify variant-dependent costing shapes actually change across majors:
    // V1 multiplyInteger is AddedSizes in A (PV 8) and MultipliedSizes in B (PV 9).
    let v1_pv8 = CostModel::mainnet_default(Language::V1, ProtocolVersion::new(8, 0));
    let v1_pv9 = CostModel::mainnet_default(Language::V1, ProtocolVersion::new(9, 0));
    assert_ne!(
        v1_pv8
            .builtins
            .eval_two(DefaultFunction::MultiplyInteger, 4, 5),
        v1_pv9
            .builtins
            .eval_two(DefaultFunction::MultiplyInteger, 4, 5),
    );

    // V3 modInteger is ConstAboveDiagonal in C (PV 10) and AboveAndBelowDiagonal in E (PV 11).
    let v3_pv10 = CostModel::mainnet_default(Language::V3, ProtocolVersion::new(10, 0));
    let v3_pv11 = CostModel::mainnet_default(Language::V3, ProtocolVersion::new(11, 0));
    let v3_pv12 = CostModel::mainnet_default(Language::V3, ProtocolVersion::new(12, 0));
    assert_ne!(
        v3_pv10.builtins.eval_two(DefaultFunction::ModInteger, 2, 5),
        v3_pv11.builtins.eval_two(DefaultFunction::ModInteger, 2, 5),
    );
    // PV 12 (G) shares the costing shapes of PV 11 (E).
    assert_eq!(v3_pv12.builtins, v3_pv11.builtins);
    assert_eq!(v3_pv12.machine, v3_pv11.machine);
    assert_eq!(v3_pv12.semantics, G);
}

#[test]
fn from_ledger_accepts_mainnet_epoch_661_and_preview_epoch_1451() {
    let mainnet = decode_ledger_cost_models(MAINNET_EPOCH_661_HEX);
    let preview = decode_ledger_cost_models(PREVIEW_EPOCH_1451_HEX);

    for (label, fixture) in [
        ("mainnet epoch 661", &mainnet),
        ("preview epoch 1451", &preview),
    ] {
        for language in [Language::V1, Language::V2, Language::V3] {
            let values = ledger_array(fixture, language);
            for major in [9, 10, 11, 12] {
                let pv = ProtocolVersion::new(major, 0);
                let model = CostModel::from_ledger(language, pv, values)
                    .unwrap_or_else(|err| panic!("{label} {language:?} at {pv} failed: {err}"));

                assert_eq!(model.machine.startup, ExBudget::new(100, 100));
                assert_eq!(model.machine.var, ExBudget::new(16_000, 100));
                assert_eq!(model.machine.constr, ExBudget::new(16_000, 100));
                assert_eq!(model.machine.case, ExBudget::new(16_000, 100));

                for &fun in DefaultFunction::ALL {
                    let is_batch_7 = BATCH_7.contains(&fun);
                    assert_eq!(
                        model.builtins.get(fun).is_none(),
                        is_batch_7,
                        "{label} {language:?} at {pv}: unexpected presence for {fun}"
                    );
                }
            }
        }
    }

    // Mainnet default constants equal the epoch 661 fixture byte-for-byte / element-for-element.
    for language in [Language::V1, Language::V2, Language::V3] {
        let values = ledger_array(&mainnet, language);
        assert_eq!(params::mainnet_default_values(language), values);
        for major in [9, 10, 11, 12] {
            let pv = ProtocolVersion::new(major, 0);
            assert_eq!(
                CostModel::mainnet_default(language, pv),
                CostModel::from_ledger(language, pv, values).unwrap(),
            );
        }
    }

    // In epoch 661, V1 and V2 carry identical values for every named parameter.
    let pv11 = ProtocolVersion::new(11, 0);
    assert_eq!(
        CostModel::mainnet_default(Language::V1, pv11),
        CostModel::mainnet_default(Language::V2, pv11),
    );
}

#[test]
fn testing_cost_model_fixture_matches_reference_variant_e_and_semantics_g() {
    let raw = load_default_cost_model_params_for_testing();
    assert_eq!(raw.len(), 369);

    let model = default_cost_model_for_testing();
    assert_eq!(model.semantics, CONFORMANCE_SEMANTICS_VARIANT);
    assert_eq!(model.semantics.cost_model_variant(), CostModelVariant::E);
    assert!(model.builtins.is_complete());
    assert_eq!(model.machine.startup, ExBudget::new(100, 100));
    assert_eq!(model.machine.case, ExBudget::new(16_000, 100));

    // Ordering the named testing parameters by the reference V3 layout reproduces the same model.
    let by_name: std::collections::HashMap<&str, i64> =
        raw.iter().map(|(k, v)| (k.as_str(), *v)).collect();
    let positional: Vec<i64> = reference_param_names(Language::V3)
        .iter()
        .map(|&name| by_name[name])
        .collect();
    let from_ledger =
        CostModel::from_ledger(Language::V3, ProtocolVersion::new(12, 0), &positional).unwrap();
    assert_eq!(from_ledger, model);

    // Spot-check updated 1.73.0.0 values (including negative quadratic coefficient -900).
    assert_eq!(
        by_name["divideInteger-cpu-arguments-model-arguments-c02"],
        -900
    );
    assert_eq!(
        model
            .builtins
            .eval_two(DefaultFunction::DivideInteger, 2, 5),
        Some(ExBudget::new(153_818, 1))
    );
    assert_eq!(
        model
            .builtins
            .eval_three(DefaultFunction::ExpModInteger, 2, 3, 4),
        Some(ExBudget::new(5_938_429, 4))
    );
    assert_eq!(
        model
            .builtins
            .eval_two(DefaultFunction::ValueContains, 5, 2),
        Some(ExBudget::new(684_907, 1))
    );
}
