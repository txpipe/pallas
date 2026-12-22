use std::collections::BTreeMap;

use anyhow::{Context, Result, bail};
use pallas_codec::minicbor;
use pallas_primitives::{
    ExUnitPrices, ExUnits, RationalNumber, alonzo, byron,
    conway::{CostModels, DRepVotingThresholds, PoolVotingThresholds},
};
use pallas_traverse::{Era, MultiEraOutput, MultiEraTx};
use pallas_validate::utils::{ConwayProtParams, EraCbor, MultiEraProtocolParameters};
use serde::{Deserialize, Deserializer};

#[derive(Debug, Clone, Deserialize)]
pub struct MinibfEpochParams {
    pub protocol_major_ver: u64,
    pub protocol_minor_ver: u64,
    #[serde(default, deserialize_with = "de_opt_u64")]
    pub max_tx_ex_mem: Option<u64>,
    #[serde(default, deserialize_with = "de_opt_u64")]
    pub max_tx_ex_steps: Option<u64>,
    #[serde(default, deserialize_with = "de_opt_u64")]
    pub max_block_ex_mem: Option<u64>,
    #[serde(default, deserialize_with = "de_opt_u64")]
    pub max_block_ex_steps: Option<u64>,
    pub cost_models_raw: MinibfCostModelsRaw,
}

#[derive(Debug, Clone, Deserialize)]
pub struct MinibfCostModelsRaw {
    #[serde(rename = "PlutusV1")]
    pub plutus_v1: Option<Vec<i64>>,
    #[serde(rename = "PlutusV2")]
    pub plutus_v2: Option<Vec<i64>>,
    #[serde(rename = "PlutusV3")]
    pub plutus_v3: Option<Vec<i64>>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum U64OrString {
    Num(u64),
    Str(String),
}

fn de_opt_u64<'de, D>(de: D) -> std::result::Result<Option<u64>, D::Error>
where
    D: Deserializer<'de>,
{
    let opt = Option::<U64OrString>::deserialize(de)?;
    match opt {
        None => Ok(None),
        Some(U64OrString::Num(n)) => Ok(Some(n)),
        Some(U64OrString::Str(s)) => s.parse::<u64>().map(Some).map_err(serde::de::Error::custom),
    }
}

fn ratio(numerator: u64, denominator: u64) -> RationalNumber {
    RationalNumber {
        numerator,
        denominator,
    }
}

/// Builds Conway protocol parameters carrying the epoch's protocol version,
/// Plutus cost models, and execution unit limits.
pub fn build_conway_pparams(params: &MinibfEpochParams) -> Result<MultiEraProtocolParameters> {
    let half = ratio(1, 2);
    let cost_models = CostModels {
        plutus_v1: params.cost_models_raw.plutus_v1.clone(),
        plutus_v2: params.cost_models_raw.plutus_v2.clone(),
        plutus_v3: params.cost_models_raw.plutus_v3.clone(),
        unknown: BTreeMap::new(),
    };
    let system_start = chrono::DateTime::parse_from_rfc3339("2017-09-23T21:44:51Z")
        .context("parse mainnet system start")?;

    Ok(MultiEraProtocolParameters::Conway(ConwayProtParams {
        system_start,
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
        protocol_version: (params.protocol_major_ver, params.protocol_minor_ver),
        min_pool_cost: 170000000,
        ada_per_utxo_byte: 4310,
        cost_models_for_script_languages: cost_models,
        execution_costs: ExUnitPrices {
            mem_price: ratio(577, 10000),
            step_price: ratio(721, 10000000),
        },
        max_tx_ex_units: ExUnits {
            mem: params.max_tx_ex_mem.unwrap_or(14_000_000),
            steps: params.max_tx_ex_steps.unwrap_or(10_000_000_000),
        },
        max_block_ex_units: ExUnits {
            mem: params.max_block_ex_mem.unwrap_or(62_000_000),
            steps: params.max_block_ex_steps.unwrap_or(20_000_000_000),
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
            treasury_withdrawal: half,
        },
        min_committee_size: 7,
        committee_term_limit: 146,
        governance_action_validity_period: 6,
        governance_action_deposit: 100000000000,
        drep_deposit: 500000000,
        drep_inactivity_period: 20,
        minfee_refscript_cost_per_byte: ratio(15, 1),
    }))
}

/// Converts a Byron output into legacy Alonzo output CBOR accepted by `eval_tx`.
pub fn byron_tx_out_to_era_cbor(out: &byron::TxOut) -> Result<EraCbor> {
    let address = minicbor::to_vec(&out.address).context("encode Byron output address")?;
    let legacy = alonzo::TransactionOutput {
        address: address.into(),
        amount: alonzo::Value::Coin(out.amount),
        datum_hash: None,
    };
    let cbor = minicbor::to_vec(&legacy).context("encode Byron output as legacy Alonzo output")?;
    Ok(EraCbor(Era::Byron, cbor))
}

pub fn multi_era_output_to_era_cbor(out: &MultiEraOutput<'_>) -> Result<EraCbor> {
    match out {
        MultiEraOutput::Byron(byron_out) => byron_tx_out_to_era_cbor(byron_out),
        _ => Ok(EraCbor(out.era(), out.encode())),
    }
}

/// Extracts produced `(index, EraCbor)` outputs from any parent tx CBOR returned by minibf:
/// Alonzo+ (4-element), Shelley/Allegra/Mary (3-element), or bare `byron::Tx`.
pub fn extract_parent_outputs(cbor: &[u8]) -> Result<Vec<(u32, EraCbor)>> {
    if let Ok(tx) = MultiEraTx::decode(cbor) {
        return tx
            .produces()
            .into_iter()
            .map(|(idx, out)| Ok((idx as u32, multi_era_output_to_era_cbor(&out)?)))
            .collect();
    }

    if let Some(outputs) = try_decode_shelley_ma_outputs(cbor)? {
        return Ok(outputs);
    }

    if let Ok(tx) = minicbor::decode::<byron::Tx>(cbor) {
        return tx
            .outputs
            .iter()
            .enumerate()
            .map(|(idx, out)| Ok((idx as u32, byron_tx_out_to_era_cbor(out)?)))
            .collect();
    }

    bail!(
        "unable to decode parent transaction CBOR ({} bytes)",
        cbor.len()
    )
}

fn try_decode_shelley_ma_outputs(cbor: &[u8]) -> Result<Option<Vec<(u32, EraCbor)>>> {
    let mut d = minicbor::Decoder::new(cbor);
    let len = match d.array() {
        Ok(l @ (Some(3) | None)) => l,
        _ => return Ok(None),
    };
    let Ok(body) = d.decode::<alonzo::TransactionBody>() else {
        return Ok(None);
    };
    if d.skip().is_err() || d.skip().is_err() {
        return Ok(None);
    }
    let consumed = match len {
        Some(3) => d.position() == cbor.len(),
        None => d.position() + 1 == cbor.len() && cbor[d.position()] == 0xff,
        _ => false,
    };
    if !consumed {
        return Ok(None);
    }
    let mut out = Vec::with_capacity(body.outputs.len());
    for (idx, tx_out) in body.outputs.iter().enumerate() {
        let bytes = minicbor::to_vec(tx_out).context("encode Shelley/MA output")?;
        out.push((idx as u32, EraCbor(Era::Alonzo, bytes)));
    }
    Ok(Some(out))
}

#[cfg(test)]
mod tests {
    use super::*;
    use pallas_addresses::{Address, ByronAddress};
    use pallas_codec::utils::{Bytes, CborWrap, EmptyMap, MaybeIndefArray, TagWrap};
    use pallas_primitives::{alonzo, conway};

