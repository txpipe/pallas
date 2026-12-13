//! Replies of the local state query in the Dijkstra era.

use std::collections::BTreeMap;
use std::num::NonZeroU32;

use pallas_codec::minicbor::{self, Decode, Decoder, Encode, Encoder, decode, encode};
use pallas_codec::utils::Nullable;

use super::codec::{DEFINITE_LENGTH_LIMIT, encode_cost_model};
use super::{BlockQuery, Client, ClientError, LedgerQuery, Request};
pub use super::{
    Coin, CostModel, DRepVotingThresholds, ExUnitPrices, ExUnits, PoolVotingThresholds,
    PositiveInterval, ProtocolVersion, RationalNumber, UnitInterval,
};
use crate::miniprotocols::localtxsubmission::SMaybe;

/// Protocol parameters of the Dijkstra era, one field per entry of the ledger's `eraPParams` in its order.
#[derive(Encode, Decode, Debug, PartialEq, Eq, Clone)]
pub struct ProtocolParam {
    #[n(0)]
    pub minfee_a: u64,
    #[n(1)]
    pub minfee_b: u64,
    #[n(2)]
    pub max_block_body_size: u32,
    #[n(3)]
    pub max_transaction_size: u32,
    #[n(4)]
    pub max_block_header_size: u16,
    #[n(5)]
    pub key_deposit: Coin,
    #[n(6)]
    pub pool_deposit: Coin,
    #[n(7)]
    pub maximum_epoch: u32,
    #[n(8)]
    pub desired_number_of_stake_pools: u16,
    #[n(9)]
    pub pool_pledge_influence: RationalNumber,
    #[n(10)]
    pub expansion_rate: UnitInterval,
    #[n(11)]
    pub treasury_growth_rate: UnitInterval,
    #[n(12)]
    pub protocol_version: ProtocolVersion,
    #[n(13)]
    pub min_pool_cost: Coin,
    #[n(14)]
    pub ada_per_utxo_byte: Coin,
    #[n(15)]
    pub cost_models_for_script_languages: CostModels,
    #[n(16)]
    pub execution_costs: ExUnitPrices,
    #[n(17)]
    pub max_tx_ex_units: ExUnits,
    #[n(18)]
    pub max_block_ex_units: ExUnits,
    #[n(19)]
    pub max_value_size: u32,
    #[n(20)]
    pub collateral_percentage: u16,
    #[n(21)]
    pub max_collateral_inputs: u16,
    #[n(22)]
    pub pool_voting_thresholds: PoolVotingThresholds,
    #[n(23)]
    pub drep_voting_thresholds: DRepVotingThresholds,
    #[n(24)]
    pub min_committee_size: u16,
    #[n(25)]
    pub committee_term_limit: u32,
    #[n(26)]
    pub governance_action_validity_period: u32,
    #[n(27)]
    pub governance_action_deposit: Coin,
    #[n(28)]
    pub drep_deposit: Coin,
    #[n(29)]
    pub drep_inactivity_period: u32,
    #[n(30)]
    pub minfee_refscript_cost_per_byte: RationalNumber,
    #[n(31)]
    pub max_ref_script_size_per_block: u32,
    #[n(32)]
    pub max_ref_script_size_per_tx: u32,
    #[n(33)]
    pub ref_script_cost_stride: NonZeroU32,
    #[n(34)]
    pub ref_script_cost_multiplier: PositiveInterval,
    #[n(35)]
    pub max_pledge_leverage: Nullable<RationalNumber>,
    #[n(36)]
    pub min_pool_margin: UnitInterval,
    #[n(37)]
    pub leios_announcement_period_length: u32,
    #[n(38)]
    pub leios_vote_period_length: u32,
    #[n(39)]
    pub leios_diffusion_period_length: u32,
    #[n(40)]
    pub leios_committee_size: u16,
    #[n(41)]
    pub leios_quorum_stake_threshold: UnitInterval,
    #[n(42)]
    pub max_endorser_block_references_size: u32,
    #[n(43)]
    pub max_endorser_block_txs_size: u32,
    #[n(44)]
    pub max_endorser_block_execution_units: ExUnits,
    #[n(45)]
    pub max_ref_script_size_per_endorser_block: u32,
    #[n(46)]
    pub peras_min_candidate_block_age: u32,
    #[n(47)]
    pub peras_healing_factor: PositiveInterval,
    #[n(48)]
    pub peras_cert_boost: u16,
    #[n(49)]
    pub peras_target_committee_size: u16,
    #[n(50)]
    pub peras_bootstrap_round: SMaybe<u32>,
    #[n(51)]
    pub peras_quorum_threshold_safety_margin: UnitInterval,
    #[n(52)]
    pub ref_inputs_cost_per_multi_asset_byte: Coin,
    #[n(53)]
    pub ref_inputs_cost_per_datum_byte: Coin,
}

