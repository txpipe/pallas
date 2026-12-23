//! Utilities required for Conway-era transaction validation.

use crate::utils::{
    ConwayProtParams,
    PostAlonzoError::*,
    UTxOs,
    ValidationError::{self, *},
    ValidationResult, aux_data_from_conway_tx, compute_native_script_hash,
    compute_plutus_v1_script_hash, compute_plutus_v2_script_hash, compute_plutus_v3_script_hash,
    conway_add_minted_non_zero, conway_add_values, conway_get_val_size_in_words,
    conway_lovelace_diff_or_fail, conway_values_are_equal, get_conway_tx_size,
    get_lovelace_from_conway_val, get_payment_part, get_shelley_address, is_byron_address,
    mk_alonzo_vk_wits_check_list, verify_signature,
};
use pallas_addresses::{
    Address, Network, ScriptHash, ShelleyAddress, ShelleyPaymentPart, StakeAddress, StakePayload,
};
use pallas_codec::utils::{Bytes, KeepRaw, NonEmptySet};
use pallas_primitives::{
    AddrKeyhash, Hash, PlutusData, PlutusScript, PolicyId, PositiveCoin, TransactionInput, babbage,
    conway::{
        DatumOption, Language, LanguageViews, Mint, Redeemers, RedeemersKey, RequiredSigners,
        ScriptRef, TransactionBody, TransactionOutput, Tx, VKeyWitness, Value, WitnessSet,
    },
};
use pallas_traverse::{MultiEraInput, MultiEraNativeScript, MultiEraOutput, OriginalHash};
use std::cmp::Ordering;
use std::ops::Deref;

pub fn validate_conway_tx(
    mtx: &Tx,
    utxos: &UTxOs,
    prot_pps: &ConwayProtParams,
    block_slot: &u64,
    network_id: &u8,
) -> ValidationResult {
    let tx_body: &TransactionBody = &mtx.transaction_body.clone();
    let size: u32 = get_conway_tx_size(mtx).ok_or(PostAlonzo(UnknownTxSize))?;
    check_ins_not_empty(tx_body)?;
    check_all_ins_in_utxos(tx_body, utxos)?;
    check_tx_validity_interval(tx_body, block_slot)?;
    check_fee(tx_body, &size, mtx, utxos, prot_pps)?;
    check_preservation_of_value(tx_body, utxos)?;
    check_min_lovelace(tx_body, prot_pps)?;
    check_output_val_size(tx_body, prot_pps)?;
    check_network_id(tx_body, network_id)?;
    check_tx_size(&size, prot_pps)?;
    check_tx_ex_units(mtx, prot_pps)?;
    check_minting(tx_body, mtx, utxos)?;
    check_well_formedness(tx_body, mtx)?;
    check_witness_set(mtx, utxos)?;
    check_languages(mtx, utxos, prot_pps)?;
    check_auxiliary_data(tx_body, mtx)?;
    check_script_data_hash(tx_body, mtx, utxos, prot_pps)
}

// The set of transaction inputs is not empty.
fn check_ins_not_empty(tx_body: &TransactionBody) -> ValidationResult {
    if tx_body.inputs.is_empty() {
        return Err(PostAlonzo(TxInsEmpty));
    }
    Ok(())
}

// All transaction inputs, collateral inputs and reference inputs are in the
// UTxO set.
fn check_all_ins_in_utxos(tx_body: &TransactionBody, utxos: &UTxOs) -> ValidationResult {
    for input in tx_body.inputs.iter() {
        if !(utxos.contains_key(&MultiEraInput::from_alonzo_compatible(input))) {
            return Err(PostAlonzo(InputNotInUTxO));
        }
    }
    match &tx_body.collateral {
        None => (),
        Some(collaterals) => {
            for collateral in collaterals {
                if !(utxos.contains_key(&MultiEraInput::from_alonzo_compatible(collateral))) {
                    return Err(PostAlonzo(CollateralNotInUTxO));
                }
            }
        }
    }
    match &tx_body.reference_inputs {
        None => (),
        Some(reference_inputs) => {
            for reference_input in reference_inputs {
                if !(utxos.contains_key(&MultiEraInput::from_alonzo_compatible(reference_input))) {
                    return Err(PostAlonzo(ReferenceInputNotInUTxO));
                }
            }
        }
    }
    Ok(())
}

// The block slot is contained in the transaction validity interval, and the
// upper bound is translatable to UTC time.
fn check_tx_validity_interval(tx_body: &TransactionBody, block_slot: &u64) -> ValidationResult {
    check_lower_bound(tx_body, *block_slot)?;
    check_upper_bound(tx_body, *block_slot)
}

// If defined, the lower bound of the validity time interval does not exceed the
// block slot.
fn check_lower_bound(tx_body: &TransactionBody, block_slot: u64) -> ValidationResult {
    match tx_body.validity_interval_start {
        Some(lower_bound) => {
            if block_slot < lower_bound {
                Err(PostAlonzo(BlockPrecedesValInt))
            } else {
                Ok(())
            }
        }
        None => Ok(()),
    }
}

// If defined, the upper bound of the validity time interval is not exceeded by
// the block slot, and it is translatable to UTC time.
fn check_upper_bound(tx_body: &TransactionBody, block_slot: u64) -> ValidationResult {
    match tx_body.ttl {
        Some(upper_bound) => {
            if upper_bound < block_slot {
                Err(PostAlonzo(BlockExceedsValInt))
            } else {
                // TODO: check that `upper_bound` is translatable to UTC time.
                Ok(())
            }
        }
        None => Ok(()),
    }
}

fn check_fee(
    tx_body: &TransactionBody,
    size: &u32,
    mtx: &Tx,
    utxos: &UTxOs,
    prot_pps: &ConwayProtParams,
) -> ValidationResult {
    check_min_fee(tx_body, size, prot_pps)?;
    if presence_of_plutus_scripts(mtx) {
        check_collaterals(tx_body, utxos, prot_pps)?
    }
    Ok(())
}

// The fee paid by the transaction should be greater than or equal to the
// minimum fee.
fn check_min_fee(
    tx_body: &TransactionBody,
    size: &u32,
    prot_pps: &ConwayProtParams,
) -> ValidationResult {
    if tx_body.fee < (prot_pps.minfee_b + prot_pps.minfee_a * size) as u64 {
        return Err(PostAlonzo(FeeBelowMin));
    }
    Ok(())
}

fn presence_of_plutus_scripts(mtx: &Tx) -> bool {
    let minted_witness_set: &WitnessSet = &mtx.transaction_witness_set;
    let plutus_v1_scripts: &[PlutusScript<1>] = minted_witness_set
        .plutus_v1_script
        .as_ref()
        .map(|x| x.as_slice())
        .unwrap_or(&[]);
    let plutus_v2_scripts: &[PlutusScript<2>] = minted_witness_set
        .plutus_v2_script
        .as_ref()
        .map(|x| x.as_slice())
        .unwrap_or(&[]);
    let plutus_v3_scripts: &[PlutusScript<3>] = minted_witness_set
        .plutus_v3_script
        .as_ref()
        .map(|x| x.as_slice())
        .unwrap_or(&[]);
    !plutus_v1_scripts.is_empty() || !plutus_v2_scripts.is_empty() || !plutus_v3_scripts.is_empty()
}

fn check_collaterals(
    tx_body: &TransactionBody,
    utxos: &UTxOs,
    prot_pps: &ConwayProtParams,
) -> ValidationResult {
    let collaterals: &[TransactionInput] = &tx_body
        .collateral
        .clone()
        .ok_or(PostAlonzo(CollateralMissing))?;
    check_collaterals_number(collaterals, prot_pps)?;
    check_collaterals_address(collaterals, utxos)?;
    check_collaterals_assets(tx_body, utxos, prot_pps)
}

// The set of collateral inputs is not empty.
// The number of collateral inputs is below maximum allowed by protocol.
fn check_collaterals_number(
    collaterals: &[TransactionInput],
    prot_pps: &ConwayProtParams,
) -> ValidationResult {
    if collaterals.is_empty() {
        Err(PostAlonzo(CollateralMissing))
    } else if collaterals.len() as u32 > prot_pps.max_collateral_inputs {
        Err(PostAlonzo(TooManyCollaterals))
    } else {
        Ok(())
    }
}

// Each collateral input refers to a verification-key address.
fn check_collaterals_address(collaterals: &[TransactionInput], utxos: &UTxOs) -> ValidationResult {
    for collateral in collaterals {
        match utxos.get(&MultiEraInput::from_alonzo_compatible(collateral)) {
            Some(multi_era_output) => {
                if let Some(conway_output) = MultiEraOutput::as_conway(multi_era_output) {
                    let address: &Bytes = match conway_output {
                        TransactionOutput::Legacy(inner) => &inner.address,
                        TransactionOutput::PostAlonzo(inner) => &inner.address,
                    };
                    if let ShelleyPaymentPart::Script(_) =
                        get_payment_part(address).ok_or(PostAlonzo(InputDecoding))?
                    {
                        return Err(PostAlonzo(CollateralNotVKeyLocked));
                    }
                }
            }
            None => {
                return Err(PostAlonzo(CollateralNotInUTxO));
            }
        }
    }
    Ok(())
}

