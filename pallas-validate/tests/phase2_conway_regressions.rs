#![cfg(feature = "phase2")]

use std::str::FromStr;

use pallas_codec::minicbor;
use pallas_crypto::hash::Hash;
use pallas_primitives::{
    ExUnitPrices, ExUnits, RationalNumber, alonzo,
    conway::{CostModels, DRepVotingThresholds, PoolVotingThresholds, TransactionOutput},
};
use pallas_traverse::{Era, MultiEraTx};
use pallas_validate::{
    phase2::{
        evaluate_tx, evaluate_tx_last_wins,
        script_context::{DataLookupTable, ResolvedInput, SlotConfig},
        tx::{eval_redeemer_with_costs, eval_tx, eval_tx_last_wins},
    },
    utils::{ConwayProtParams, EraCbor, MultiEraProtocolParameters, TxoRef, UtxoMap},
};

fn hex_fixture(text: &str) -> Vec<u8> {
    hex::decode(text.trim()).expect("hex fixture")
}

fn ratio(numerator: u64, denominator: u64) -> RationalNumber {
    RationalNumber {
        numerator,
        denominator,
    }
}

fn pparams(protocol_version: (u64, u64), cost_models: &str) -> MultiEraProtocolParameters {
    let cost_models: CostModels = minicbor::decode(&hex_fixture(cost_models)).unwrap();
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
        max_tx_ex_units: ExUnits {
            mem: 16_500_000,
            steps: 10_000_000_000,
        },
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

fn load_utxos(text: &str) -> UtxoMap {
    let mut utxos = UtxoMap::new();
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let mut parts = line.split_whitespace();
        let tx_hash = Hash::<32>::from_str(parts.next().expect("tx hash")).expect("valid tx hash");
        let index: u32 = parts.next().expect("index").parse().expect("valid index");
        let cbor = hex::decode(parts.next().expect("output cbor")).expect("valid hex");
        utxos.insert(TxoRef(tx_hash, index), EraCbor(Era::Conway, cbor));
    }
    utxos
}

fn assert_on_chain_units(
    tx_hex: &str,
    utxos_text: &str,
    protocol_version: (u64, u64),
    cost_models: &str,
) {
    let cbor = hex_fixture(tx_hex);
    let tx = MultiEraTx::decode(&cbor).unwrap();
    let utxos = load_utxos(utxos_text);
    let params = pparams(protocol_version, cost_models);

    let report = eval_tx(&tx, &params, &utxos, &SlotConfig::default()).unwrap();
    assert_eq!(report.len(), tx.redeemers().len());

    for (result, redeemer) in report.iter().zip(tx.redeemers()) {
        assert!(
            result.success,
            "{:?}[{}] failed: {:?}",
            result.tag, result.index, result.failure_message
        );
        let on_chain = redeemer.ex_units();
        assert_eq!(result.units, on_chain, "{:?}[{}]", result.tag, result.index);
    }
}

#[test]
// Mainnet 7dc60dd77b3b323ceac0011e49dab36a9b03126210fa1421f09ff21e58b6e9ed (epoch 661, PV 11):
// PlutusV1 spending transaction with reference inputs carrying reference scripts.
fn mainnet_conway_plutus_v1_reference_inputs() {
    assert_on_chain_units(
        include_str!("../../test_data/mainnet_conway_v1_ref_ep661.tx"),
        include_str!("../../test_data/mainnet_conway_v1_ref_ep661.utxos"),
        (11, 0),
        include_str!("../../test_data/mainnet_epoch_661.cost_models"),
    );
}

#[test]
// Mainnet 6f8885b57910394089b1281e55b083a47788254e4be7217f36a0131fa388f0ee (epoch 661, PV 11):
// Conway Certificate::Reg with a script staking credential.
fn mainnet_conway_cert_reg_ep661() {
    assert_on_chain_units(
        include_str!("../../test_data/mainnet_conway_cert_reg_ep661.tx"),
        include_str!("../../test_data/mainnet_conway_cert_reg_ep661.utxos"),
        (11, 0),
        include_str!("../../test_data/mainnet_epoch_661.cost_models"),
    );
}

#[test]
// Mainnet 9275d89ac5460ec48d038747266760f9b602d55003c3d2186a6c56ab1d5a926f (epoch 600, PV 10):
// Conway Certificate::Reg with a script staking credential.
fn mainnet_conway_cert_reg_ep600() {
    assert_on_chain_units(
        include_str!("../../test_data/mainnet_conway_cert_reg_ep600.tx"),
        include_str!("../../test_data/mainnet_conway_cert_reg_ep600.utxos"),
        (10, 0),
        include_str!("../../test_data/mainnet_epoch_600.cost_models"),
    );
}