/// Cost models of the Dijkstra era, with key 3 for Plutus V4.
#[derive(Debug, PartialEq, Eq, Clone)]
pub struct CostModels {
    pub plutus_v1: Option<CostModel>,

    pub plutus_v2: Option<CostModel>,

    pub plutus_v3: Option<CostModel>,

    pub plutus_v4: Option<CostModel>,

    pub unknown: BTreeMap<u64, CostModel>,
}

impl CostModels {
    /// Every model with its key, ascending.
    fn entries(&self) -> BTreeMap<u64, &CostModel> {
        let mut entries: BTreeMap<u64, &CostModel> = self
            .unknown
            .iter()
            .map(|(key, model)| (*key, model))
            .collect();

        let named = [
            (0u64, &self.plutus_v1),
            (1, &self.plutus_v2),
            (2, &self.plutus_v3),
            (3, &self.plutus_v4),
        ];

        for (key, model) in named {
            if let Some(model) = model {
                entries.insert(key, model);
            }
        }

        entries
    }
}

impl<'b, C> Decode<'b, C> for CostModels {
    fn decode(d: &mut Decoder<'b>, ctx: &mut C) -> Result<Self, decode::Error> {
        let mut unknown: BTreeMap<u64, CostModel> = d.decode_with(ctx)?;

        Ok(Self {
            plutus_v1: unknown.remove(&0),
            plutus_v2: unknown.remove(&1),
            plutus_v3: unknown.remove(&2),
            plutus_v4: unknown.remove(&3),
            unknown,
        })
    }
}

impl<C> Encode<C> for CostModels {
    fn encode<W: encode::Write>(
        &self,
        e: &mut Encoder<W>,
        _ctx: &mut C,
    ) -> Result<(), encode::Error<W::Error>> {
        let entries = self.entries();
        let definite = entries.len() <= DEFINITE_LENGTH_LIMIT;

        if definite {
            e.map(entries.len() as u64)?;
        } else {
            e.begin_map()?;
        }

        for (key, model) in entries {
            e.u64(key)?;
            encode_cost_model(e, model)?;
        }

        if !definite {
            e.end()?;
        }

        Ok(())
    }
}

/// Get the current protocol parameters of the Dijkstra era.
pub async fn get_current_pparams(
    client: &mut Client,
    era: u16,
) -> Result<ProtocolParam, ClientError> {
    let query = BlockQuery::GetCurrentPParams;
    let query = LedgerQuery::BlockQuery(era, query);
    let query = Request::LedgerQuery(query);
    let (result,) = client.query(query).await?;

    Ok(result)
}

#[cfg(test)]
mod tests {
    use pallas_codec::minicbor;

    /// The node's reply to `GetCurrentPParams` at epoch 39 of the rc-2026w49 testnet.
    const PPARAMS_REPLY: &[u8] = include_bytes!(
        "../../../../../test_data/leios-rc-2026w49-local-state-query/get-current-pparams.cbor"
    );

    /// What `cardano-cli dijkstra query protocol-parameters` printed for the same epoch.
    const PPARAMS_CLI: &str = include_str!(
        "../../../../../test_data/leios-rc-2026w49-local-state-query/protocol-parameters.json"
    );

    /// The members of one JSON object, with the names a comparison has read.
    struct Members {
        members: serde_json::Map<String, serde_json::Value>,
        read: std::collections::BTreeSet<String>,
    }

    impl Members {
        fn new(value: &serde_json::Value) -> Self {
            Self {
                members: value.as_object().expect("a JSON object").clone(),
                read: Default::default(),
            }
        }

        fn get(&mut self, name: &str) -> serde_json::Value {
            self.read.insert(name.to_string());
            self.members
                .get(name)
                .unwrap_or_else(|| panic!("cardano-cli writes no {name}"))
                .clone()
        }

        fn int(&mut self, name: &str, value: u64) {
            assert_eq!(self.get(name).as_u64(), Some(value), "{name}");
        }

        fn ratio(&mut self, name: &str, value: &super::RationalNumber) {
            let json = self.get(name);
            assert_ratio(name, &json, value);
        }

        fn units(&mut self, name: &str, value: &super::ExUnits) {
            let mut units = Members::new(&self.get(name));
            units.int("memory", value.mem);
            units.int("steps", value.steps);
            units.all_read(name);
        }