    fn sample_byron_out(amount: u64) -> byron::TxOut {
        let addr = ByronAddress::from_base58(
            "Ae2tdPwUPEZLs4HtbuNey7tK4hTKrwNwYtGqp7bDfCy2WdR3P6735W5Yfpe",
        )
        .unwrap();
        byron::TxOut {
            address: byron::Address {
                payload: TagWrap(addr.payload.0.clone()),
                crc: addr.crc,
            },
            amount,
        }
    }

    #[test]
    fn extracts_alonzo_plus_valid_and_invalid_collateral_return() {
        let cbor = hex::decode(include_str!("../../../test_data/conway1.tx").trim()).unwrap();
        let outputs = extract_parent_outputs(&cbor).unwrap();
        assert!(!outputs.is_empty());
        for (_, eracbor) in &outputs {
            let _: conway::TransactionOutput = minicbor::decode(&eracbor.1).unwrap();
        }

        let tx = MultiEraTx::decode(&cbor).unwrap();
        let conway_tx = tx.as_conway().unwrap();
        let mut invalid = conway_tx.clone();
        invalid.success = false;
        let expected_idx = invalid.transaction_body.outputs.len() as u32;
        let ret = conway::TransactionOutput::Legacy(pallas_codec::utils::KeepRaw::from(
            alonzo::TransactionOutput {
                address: Bytes::from(vec![0x61; 29]),
                amount: alonzo::Value::Coin(1_500_000),
                datum_hash: None,
            },
        ));
        let mut body = invalid.transaction_body.unwrap().clone();
        body.collateral_return = Some(ret);
        invalid.transaction_body = pallas_codec::utils::KeepRaw::from(body);
        let invalid_cbor = minicbor::to_vec(&invalid).unwrap();
        let extracted = extract_parent_outputs(&invalid_cbor).unwrap();
        assert_eq!(extracted.len(), 1);
        assert_eq!(extracted[0].0, expected_idx);
    }