#[test]
// Mainnet 4c9703367bc81b075fbdd5d8b6862882e347a7b1d308b3ef6a485131ace5c739 (epoch 520, PV 9):
// PlutusV2 certifying transaction where DCert wraps the staking credential in StakingHash.
fn mainnet_conway_plutus_v2_cert_staking_hash() {
    assert_on_chain_units(
        include_str!("../../test_data/mainnet_conway_v2_cert_ep520.tx"),
        include_str!("../../test_data/mainnet_conway_v2_cert_ep520.utxos"),
        (9, 0),
        include_str!("../../test_data/mainnet_epoch_507.cost_models"),
    );
}

#[test]
// Mainnet d7bc3a467e1fda97a6d363d22f50036ebaddabf75e08ce495e0dc1504cb78c54 (epoch 520, PV 9):
// spends a legacy Mary/Alonzo output containing a zero-quantity native asset entry.
fn mainnet_conway_zero_quantity_legacy_asset() {
    let utxos_text = include_str!("../../test_data/mainnet_conway_zero_asset_ep520.utxos");
    let utxos = load_utxos(utxos_text);
    let has_zero_legacy_asset = utxos.values().any(|era_cbor| {
        if let Ok(TransactionOutput::Legacy(legacy)) = minicbor::decode(&era_cbor.1)
            && let alonzo::Value::Multiasset(_, ref assets) = legacy.amount
        {
            assets
                .iter()
                .any(|(_, tokens)| tokens.iter().any(|(_, qty)| *qty == 0))
        } else {
            false
        }
    });
    assert!(
        has_zero_legacy_asset,
        "fixture must contain a legacy output with a 0-quantity native asset"
    );

    assert_on_chain_units(
        include_str!("../../test_data/mainnet_conway_zero_asset_ep520.tx"),
        utxos_text,
        (9, 0),
        include_str!("../../test_data/mainnet_epoch_507.cost_models"),
    );
}

#[test]
// Mainnet ee4e4f32a617e854557bee33315e575edee83a65e37873dbadb04aa58c766074 (epoch 507, PV 9):
// PlutusV1 spend transaction with duplicate witness datums.
fn mainnet_conway_plutus_v1_duplicate_datums_ep507() {
    assert_on_chain_units(
        include_str!("../../test_data/mainnet_conway_v1_dup_datum_ep507.tx"),
        include_str!("../../test_data/mainnet_conway_v1_dup_datum_ep507.utxos"),
        (9, 0),
        include_str!("../../test_data/mainnet_epoch_507.cost_models"),
    );
}

#[test]
// Mainnet 17354c81449608eb3dc6fe7135aef0f2cbfbc0fb0922cfe274fbe8b30a24dc93 (epoch 520, PV 9):
// PlutusV1 spend transaction with duplicate witness datums.
fn mainnet_conway_plutus_v1_duplicate_datums_ep520() {
    assert_on_chain_units(
        include_str!("../../test_data/mainnet_conway_v1_dup_datum_ep520.tx"),
        include_str!("../../test_data/mainnet_conway_v1_dup_datum_ep520.utxos"),
        (9, 0),
        include_str!("../../test_data/mainnet_epoch_507.cost_models"),
    );
}

#[test]
// Mainnet 4afb418ebeff1832a365f67d9cdd6e13c31661aabd7c709875220a40d75c3636 (epoch 515, PV 9):
// validity_interval_start = 1000 (Byron era slot).
fn mainnet_conway_byron_validity_start_ep515() {
    assert_on_chain_units(
        include_str!("../../test_data/mainnet_conway_byron_slot_ep515.tx"),
        include_str!("../../test_data/mainnet_conway_byron_slot_ep515.utxos"),
        (9, 0),
        include_str!("../../test_data/mainnet_epoch_507.cost_models"),
    );
}

#[test]
// Mainnet 526d77225ca39291d55e834794e7887533f9457f2e867e1342c628a0cdd53c8c (epoch 632, PV 10):
// validity_interval_start = 1000 (Byron era slot).
fn mainnet_conway_byron_validity_start_ep632() {
    assert_on_chain_units(
        include_str!("../../test_data/mainnet_conway_byron_slot_ep632.tx"),
        include_str!("../../test_data/mainnet_conway_byron_slot_ep632.utxos"),
        (10, 0),
        include_str!("../../test_data/mainnet_epoch_600.cost_models"),
    );
}

