#![cfg(feature = "phase2")]

use std::collections::BTreeMap;

use pallas_codec::minicbor;
use pallas_codec::utils::{Bytes, CborWrap, Int, KeepRaw, MaybeIndefArray};
use pallas_primitives::{
    BigInt, ExUnitPrices, ExUnits, PlutusData, PlutusScript, RationalNumber,
    conway::{
        CostModels, DRepVotingThresholds, DatumOption, Language, PoolVotingThresholds,
        PostAlonzoTransactionOutput, Redeemers, ScriptRef, TransactionOutput, Tx, Value,
        WitnessSet,
    },
};
use pallas_traverse::{Era, MultiEraTx};
use pallas_validate::{
    phase2::{
        error::Error,
        script_context::{DataLookupTable, ResolvedInput, SlotConfig},
        tx::{eval_redeemer, eval_redeemer_with_costs, eval_tx},
    },
    utils::{ConwayProtParams, EraCbor, MultiEraProtocolParameters, TxoRef, UtxoMap},
};

const CONWAY4_SCRIPT_HEX: &str = "58a701010032323232323225333002323232323253330073370e900118041baa0011323322533300a3370e900018059baa00513232533300f30110021533300c3370e900018069baa00313371e6eb8c040c038dd50039bae3010300e37546020601c6ea800c5858dd7180780098061baa00516300c001300c300d001300937540022c6014601600660120046010004601000260086ea8004526136565734aae7555cf2ab9f5742ae89";

const CONWAY_V3_COST_MODEL: &[i64] = &[
    100788, 420, 1, 1, 1000, 173, 0, 1, 1000, 59957, 4, 1, 11183, 32, 201305, 8356, 4, 16000, 100,
    16000, 100, 16000, 100, 16000, 100, 16000, 100, 16000, 100, 100, 100, 16000, 100, 94375, 32,
    132994, 32, 61462, 4, 72010, 178, 0, 1, 22151, 32, 91189, 769, 4, 2, 85848, 123203, 7305, -900,
    1716, 549, 57, 85848, 0, 1, 1, 1000, 42921, 4, 2, 24548, 29498, 38, 1, 898148, 27279, 1, 51775,
    558, 1, 39184, 1000, 60594, 1, 141895, 32, 83150, 32, 15299, 32, 76049, 1, 13169, 4, 22100, 10,
    28999, 74, 1, 28999, 74, 1, 43285, 552, 1, 44749, 541, 1, 33852, 32, 68246, 32, 72362, 32,
    7243, 32, 7391, 32, 11546, 32, 85848, 123203, 7305, -900, 1716, 549, 57, 85848, 0, 1, 90434,
    519, 0, 1, 74433, 32, 85848, 123203, 7305, -900, 1716, 549, 57, 85848, 0, 1, 1, 85848, 123203,
    7305, -900, 1716, 549, 57, 85848, 0, 1, 955506, 213312, 0, 2, 270652, 22588, 4, 1457325, 64566,
    4, 20467, 1, 4, 0, 141992, 32, 100788, 420, 1, 1, 81663, 32, 59498, 32, 20142, 32, 24588, 32,
    20744, 32, 25933, 32, 24623, 32, 43053543, 10, 53384111, 14333, 10, 43574283, 26308, 10, 16000,
    100, 16000, 100, 962335, 18, 2780678, 6, 442008, 1, 52538055, 3756, 18, 267929, 18, 76433006,
    8868, 18, 52948122, 18, 1995836, 36, 3227919, 12, 901022, 1, 166917843, 4307, 36, 284546, 36,
    158221314, 26549, 36, 74698472, 36, 333849714, 1, 254006273, 72, 2174038, 72, 2261318, 64571,
    4, 207616, 8310, 4, 1293828, 28716, 63, 0, 1, 1006041, 43623, 251, 0, 1, 100181, 726, 719, 0,
    1, 100181, 726, 719, 0, 1, 100181, 726, 719, 0, 1, 107878, 680, 0, 1, 95336, 1, 281145, 18848,
    0, 1, 180194, 159, 1, 1, 158519, 8942, 0, 1, 159378, 8813, 0, 1, 107490, 3298, 1, 106057, 655,
    1, 1964219, 24520, 3,
];

fn hex_fixture(text: &str) -> Vec<u8> {
    hex::decode(text.trim()).expect("hex fixture")
}