    #[test]
    fn extracts_shelley_and_mary_three_element_arrays() {
        let mut assets = BTreeMap::new();
        assets.insert(Bytes::from(b"TOK".to_vec()), 42u64);
        let mut ma = BTreeMap::new();
        ma.insert(pallas_crypto::hash::Hash::new([0x11; 28]), assets);

        let body = alonzo::TransactionBody {
            inputs: vec![],
            outputs: vec![
                alonzo::TransactionOutput {
                    address: Bytes::from(vec![0x61; 29]),
                    amount: alonzo::Value::Coin(2_000_000),
                    datum_hash: None,
                },
                alonzo::TransactionOutput {
                    address: Bytes::from(vec![0x61; 29]),
                    amount: alonzo::Value::Multiasset(3_000_000, ma),
                    datum_hash: None,
                },
            ],
            fee: 170_000,
            ttl: Some(100),
            certificates: None,
            withdrawals: None,
            update: None,
            auxiliary_data_hash: None,
            validity_interval_start: None,
            mint: None,
            script_data_hash: None,
            collateral: None,
            required_signers: None,
            network_id: None,
        };

        let mut def_buf = Vec::new();
        let mut e = minicbor::Encoder::new(&mut def_buf);
        e.array(3)
            .unwrap()
            .encode(&body)
            .unwrap()
            .map(0)
            .unwrap()
            .null()
            .unwrap();
        let outs = extract_parent_outputs(&def_buf).unwrap();
        assert_eq!(outs.len(), 2);
        assert_eq!(outs[0].0, 0);
        assert_eq!(outs[1].0, 1);
        for (_, eracbor) in &outs {
            let _: conway::TransactionOutput = minicbor::decode(&eracbor.1).unwrap();
        }

        let mut indef_buf = Vec::new();
        let mut e = minicbor::Encoder::new(&mut indef_buf);
        e.begin_array()
            .unwrap()
            .encode(&body)
            .unwrap()
            .map(0)
            .unwrap()
            .null()
            .unwrap()
            .end()
            .unwrap();
        let outs_indef = extract_parent_outputs(&indef_buf).unwrap();
        assert_eq!(outs_indef.len(), 2);
    }

    #[test]
    fn extracts_bare_byron_tx_and_tx_payload() {
        let bare = byron::Tx {
            inputs: MaybeIndefArray::Def(vec![byron::TxIn::Variant0(CborWrap((
                pallas_crypto::hash::Hash::new([0xaa; 32]),
                0,
            )))]),
            outputs: MaybeIndefArray::Def(vec![sample_byron_out(5_000_000)]),
            attributes: EmptyMap,
        };
        let bare_cbor = minicbor::to_vec(&bare).unwrap();
        let outs = extract_parent_outputs(&bare_cbor).unwrap();
        assert_eq!(outs.len(), 1);
        assert_eq!(outs[0].0, 0);
        assert_eq!(outs[0].1.0, Era::Byron);
        let decoded: conway::TransactionOutput = minicbor::decode(&outs[0].1.1).unwrap();
        let conway::TransactionOutput::Legacy(legacy) = decoded else {
            panic!("expected legacy output");
        };
        assert_eq!(legacy.amount, alonzo::Value::Coin(5_000_000));
        assert!(matches!(
            Address::from_bytes(&legacy.address).unwrap(),
            Address::Byron(_)
        ));

        let payload_cbor =
            hex::decode(include_str!("../../../test_data/byron1.tx").trim()).unwrap();
        let payload_outs = extract_parent_outputs(&payload_cbor).unwrap();
        assert!(!payload_outs.is_empty());
        assert_eq!(payload_outs[0].1.0, Era::Byron);
    }

    #[test]
    fn parses_minibf_epoch_params_and_builds_conway_pparams() {
        let raw = r#"{
            "protocol_major_ver": 11,
            "protocol_minor_ver": 0,
            "max_tx_ex_mem": "16500000",
            "max_tx_ex_steps": 10000000000,
            "max_block_ex_mem": "72000000",
            "max_block_ex_steps": "20000000000",
            "cost_models_raw": {
                "PlutusV1": [1, 2],
                "PlutusV2": [3, 4],
                "PlutusV3": [5, 6]
            }
        }"#;
        let parsed: MinibfEpochParams = serde_json::from_str(raw).unwrap();
        let pparams = build_conway_pparams(&parsed).unwrap();
        let MultiEraProtocolParameters::Conway(conway) = pparams else {
            panic!("expected Conway params");
        };
        assert_eq!(conway.protocol_version, (11, 0));
        assert_eq!(conway.max_tx_ex_units.mem, 16_500_000);
        assert_eq!(conway.max_tx_ex_units.steps, 10_000_000_000);
        assert_eq!(
            conway.cost_models_for_script_languages.plutus_v1,
            Some(vec![1, 2])
        );
        assert_eq!(
            conway.cost_models_for_script_languages.plutus_v2,
            Some(vec![3, 4])
        );
        assert_eq!(
            conway.cost_models_for_script_languages.plutus_v3,
            Some(vec![5, 6])
        );
    }
}
