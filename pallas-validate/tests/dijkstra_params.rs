#![cfg(feature = "unstable")]

use pallas_primitives::{
    alonzo::{ExUnitPrices, ExUnits, RationalNumber},
    conway::{DRepVotingThresholds, PoolVotingThresholds},
    dijkstra,
};
use pallas_traverse::{Era, MultiEraTx};
use pallas_validate::{
    phase1::validate_tx,
    utils::{
        AccountState, CertState, DijkstraProtParams, Environment, MultiEraProtocolParameters,
        UTxOs,
        ValidationError::{TxAndProtParamsDiffer, UnsupportedEra},
    },
};

fn ratio(numerator: u64, denominator: u64) -> RationalNumber {
    RationalNumber {
        numerator,
        denominator,
    }
}

fn params() -> MultiEraProtocolParameters {
    MultiEraProtocolParameters::Dijkstra(DijkstraProtParams {
        system_start: "2026-09-07T00:00:00Z".parse().unwrap(),
        epoch_length: 21_600,
        slot_length: 2,
        minfee_a: 4_294_967_296,
        minfee_b: 5_000_000_000,
        max_block_body_size: 90_112,
        max_transaction_size: 16_384,
        max_block_header_size: 1_100,
        key_deposit: 2_000_000,
        pool_deposit: 500_000_000,
        desired_number_of_stake_pools: 500,
        protocol_version: (12, 0),
        min_pool_cost: 170_000_000,
        ada_per_utxo_byte: 4_310,
        cost_models_for_script_languages: dijkstra::CostModels {
            plutus_v1: None,
            plutus_v2: None,
            plutus_v3: None,
            plutus_v4: None,
            unknown: Default::default(),
        },
        execution_costs: ExUnitPrices {
            mem_price: ratio(577, 10_000),
            step_price: ratio(721, 10_000_000),
        },
        max_tx_ex_units: ExUnits {
            mem: 14_000_000,
            steps: 10_000_000_000,
        },
        max_block_ex_units: ExUnits {
            mem: 62_000_000,
            steps: 20_000_000_000,
        },
        max_value_size: 5_000,
        collateral_percentage: 150,
        max_collateral_inputs: 3,
        expansion_rate: ratio(3, 1_000),
        treasury_growth_rate: ratio(1, 5),
        maximum_epoch: 18,
        pool_pledge_influence: ratio(3, 10),
        pool_voting_thresholds: PoolVotingThresholds {
            motion_no_confidence: ratio(51, 100),
            committee_normal: ratio(51, 100),
            committee_no_confidence: ratio(51, 100),
            hard_fork_initiation: ratio(51, 100),
            security_voting_threshold: ratio(51, 100),
        },
        drep_voting_thresholds: DRepVotingThresholds {
            motion_no_confidence: ratio(67, 100),
            committee_normal: ratio(67, 100),
            committee_no_confidence: ratio(3, 5),
            update_constitution: ratio(3, 4),
            hard_fork_initiation: ratio(3, 5),
            pp_network_group: ratio(67, 100),
            pp_economic_group: ratio(67, 100),
            pp_technical_group: ratio(67, 100),
            pp_governance_group: ratio(3, 4),
            treasury_withdrawal: ratio(67, 100),
        },
        min_committee_size: 7,
        committee_term_limit: 146,
        governance_action_validity_period: 6,
        governance_action_deposit: 100_000_000_000,
        drep_deposit: 500_000_000,
        drep_inactivity_period: 20,
        minfee_refscript_cost_per_byte: ratio(15, 1),
        max_ref_script_size_per_block: 1_048_576,
        max_ref_script_size_per_tx: 204_800,
        ref_script_cost_stride: 25_600,
        ref_script_cost_multiplier: ratio(6, 5),
        max_pledge_leverage: None,
        min_pool_margin: ratio(3, 200),
        leios_announcement_period_length: 1_000,
        leios_vote_period_length: 4_000,
        leios_diffusion_period_length: 7_000,
        leios_committee_size: 900,
        leios_quorum_stake_threshold: ratio(3, 4),
        max_endorser_block_references_size: 12_500_000,
        max_endorser_block_txs_size: 12_500_000,
        max_endorser_block_ex_units: ExUnits {
            mem: 2_000_000_000,
            steps: 2_000_000_000_000,
        },
        max_ref_script_size_per_endorser_block: 1_048_576,
        peras_min_candidate_block_age: 0,
        peras_healing_factor: ratio(1, 1),
        peras_cert_boost: 0,
        peras_target_committee_size: 0,
        peras_bootstrap_round: None,
        peras_quorum_threshold_safety_margin: ratio(0, 1),
        ref_inputs_cost_per_multi_asset_byte: 0,
        ref_inputs_cost_per_datum_byte: 0,
    })
}

#[test]
fn a_dijkstra_parameter_set_reports_its_own_timing_and_version() {
    let params = params();

    assert_eq!(
        params.system_start(),
        "2026-09-07T00:00:00Z"
            .parse::<chrono::DateTime<chrono::FixedOffset>>()
            .unwrap()
    );
    assert_eq!(params.epoch_length(), 21_600);
    assert_eq!(params.slot_length(), 2);
    assert_eq!(params.protocol_version(), 12);
}

#[test]
fn the_dijkstra_fee_coefficients_hold_values_over_32_bits() {
    let MultiEraProtocolParameters::Dijkstra(params) = params() else {
        panic!("Dijkstra parameters");
    };

    assert_eq!(
        (params.minfee_a, params.minfee_b),
        (4_294_967_296, 5_000_000_000)
    );
}