fn ratio(numerator: u64, denominator: u64) -> RationalNumber {
    RationalNumber {
        numerator,
        denominator,
    }
}

fn conway_pparams(
    protocol_version: (u64, u64),
    cost_models: CostModels,
    max_tx_ex_units: ExUnits,
) -> MultiEraProtocolParameters {
    let half = ratio(1, 2);

    MultiEraProtocolParameters::Conway(ConwayProtParams {
        system_start: chrono::DateTime::parse_from_rfc3339("2017-09-23T21:44:51Z").unwrap(),
        epoch_length: 432000,
        slot_length: 1,
        minfee_a: 44,
        minfee_b: 155381,
        max_block_body_size: 90112,
        max_transaction_size: 16384,
        max_block_header_size: 1100,
        key_deposit: 2000000,
        pool_deposit: 500000000,
        desired_number_of_stake_pools: 500,
        protocol_version,
        min_pool_cost: 170000000,
        ada_per_utxo_byte: 4310,
        cost_models_for_script_languages: cost_models,
        execution_costs: ExUnitPrices {
            mem_price: ratio(577, 10000),
            step_price: ratio(721, 10000000),
        },
        max_tx_ex_units,
        max_block_ex_units: ExUnits {
            mem: 72_000_000,
            steps: 20_000_000_000,
        },
        max_value_size: 5000,
        collateral_percentage: 150,
        max_collateral_inputs: 3,
        expansion_rate: ratio(3, 1000),
        treasury_growth_rate: ratio(2, 10),
        maximum_epoch: 18,
        pool_pledge_influence: ratio(3, 10),
        pool_voting_thresholds: PoolVotingThresholds {
            motion_no_confidence: half.clone(),
            committee_normal: half.clone(),
            committee_no_confidence: half.clone(),
            hard_fork_initiation: half.clone(),
            security_voting_threshold: half.clone(),
        },
        drep_voting_thresholds: DRepVotingThresholds {
            motion_no_confidence: half.clone(),
            committee_normal: half.clone(),
            committee_no_confidence: half.clone(),
            update_constitution: half.clone(),
            hard_fork_initiation: half.clone(),
            pp_network_group: half.clone(),
            pp_economic_group: half.clone(),
            pp_technical_group: half.clone(),
            pp_governance_group: half.clone(),
            treasury_withdrawal: half.clone(),
        },
        min_committee_size: 7,
        committee_term_limit: 146,
        governance_action_validity_period: 6,
        governance_action_deposit: 100000000000,
        drep_deposit: 500000000,
        drep_inactivity_period: 20,
        minfee_refscript_cost_per_byte: ratio(15, 1),
    })
}

fn conway4_fixture() -> (Vec<u8>, UtxoMap) {
    let tx_cbor = hex_fixture(include_str!("../../test_data/conway4.tx"));
    let tx: Tx = minicbor::decode(&tx_cbor).unwrap();

    let datum_bytes = hex_fixture("d8799f4568656c6c6fff");
    let datum_opt = DatumOption::Data(CborWrap(minicbor::decode(&datum_bytes).unwrap()));
    let datum_opt_cbor = minicbor::to_vec(datum_opt).unwrap();
    let datum_opt_raw: KeepRaw<'_, DatumOption> = minicbor::decode(&datum_opt_cbor).unwrap();

    let inputs: Vec<_> = tx.transaction_body.inputs.iter().cloned().collect();
    let refs: Vec<_> = tx
        .transaction_body
        .reference_inputs
        .as_ref()
        .unwrap()
        .iter()
        .cloned()
        .collect();

    let mut utxos = UtxoMap::new();
    let insert_out = |utxos: &mut UtxoMap,
                      input: &pallas_primitives::TransactionInput,
                      out: PostAlonzoTransactionOutput<'_>| {
        let encoded = minicbor::to_vec(TransactionOutput::PostAlonzo(KeepRaw::from(out))).unwrap();
        utxos.insert(
            TxoRef(input.transaction_id, input.index as u32),
            EraCbor(Era::Conway, encoded),
        );
    };

    insert_out(
        &mut utxos,
        &inputs[1],
        PostAlonzoTransactionOutput {
            address: Bytes::from(hex_fixture(
                "70faae60072c45d121b6e58ae35c624693ee3dad9ea8ed765eb6f76f9f",
            )),
            value: Value::Coin(100270605),
            datum_option: Some(datum_opt_raw),
            script_ref: None,
        },
    );
    insert_out(
        &mut utxos,
        &inputs[0],
        PostAlonzoTransactionOutput {
            address: Bytes::from(hex_fixture(
                "005c5c318d01f729e205c95eb1b02d623dd10e78ea58f72d0c13f892b2e8904edc699e2f0ce7b72be7cec991df651a222e2ae9244eb5975cba",
            )),
            value: Value::Coin(2554439518),
            datum_option: None,
            script_ref: None,
        },
    );
    insert_out(
        &mut utxos,
        &refs[0],
        PostAlonzoTransactionOutput {
            address: Bytes::from(hex_fixture(
                "70faae60072c45d121b6e58ae35c624693ee3dad9ea8ed765eb6f76f9f",
            )),
            value: Value::Coin(1624870),
            datum_option: None,
            script_ref: Some(CborWrap(ScriptRef::PlutusV3Script(PlutusScript::<3>(
                Bytes::from(hex_fixture(CONWAY4_SCRIPT_HEX)),
            )))),
        },
    );

    (tx_cbor, utxos)
}