#[test]
// Mainnet ecda4e47f7c7b669beed2eeb73b6180a090b2cf3678487736a3db9e6c0683bd3 (epoch 673, PV 11):
// validity_interval_start = 0 (Byron genesis slot).
fn mainnet_conway_byron_validity_start_ep673() {
    assert_on_chain_units(
        include_str!("../../test_data/mainnet_conway_byron_slot_ep673.tx"),
        include_str!("../../test_data/mainnet_conway_byron_slot_ep673.utxos"),
        (11, 0),
        include_str!("../../test_data/mainnet_epoch_661.cost_models"),
    );
}

#[test]
// Mainnet 51f495aa23f4b3b3aa90afde4a0e67823bb7ac4ac65f5ffbb138373b863f2f74 (epoch 518, PV 9):
// Propose governance action updating ProtocolParamUpdate cost_models_for_script_languages (key 18).
fn mainnet_conway_propose_cost_models_ep518() {
    assert_on_chain_units(
        include_str!("../../test_data/mainnet_conway_propose_cm_ep518.tx"),
        include_str!("../../test_data/mainnet_conway_propose_cm_ep518.utxos"),
        (9, 0),
        include_str!("../../test_data/mainnet_epoch_507.cost_models"),
    );
}

#[test]
// Mainnet c82f3834898e4d70d3605fa0d92ffe31345701075b107a54309c1525f9581f62 (epoch 633, PV 10):
// Propose governance action updating ProtocolParamUpdate cost_models_for_script_languages (key 18).
fn mainnet_conway_propose_cost_models_ep633() {
    assert_on_chain_units(
        include_str!("../../test_data/mainnet_conway_propose_cm_ep633.tx"),
        include_str!("../../test_data/mainnet_conway_propose_cm_ep633.utxos"),
        (10, 0),
        include_str!("../../test_data/mainnet_epoch_600.cost_models"),
    );
}

#[test]
// Mainnet 9edff91bb58d0e187a9a793039cd0b4305bee807b38dfcea340951682c4fcd48 (epoch 517, PV 9):
// spends a PostAlonzo output containing a zero-quantity native asset entry.
fn mainnet_conway_zero_quantity_post_alonzo_asset() {
    let utxos_text = include_str!("../../test_data/mainnet_conway_zero_post_alonzo_ep517.utxos");
    let utxos = load_utxos(utxos_text);
    let has_zero_post_alonzo_asset = utxos.values().any(|era_cbor| {
        if let Ok(TransactionOutput::PostAlonzo(output)) = minicbor::decode(&era_cbor.1)
            && let pallas_primitives::conway::Value::Multiasset(_, ref assets) = output.value
        {
            assets
                .values()
                .any(|tokens| tokens.values().any(|qty| u64::from(*qty) == 0))
        } else {
            false
        }
    });
    assert!(
        has_zero_post_alonzo_asset,
        "fixture must contain a PostAlonzo output with a 0-quantity native asset"
    );

    assert_on_chain_units(
        include_str!("../../test_data/mainnet_conway_zero_post_alonzo_ep517.tx"),
        utxos_text,
        (9, 0),
        include_str!("../../test_data/mainnet_epoch_507.cost_models"),
    );
}

fn resolved_inputs_from_utxos<'a>(
    utxos: &'a UtxoMap,
) -> Vec<pallas_plutus::ledger::script_context::ResolvedInput<'a>> {
    utxos
        .iter()
        .map(
            |(txoref, eracbor)| pallas_plutus::ledger::script_context::ResolvedInput {
                input: pallas_primitives::TransactionInput {
                    transaction_id: txoref.0,
                    index: txoref.1.into(),
                },
                output: minicbor::decode(&eracbor.1).unwrap(),
            },
        )
        .collect()
}

fn v1_resolved_inputs_from_utxos<'a>(utxos: &'a UtxoMap) -> Vec<ResolvedInput<'a>> {
    utxos
        .iter()
        .map(|(txoref, eracbor)| ResolvedInput {
            input: pallas_primitives::TransactionInput {
                transaction_id: txoref.0,
                index: txoref.1.into(),
            },
            output: minicbor::decode(&eracbor.1).unwrap(),
        })
        .collect()
}