        fn all_read(&self, name: &str) {
            let names: std::collections::BTreeSet<String> = self.members.keys().cloned().collect();
            assert_eq!(names, self.read, "members of {name} left unread");
        }
    }

    /// A ratio equals a JSON number when the double nearest it is that number.
    fn assert_ratio(name: &str, json: &serde_json::Value, value: &super::RationalNumber) {
        let exact = 1u64 << 53;
        assert!(
            value.numerator < exact && value.denominator < exact,
            "{name} is not exact as a double"
        );
        let ratio = value.numerator as f64 / value.denominator as f64;
        assert_eq!(Some(ratio), json.as_f64(), "{name}");
    }

    #[test]
    fn the_node_pparams_reply_reencodes_as_it_came() {
        let params: super::ProtocolParam = minicbor::decode(PPARAMS_REPLY).expect("decode");

        let written = minicbor::to_vec(&params).expect("encode");

        assert_eq!(hex::encode(written), hex::encode(PPARAMS_REPLY));
    }

    #[test]
    fn the_node_pparams_reply_reads_as_cardano_cli_reports_it() {
        use pallas_codec::utils::Nullable;

        use crate::miniprotocols::localtxsubmission::SMaybe;

        let params: super::ProtocolParam = minicbor::decode(PPARAMS_REPLY).expect("decode");
        let mut node = Members::new(&serde_json::from_str(PPARAMS_CLI).expect("JSON"));

        node.int("txFeePerByte", params.minfee_a);
        node.int("txFeeFixed", params.minfee_b);
        node.int("maxBlockBodySize", params.max_block_body_size.into());
        node.int("maxTxSize", params.max_transaction_size.into());
        node.int("maxBlockHeaderSize", params.max_block_header_size.into());
        node.int("stakeAddressDeposit", (&params.key_deposit).into());
        node.int("stakePoolDeposit", (&params.pool_deposit).into());
        node.int("poolRetireMaxEpoch", params.maximum_epoch.into());
        node.int(
            "stakePoolTargetNum",
            params.desired_number_of_stake_pools.into(),
        );
        node.ratio("poolPledgeInfluence", &params.pool_pledge_influence);
        node.ratio("monetaryExpansion", &params.expansion_rate);
        node.ratio("treasuryCut", &params.treasury_growth_rate);

        let mut version = Members::new(&node.get("protocolVersion"));
        version.int("major", params.protocol_version.0);
        version.int("minor", params.protocol_version.1);
        version.all_read("protocolVersion");

        node.int("minPoolCost", (&params.min_pool_cost).into());
        node.int("utxoCostPerByte", (&params.ada_per_utxo_byte).into());

        let models = &params.cost_models_for_script_languages;
        let mut languages = Members::new(&node.get("costModels"));
        for (language, model) in [
            ("PlutusV1", &models.plutus_v1),
            ("PlutusV2", &models.plutus_v2),
            ("PlutusV3", &models.plutus_v3),
            ("PlutusV4", &models.plutus_v4),
        ] {
            let json: Vec<i64> = serde_json::from_value(languages.get(language)).expect(language);
            assert_eq!(Some(&json), model.as_ref(), "{language}");
        }
        languages.all_read("costModels");
        assert!(models.unknown.is_empty(), "{:?}", models.unknown.keys());

        let mut prices = Members::new(&node.get("executionUnitPrices"));
        prices.ratio("priceMemory", &params.execution_costs.mem_price);
        prices.ratio("priceSteps", &params.execution_costs.step_price);
        prices.all_read("executionUnitPrices");

        node.units("maxTxExecutionUnits", &params.max_tx_ex_units);
        node.units("maxBlockExecutionUnits", &params.max_block_ex_units);
        node.int("maxValueSize", params.max_value_size.into());
        node.int("collateralPercentage", params.collateral_percentage.into());
        node.int("maxCollateralInputs", params.max_collateral_inputs.into());

        let pool = &params.pool_voting_thresholds;
        let mut thresholds = Members::new(&node.get("poolVotingThresholds"));
        thresholds.ratio("motionNoConfidence", &pool.motion_no_confidence);
        thresholds.ratio("committeeNormal", &pool.committee_normal);
        thresholds.ratio("committeeNoConfidence", &pool.committee_no_confidence);
        thresholds.ratio("hardForkInitiation", &pool.hard_fork_initiation);
        thresholds.ratio("ppSecurityGroup", &pool.pp_security_group);
        thresholds.all_read("poolVotingThresholds");

        let drep = &params.drep_voting_thresholds;
        let mut thresholds = Members::new(&node.get("dRepVotingThresholds"));
        thresholds.ratio("motionNoConfidence", &drep.motion_no_confidence);
        thresholds.ratio("committeeNormal", &drep.committee_normal);
        thresholds.ratio("committeeNoConfidence", &drep.committee_no_confidence);
        thresholds.ratio("updateToConstitution", &drep.update_to_constitution);
        thresholds.ratio("hardForkInitiation", &drep.hard_fork_initiation);
        thresholds.ratio("ppNetworkGroup", &drep.pp_network_group);
        thresholds.ratio("ppEconomicGroup", &drep.pp_economic_group);
        thresholds.ratio("ppTechnicalGroup", &drep.pp_technical_group);
        thresholds.ratio("ppGovGroup", &drep.pp_gov_group);
        thresholds.ratio("treasuryWithdrawal", &drep.treasury_withdrawal);
        thresholds.all_read("dRepVotingThresholds");

        node.int("committeeMinSize", params.min_committee_size.into());
        node.int("committeeMaxTermLength", params.committee_term_limit.into());
        node.int(
            "govActionLifetime",
            params.governance_action_validity_period.into(),
        );
        node.int(
            "govActionDeposit",
            (&params.governance_action_deposit).into(),
        );
        node.int("dRepDeposit", (&params.drep_deposit).into());
        node.int("dRepActivity", params.drep_inactivity_period.into());
        node.ratio(
            "minFeeRefScriptCostPerByte",
            &params.minfee_refscript_cost_per_byte,
        );
        node.int(
            "maxRefScriptSizePerBlock",
            params.max_ref_script_size_per_block.into(),
        );
        node.int(
            "maxRefScriptSizePerTx",
            params.max_ref_script_size_per_tx.into(),
        );
        node.int(
            "refScriptCostStride",
            params.ref_script_cost_stride.get().into(),
        );
        node.ratio(
            "refScriptCostMultiplier",
            &params.ref_script_cost_multiplier,
        );

        match &params.max_pledge_leverage {
            Nullable::Some(leverage) => node.ratio("maxPledgeLeverage", leverage),
            Nullable::Null => assert!(node.get("maxPledgeLeverage").is_null()),
            Nullable::Undefined => panic!("maxPledgeLeverage is undefined"),
        }

        node.ratio("minPoolMargin", &params.min_pool_margin);
        node.int(
            "leiosAnnouncementPeriodLength",
            params.leios_announcement_period_length.into(),
        );
        node.int(
            "leiosVotePeriodLength",
            params.leios_vote_period_length.into(),
        );
        node.int(
            "leiosDiffusionPeriodLength",
            params.leios_diffusion_period_length.into(),
        );
        node.int("leiosCommitteeSize", params.leios_committee_size.into());
        node.ratio(
            "leiosQuorumStakeThreshold",
            &params.leios_quorum_stake_threshold,
        );
        node.int(
            "maxEndorserBlockReferencesSize",
            params.max_endorser_block_references_size.into(),
        );
        node.int(
            "maxEndorserBlockTxsSize",
            params.max_endorser_block_txs_size.into(),
        );
        node.units(
            "maxEndorserBlockExecutionUnits",
            &params.max_endorser_block_execution_units,
        );
        node.int(
            "maxRefScriptSizePerEndorserBlock",
            params.max_ref_script_size_per_endorser_block.into(),
        );
        node.int(
            "perasMinCandidateBlockAge",
            params.peras_min_candidate_block_age.into(),
        );
        node.ratio("perasHealingFactor", &params.peras_healing_factor);
        node.int("perasCertBoost", params.peras_cert_boost.into());
        node.int(
            "perasTargetCommitteeSize",
            params.peras_target_committee_size.into(),
        );

        match params.peras_bootstrap_round {
            SMaybe::Some(round) => node.int("perasBootstrapRound", round.into()),
            SMaybe::None => assert!(node.get("perasBootstrapRound").is_null()),
        }

        node.ratio(
            "perasQuorumThresholdSafetyMargin",
            &params.peras_quorum_threshold_safety_margin,
        );
        node.int(
            "refInputsCostPerMultiAssetByte",
            (&params.ref_inputs_cost_per_multi_asset_byte).into(),
        );
        node.int(
            "refInputsCostPerDatumByte",
            (&params.ref_inputs_cost_per_datum_byte).into(),
        );

        node.all_read("the protocol parameters");
    }
}