fn drain_plutus_data(root: &mut PlutusData) {
    let mut pending = Vec::new();
    match root {
        PlutusData::Array(MaybeIndefArray::Def(xs) | MaybeIndefArray::Indef(xs)) => {
            pending.append(xs);
        }
        PlutusData::Map(
            pallas_codec::utils::KeyValuePairs::Def(kvs)
            | pallas_codec::utils::KeyValuePairs::Indef(kvs),
        ) => {
            for (k, v) in std::mem::take(kvs) {
                pending.push(k);
                pending.push(v);
            }
        }
        PlutusData::Constr(c) => match &mut c.fields {
            MaybeIndefArray::Def(xs) | MaybeIndefArray::Indef(xs) => pending.append(xs),
        },
        PlutusData::BigInt(_) | PlutusData::BoundedBytes(_) => return,
    }
    while let Some(node) = pending.pop() {
        match node {
            PlutusData::Array(MaybeIndefArray::Def(xs) | MaybeIndefArray::Indef(xs)) => {
                pending.extend(xs);
            }
            PlutusData::Map(
                pallas_codec::utils::KeyValuePairs::Def(kvs)
                | pallas_codec::utils::KeyValuePairs::Indef(kvs),
            ) => {
                for (k, v) in kvs {
                    pending.push(k);
                    pending.push(v);
                }
            }
            PlutusData::Constr(c) => match c.fields {
                MaybeIndefArray::Def(xs) | MaybeIndefArray::Indef(xs) => pending.extend(xs),
            },
            PlutusData::BigInt(_) | PlutusData::BoundedBytes(_) => {}
        }
    }
}

fn replace_redeemer_data(tx_cbor: &[u8], new_data: PlutusData) -> Vec<u8> {
    let mut tx: Tx = minicbor::decode(tx_cbor).unwrap();
    let mut wits: WitnessSet = (*tx.transaction_witness_set).clone();
    let mut redeemers = match wits.redeemer.take().unwrap().unwrap() {
        Redeemers::List(mut items) => {
            items[0].data = new_data;
            Redeemers::List(items)
        }
        Redeemers::Map(mut kvs) => {
            kvs.values_mut().next().unwrap().data = new_data;
            Redeemers::Map(kvs)
        }
    };
    let redeemers_cbor = minicbor::to_vec(&redeemers).unwrap();
    match &mut redeemers {
        Redeemers::List(items) => drain_plutus_data(&mut items[0].data),
        Redeemers::Map(kvs) => drain_plutus_data(&mut kvs.values_mut().next().unwrap().data),
    }

    // Re-encode the witness set and transaction on a fresh large-stack builder
    // or with iterative draining so debug-mode recursive PlutusData::drop does
    // not overflow the test runner's 2 MiB stack.
    let wits_cbor = {
        let mut raw_redeemers: KeepRaw<'_, Redeemers> = minicbor::decode(&redeemers_cbor).unwrap();
        wits.redeemer = Some(raw_redeemers);
        let bytes = minicbor::to_vec(&wits).unwrap();
        if let Some(r) = wits.redeemer.take() {
            raw_redeemers = r;
            let mut inner = raw_redeemers.unwrap();
            match &mut inner {
                Redeemers::List(items) => drain_plutus_data(&mut items[0].data),
                Redeemers::Map(kvs) => {
                    drain_plutus_data(&mut kvs.values_mut().next().unwrap().data);
                }
            }
        }
        bytes
    };

    tx.transaction_witness_set = minicbor::decode(&wits_cbor).unwrap();
    let out = minicbor::to_vec(&tx).unwrap();
    let mut decoded_wits = tx.transaction_witness_set.unwrap();
    if let Some(r) = decoded_wits.redeemer.take() {
        let mut inner = r.unwrap();
        match &mut inner {
            Redeemers::List(items) => drain_plutus_data(&mut items[0].data),
            Redeemers::Map(kvs) => drain_plutus_data(&mut kvs.values_mut().next().unwrap().data),
        }
    }
    out
}