fn fits_budget(eval: ExUnits, declared: ExUnits) -> bool {
    eval.mem <= declared.mem && eval.steps <= declared.steps
}

fn assert_duplicate_mint_redeemer_last_wins(
    tx_hex: &str,
    utxos_text: &str,
    expected_raw_len: usize,
) {
    use pallas_plutus::ledger::script_context::{SlotConfig as LedgerSlotConfig, TxInfo, TxInfoV2};
    use pallas_primitives::conway::RedeemerTag;

    let cbor = hex_fixture(tx_hex);
    let tx = MultiEraTx::decode(&cbor).unwrap();
    let raw_redeemers = tx.redeemers();
    assert_eq!(raw_redeemers.len(), expected_raw_len);
    let last = raw_redeemers.last().unwrap();

    let utxos = load_utxos(utxos_text);
    let params = pparams(
        (9, 0),
        include_str!("../../test_data/mainnet_epoch_507.cost_models"),
    );
    let report = eval_tx_last_wins(&tx, &params, &utxos, &SlotConfig::default()).unwrap();
    let facade_report =
        evaluate_tx_last_wins(&tx, &params, &utxos, &SlotConfig::default()).unwrap();

    assert_eq!(report.len(), 1);
    assert_eq!(facade_report.len(), 1);
    assert_eq!(facade_report[0].tag, report[0].tag);
    assert_eq!(facade_report[0].index, report[0].index);
    assert_eq!(facade_report[0].units, report[0].units);
    assert_eq!(facade_report[0].success, report[0].success);

    let result = &report[0];
    assert!(
        result.success,
        "{:?}[{}] failed: {:?}",
        result.tag, result.index, result.failure_message
    );
    assert_eq!(result.tag, RedeemerTag::Mint);
    assert_eq!(result.index, 0);
    assert!(
        fits_budget(result.units, last.ex_units()),
        "eval {:?} must fit last declared {:?}",
        result.units,
        last.ex_units()
    );

    let conway_tx = tx.as_conway().unwrap();
    let resolved = resolved_inputs_from_utxos(&utxos);
    let TxInfo::V2(tx_info) =
        TxInfoV2::from_transaction(conway_tx, &resolved, &LedgerSlotConfig::default()).unwrap()
    else {
        panic!("expected TxInfo::V2");
    };
    assert_eq!(tx_info.redeemers.len(), 1);
    assert_eq!(tx_info.redeemers[0].1.ex_units, last.ex_units());
    assert_eq!(&tx_info.redeemers[0].1.data, last.data());
}

#[test]
// Mainnet e4945931b9c51a03f39eeb5bdb5c41d61612ea5c45b0143efacab71f226b2fca (epoch 523, PV 9):
// duplicate (Mint, 0) list entries where entry 0 declares a smaller budget than surviving entry 1.
fn mainnet_conway_dup_redeemer_ep523() {
    use pallas_primitives::conway::RedeemerTag;

    let tx_hex = include_str!("../../test_data/mainnet_conway_dup_redeemer_ep523.tx");
    let utxos_text = include_str!("../../test_data/mainnet_conway_dup_redeemer_ep523.utxos");
    assert_duplicate_mint_redeemer_last_wins(tx_hex, utxos_text, 2);

    let cbor = hex_fixture(tx_hex);
    let tx = MultiEraTx::decode(&cbor).unwrap();
    let raw = tx.redeemers();
    let utxos = load_utxos(utxos_text);
    let params = pparams(
        (9, 0),
        include_str!("../../test_data/mainnet_epoch_507.cost_models"),
    );
    let report = eval_tx_last_wins(&tx, &params, &utxos, &SlotConfig::default()).unwrap();
    assert!(
        !fits_budget(report[0].units, raw[0].ex_units()),
        "eval {:?} should exceed overwritten entry 0 {:?}",
        report[0].units,
        raw[0].ex_units()
    );

    // Legacy v1 entry points keep one report per raw redeemer and build context for overwritten entries.
    let legacy_report = eval_tx(&tx, &params, &utxos, &SlotConfig::default()).unwrap();
    let legacy_facade = evaluate_tx(&tx, &params, &utxos, &SlotConfig::default()).unwrap();
    assert_eq!(legacy_report.len(), raw.len());
    assert_eq!(legacy_facade.len(), raw.len());
    for entry in legacy_report.iter().chain(legacy_facade.iter()) {
        assert_eq!(entry.tag, RedeemerTag::Mint);
        assert_eq!(entry.index, 0);
    }

    let v1_resolved = v1_resolved_inputs_from_utxos(&utxos);
    let lookup_table = DataLookupTable::from_transaction(&tx, &v1_resolved);
    let single_overwritten = eval_redeemer_with_costs(
        &raw[0],
        &tx,
        &v1_resolved,
        &lookup_table,
        &SlotConfig::default(),
        &params,
    )
    .expect("legacy single-redeemer evaluation must preserve overwritten entry context");
    assert_eq!(single_overwritten.tag, RedeemerTag::Mint);
    assert_eq!(single_overwritten.index, 0);
}