// The balance between collateral inputs and output contains only lovelace.
// The balance is not lower than the minimum allowed.
// The balance matches exactly the collateral annotated in the transaction body.
fn check_collaterals_assets(
    tx_body: &TransactionBody,
    utxos: &UTxOs,
    prot_pps: &ConwayProtParams,
) -> ValidationResult {
    match &tx_body.collateral {
        Some(collaterals) => {
            let first_collateral = collaterals.first().unwrap();
            let mut coll_input =
                match utxos.get(&MultiEraInput::from_alonzo_compatible(first_collateral)) {
                    Some(multi_era_output) => val_from_multi_era_output(multi_era_output),
                    None => return Err(PostAlonzo(CollateralNotInUTxO)),
                };
            for collateral in collaterals.iter().skip(1) {
                match utxos.get(&MultiEraInput::from_alonzo_compatible(collateral)) {
                    Some(multi_era_output) => {
                        coll_input = conway_add_values(
                            &coll_input,
                            &val_from_multi_era_output(multi_era_output),
                            &PostAlonzo(NegativeValue),
                        )?
                    }
                    None => {
                        return Err(PostAlonzo(CollateralNotInUTxO));
                    }
                }
            }
            let coll_return: Value = match &tx_body.collateral_return {
                Some(TransactionOutput::Legacy(output)) => {
                    let amount = output.amount.clone();
                    match amount {
                        babbage::Value::Coin(coin) => Value::Coin(coin),
                        babbage::Value::Multiasset(coin, assets) => {
                            let mut conway_assets = Vec::new();
                            for (key, val) in assets.into_iter() {
                                let mut conway_value = Vec::new();
                                for (inner_key, inner_val) in val.into_iter() {
                                    conway_value.push((
                                        inner_key,
                                        PositiveCoin::try_from(inner_val).unwrap(),
                                    ));
                                }
                                conway_assets.push((key, conway_value.into_iter().collect()));
                            }
                            let conway_assets = conway_assets.into_iter().collect();
                            Value::Multiasset(coin, conway_assets)
                        }
                    }
                }
                Some(TransactionOutput::PostAlonzo(output)) => output.value.clone(),
                None => Value::Coin(0),
            };
            // The balance between collateral inputs and output contains only lovelace.
            let paid_collateral: u64 = conway_lovelace_diff_or_fail(
                &coll_input,
                &coll_return,
                &PostAlonzo(NonLovelaceCollateral),
            )?;
            let fee_percentage: u64 = tx_body.fee * prot_pps.collateral_percentage as u64;
            // The balance is not lower than the minimum allowed.
            if paid_collateral * 100 < fee_percentage {
                return Err(PostAlonzo(CollateralMinLovelace));
            }
            // The balance matches exactly the collateral annotated in the transaction body.
            if let Some(annotated_collateral) = &tx_body.total_collateral
                && paid_collateral != *annotated_collateral
            {
                return Err(PostAlonzo(CollateralAnnotation));
            }
        }
        None => return Err(PostAlonzo(CollateralMissing)),
    }
    Ok(())
}

fn val_from_multi_era_output(multi_era_output: &MultiEraOutput) -> Value {
    let value = multi_era_output.value();
    value.into_conway()
}

// The preservation of value property holds.
fn check_preservation_of_value(tx_body: &TransactionBody, utxos: &UTxOs) -> ValidationResult {
    let mut input: Value = get_consumed(tx_body, utxos)?;
    let produced: Value = get_produced(tx_body)?;
    let output: Value = conway_add_values(
        &produced,
        &Value::Coin(tx_body.fee),
        &PostAlonzo(NegativeValue),
    )?;
    if let Some(m) = &tx_body.mint {
        input = conway_add_minted_non_zero(&input, m, &PostAlonzo(NegativeValue))?;
    }

    if !conway_values_are_equal(&input, &output) {
        return Err(PostAlonzo(PreservationOfValue));
    }
    Ok(())
}

fn get_consumed(tx_body: &TransactionBody, utxos: &UTxOs) -> Result<Value, ValidationError> {
    let mut inputs_iter = tx_body.inputs.iter();
    let Some(first_input) = inputs_iter.next() else {
        return Err(PostAlonzo(TxInsEmpty));
    };
    let multi_era_output: &MultiEraOutput = utxos
        .get(&MultiEraInput::from_alonzo_compatible(first_input))
        .ok_or(PostAlonzo(InputNotInUTxO))?;
    let mut res: Value = val_from_multi_era_output(multi_era_output);
    for input in inputs_iter {
        let multi_era_output: &MultiEraOutput = utxos
            .get(&MultiEraInput::from_alonzo_compatible(input))
            .ok_or(PostAlonzo(InputNotInUTxO))?;
        let val: Value = val_from_multi_era_output(multi_era_output);
        res = conway_add_values(&res, &val, &PostAlonzo(NegativeValue))?;
    }
    Ok(res)
}

fn get_produced(tx_body: &TransactionBody) -> Result<Value, ValidationError> {
    let mut outputs_iter = tx_body.outputs.iter();
    let Some(first_output) = outputs_iter.next() else {
        return Err(PostAlonzo(TxInsEmpty));
    };
    let mut res: Value = match first_output {
        TransactionOutput::Legacy(output) => {
            let amount = output.amount.clone();
            match amount {
                babbage::Value::Coin(coin) => Value::Coin(coin),
                babbage::Value::Multiasset(coin, assets) => {
                    let mut conway_assets = Vec::new();
                    for (key, val) in assets.into_iter() {
                        let mut conway_value = Vec::new();
                        for (inner_key, inner_val) in val.into_iter() {
                            conway_value
                                .push((inner_key, PositiveCoin::try_from(inner_val).unwrap()));
                        }
                        conway_assets.push((key, conway_value.into_iter().collect()));
                    }
                    let conway_assets = conway_assets.into_iter().collect();
                    Value::Multiasset(coin, conway_assets)
                }
            }
        }
        TransactionOutput::PostAlonzo(output) => output.value.clone(),
    };
    for output in outputs_iter {
        match output {
            TransactionOutput::Legacy(output) => {
                let amount = output.amount.clone();
                match amount {
                    babbage::Value::Coin(coin) => {
                        res =
                            conway_add_values(&res, &Value::Coin(coin), &PostAlonzo(NegativeValue))?
                    }
                    babbage::Value::Multiasset(coin, assets) => {
                        let mut conway_assets = Vec::new();
                        for (key, val) in assets.into_iter() {
                            let mut conway_value = Vec::new();
                            for (inner_key, inner_val) in val.into_iter() {
                                conway_value
                                    .push((inner_key, PositiveCoin::try_from(inner_val).unwrap()));
                            }
                            conway_assets.push((key, conway_value.into_iter().collect()));
                        }
                        let conway_assets = conway_assets.into_iter().collect();
                        res = conway_add_values(
                            &res,
                            &Value::Multiasset(coin, conway_assets),
                            &PostAlonzo(NegativeValue),
                        )?
                    }
                }
            }
            TransactionOutput::PostAlonzo(output) => {
                res = conway_add_values(&res, &output.value, &PostAlonzo(NegativeValue))?
            }
        }
    }
    Ok(res)
}

fn check_min_lovelace(tx_body: &TransactionBody, prot_pps: &ConwayProtParams) -> ValidationResult {
    for output in tx_body.outputs.iter() {
        let val: &Value = match output {
            TransactionOutput::Legacy(output) => {
                let amount = output.amount.clone();
                match amount {
                    babbage::Value::Coin(coin) => &Value::Coin(coin),
                    babbage::Value::Multiasset(coin, assets) => {
                        let mut conway_assets = Vec::new();
                        for (key, val) in assets.into_iter() {
                            let mut conway_value = Vec::new();
                            for (inner_key, inner_val) in val.into_iter() {
                                conway_value
                                    .push((inner_key, PositiveCoin::try_from(inner_val).unwrap()));
                            }
                            conway_assets.push((key, conway_value.into_iter().collect()));
                        }
                        let conway_assets = conway_assets.into_iter().collect();
                        &Value::Multiasset(coin, conway_assets)
                    }
                }
            }
            TransactionOutput::PostAlonzo(output) => &output.value,
        };
        if get_lovelace_from_conway_val(val) < compute_min_lovelace(val, prot_pps) {
            return Err(PostAlonzo(MinLovelaceUnreached));
        }
    }
    Ok(())
}

fn compute_min_lovelace(val: &Value, prot_pps: &ConwayProtParams) -> u64 {
    prot_pps.ada_per_utxo_byte * (conway_get_val_size_in_words(val) + 160)
}