fn nested_singleton_arrays(depth: usize) -> PlutusData {
    let mut data = PlutusData::BigInt(BigInt::Int(Int::from(0)));
    for _ in 0..depth {
        data = PlutusData::Array(MaybeIndefArray::Def(vec![data]));
    }
    data
}

#[test]
fn deep_redeemer_does_not_overflow_2mib_stack() {
    let (base_cbor, utxos) = conway4_fixture();
    let tx_cbor = replace_redeemer_data(&base_cbor, nested_singleton_arrays(8_000));
    let pparams = conway_pparams(
        (9, 0),
        CostModels {
            plutus_v1: None,
            plutus_v2: None,
            plutus_v3: Some(CONWAY_V3_COST_MODEL.to_vec()),
            unknown: BTreeMap::new(),
        },
        ExUnits {
            mem: 14_000_000,
            steps: 10_000_000_000,
        },
    );

    let outcome = std::thread::Builder::new()
        .stack_size(2 * 1024 * 1024)
        .spawn(move || {
            let tx = MultiEraTx::decode(&tx_cbor).expect("decode mutated conway tx");
            let report = eval_tx(&tx, &pparams, &utxos, &SlotConfig::default());
            // PlutusData::drop still recurses in debug builds; keep release
            // testing drop on the 2 MiB thread too, and avoid debug drop abort.
            #[cfg(debug_assertions)]
            let _tx = std::mem::ManuallyDrop::new(tx);
            match report {
                Ok(results) => {
                    assert_eq!(results.len(), 1);
                    Ok(results[0].success)
                }
                Err(err) => Err(err.to_string()),
            }
        })
        .expect("spawn 2 MiB thread")
        .join()
        .expect("2 MiB thread must not panic or abort");

    // Reaching here without a stack overflow proves the deep redeemer evaluates
    // to a typed result or error on a 2 MiB stack.
    let _ = outcome;
}

#[test]
fn eval_tx_requires_cost_model_only_for_used_languages() {
    let (tx_cbor, utxos) = conway4_fixture();
    let tx = MultiEraTx::decode(&tx_cbor).unwrap();
    let budget = ExUnits {
        mem: 14_000_000,
        steps: 10_000_000_000,
    };

    // Missing V3 cost model returns CostModelNotFound(PlutusV3).
    let missing_v3 = conway_pparams(
        (9, 0),
        CostModels {
            plutus_v1: Some(vec![0; 166]),
            plutus_v2: Some(vec![0; 175]),
            plutus_v3: None,
            unknown: BTreeMap::new(),
        },
        budget,
    );
    let err = eval_tx(&tx, &missing_v3, &utxos, &SlotConfig::default()).unwrap_err();
    assert!(
        matches!(err, Error::CostModelNotFound(Language::PlutusV3)),
        "got {err:?}"
    );

    // Unused V1/V2 languages may be absent when V3 is present.
    let only_v3 = conway_pparams(
        (9, 0),
        CostModels {
            plutus_v1: None,
            plutus_v2: None,
            plutus_v3: Some(CONWAY_V3_COST_MODEL.to_vec()),
            unknown: BTreeMap::new(),
        },
        budget,
    );
    let report = eval_tx(&tx, &only_v3, &utxos, &SlotConfig::default()).unwrap();
    assert_eq!(report.len(), 1);
    assert!(report[0].success, "{report:#?}");
    assert_eq!(
        report[0].units,
        ExUnits {
            mem: 19_728,
            steps: 6_218_182,
        }
    );
}

