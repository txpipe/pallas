#![cfg(feature = "phase2")]

use pallas_codec::minicbor;
use pallas_primitives::{
    ExUnitPrices, ExUnits, RationalNumber,
    conway::{CostModels, DRepVotingThresholds, PoolVotingThresholds},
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

// Phase-2 evaluation reads only the protocol version and the cost models.
fn pparams(cost_models: &str) -> MultiEraProtocolParameters {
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
        protocol_version: (11, 0),
        min_pool_cost: 170000000,
        ada_per_utxo_byte: 4310,
        cost_models_for_script_languages: cost_models,
        execution_costs: ExUnitPrices {
            mem_price: ratio(577, 10000),
            step_price: ratio(721, 10000000),
        },
        max_tx_ex_units: ExUnits {
            mem: 16500000,
            steps: 10000000000,
        },
        max_block_ex_units: ExUnits {
            mem: 72000000,
            steps: 20000000000,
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

// Resolves every input, collateral and reference input from its parent's on-chain bytes.
fn resolve_inputs(tx: &MultiEraTx, parents: &[&str]) -> UtxoMap {
    let parents: Vec<Vec<u8>> = parents.iter().map(|x| hex_fixture(x)).collect();
    let parents: Vec<MultiEraTx> = parents
        .iter()
        .map(|x| MultiEraTx::decode(x).unwrap())
        .collect();

    let inputs = tx
        .inputs()
        .into_iter()
        .chain(tx.collateral())
        .chain(tx.reference_inputs());

    let mut utxos = UtxoMap::new();

    for input in inputs {
        let parent = parents
            .iter()
            .find(|x| x.hash() == *input.hash())
            .expect("parent of a resolved input");
        let output = parent.output_at(input.index() as usize).unwrap();
        utxos.insert(
            TxoRef(*input.hash(), input.index() as u32),
            EraCbor(Era::Conway, output.encode()),
        );
    }

    utxos
}

fn assert_on_chain_units(
    tx: &MultiEraTx,
    pparams: &MultiEraProtocolParameters,
    utxos: &UtxoMap,
    slot_config: &SlotConfig,
) {
    let report = eval_tx(tx, pparams, utxos, slot_config).unwrap();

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
// Preview 4b3170b8556c6c2bac760785f01b9b922be6a3f37359788de28f5d132f00a763, block 4759511:
// a PlutusV2 mint policy calling expModInteger.
fn preview_plutus_v2_exp_mod_integer() {
    let cbor = hex_fixture(include_str!(
        "../../test_data/preview_pv11_exp_mod_integer.tx"
    ));
    let tx = MultiEraTx::decode(&cbor).unwrap();

    let utxos = resolve_inputs(
        &tx,
        &[
            include_str!("../../test_data/preview_pv11_exp_mod_integer.81129702.parent.tx"),
            include_str!("../../test_data/preview_pv11_exp_mod_integer.c1f34448.parent.tx"),
        ],
    );

    let slot_config = SlotConfig {
        slot_length: 1000,
        zero_slot: 0,
        zero_time: 1666656000000,
    };

    assert_on_chain_units(
        &tx,
        &pparams(include_str!(
            "../../test_data/preview_epoch_1451.cost_models"
        )),
        &utxos,
        &slot_config,
    );
}

#[test]
// Mainnet 6ffc26635ba21a2e9b47592107bf99c79f0e67e304fa6b2cdb01b7f334e33a72, block 14069836:
// a PlutusV3 reward script calling valueContains and holding an empty list of BLS12-381 G1
// elements, spent alongside a PlutusV3 spending validator.
fn mainnet_plutus_v3_value_contains() {
    let cbor = hex_fixture(include_str!(
        "../../test_data/mainnet_pv11_value_contains.tx"
    ));
    let tx = MultiEraTx::decode(&cbor).unwrap();

    let utxos = resolve_inputs(
        &tx,
        &[
            include_str!("../../test_data/mainnet_pv11_value_contains.74c9bfe1.parent.tx"),
            include_str!("../../test_data/mainnet_pv11_value_contains.ca473da2.parent.tx"),
            include_str!("../../test_data/mainnet_pv11_value_contains.10acaca0.parent.tx"),
        ],
    );

    assert_on_chain_units(
        &tx,
        &pparams(include_str!(
            "../../test_data/mainnet_epoch_661.cost_models"
        )),
        &utxos,
        &SlotConfig::default(),
    );
}