// The size of the value in each of the outputs should not be greater than the
// maximum allowed.
fn check_output_val_size(
    tx_body: &TransactionBody,
    prot_pps: &ConwayProtParams,
) -> ValidationResult {
    for output in tx_body.outputs.iter() {
        let val: &Value = match output {
            TransactionOutput::Legacy(output) => {
                let amount = output.amount.clone();
                match amount {
                    babbage::Value::Coin(coin) => &Value::Coin(coin),
                    babbage::Value::Multiasset(coin, assets) => {
                        let mut conway_assets = Vec::new();
                        for (key, val) in assets.into_iter() {
                            let mut conway_value = Vec::new();
                            for (inner_key, inner_val) in val.into_iter() {
                                conway_value
                                    .push((inner_key, PositiveCoin::try_from(inner_val).unwrap()));
                            }
                            conway_assets.push((key, conway_value.into_iter().collect()));
                        }
                        let conway_assets = conway_assets.into_iter().collect();
                        &Value::Multiasset(coin, conway_assets)
                    }
                }
            }
            TransactionOutput::PostAlonzo(output) => &output.value,
        };
        if conway_get_val_size_in_words(val) > prot_pps.max_value_size as u64 {
            return Err(PostAlonzo(MaxValSizeExceeded));
        }
    }
    Ok(())
}

fn check_network_id(tx_body: &TransactionBody, network_id: &u8) -> ValidationResult {
    check_tx_outs_network_id(tx_body, network_id)?;
    check_tx_network_id(tx_body, network_id)
}

fn check_tx_outs_network_id(tx_body: &TransactionBody, network_id: &u8) -> ValidationResult {
    for output in tx_body.outputs.iter() {
        let addr_bytes: &Bytes = match output {
            TransactionOutput::Legacy(output) => &output.address,
            TransactionOutput::PostAlonzo(output) => &output.address,
        };
        let addr: ShelleyAddress =
            get_shelley_address(Bytes::deref(addr_bytes)).ok_or(PostAlonzo(AddressDecoding))?;
        if addr.network().value() != *network_id {
            return Err(PostAlonzo(OutputWrongNetworkID));
        }
    }
    Ok(())
}

// The network ID of the transaction body is either undefined or equal to the
// global network ID.
fn check_tx_network_id(tx_body: &TransactionBody, network_id: &u8) -> ValidationResult {
    if let Some(tx_network_id) = tx_body.network_id
        && u8::from(tx_network_id) != *network_id
    {
        return Err(PostAlonzo(TxWrongNetworkID));
    }
    Ok(())
}

fn check_tx_size(size: &u32, prot_pps: &ConwayProtParams) -> ValidationResult {
    if *size > prot_pps.max_transaction_size {
        return Err(PostAlonzo(MaxTxSizeExceeded));
    }
    Ok(())
}

fn check_tx_ex_units(mtx: &Tx, prot_pps: &ConwayProtParams) -> ValidationResult {
    let tx_wits: &WitnessSet = &mtx.transaction_witness_set;
    if presence_of_plutus_scripts(mtx) {
        match &tx_wits.redeemer {
            Some(redeemers_vec) => {
                let mut steps: u64 = 0;
                let mut mem: u64 = 0;
                match redeemers_vec.clone().unwrap() {
                    Redeemers::List(r) => {
                        let _ = r.iter().map(|x| {
                            mem += x.ex_units.mem;
                            steps += x.ex_units.steps;
                        });
                    }
                    Redeemers::Map(r) => {
                        let _ = r.iter().map(|x| {
                            mem += x.1.ex_units.mem;
                            steps += x.1.ex_units.steps;
                        });
                    }
                }

                if mem > prot_pps.max_tx_ex_units.mem || steps > prot_pps.max_tx_ex_units.steps {
                    return Err(PostAlonzo(TxExUnitsExceeded));
                }
            }
            None => return Err(PostAlonzo(RedeemerMissing)),
        }
    }
    Ok(())
}

// Each minted / burned asset is paired with an appropriate native script or
// Plutus script.
fn check_minting(tx_body: &TransactionBody, mtx: &Tx, utxos: &UTxOs) -> ValidationResult {
    match &tx_body.mint {
        Some(minted_value) => {
            let native_script_wits = mtx
                .transaction_witness_set
                .native_script
                .iter()
                .flatten()
                .map(|x| compute_native_script_hash(x));

            let v1_scripts_wits = mtx
                .transaction_witness_set
                .plutus_v1_script
                .iter()
                .flatten()
                .map(compute_plutus_v1_script_hash);

            let v2_scripts_wits = mtx
                .transaction_witness_set
                .plutus_v2_script
                .iter()
                .flatten()
                .map(compute_plutus_v2_script_hash);

            let v3_scripts_wits = mtx
                .transaction_witness_set
                .plutus_v3_script
                .iter()
                .flatten()
                .map(compute_plutus_v3_script_hash);

            let ref_scripts = tx_body
                .reference_inputs
                .iter()
                .flatten()
                .filter_map(|x| get_script_hash_from_reference_input(x, utxos));

            let all_scripts_wits: Vec<_> = native_script_wits
                .chain(v1_scripts_wits)
                .chain(v2_scripts_wits)
                .chain(v3_scripts_wits)
                .chain(ref_scripts)
                .collect();

            for policy in minted_value.keys() {
                if !all_scripts_wits.contains(policy) {
                    return Err(PostAlonzo(MintingLacksPolicy(*policy)));
                }
            }
            Ok(())
        }
        None => Ok(()),
    }
}

fn check_well_formedness(_tx_body: &TransactionBody, _mtx: &Tx) -> ValidationResult {
    Ok(())
}

fn check_witness_set(mtx: &Tx, utxos: &UTxOs) -> ValidationResult {
    let tx_body: &TransactionBody = &mtx.transaction_body;
    let tx_hash: &Vec<u8> = &Vec::from(mtx.transaction_body.original_hash().as_ref());
    let tx_wits: &WitnessSet = &mtx.transaction_witness_set;
    let vkey_wits: &Option<Vec<VKeyWitness>> = &Some(
        tx_wits
            .vkeywitness
            .clone()
            .map(|wits| wits.to_vec())
            .unwrap_or_default(),
    );
    let native_scripts: Vec<PolicyId> = match &tx_wits.native_script {
        Some(scripts) => scripts
            .clone()
            .iter()
            .map(|raw_script| compute_native_script_hash(raw_script))
            .collect(),
        None => Vec::new(),
    };
    let plutus_v1_scripts: Vec<PolicyId> = match &tx_wits.plutus_v1_script {
        Some(scripts) => scripts
            .clone()
            .iter()
            .map(compute_plutus_v1_script_hash)
            .collect(),
        None => Vec::new(),
    };
    let plutus_v2_scripts: Vec<PolicyId> = match &tx_wits.plutus_v2_script {
        Some(scripts) => scripts
            .clone()
            .iter()
            .map(compute_plutus_v2_script_hash)
            .collect(),
        None => Vec::new(),
    };
    let plutus_v3_scripts: Vec<PolicyId> = match &tx_wits.plutus_v3_script {
        Some(scripts) => scripts
            .clone()
            .iter()
            .map(compute_plutus_v3_script_hash)
            .collect(),
        None => Vec::new(),
    };
    // Script-presence checks need every reference script, native included: a
    // native script supplied only by reference input still satisfies the
    // spending and minting requirements.
    let reference_scripts: Vec<PolicyId> = get_reference_script_hashes(tx_body, utxos);
    check_needed_scripts(
        tx_body,
        utxos,
        &native_scripts,
        &plutus_v1_scripts,
        &plutus_v2_scripts,
        &plutus_v3_scripts,
        &reference_scripts,
    )?;
    let plutus_data = tx_wits.plutus_data.clone();
    check_datums(tx_body, utxos, &plutus_data)?;
    // Redeemer pointers are only built for phase-2 scripts, so the Plutus-only
    // view of the reference inputs is what `check_redeemers` needs.
    let plutus_reference_scripts: Vec<PolicyId> =
        get_plutus_reference_script_hashes(tx_body, utxos);
    check_redeemers(
        &plutus_v1_scripts,
        &plutus_v2_scripts,
        &plutus_v3_scripts,
        &plutus_reference_scripts,
        tx_body,
        tx_wits,
        utxos,
    )?;
    check_required_signers(&tx_body.required_signers, vkey_wits, tx_hash)?;
    check_vkey_input_wits(
        mtx,
        &Some(
            tx_wits
                .vkeywitness
                .clone()
                .map(|wits| wits.to_vec())
                .unwrap_or_default(),
        ),
        utxos,
    )
}