#[test]
fn eval_tx_and_eval_redeemer_with_costs_use_parameter_cost_models() {
    let (tx_cbor, utxos) = conway4_fixture();
    let tx = MultiEraTx::decode(&tx_cbor).unwrap();
    let budget = ExUnits {
        mem: 14_000_000,
        steps: 10_000_000_000,
    };

    // Double cekStartupCost-exBudgetCPU (index 29) and cekStartupCost-exBudgetMemory (index 30)
    // in the V3 cost model to prove eval_tx and eval_redeemer_with_costs use the supplied parameters
    // rather than mainnet defaults.
    let mut shifted_v3 = CONWAY_V3_COST_MODEL.to_vec();
    shifted_v3[29] += 50_000;
    shifted_v3[30] += 500;

    let custom_pparams = conway_pparams(
        (9, 0),
        CostModels {
            plutus_v1: None,
            plutus_v2: None,
            plutus_v3: Some(shifted_v3),
            unknown: BTreeMap::new(),
        },
        budget,
    );

    let custom_report = eval_tx(&tx, &custom_pparams, &utxos, &SlotConfig::default()).unwrap();
    assert_eq!(custom_report.len(), 1);
    assert!(custom_report[0].success);
    assert_eq!(
        custom_report[0].units,
        ExUnits {
            mem: 19_728 + 500,
            steps: 6_218_182 + 50_000,
        }
    );

    let resolved: Vec<ResolvedInput<'_>> = utxos
        .iter()
        .map(|(txoref, eracbor)| ResolvedInput {
            input: pallas_primitives::TransactionInput {
                transaction_id: txoref.0,
                index: txoref.1.into(),
            },
            output: minicbor::decode(&eracbor.1).unwrap(),
        })
        .collect();
    let lookup_table = DataLookupTable::from_transaction(&tx, &resolved);
    let redeemer = &tx.redeemers()[0];

    let with_costs = eval_redeemer_with_costs(
        redeemer,
        &tx,
        &resolved,
        &lookup_table,
        &SlotConfig::default(),
        &custom_pparams,
    )
    .unwrap();
    assert!(with_costs.success);
    assert_eq!(with_costs.units, custom_report[0].units);

    let with_defaults = eval_redeemer(
        redeemer,
        &tx,
        &resolved,
        &lookup_table,
        &SlotConfig::default(),
        9,
    )
    .unwrap();
    assert!(with_defaults.success);
    assert_ne!(with_defaults.units, with_costs.units);
}

#[test]
fn eval_tx_respects_max_tx_ex_units() {
    let (tx_cbor, utxos) = conway4_fixture();
    let tx = MultiEraTx::decode(&tx_cbor).unwrap();

    // conway4 spends mem=19_728, steps=6_218_182 under CONWAY_V3_COST_MODEL;
    // constrain both together and each limit alone so neither can be ignored.
    let cases = [
        (
            "both tight",
            ExUnits {
                mem: 1_000,
                steps: 100_000,
            },
        ),
        (
            "cpu only",
            ExUnits {
                mem: 14_000_000,
                steps: 100_000,
            },
        ),
        (
            "mem only",
            ExUnits {
                mem: 1_000,
                steps: 10_000_000_000,
            },
        ),
    ];

    for (label, max_tx_ex_units) in cases {
        let tight_pparams = conway_pparams(
            (9, 0),
            CostModels {
                plutus_v1: None,
                plutus_v2: None,
                plutus_v3: Some(CONWAY_V3_COST_MODEL.to_vec()),
                unknown: BTreeMap::new(),
            },
            max_tx_ex_units,
        );

        let report = eval_tx(&tx, &tight_pparams, &utxos, &SlotConfig::default()).unwrap();
        assert_eq!(report.len(), 1, "{label}");
        assert!(!report[0].success, "{label}: {report:#?}");
        assert_eq!(
            report[0].failure_message.as_deref(),
            Some("execution budget exhausted"),
            "{label}: {report:#?}"
        );
    }
}