fn environment() -> Environment {
    Environment {
        prot_params: params(),
        prot_magic: 2,
        block_slot: 0,
        network_id: 0,
        acnt: Some(AccountState::default()),
    }
}

#[test]
fn a_conway_transaction_under_dijkstra_parameters_differs_from_them() {
    let cbor = hex::decode(include_str!("../../test_data/conway1.tx")).unwrap();
    let tx = MultiEraTx::decode_for_era(Era::Conway, &cbor).unwrap();

    let result = validate_tx(
        &tx,
        0,
        &environment(),
        &UTxOs::new(),
        &mut CertState::default(),
    );

    assert!(matches!(result, Err(TxAndProtParamsDiffer)), "{result:?}");
}

#[test]
fn a_dijkstra_transaction_under_dijkstra_parameters_is_an_unsupported_era() {
    let cbor =
        hex::decode(include_str!("../../test_data/dijkstra-guarding-redeemer.tx").trim()).unwrap();
    let tx = MultiEraTx::decode_for_era(Era::Dijkstra, &cbor).unwrap();
    assert!(matches!(tx, MultiEraTx::Dijkstra(_)));

    let result = validate_tx(
        &tx,
        0,
        &environment(),
        &UTxOs::new(),
        &mut CertState::default(),
    );

    assert!(matches!(result, Err(UnsupportedEra)), "{result:?}");
}

#[test]
fn a_dijkstra_sub_transaction_under_dijkstra_parameters_is_an_unsupported_era() {
    let cbor = hex::decode(include_str!("../../test_data/dijkstra-sub-output-top-datum.tx").trim())
        .unwrap();
    let tx = MultiEraTx::decode_for_era(Era::Dijkstra, &cbor).unwrap();
    let subs = tx.sub_transactions();
    let sub = subs.first().expect("body key 23 holds one sub transaction");
    assert!(matches!(sub, MultiEraTx::DijkstraSub(..)));

    let result = validate_tx(
        sub,
        0,
        &environment(),
        &UTxOs::new(),
        &mut CertState::default(),
    );

    assert!(matches!(result, Err(UnsupportedEra)), "{result:?}");
}

#[cfg(feature = "phase2")]
mod phase2 {
    use super::*;
    use pallas_validate::{
        phase2::{error::Error, evaluate_tx, script_context::SlotConfig},
        utils::{ByronProtParams, UtxoMap},
    };

    fn byron_params() -> MultiEraProtocolParameters {
        MultiEraProtocolParameters::Byron(ByronProtParams {
            block_version: (1, 0, 0),
            start_time: 1_506_203_091,
            script_version: 0,
            slot_duration: 20_000,
            max_block_size: 2_000_000,
            max_header_size: 2_000_000,
            max_tx_size: 4_096,
            max_proposal_size: 700,
            mpc_thd: 20_000_000_000_000,
            heavy_del_thd: 300_000_000_000,
            update_vote_thd: 1_000_000_000_000,
            update_proposal_thd: 100_000_000_000_000,
            update_implicit: 10_000,
            soft_fork_rule: (900_000_000_000_000, 600_000_000_000_000, 50_000_000_000_000),
            summand: 155_381_000_000_000,
            multiplier: 43_946_000_000,
            unlock_stake_epoch: 18_446_744_073_709_551_615,
        })
    }

    #[test]
    fn phase_two_refuses_a_dijkstra_transaction_without_top_level_redeemers() {
        let cbor =
            hex::decode(include_str!("../../test_data/dijkstra-v4-sub-witness.tx").trim()).unwrap();
        let tx = MultiEraTx::decode_for_era(Era::Dijkstra, &cbor).unwrap();
        assert!(matches!(tx, MultiEraTx::Dijkstra(_)));
        assert!(tx.redeemers().is_empty());

        let result = evaluate_tx(&tx, &params(), &UtxoMap::new(), &SlotConfig::default());

        assert!(matches!(result, Err(Error::WrongEra())), "{result:?}");
    }

    #[test]
    fn phase_two_refuses_a_dijkstra_sub_transaction() {
        let cbor =
            hex::decode(include_str!("../../test_data/dijkstra-v4-sub-witness.tx").trim()).unwrap();
        let tx = MultiEraTx::decode_for_era(Era::Dijkstra, &cbor).unwrap();
        let subs = tx.sub_transactions();
        assert_eq!(subs.len(), 2);
        assert!(subs[0].redeemers().is_empty());

        for sub in &subs {
            assert!(matches!(sub, MultiEraTx::DijkstraSub(..)));
            let result = evaluate_tx(sub, &params(), &UtxoMap::new(), &SlotConfig::default());
            assert!(matches!(result, Err(Error::WrongEra())), "{result:?}");
        }
    }

    #[test]
    fn phase_two_returns_empty_for_an_earlier_era_transaction_without_redeemers() {
        let cbor = hex::decode(include_str!("../../test_data/byron1.tx").trim()).unwrap();
        let tx = MultiEraTx::decode_for_era(Era::Byron, &cbor).unwrap();
        assert!(tx.redeemers().is_empty());

        let result = evaluate_tx(
            &tx,
            &byron_params(),
            &UtxoMap::new(),
            &SlotConfig::default(),
        );

        assert!(
            matches!(result, Ok(ref reports) if reports.is_empty()),
            "{result:?}"
        );
    }
}