// Each minting policy or script hash in a script input address can be matched
// to a script in the transaction witness set, except when it can be found in a
// reference input
fn check_needed_scripts(
    tx_body: &TransactionBody,
    utxos: &UTxOs,
    native_scripts: &[PolicyId],
    plutus_v1_scripts: &[PolicyId],
    plutus_v2_scripts: &[PolicyId],
    plutus_v3_scripts: &[PolicyId],
    reference_scripts: &[PolicyId],
) -> ValidationResult {
    let mut filtered_native_scripts: Vec<(bool, PolicyId)> = native_scripts
        .iter()
        .map(|&script_hash| (false, script_hash))
        .collect();
    filtered_native_scripts
        .retain(|&(_, native_script_hash)| !reference_scripts.contains(&native_script_hash));
    let mut filtered_plutus_v1_scripts: Vec<(bool, PolicyId)> = plutus_v1_scripts
        .iter()
        .map(|&script_hash| (false, script_hash))
        .collect();
    filtered_plutus_v1_scripts
        .retain(|&(_, plutus_v1_script_hash)| !reference_scripts.contains(&plutus_v1_script_hash));
    let mut filtered_plutus_v2_scripts: Vec<(bool, PolicyId)> = plutus_v2_scripts
        .iter()
        .map(|&script_hash| (false, script_hash))
        .collect();
    filtered_plutus_v2_scripts
        .retain(|&(_, plutus_v2_script_hash)| !reference_scripts.contains(&plutus_v2_script_hash));
    let mut filtered_plutus_v3_scripts: Vec<(bool, PolicyId)> = plutus_v3_scripts
        .iter()
        .map(|&script_hash| (false, script_hash))
        .collect();
    filtered_plutus_v3_scripts
        .retain(|&(_, plutus_v3_script_hash)| !reference_scripts.contains(&plutus_v3_script_hash));
    check_input_scripts(
        tx_body,
        &mut filtered_native_scripts,
        &mut filtered_plutus_v1_scripts,
        &mut filtered_plutus_v2_scripts,
        &mut filtered_plutus_v3_scripts,
        reference_scripts,
        utxos,
    )?;
    check_minting_policies(
        tx_body,
        &mut filtered_native_scripts,
        &mut filtered_plutus_v1_scripts,
        &mut filtered_plutus_v2_scripts,
        &mut filtered_plutus_v3_scripts,
        reference_scripts,
    )?;
    for (covered, _) in filtered_native_scripts.iter() {
        if !covered {
            return Err(PostAlonzo(UnneededNativeScript));
        }
    }
    for (covered, _) in filtered_plutus_v1_scripts.iter() {
        if !covered {
            return Err(PostAlonzo(UnneededPlutusV1Script));
        }
    }
    for (covered, _) in filtered_plutus_v2_scripts.iter() {
        if !covered {
            return Err(PostAlonzo(UnneededPlutusV2Script));
        }
    }
    for (covered, _) in filtered_plutus_v3_scripts.iter() {
        if !covered {
            return Err(PostAlonzo(UnneededPlutusV2Script));
        }
    }
    Ok(())
}

/// The reference-script hashes a tx supplies, in reference-input order.
///
/// Native and Plutus scripts alike: this list answers "is this script available
/// to the tx", and a native script reached through a reference input is.
fn get_reference_script_hashes(tx_body: &TransactionBody, utxos: &UTxOs) -> Vec<PolicyId> {
    let mut res: Vec<PolicyId> = Vec::new();
    if let Some(reference_inputs) = &tx_body.reference_inputs {
        for input in reference_inputs.iter() {
            if let Some(script_hash) = get_script_hash_from_reference_input(input, utxos) {
                res.push(script_hash)
            }
        }
    }
    res
}

/// The Plutus reference-script hashes a tx supplies, in reference-input order.
///
/// Native reference scripts are skipped: `is_phase_2_script` matches on hash
/// alone, so a native script in this list would be read as a phase-2 script
/// and get a redeemer pointer it has no redeemer for.
fn get_plutus_reference_script_hashes(tx_body: &TransactionBody, utxos: &UTxOs) -> Vec<PolicyId> {
    let mut res: Vec<PolicyId> = Vec::new();
    if let Some(reference_inputs) = &tx_body.reference_inputs {
        for input in reference_inputs.iter() {
            if let Some(ScriptKind::Plutus(script_hash)) =
                get_script_kind_from_reference_input(input, utxos)
            {
                res.push(script_hash)
            }
        }
    }
    res
}

fn check_input_scripts(
    tx_body: &TransactionBody,
    native_scripts: &mut [(bool, PolicyId)],
    plutus_v1_scripts: &mut [(bool, PolicyId)],
    plutus_v2_scripts: &mut [(bool, PolicyId)],
    pluts_v3_scripts: &mut [(bool, PolicyId)],
    reference_scripts: &[PolicyId],
    utxos: &UTxOs,
) -> ValidationResult {
    let mut needed_input_scripts: Vec<(bool, ScriptHash)> =
        get_script_hashes_from_inputs(tx_body, utxos);
    for (covered, hash) in &mut needed_input_scripts {
        for (native_script_covered, native_script_hash) in native_scripts.iter_mut() {
            if *hash == *native_script_hash {
                *covered = true;
                *native_script_covered = true;
            }
        }
        for (plutus_v1_script_covered, plutus_v1_script_hash) in plutus_v1_scripts.iter_mut() {
            if *hash == *plutus_v1_script_hash {
                *covered = true;
                *plutus_v1_script_covered = true;
            }
        }
        for (plutus_v2_script_covered, plutus_v2_script_hash) in plutus_v2_scripts.iter_mut() {
            if *hash == *plutus_v2_script_hash {
                *covered = true;
                *plutus_v2_script_covered = true;
            }
        }
        for (plutus_v3_script_covered, plutus_v3_script_hash) in pluts_v3_scripts.iter_mut() {
            if *hash == *plutus_v3_script_hash {
                *covered = true;
                *plutus_v3_script_covered = true;
            }
        }
    }
    for (covered, hash) in needed_input_scripts {
        if !covered && !reference_scripts.contains(&hash) {
            return Err(PostAlonzo(ScriptWitnessMissing));
        }
    }
    Ok(())
}

fn get_script_hashes_from_inputs(
    tx_body: &TransactionBody,
    utxos: &UTxOs,
) -> Vec<(bool, ScriptHash)> {
    let mut res: Vec<(bool, ScriptHash)> = Vec::new();
    for input in tx_body.inputs.iter() {
        if let Some(script_hash) = get_script_hash_from_input(input, utxos) {
            res.push((false, script_hash))
        }
    }
    res
}

fn get_script_hash_from_input(input: &TransactionInput, utxos: &UTxOs) -> Option<ScriptHash> {
    match utxos
        .get(&MultiEraInput::from_alonzo_compatible(input))
        .and_then(MultiEraOutput::as_conway)
    {
        Some(TransactionOutput::Legacy(output)) => match get_payment_part(&output.address) {
            Some(ShelleyPaymentPart::Script(script_hash)) => Some(script_hash),
            _ => None,
        },
        Some(TransactionOutput::PostAlonzo(output)) => match get_payment_part(&output.address) {
            Some(ShelleyPaymentPart::Script(script_hash)) => Some(script_hash),
            _ => None,
        },
        None => None,
    }
}

/// The reference script of a reference input. The output may date from the
/// Babbage era, so it is not necessarily a Conway one.
fn get_script_ref_from_reference_input<'a>(
    ref_input: &'a TransactionInput,
    utxos: &'a UTxOs,
) -> Option<ScriptRef<'a>> {
    utxos
        .get(&MultiEraInput::from_alonzo_compatible(ref_input))?
        .multi_era_script_ref()?
        .as_conway()
        .cloned()
}

/// Whether a reference input carries a Plutus reference script, and its hash
/// if so.
///
/// The kind matters because `is_phase_2_script` and `check_input_scripts` both
/// match on hash alone, and a native script and a Plutus script are otherwise
/// indistinguishable once hashed into the same list.
enum ScriptKind {
    Native,
    Plutus(PolicyId),
}

fn get_script_kind_from_reference_input(
    ref_input: &TransactionInput,
    utxos: &UTxOs,
) -> Option<ScriptKind> {
    Some(
        match get_script_ref_from_reference_input(ref_input, utxos)? {
            ScriptRef::NativeScript(_) => ScriptKind::Native,
            ScriptRef::PlutusV1Script(plutus_v1_script) => {
                // First, the PlutusV1Script header.
                let mut val_to_hash: Vec<u8> = vec![1];
                // Then, the CBOR content.
                val_to_hash.extend_from_slice(plutus_v1_script.as_ref());
                ScriptKind::Plutus(pallas_crypto::hash::Hasher::<224>::hash(&val_to_hash))
            }
            ScriptRef::PlutusV2Script(plutus_v2_script) => {
                // First, the PlutusV2Script header.
                let mut val_to_hash: Vec<u8> = vec![2];
                // Then, the CBOR content.
                val_to_hash.extend_from_slice(plutus_v2_script.as_ref());
                ScriptKind::Plutus(pallas_crypto::hash::Hasher::<224>::hash(&val_to_hash))
            }
            ScriptRef::PlutusV3Script(plutus_v3_script) => {
                // First, the PlutusV3Script header.
                let mut val_to_hash: Vec<u8> = vec![3];
                // Then, the CBOR content.
                val_to_hash.extend_from_slice(plutus_v3_script.as_ref());
                ScriptKind::Plutus(pallas_crypto::hash::Hasher::<224>::hash(&val_to_hash))
            }
        },
    )
}