#[test]
// Mainnet ef1d532dbd73dfb58f370e5f370179152f11d78057845a92790ae32c64c129b3 (epoch 524, PV 9):
// duplicate (Mint, 0) list entries where entry 0 declares a smaller budget than surviving entry 1.
fn mainnet_conway_dup_redeemer_ep524() {
    let tx_hex = include_str!("../../test_data/mainnet_conway_dup_redeemer_ep524.tx");
    let utxos_text = include_str!("../../test_data/mainnet_conway_dup_redeemer_ep524.utxos");
    assert_duplicate_mint_redeemer_last_wins(tx_hex, utxos_text, 2);

    let cbor = hex_fixture(tx_hex);
    let tx = MultiEraTx::decode(&cbor).unwrap();
    let raw = tx.redeemers();
    let params = pparams(
        (9, 0),
        include_str!("../../test_data/mainnet_epoch_507.cost_models"),
    );
    let report = eval_tx_last_wins(
        &tx,
        &params,
        &load_utxos(utxos_text),
        &SlotConfig::default(),
    )
    .unwrap();
    assert!(
        !fits_budget(report[0].units, raw[0].ex_units()),
        "eval {:?} should exceed overwritten entry 0 {:?}",
        report[0].units,
        raw[0].ex_units()
    );
}

#[test]
// Mainnet 90ccdff35f48205905b3e7ec556d009fd44503f39664c938361e155764d80834 (epoch 509, PV 9):
// 16 duplicate (Mint, 0) list entries where earlier entries declare larger budgets than the last.
fn mainnet_conway_dup_redeemer_ep509() {
    let tx_hex = include_str!("../../test_data/mainnet_conway_dup_redeemer_ep509.tx");
    let utxos_text = include_str!("../../test_data/mainnet_conway_dup_redeemer_ep509.utxos");
    assert_duplicate_mint_redeemer_last_wins(tx_hex, utxos_text, 16);

    let cbor = hex_fixture(tx_hex);
    let tx = MultiEraTx::decode(&cbor).unwrap();
    let raw = tx.redeemers();
    let last_units = raw.last().unwrap().ex_units();
    assert!(
        raw[..raw.len() - 1]
            .iter()
            .any(|r| r.ex_units().mem > last_units.mem && r.ex_units().steps > last_units.steps),
        "fixture must contain an earlier entry with a larger budget than the last entry"
    );

    let params = pparams(
        (9, 0),
        include_str!("../../test_data/mainnet_epoch_507.cost_models"),
    );
    let legacy_report = eval_tx(
        &tx,
        &params,
        &load_utxos(utxos_text),
        &SlotConfig::default(),
    )
    .unwrap();
    assert_eq!(legacy_report.len(), raw.len());
}