#[test]
fn eval_tx_reports_missing_v2_cost_model() {
    let tx_cbor = hex_fixture(include_str!(
        "../../test_data/preview_pv11_exp_mod_integer.tx"
    ));
    let tx = MultiEraTx::decode(&tx_cbor).unwrap();
    let parents = [
        hex_fixture(include_str!(
            "../../test_data/preview_pv11_exp_mod_integer.81129702.parent.tx"
        )),
        hex_fixture(include_str!(
            "../../test_data/preview_pv11_exp_mod_integer.c1f34448.parent.tx"
        )),
    ];
    let decoded_parents: Vec<_> = parents
        .iter()
        .map(|b| MultiEraTx::decode(b).unwrap())
        .collect();

    let mut utxos = UtxoMap::new();
    for input in tx
        .inputs()
        .into_iter()
        .chain(tx.collateral())
        .chain(tx.reference_inputs())
    {
        let parent = decoded_parents
            .iter()
            .find(|p| p.hash() == *input.hash())
            .unwrap();
        let out = parent.output_at(input.index() as usize).unwrap();
        utxos.insert(
            TxoRef(*input.hash(), input.index() as u32),
            EraCbor(Era::Conway, out.encode()),
        );
    }

    let missing_v2 = conway_pparams(
        (11, 0),
        CostModels {
            plutus_v1: None,
            plutus_v2: None,
            plutus_v3: Some(CONWAY_V3_COST_MODEL.to_vec()),
            unknown: BTreeMap::new(),
        },
        ExUnits {
            mem: 16_500_000,
            steps: 10_000_000_000,
        },
    );
    let slot_config = SlotConfig {
        slot_length: 1000,
        zero_slot: 0,
        zero_time: 1666656000000,
    };

    let err = eval_tx(&tx, &missing_v2, &utxos, &slot_config).unwrap_err();
    assert!(
        matches!(err, Error::CostModelNotFound(Language::PlutusV2)),
        "got {err:?}"
    );
}

#[test]
fn eval_tx_and_eval_redeemer_propagate_ledger_errors_and_lookup_table() {
    let (tx_cbor, utxos) = conway4_fixture();
    let tx = MultiEraTx::decode(&tx_cbor).unwrap();
    let pparams = conway_pparams(
        (9, 0),
        CostModels {
            plutus_v1: None,
            plutus_v2: None,
            plutus_v3: Some(CONWAY_V3_COST_MODEL.to_vec()),
            unknown: BTreeMap::new(),
        },
        ExUnits {
            mem: 14_000_000,
            steps: 10_000_000_000,
        },
    );

    // Missing resolved input propagates ResolvedInputNotFound through Error::from_ledger.
    let err = eval_tx(&tx, &pparams, &UtxoMap::new(), &SlotConfig::default()).unwrap_err();
    assert!(
        matches!(err, Error::ResolvedInputNotFound(_)),
        "got {err:?}"
    );

    let resolved: Vec<ResolvedInput<'_>> = utxos
        .iter()
        .map(|(txoref, eracbor)| ResolvedInput {
            input: pallas_primitives::TransactionInput {
                transaction_id: txoref.0,
                index: txoref.1.into(),
            },
            output: minicbor::decode(&eracbor.1).unwrap(),
        })
        .collect();
    let empty_table = DataLookupTable::from_transaction(&tx, &[]);
    let redeemer = &tx.redeemers()[0];

    // Empty lookup table fails with MissingRequiredScript, proving eval_redeemer
    // forwards the caller-supplied DataLookupTable.
    let err = eval_redeemer(
        redeemer,
        &tx,
        &resolved,
        &empty_table,
        &SlotConfig::default(),
        9,
    )
    .unwrap_err();
    assert!(
        matches!(err, Error::MissingRequiredScript { .. }),
        "got {err:?}"
    );

    // Setting zero_slot past the tx validity bound propagates SlotTooFarInThePast.
    let mut bounded_tx: Tx = minicbor::decode(&tx_cbor).unwrap();
    let mut body = (*bounded_tx.transaction_body).clone();
    body.validity_interval_start = Some(1);
    let body_cbor = minicbor::to_vec(&body).unwrap();
    bounded_tx.transaction_body = minicbor::decode(&body_cbor).unwrap();
    let bounded_tx_cbor = minicbor::to_vec(&bounded_tx).unwrap();
    let bounded_multi_tx = MultiEraTx::decode(&bounded_tx_cbor).unwrap();
    let bounded_table = DataLookupTable::from_transaction(&bounded_multi_tx, &resolved);
    let bounded_redeemer = &bounded_multi_tx.redeemers()[0];
    let future_slot_config = SlotConfig {
        slot_length: 1000,
        zero_slot: u64::MAX,
        zero_time: 1596059091000,
    };
    let err = eval_redeemer_with_costs(
        bounded_redeemer,
        &bounded_multi_tx,
        &resolved,
        &bounded_table,
        &future_slot_config,
        &pparams,
    )
    .unwrap_err();
    assert!(
        matches!(
            err,
            Error::SlotTooFarInThePast {
                oldest_allowed: u64::MAX
            }
        ),
        "got {err:?}"
    );
}