fn get_script_hash_from_reference_input(
    ref_input: &TransactionInput,
    utxos: &UTxOs,
) -> Option<PolicyId> {
    match get_script_ref_from_reference_input(ref_input, utxos)? {
        ScriptRef::NativeScript(native_script) => {
            Some(MultiEraNativeScript::from_alonzo_compatible(&native_script).hash())
        }
        ScriptRef::PlutusV1Script(plutus_v1_script) => {
            // First, the PlutusV1Script header.
            let mut val_to_hash: Vec<u8> = vec![1];
            // Then, the CBOR content.
            val_to_hash.extend_from_slice(plutus_v1_script.as_ref());
            Some(pallas_crypto::hash::Hasher::<224>::hash(&val_to_hash))
        }
        ScriptRef::PlutusV2Script(plutus_v2_script) => {
            // First, the PlutusV2Script header.
            let mut val_to_hash: Vec<u8> = vec![2];
            // Then, the CBOR content.
            val_to_hash.extend_from_slice(plutus_v2_script.as_ref());
            Some(pallas_crypto::hash::Hasher::<224>::hash(&val_to_hash))
        }
        ScriptRef::PlutusV3Script(plutus_v3_script) => {
            // First, the PlutusV3Script header.
            let mut val_to_hash: Vec<u8> = vec![3];
            // Then, the CBOR content.
            val_to_hash.extend_from_slice(plutus_v3_script.as_ref());
            Some(pallas_crypto::hash::Hasher::<224>::hash(&val_to_hash))
        }
    }
}

fn check_minting_policies(
    tx_body: &TransactionBody,
    native_scripts: &mut [(bool, PolicyId)],
    plutus_v1_scripts: &mut [(bool, PolicyId)],
    plutus_v2_scripts: &mut [(bool, PolicyId)],
    plutus_v3_scripts: &mut [(bool, PolicyId)],
    reference_scripts: &[PolicyId],
) -> ValidationResult {
    match &tx_body.mint {
        None => Ok(()),
        Some(minted_value) => {
            let mut minting_policies: Vec<(bool, PolicyId)> =
                minted_value.keys().map(|pol| (false, *pol)).collect();
            for (policy_covered, policy) in &mut minting_policies {
                for (native_script_covered, native_script_hash) in native_scripts.iter_mut() {
                    if *policy == *native_script_hash {
                        *policy_covered = true;
                        *native_script_covered = true;
                    }
                }
                for (plutus_script_covered, plutus_v1_script_hash) in plutus_v1_scripts.iter_mut() {
                    if *policy == *plutus_v1_script_hash {
                        *policy_covered = true;
                        *plutus_script_covered = true;
                    }
                }
                for (plutus_script_covered, plutus_v2_script_hash) in plutus_v2_scripts.iter_mut() {
                    if *policy == *plutus_v2_script_hash {
                        *policy_covered = true;
                        *plutus_script_covered = true;
                    }
                }
                for (plutus_script_covered, plutus_v3_script_hash) in plutus_v3_scripts.iter_mut() {
                    if *policy == *plutus_v3_script_hash {
                        *policy_covered = true;
                        *plutus_script_covered = true;
                    }
                }
                for reference_script_hash in reference_scripts.iter() {
                    if *policy == *reference_script_hash {
                        *policy_covered = true;
                    }
                }
            }
            for (policy_covered, policy) in minting_policies {
                if !policy_covered {
                    return Err(PostAlonzo(MintingLacksPolicy(policy)));
                }
            }
            Ok(())
        }
    }
}

// Each datum hash in a Plutus script input matches the hash of a datum in the
// transaction witness set
fn check_datums(
    tx_body: &TransactionBody,
    utxos: &UTxOs,
    option_plutus_data: &Option<KeepRaw<NonEmptySet<KeepRaw<PlutusData>>>>,
) -> ValidationResult {
    let mut plutus_data_hashes: Vec<(bool, Hash<32>)> = match option_plutus_data {
        Some(plutus_data) => plutus_data
            .iter()
            .map(|datum| {
                (
                    false,
                    pallas_crypto::hash::Hasher::<256>::hash(datum.raw_cbor()),
                )
            })
            .collect(),
        None => Vec::new(),
    };
    check_input_datum_hash_in_witness_set(tx_body, utxos, &mut plutus_data_hashes)?;
    check_remaining_datums(&plutus_data_hashes, tx_body, utxos)
}

// Each datum hash in a Plutus script input matches the hash of a datum in the
// transaction witness set.
fn check_input_datum_hash_in_witness_set(
    tx_body: &TransactionBody,
    utxos: &UTxOs,
    plutus_data_hash: &mut [(bool, Hash<32>)],
) -> ValidationResult {
    for input in &tx_body.inputs {
        let output = utxos
            .get(&MultiEraInput::from_alonzo_compatible(input))
            .ok_or(PostAlonzo(InputNotInUTxO))?;

        // we only check for datum in the witness set if it's not an inline datum in the
        // output (aka: DatumOption::Hash).
        if let Some(DatumOption::Hash(hash)) = output.datum() {
            find_plutus_datum_in_witness_set(&hash, plutus_data_hash)?
        }
    }

    Ok(())
}

// Extract datum hash if one is contained.
fn get_datum_hash(output: &TransactionOutput) -> Option<Hash<32>> {
    match output {
        TransactionOutput::Legacy(output) => output.datum_hash,
        TransactionOutput::PostAlonzo(output) => match output.datum_option.as_deref() {
            Some(DatumOption::Hash(hash)) => Some(*hash),
            _ => None,
        },
    }
}

fn find_plutus_datum_in_witness_set(
    hash: &Hash<32>,
    plutus_data_hash: &mut [(bool, Hash<32>)],
) -> ValidationResult {
    for (found, plutus_datum_hash) in plutus_data_hash {
        if hash == plutus_datum_hash {
            *found = true;
            return Ok(());
        }
    }
    Err(PostAlonzo(DatumMissing))
}

// Each datum in the transaction witness set can be related to the datum hash in
// a Plutus script input, or in a reference input, or in a regular output, or in
// the collateral return output
fn check_remaining_datums(
    plutus_data_hash: &[(bool, Hash<32>)],
    tx_body: &TransactionBody,
    utxos: &UTxOs,
) -> ValidationResult {
    for (found, plutus_datum_hash) in plutus_data_hash {
        if !found {
            find_datum(plutus_datum_hash, tx_body, utxos)?
        }
    }
    Ok(())
}

fn find_datum(hash: &Hash<32>, tx_body: &TransactionBody, utxos: &UTxOs) -> ValidationResult {
    // Look for hash in transaction (regular) outputs
    for output in tx_body.outputs.iter() {
        if let Some(datum_hash) = get_datum_hash(output)
            && *hash == datum_hash
        {
            return Ok(());
        }
    }
    // Look for hash in collateral return output
    if let Some(babbage_output) = &tx_body.collateral_return {
        match babbage_output {
            TransactionOutput::Legacy(output) => {
                if let Some(datum_hash) = &output.datum_hash
                    && *hash == *datum_hash
                {
                    return Ok(());
                }
            }
            TransactionOutput::PostAlonzo(output) => {
                if let Some(DatumOption::Hash(datum_hash)) = &output.datum_option.as_deref()
                    && *hash == *datum_hash
                {
                    return Ok(());
                }
            }
        }
    }
    // Look for hash in reference input
    if let Some(reference_inputs) = &tx_body.reference_inputs {
        for reference_input in reference_inputs.iter() {
            match utxos
                .get(&MultiEraInput::from_alonzo_compatible(reference_input))
                .and_then(MultiEraOutput::as_conway)
            {
                Some(TransactionOutput::Legacy(output)) => {
                    if let Some(datum_hash) = &output.datum_hash
                        && *hash == *datum_hash
                    {
                        return Ok(());
                    }
                }
                Some(TransactionOutput::PostAlonzo(output)) => {
                    if let Some(DatumOption::Hash(datum_hash)) = &output.datum_option.as_deref()
                        && *hash == *datum_hash
                    {
                        return Ok(());
                    }
                }
                _ => (),
            }
        }
    }
    Err(PostAlonzo(UnneededDatum))
}