#[test]
fn conway_map_redeemer_duplicate_keys_last_wins() {
    use pallas_plutus::ledger::script_context::{SlotConfig as LedgerSlotConfig, TxInfo, TxInfoV2};
    use pallas_primitives::conway::{BigInt, PlutusData, RedeemerTag, Tx};

    let cbor = hex_fixture(include_str!(
        "../../test_data/mainnet_conway_dup_redeemer_ep523.tx"
    ));
    let utxos_text = include_str!("../../test_data/mainnet_conway_dup_redeemer_ep523.utxos");
    let utxos = load_utxos(utxos_text);
    let orig_tx: Tx<'_> = minicbor::decode(&cbor).unwrap();
    let orig_multi = MultiEraTx::decode(&cbor).unwrap();
    let orig_redeemers = orig_multi.redeemers();
    let last = orig_redeemers.last().unwrap();

    // Rebuild the witness set map with field 5 encoded as a CBOR map containing duplicate [1, 0] keys.
    let mut redeemer_map = Vec::new();
    let mut r_enc = minicbor::Encoder::new(&mut redeemer_map);
    r_enc.map(2).unwrap();
    // Entry 0: overwritten bogus data and tiny budget.
    r_enc.array(2).unwrap();
    r_enc.encode(RedeemerTag::Mint).unwrap();
    r_enc.u32(0).unwrap();
    r_enc.array(2).unwrap();
    r_enc
        .encode(PlutusData::BigInt(BigInt::Int(999_999_i64.into())))
        .unwrap();
    r_enc.encode(ExUnits { mem: 1, steps: 1 }).unwrap();
    // Entry 1: surviving real redeemer from the ep523 transaction.
    r_enc.array(2).unwrap();
    r_enc.encode(RedeemerTag::Mint).unwrap();
    r_enc.u32(0).unwrap();
    r_enc.array(2).unwrap();
    r_enc.encode(last.data()).unwrap();
    r_enc.encode(last.ex_units()).unwrap();

    let ws_orig = orig_tx.transaction_witness_set.raw_cbor();
    let mut ws_dec = minicbor::Decoder::new(ws_orig);
    let ws_len = ws_dec.map().unwrap();
    let mut ws_new = Vec::new();
    let mut ws_enc = minicbor::Encoder::new(&mut ws_new);
    match ws_len {
        Some(n) => {
            ws_enc.map(n).unwrap();
        }
        None => {
            ws_enc.begin_map().unwrap();
        }
    }
    let mut i = 0u64;
    loop {
        if let Some(n) = ws_len {
            if i >= n {
                break;
            }
        } else if ws_dec.datatype().unwrap() == minicbor::data::Type::Break {
            ws_dec.skip().unwrap();
            ws_enc.end().unwrap();
            break;
        }
        let k_start = ws_dec.position();
        let key: u64 = ws_dec.u64().unwrap();
        let k_end = ws_dec.position();
        let v_start = ws_dec.position();
        ws_dec.skip().unwrap();
        let v_end = ws_dec.position();
        ws_enc
            .writer_mut()
            .extend_from_slice(&ws_orig[k_start..k_end]);
        if key == 5 {
            ws_enc.writer_mut().extend_from_slice(&redeemer_map);
        } else {
            ws_enc
                .writer_mut()
                .extend_from_slice(&ws_orig[v_start..v_end]);
        }
        i += 1;
    }

    // Reassemble [body, ws_new, is_valid, aux_data].
    let mut tx_new = vec![0x84];
    tx_new.extend_from_slice(orig_tx.transaction_body.raw_cbor());
    tx_new.extend_from_slice(&ws_new);
    tx_new.push(if orig_tx.success { 0xf5 } else { 0xf4 });
    let mut aux_enc = minicbor::Encoder::new(&mut tx_new);
    aux_enc.encode(&orig_tx.auxiliary_data).unwrap();

    let decoded = MultiEraTx::decode(&tx_new).unwrap();
    let params = pparams(
        (9, 0),
        include_str!("../../test_data/mainnet_epoch_507.cost_models"),
    );
    let report = eval_tx_last_wins(&decoded, &params, &utxos, &SlotConfig::default()).unwrap();

    assert_eq!(report.len(), 1);
    assert!(
        report[0].success,
        "expected surviving entry to succeed: {:?}",
        report[0].failure_message
    );
    assert_eq!(report[0].tag, RedeemerTag::Mint);
    assert_eq!(report[0].index, 0);
    assert!(fits_budget(report[0].units, last.ex_units()));

    // Redeemers::Map decodes into a BTreeMap, so legacy eval_tx matches decoded.redeemers().len() (1).
    let legacy_report = eval_tx(&decoded, &params, &utxos, &SlotConfig::default()).unwrap();
    assert_eq!(legacy_report.len(), decoded.redeemers().len());
    assert_eq!(legacy_report.len(), 1);
    assert!(
        legacy_report[0].success,
        "expected legacy surviving entry to succeed: {:?}",
        legacy_report[0].failure_message
    );
    assert!(fits_budget(legacy_report[0].units, last.ex_units()));

    let resolved = resolved_inputs_from_utxos(&utxos);
    let TxInfo::V2(tx_info) = TxInfoV2::from_transaction(
        decoded.as_conway().unwrap(),
        &resolved,
        &LedgerSlotConfig::default(),
    )
    .unwrap() else {
        panic!("expected TxInfo::V2");
    };
    assert_eq!(tx_info.redeemers.len(), 1);
    assert_eq!(tx_info.redeemers[0].1.ex_units, last.ex_units());
    assert_eq!(&tx_info.redeemers[0].1.data, last.data());
}
