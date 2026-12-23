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
    phase2::{script_context::SlotConfig, tx::eval_tx},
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