fn check_redeemers(
    plutus_v1_scripts: &[PolicyId],
    plutus_v2_scripts: &[PolicyId],
    plutus_v3_scripts: &[PolicyId],
    reference_scripts: &[PolicyId],
    tx_body: &TransactionBody,
    tx_wits: &WitnessSet,
    utxos: &UTxOs,
) -> ValidationResult {
    let redeemer_key: Vec<RedeemersKey> = match &tx_wits.redeemer {
        Some(redeemers) => match redeemers.clone().unwrap() {
            Redeemers::List(redeemers) => redeemers
                .iter()
                .map(|x| RedeemersKey {
                    tag: x.tag,
                    index: x.index,
                })
                .collect(),
            Redeemers::Map(redeemers) => redeemers
                .iter()
                .map(|x| RedeemersKey {
                    tag: x.0.tag,
                    index: x.0.index,
                })
                .collect(),
        },

        None => Vec::new(),
    };

    let plutus_scripts: Vec<RedeemersKey> = mk_plutus_script_redeemer_pointers(
        plutus_v1_scripts,
        plutus_v2_scripts,
        plutus_v3_scripts,
        reference_scripts,
        tx_body,
        utxos,
    )?;
    redeemer_key_coincide(&redeemer_key, &plutus_scripts)
}

// Lexicographical sorting for inputs.
fn sort_inputs(unsorted_inputs: &[TransactionInput]) -> Vec<TransactionInput> {
    let mut res: Vec<TransactionInput> = unsorted_inputs.to_owned();
    res.sort();
    res
}

// Sorting function for reward accounts (withdrawals).
fn sort_reward_accounts(a: &StakeAddress, b: &StakeAddress) -> Ordering {
    fn network_tag(network: Network) -> u8 {
        match network {
            Network::Testnet => 0,
            Network::Mainnet => 1,
            Network::Other(tag) => tag,
        }
    }

    if a.network() != b.network() {
        return network_tag(a.network()).cmp(&network_tag(b.network()));
    }

    match (a.payload(), b.payload()) {
        (StakePayload::Script(..), StakePayload::Stake(..)) => Ordering::Less,
        (StakePayload::Stake(..), StakePayload::Script(..)) => Ordering::Greater,
        (StakePayload::Script(hash_a), StakePayload::Script(hash_b)) => hash_a.cmp(hash_b),
        (StakePayload::Stake(hash_a), StakePayload::Stake(hash_b)) => hash_a.cmp(hash_b),
    }
}

fn mk_plutus_script_redeemer_pointers(
    plutus_v1_scripts: &[PolicyId],
    plutus_v2_scripts: &[PolicyId],
    plutus_v3_scripts: &[PolicyId],
    reference_scripts: &[PolicyId],
    tx_body: &TransactionBody,
    utxos: &UTxOs,
) -> Result<Vec<RedeemersKey>, ValidationError> {
    let mut res: Vec<RedeemersKey> = Vec::new();
    let sorted_inputs: &Vec<TransactionInput> = &sort_inputs(&tx_body.inputs);
    for (index, input) in sorted_inputs.iter().enumerate() {
        if let Some(script_hash) = get_script_hash_from_input(input, utxos) {
            // Only create redeemer pointer for Plutus scripts, not native scripts
            if is_phase_2_script(
                &script_hash,
                plutus_v1_scripts,
                plutus_v2_scripts,
                plutus_v3_scripts,
                reference_scripts,
            ) {
                res.push(RedeemersKey {
                    tag: pallas_primitives::conway::RedeemerTag::Spend,
                    index: index as u32,
                })
            }
        }
    }
    if let Some(mint) = &tx_body.mint {
        for (index, policy) in sort_policies(mint).iter().enumerate() {
            if is_phase_2_script(
                policy,
                plutus_v1_scripts,
                plutus_v2_scripts,
                plutus_v3_scripts,
                reference_scripts,
            ) {
                res.push(RedeemersKey {
                    tag: pallas_primitives::conway::RedeemerTag::Mint,
                    index: index as u32,
                })
            }
        }
    }
    if let Some(withdrawals) = &tx_body.withdrawals {
        let mut parsed: Vec<StakeAddress> = withdrawals
            .keys()
            .map(|bytes| match Address::from_bytes(bytes) {
                Ok(Address::Stake(addr)) => Ok(addr),
                _ => Err(PostAlonzo(InputDecoding)),
            })
            .collect::<Result<_, _>>()?;
        parsed.sort_by(sort_reward_accounts);
        for (index, stake_addr) in parsed.iter().enumerate() {
            if stake_addr.is_script() {
                let script_hash = stake_addr.payload().as_hash();
                if is_phase_2_script(
                    script_hash,
                    plutus_v1_scripts,
                    plutus_v2_scripts,
                    plutus_v3_scripts,
                    reference_scripts,
                ) {
                    res.push(RedeemersKey {
                        tag: pallas_primitives::conway::RedeemerTag::Reward,
                        index: index as u32,
                    })
                }
            }
        }
    }
    Ok(res)
}

// Lexicographical sorting for PolicyID's.
fn sort_policies(mint: &Mint) -> Vec<PolicyId> {
    let mut res: Vec<PolicyId> = mint.clone().keys().copied().collect();
    res.sort();
    res
}

fn is_phase_2_script(
    policy: &PolicyId,
    plutus_v1_scripts: &[PolicyId],
    plutus_v2_scripts: &[PolicyId],
    plutus_v3_scripts: &[PolicyId],
    reference_scripts: &[PolicyId],
) -> bool {
    plutus_v1_scripts
        .iter()
        .any(|v1_script| policy == v1_script)
        || plutus_v2_scripts
            .iter()
            .any(|v2_script| policy == v2_script)
        || plutus_v3_scripts
            .iter()
            .any(|v3_script| policy == v3_script)
        || reference_scripts
            .iter()
            .any(|ref_script| policy == ref_script)
}

fn redeemer_key_coincide(
    redeemers: &[RedeemersKey],
    plutus_scripts: &[RedeemersKey],
) -> ValidationResult {
    for redeemer_pointer in redeemers {
        if !plutus_scripts.iter().any(|x| x == redeemer_pointer) {
            return Err(PostAlonzo(UnneededRedeemer));
        }
    }
    for ps_redeemer_pointer in plutus_scripts {
        if !redeemers.iter().any(|x| x == ps_redeemer_pointer) {
            return Err(PostAlonzo(RedeemerMissing));
        }
    }
    Ok(())
}

// All required signers (needed by a Plutus script) have a corresponding match
// in the transaction witness set.
fn check_required_signers(
    required_signers: &Option<RequiredSigners>,
    vkey_wits: &Option<Vec<VKeyWitness>>,
    data_to_verify: &[u8],
) -> ValidationResult {
    if let Some(req_signers) = &required_signers {
        match &vkey_wits {
            Some(vkey_wits) => {
                for req_signer in req_signers {
                    find_and_check_req_signer(req_signer, vkey_wits, data_to_verify)?
                }
            }
            None => return Err(PostAlonzo(ReqSignerMissing)),
        }
    }
    Ok(())
}

// Try to find the verification key in the witnesses, and verify the signature.
fn find_and_check_req_signer(
    vkey_hash: &AddrKeyhash,
    vkey_wits: &[VKeyWitness],
    data_to_verify: &[u8],
) -> ValidationResult {
    for vkey_wit in vkey_wits {
        if pallas_crypto::hash::Hasher::<224>::hash(&vkey_wit.vkey.clone()) == *vkey_hash {
            if !verify_signature(vkey_wit, data_to_verify) {
                return Err(PostAlonzo(ReqSignerWrongSig));
            } else {
                return Ok(());
            }
        }
    }
    Err(PostAlonzo(ReqSignerMissing))
}

fn check_vkey_input_wits(
    mtx: &Tx,
    vkey_wits: &Option<Vec<VKeyWitness>>,
    utxos: &UTxOs,
) -> ValidationResult {
    let tx_body: &TransactionBody = &mtx.transaction_body;
    let vk_wits: &mut Vec<(bool, VKeyWitness)> =
        &mut mk_alonzo_vk_wits_check_list(vkey_wits, PostAlonzo(VKWitnessMissing))?;
    let tx_hash: &Vec<u8> = &Vec::from(mtx.transaction_body.original_hash().as_ref());
    let mut inputs_and_collaterals: Vec<TransactionInput> = Vec::new();
    inputs_and_collaterals.extend(tx_body.inputs.clone().to_vec());
    if let Some(collaterals) = &tx_body.collateral {
        inputs_and_collaterals.extend(collaterals.clone().to_vec())
    }
    for input in inputs_and_collaterals.iter() {
        match utxos.get(&MultiEraInput::from_alonzo_compatible(input)) {
            Some(multi_era_output) => {
                // Try to get address from Conway output first
                let address: Option<Bytes> = if let Some(conway_output) =
                    MultiEraOutput::as_conway(multi_era_output)
                {
                    match conway_output {
                        TransactionOutput::Legacy(output) => Some(output.address.clone()),
                        TransactionOutput::PostAlonzo(output) => Some(output.address.clone()),
                    }
                } else if let Some(alonzo_output) = multi_era_output.as_alonzo() {
                    // Alonzo, Mary, Allegra, Shelley
                    Some(alonzo_output.address.clone())
                } else if let Some(babbage_output) = multi_era_output.as_babbage() {
                    // Babbage
                    match babbage_output {
                        babbage::TransactionOutput::Legacy(output) => Some(output.address.clone()),
                        babbage::TransactionOutput::PostAlonzo(output) => {
                            Some(output.address.clone())
                        }
                    }
                } else {
                    // Byron outputs are handled separately below
                    None
                };

                if let Some(address) = address {
                    match get_payment_part(&address).ok_or(PostAlonzo(InputDecoding))? {
                        ShelleyPaymentPart::Key(payment_key_hash) => {
                            check_vk_wit(&payment_key_hash, vk_wits, tx_hash)?
                        }
                        ShelleyPaymentPart::Script(_) => {}
                    }
                } else {
                    return Err(PostAlonzo(InputDecoding));
                }
            }
            None => return Err(PostAlonzo(InputNotInUTxO)),
        }
    }
    check_remaining_vk_wits(vk_wits, tx_hash) // required for native scripts
}

fn check_vk_wit(
    payment_key_hash: &AddrKeyhash,
    wits: &mut [(bool, VKeyWitness)],
    data_to_verify: &[u8],
) -> ValidationResult {
    for (vkey_wit_covered, vkey_wit) in wits.iter_mut() {
        let vkey_hash = pallas_crypto::hash::Hasher::<224>::hash(&vkey_wit.vkey);
        if vkey_hash == *payment_key_hash {
            if !verify_signature(vkey_wit, data_to_verify) {
                return Err(PostAlonzo(VKWrongSignature));
            } else {
                *vkey_wit_covered = true;
                return Ok(());
            }
        }
    }
    Err(PostAlonzo(VKWitnessMissing))
}

fn check_remaining_vk_wits(
    wits: &mut [(bool, VKeyWitness)],
    data_to_verify: &[u8],
) -> ValidationResult {
    for (covered, vkey_wit) in wits {
        if !*covered && !verify_signature(vkey_wit, data_to_verify) {
            return Err(PostAlonzo(VKWrongSignature));
        }
    }
    Ok(())
}

fn check_languages(mtx: &Tx, utxos: &UTxOs, prot_pps: &ConwayProtParams) -> ValidationResult {
    let used_langs = tx_languages(mtx, utxos);
    let allowed_langs: Vec<Language> = allowed_tx_langs(mtx, utxos);
    let available_langs: Vec<Language> = available_langs(prot_pps);

    for tx_lang in used_langs.iter() {
        if !available_langs.contains(tx_lang) && !allowed_langs.contains(tx_lang) {
            return Err(PostAlonzo(UnsupportedPlutusLanguage));
        }
    }

    Ok(())
}

fn available_langs(prot_pps: &ConwayProtParams) -> Vec<Language> {
    let mut res: Vec<Language> = Vec::new();

    if prot_pps
        .cost_models_for_script_languages
        .plutus_v1
        .is_some()
    {
        res.push(Language::PlutusV1);
    }

    if prot_pps
        .cost_models_for_script_languages
        .plutus_v2
        .is_some()
    {
        res.push(Language::PlutusV2);
    }

    if prot_pps
        .cost_models_for_script_languages
        .plutus_v3
        .is_some()
    {
        res.push(Language::PlutusV3);
    }

    res
}

fn allowed_tx_langs(mtx: &Tx, utxos: &UTxOs) -> Vec<Language> {
    let all_outputs: Vec<&TransactionOutput> = compute_all_outputs(mtx, utxos);
    if any_byron_addresses(&all_outputs) {
        vec![]
    } else if any_datums_or_script_refs(&all_outputs)
        || any_reference_inputs(
            &mtx.transaction_body
                .reference_inputs
                .clone()
                .map(|x| x.to_vec()),
        )
    {
        vec![Language::PlutusV2, Language::PlutusV3]
    } else {
        vec![Language::PlutusV1, Language::PlutusV2, Language::PlutusV3]
    }
}

fn compute_all_outputs<'a>(mtx: &'a Tx, utxos: &'a UTxOs) -> Vec<&'a TransactionOutput<'a>> {
    let mut res: Vec<&TransactionOutput> = Vec::new();
    for input in mtx.transaction_body.inputs.iter() {
        if let Some(output) = utxos
            .get(&MultiEraInput::from_alonzo_compatible(input))
            .and_then(MultiEraOutput::as_conway)
        {
            res.push(output)
        }
    }
    if let Some(reference_inputs) = &mtx.transaction_body.reference_inputs {
        for ref_input in reference_inputs.iter() {
            if let Some(output) = utxos
                .get(&MultiEraInput::from_alonzo_compatible(ref_input))
                .and_then(MultiEraOutput::as_conway)
            {
                res.push(output)
            }
        }
    }
    for output in mtx.transaction_body.outputs.iter() {
        res.push(output)
    }
    res
}

fn any_byron_addresses(all_outputs: &[&TransactionOutput]) -> bool {
    for output in all_outputs.iter() {
        match output {
            TransactionOutput::Legacy(output) => {
                if is_byron_address(&output.address) {
                    return true;
                }
            }
            TransactionOutput::PostAlonzo(output) => {
                if is_byron_address(&output.address) {
                    return true;
                }
            }
        }
    }
    false
}

fn any_datums_or_script_refs(all_outputs: &[&TransactionOutput]) -> bool {
    for output in all_outputs.iter() {
        match output {
            TransactionOutput::Legacy(_) => (),
            TransactionOutput::PostAlonzo(output) => {
                if output.script_ref.is_some() {
                    return true;
                } else if let Some(DatumOption::Data(_)) = &output.datum_option.as_deref() {
                    return true;
                }
            }
        }
    }
    false
}

fn any_reference_inputs(reference_inputs: &Option<Vec<TransactionInput>>) -> bool {
    match reference_inputs {
        Some(reference_inputs) => !reference_inputs.is_empty(),
        None => false,
    }
}

/// Whether a reference input carries a Plutus script that the tx runs. The
/// ledger leaves other reference scripts out of the script integrity hash.
fn is_needed_plutus_reference_script(
    ref_input: &TransactionInput,
    tx_body: &TransactionBody,
    utxos: &UTxOs,
) -> bool {
    let Some(ScriptKind::Plutus(hash)) = get_script_kind_from_reference_input(ref_input, utxos)
    else {
        return false;
    };
    mk_plutus_script_redeemer_pointers(&[], &[], &[], &[hash], tx_body, utxos)
        .is_ok_and(|pointers| !pointers.is_empty())
}

fn tx_languages(mtx: &Tx, utxos: &UTxOs) -> Vec<Language> {
    let mut v1_scripts: bool = false;
    let mut v2_scripts: bool = false;
    let mut v3_scripts: bool = false;
    if let Some(v1_scripts_vec) = &mtx.transaction_witness_set.plutus_v1_script
        && !v1_scripts_vec.is_empty()
    {
        v1_scripts = true
    }
    if let Some(v2_scripts_vec) = &mtx.transaction_witness_set.plutus_v2_script
        && !v2_scripts_vec.is_empty()
    {
        v2_scripts = true;
    }
    if let Some(v3_scripts_vec) = &mtx.transaction_witness_set.plutus_v3_script
        && !v3_scripts_vec.is_empty()
    {
        v3_scripts = true;
    }
    if let Some(reference_inputs) = &mtx.transaction_body.reference_inputs {
        for ref_input in reference_inputs.iter() {
            if let Some(script_ref) = get_script_ref_from_reference_input(ref_input, utxos)
                && is_needed_plutus_reference_script(ref_input, &mtx.transaction_body, utxos)
            {
                match script_ref {
                    ScriptRef::PlutusV1Script(_) => v1_scripts = true,
                    ScriptRef::PlutusV2Script(_) => v2_scripts = true,
                    ScriptRef::PlutusV3Script(_) => v3_scripts = true,
                    _ => (),
                }
            }
        }
    }
    let mut langs = vec![];
    if v1_scripts {
        langs.push(Language::PlutusV1);
    }
    if v2_scripts {
        langs.push(Language::PlutusV2);
    }
    if v3_scripts {
        langs.push(Language::PlutusV3);
    }
    langs
}

// The metadata of the transaction is valid.
fn check_auxiliary_data(tx_body: &TransactionBody, mtx: &Tx) -> ValidationResult {
    match (&tx_body.auxiliary_data_hash, aux_data_from_conway_tx(mtx)) {
        (Some(metadata_hash), Some(metadata)) => {
            if metadata_hash.as_slice()
                == pallas_crypto::hash::Hasher::<256>::hash(metadata).as_ref()
            {
                Ok(())
            } else {
                Err(PostAlonzo(MetadataHash))
            }
        }
        (None, None) => Ok(()),
        _ => Err(PostAlonzo(MetadataHash)),
    }
}

fn check_script_data_hash(
    tx_body: &TransactionBody,
    mtx: &Tx,
    utxos: &UTxOs,
    prot_pps: &ConwayProtParams,
) -> ValidationResult {
    let tx_languages = tx_languages(mtx, utxos);

    let Some(provided) = tx_body.script_data_hash else {
        if tx_languages.is_empty() {
            return Ok(());
        } else {
            return Err(PostAlonzo(ScriptIntegrityHash));
        }
    };

    let Some(language_views) = cost_model_for_tx(&tx_languages, prot_pps) else {
        return Err(PostAlonzo(ScriptIntegrityHash));
    };

    let expected = pallas_primitives::conway::ScriptData::build_for(
        &mtx.transaction_witness_set,
        &Some(language_views),
    )
    .ok_or(PostAlonzo(ScriptIntegrityHash))?
    .hash();

    if provided != expected {
        return Err(PostAlonzo(ScriptIntegrityHash));
    }

    Ok(())
}

fn cost_model_for_tx(
    tx_languages: &[Language],
    prot_pps: &ConwayProtParams,
) -> Option<LanguageViews> {
    let cost_models = &prot_pps.cost_models_for_script_languages;
    let mut map = std::collections::BTreeMap::new();
    for lang in tx_languages {
        let costs = match lang {
            Language::PlutusV1 => cost_models.plutus_v1.clone()?,
            Language::PlutusV2 => cost_models.plutus_v2.clone()?,
            Language::PlutusV3 => cost_models.plutus_v3.clone()?,
        };
        map.insert(lang.clone() as u8, costs);
    }
    Some(LanguageViews(map))
}

#[cfg(test)]
mod tests {
    use super::*;
    use pallas_codec::minicbor;
    use pallas_codec::utils::{CborWrap, Set};
    use pallas_primitives::alonzo::NativeScript;
    use std::collections::HashMap;

    fn ref_input(byte: u8, index: u64) -> TransactionInput {
        TransactionInput {
            transaction_id: Hash::from([byte; 32]),
            index,
        }
    }

    fn ref_output(script_ref: ScriptRef) -> Vec<u8> {
        let output = pallas_primitives::conway::PostAlonzoTransactionOutput {
            address: Bytes::from(vec![0x61; 29]),
            value: Value::Coin(2_000_000),
            datum_option: None,
            script_ref: Some(CborWrap(script_ref)),
        };
        let mut buf = Vec::new();
        minicbor::encode(&output, &mut buf).expect("output encodes");
        buf
    }

    fn decode_output(bytes: &[u8]) -> TransactionOutput<'_> {
        minicbor::decode(bytes).expect("output decodes")
    }

    // A native script reached only through a reference input must stay out
    // of the Plutus-only list (no redeemer pointer for it) while remaining
    // in the full list answered by `get_reference_script_hashes`.
    #[test]
    fn plutus_reference_scripts_skip_native() {
        let native_script = NativeScript::ScriptPubkey(AddrKeyhash::from([0x11; 28]));
        let mut native_bytes = Vec::new();
        minicbor::encode(&native_script, &mut native_bytes).expect("native encodes");
        let native_ref: ScriptRef =
            ScriptRef::NativeScript(minicbor::decode(&native_bytes).expect("native decodes"));

        let plutus_script = PlutusScript::<1>(Bytes::from(vec![0x01, 0x02]));
        let plutus_ref = ScriptRef::PlutusV1Script(plutus_script.clone());

        let native_out_bytes = ref_output(native_ref);
        let plutus_out_bytes = ref_output(plutus_ref);
        let native_out = decode_output(&native_out_bytes);
        let plutus_out = decode_output(&plutus_out_bytes);

        let native_input = ref_input(0xAA, 0);
        let plutus_input = ref_input(0xBB, 0);

        let mut utxos: UTxOs = HashMap::new();
        utxos.insert(
            MultiEraInput::from_alonzo_compatible(&native_input),
            MultiEraOutput::from_conway(&native_out),
        );
        utxos.insert(
            MultiEraInput::from_alonzo_compatible(&plutus_input),
            MultiEraOutput::from_conway(&plutus_out),
        );

        let body = TransactionBody {
            inputs: Set::from(vec![]),
            outputs: vec![],
            fee: 0,
            ttl: None,
            certificates: None,
            withdrawals: None,
            auxiliary_data_hash: None,
            validity_interval_start: None,
            mint: None,
            script_data_hash: None,
            collateral: None,
            required_signers: None,
            network_id: None,
            collateral_return: None,
            total_collateral: None,
            reference_inputs: Some(
                NonEmptySet::try_from(vec![native_input.clone(), plutus_input.clone()])
                    .expect("non-empty"),
            ),
            voting_procedures: None,
            proposal_procedures: None,
            treasury_value: None,
            donation: None,
        };

        let expected_plutus = compute_plutus_v1_script_hash(&plutus_script);
        assert_eq!(
            get_plutus_reference_script_hashes(&body, &utxos),
            vec![expected_plutus],
            "only the Plutus reference script is listed",
        );

        let expected_native = compute_native_script_hash(&native_script);
        assert_eq!(
            get_reference_script_hashes(&body, &utxos),
            vec![expected_native, expected_plutus],
            "the full list keeps both, in reference-input order",
        );
    }

    /// The key of the native reference script on output 1 of mainnet
    /// transaction `f3bc29c3787014b772be3ede9b0d04683f616f90f2d9bb4f56c28a0489b43eee`.
    const MAINNET_KEY: &str = "40e3e9c3dcde34a83552f8ef5adc959553603b462eae174fa66d7514";

    fn reference_script_hash(script_ref: ScriptRef) -> Option<String> {
        let output = TransactionOutput::PostAlonzo(KeepRaw::from(
            pallas_primitives::conway::PostAlonzoTransactionOutput {
                address: Bytes::from(vec![0x61; 29]),
                value: Value::Coin(2_000_000),
                datum_option: None,
                script_ref: Some(CborWrap(script_ref)),
            },
        ));
        let input = ref_input(0xAA, 0);
        let mut utxos: UTxOs = HashMap::new();
        utxos.insert(
            MultiEraInput::from_alonzo_compatible(&input),
            MultiEraOutput::from_conway(&output),
        );

        get_script_hash_from_reference_input(&input, &utxos).map(|hash| hash.to_string())
    }

    #[test]
    fn a_read_native_reference_script_hashes_the_bytes_it_arrived_in() {
        let bytes = hex::decode(format!("820082019f8200581c{MAINNET_KEY}ff")).unwrap();
        let script: ScriptRef = minicbor::decode(&bytes).unwrap();

        assert_eq!(
            reference_script_hash(script).as_deref(),
            Some("bffefcf34609c056e83ded08b486018c92e3737d9e6694d1d5e6b236")
        );
    }

    #[test]
    fn a_built_native_reference_script_hashes_its_encoding() {
        let script = NativeScript::ScriptAll(vec![NativeScript::ScriptPubkey(
            MAINNET_KEY.parse().unwrap(),
        )]);

        assert_eq!(
            reference_script_hash(ScriptRef::NativeScript(script.into())).as_deref(),
            Some("f4d124eaaac12b8958bf62a02a8813d9ea4b87bf94aef009240ecd5f"),
            "the hash mainnet keys that script by"
        );
    }

    #[test]
    fn reference_scripts_in_babbage_outputs_are_found() {
        use pallas_primitives::babbage;
        use pallas_traverse::{ComputeHash, Era};

        let script = PlutusScript::<2>(Bytes::from(vec![0x01, 0x02]));
        let output = babbage::PostAlonzoTransactionOutput {
            address: Bytes::from(vec![0x61; 29]),
            value: pallas_primitives::alonzo::Value::Coin(2_000_000),
            datum_option: None,
            script_ref: Some(CborWrap(babbage::ScriptRef::PlutusV2Script(script.clone()))),
        };
        let output = minicbor::to_vec(&output).expect("output encodes");
        let input = ref_input(0xAA, 0);
        let mut utxos: UTxOs = HashMap::new();
        utxos.insert(
            MultiEraInput::from_alonzo_compatible(&input),
            MultiEraOutput::decode(Era::Babbage, &output).expect("output decodes"),
        );

        let tx = hex::decode(include_str!("../../../test_data/conway3.tx").trim()).unwrap();
        let mut mtx: Tx = minicbor::decode(&tx).expect("tx decodes");
        let expected = script.compute_hash();
        let mut body = (*mtx.transaction_body).clone();
        body.reference_inputs =
            Some(NonEmptySet::try_from(vec![input.clone()]).expect("non-empty"));
        body.mint = None;
        mtx.transaction_body = KeepRaw::from(body.clone());

        assert_eq!(
            get_reference_script_hashes(&mtx.transaction_body, &utxos),
            vec![expected]
        );
        assert_eq!(
            get_plutus_reference_script_hashes(&mtx.transaction_body, &utxos),
            vec![expected]
        );
        assert!(
            tx_languages(&mtx, &utxos).is_empty(),
            "nothing in the tx runs the script"
        );

        let minted = [(Bytes::from(vec![0x01]), 1.try_into().unwrap())];
        body.mint = Some([(expected, minted.into())].into());
        mtx.transaction_body = KeepRaw::from(body);
        assert!(tx_languages(&mtx, &utxos) == vec![Language::PlutusV2]);
    }
}
