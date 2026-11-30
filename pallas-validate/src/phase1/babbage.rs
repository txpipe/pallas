//! Utilities required for Babbage-era transaction validation.

use crate::utils::{
    BabbageProtParams,
    PostAlonzoError::*,
    UTxOs,
    ValidationError::{self, *},
    ValidationResult, add_minted_value, add_values, aux_data_from_babbage_tx,
    compute_native_script_hash, compute_plutus_v1_script_hash, compute_plutus_v2_script_hash,
    empty_value, eval_native_script, get_babbage_tx_size, get_lovelace_from_alonzo_val,
    get_payment_part, get_shelley_address, get_val_size_in_words, is_byron_address,
    lovelace_diff_or_fail, mk_alonzo_vk_wits_check_list, sort_reward_accounts, values_are_equal,
    verify_signature,
};
use pallas_addresses::{
    Address, ScriptHash, ShelleyAddress, ShelleyPaymentPart, StakeAddress, StakePayload,
};
use pallas_codec::{
    minicbor::{Encoder, encode},
    utils::{Bytes, KeepRaw},
};
use pallas_primitives::{
    AddrKeyhash, Hash, PlutusData, PlutusScript, PolicyId, StakeCredential, TransactionInput,
    alonzo::{NativeScript, RedeemerPointer, RedeemerTag},
    babbage::{
        Certificate, DatumOption, Language, Mint, Redeemer, RequiredSigners, ScriptRef,
        TransactionBody, TransactionOutput, Tx, VKeyWitness, Value, WitnessSet,
    },
};
use pallas_traverse::{MultiEraInput, MultiEraOutput, OriginalHash};
use std::ops::Deref;

pub fn validate_babbage_tx(
    mtx: &Tx,
    utxos: &UTxOs,
    prot_pps: &BabbageProtParams,
    block_slot: &u64,
    network_magic: &u32,
    network_id: &u8,
) -> ValidationResult {
    let tx_body: &TransactionBody = &mtx.transaction_body.clone();
    let size: u32 = get_babbage_tx_size(mtx).ok_or(PostAlonzo(UnknownTxSize))?;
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
    check_languages(mtx, utxos, network_magic, network_id, block_slot)?;
    check_auxiliary_data(tx_body, mtx)?;
    check_script_data_hash(tx_body, mtx, utxos, network_magic, network_id, block_slot)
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
    prot_pps: &BabbageProtParams,
) -> ValidationResult {
    check_min_fee(tx_body, size, prot_pps)?;
    if needs_phase_2_checks(mtx) {
        check_collaterals(tx_body, utxos, prot_pps)?
    }
    Ok(())
}

// The fee paid by the transaction should be greater than or equal to the
// minimum fee.
fn check_min_fee(
    tx_body: &TransactionBody,
    size: &u32,
    prot_pps: &BabbageProtParams,
) -> ValidationResult {
    if tx_body.fee < (prot_pps.minfee_b + prot_pps.minfee_a * size) as u64 {
        return Err(PostAlonzo(FeeBelowMin));
    }
    Ok(())
}

/// Whether the collateral and execution-unit checks apply: the tx carries
/// Plutus scripts in its witness set, or has redeemers.
///
/// The ledger checks collateral whenever a tx has redeemers
/// (`babbageFeesOK`), which also covers a tx whose Plutus scripts all come
/// from reference inputs, and so are not in its witness set.
fn needs_phase_2_checks(mtx: &Tx) -> bool {
    let has_redeemers = mtx
        .transaction_witness_set
        .redeemer
        .as_ref()
        .is_some_and(|redeemers| !redeemers.is_empty());
    presence_of_plutus_scripts(mtx) || has_redeemers
}

fn presence_of_plutus_scripts(mtx: &Tx) -> bool {
    let minted_witness_set: &WitnessSet = &mtx.transaction_witness_set;
    let plutus_v1_scripts: &[PlutusScript<1>] = &minted_witness_set
        .plutus_v1_script
        .clone()
        .unwrap_or_default();
    let plutus_v2_scripts: &[PlutusScript<2>] = &minted_witness_set
        .plutus_v2_script
        .clone()
        .unwrap_or_default();
    !plutus_v1_scripts.is_empty() || !plutus_v2_scripts.is_empty()
}

fn check_collaterals(
    tx_body: &TransactionBody,
    utxos: &UTxOs,
    prot_pps: &BabbageProtParams,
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
    prot_pps: &BabbageProtParams,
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
                if let Some(babbage_output) = MultiEraOutput::as_babbage(multi_era_output) {
                    let address: &Bytes = match babbage_output {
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
    prot_pps: &BabbageProtParams,
) -> ValidationResult {
    match &tx_body.collateral {
        Some(collaterals) => {
            let mut coll_input: Value = empty_value();
            for collateral in collaterals {
                match utxos.get(&MultiEraInput::from_alonzo_compatible(collateral)) {
                    Some(multi_era_output) => {
                        coll_input = add_values(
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
            let coll_return: Value = match &tx_body.collateral_return.as_deref() {
                Some(TransactionOutput::Legacy(output)) => output.amount.clone(),
                Some(TransactionOutput::PostAlonzo(output)) => output.value.clone(),
                None => Value::Coin(0),
            };
            // The balance between collateral inputs and output contains only lovelace.
            let paid_collateral: u64 = lovelace_diff_or_fail(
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
    match multi_era_output {
        MultiEraOutput::Byron(output) => Value::Coin(output.amount),
        MultiEraOutput::AlonzoCompatible(output, _) => output.amount.clone(),
        babbage_output => match babbage_output.as_babbage() {
            Some(TransactionOutput::Legacy(output)) => output.amount.clone(),
            Some(TransactionOutput::PostAlonzo(output)) => output.value.clone(),
            None => unimplemented!(), /* If this is the case, then it must be that non-exhaustive
                                       * type MultiEraOutput was extended with another variant */
        },
    }
}

// The preservation of value property holds.
fn check_preservation_of_value(tx_body: &TransactionBody, utxos: &UTxOs) -> ValidationResult {
    let mut input: Value = get_consumed(tx_body, utxos)?;
    let produced: Value = get_produced(tx_body)?;
    let output: Value = add_values(
        &produced,
        &Value::Coin(tx_body.fee),
        &PostAlonzo(NegativeValue),
    )?;
    if let Some(m) = &tx_body.mint {
        input = add_minted_value(&input, m, &PostAlonzo(NegativeValue))?;
    }
    if !values_are_equal(&input, &output) {
        return Err(PostAlonzo(PreservationOfValue));
    }
    Ok(())
}

fn get_consumed(tx_body: &TransactionBody, utxos: &UTxOs) -> Result<Value, ValidationError> {
    let mut res: Value = empty_value();
    for input in tx_body.inputs.iter() {
        let multi_era_output: &MultiEraOutput = utxos
            .get(&MultiEraInput::from_alonzo_compatible(input))
            .ok_or(PostAlonzo(InputNotInUTxO))?;
        let val: Value = val_from_multi_era_output(multi_era_output);
        res = add_values(&res, &val, &PostAlonzo(NegativeValue))?;
    }
    Ok(res)
}

fn get_produced(tx_body: &TransactionBody) -> Result<Value, ValidationError> {
    let mut res: Value = empty_value();
    for output in tx_body.outputs.iter() {
        match output.deref() {
            TransactionOutput::Legacy(output) => {
                res = add_values(&res, &output.amount, &PostAlonzo(NegativeValue))?
            }
            TransactionOutput::PostAlonzo(output) => {
                res = add_values(&res, &output.value, &PostAlonzo(NegativeValue))?
            }
        }
    }
    Ok(res)
}

fn check_min_lovelace(tx_body: &TransactionBody, prot_pps: &BabbageProtParams) -> ValidationResult {
    for output in tx_body.outputs.iter() {
        let val: &Value = match output.deref() {
            TransactionOutput::Legacy(output) => &output.amount,
            TransactionOutput::PostAlonzo(output) => &output.value,
        };
        if get_lovelace_from_alonzo_val(val) < compute_min_lovelace(val, prot_pps) {
            return Err(PostAlonzo(MinLovelaceUnreached));
        }
    }
    Ok(())
}

fn compute_min_lovelace(val: &Value, prot_pps: &BabbageProtParams) -> u64 {
    prot_pps.ada_per_utxo_byte * (get_val_size_in_words(val) + 160)
}

// The size of the value in each of the outputs should not be greater than the
// maximum allowed.
fn check_output_val_size(
    tx_body: &TransactionBody,
    prot_pps: &BabbageProtParams,
) -> ValidationResult {
    for output in tx_body.outputs.iter() {
        let val: &Value = match output.deref() {
            TransactionOutput::Legacy(output) => &output.amount,
            TransactionOutput::PostAlonzo(output) => &output.value,
        };
        if get_val_size_in_words(val) > prot_pps.max_value_size as u64 {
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
        let addr_bytes: &Bytes = match output.deref() {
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

fn check_tx_size(size: &u32, prot_pps: &BabbageProtParams) -> ValidationResult {
    if *size > prot_pps.max_transaction_size {
        return Err(PostAlonzo(MaxTxSizeExceeded));
    }
    Ok(())
}

fn check_tx_ex_units(mtx: &Tx, prot_pps: &BabbageProtParams) -> ValidationResult {
    let tx_wits: &WitnessSet = &mtx.transaction_witness_set;
    if needs_phase_2_checks(mtx) {
        match &tx_wits.redeemer {
            Some(redeemers_vec) => {
                let mut steps: u64 = 0;
                let mut mem: u64 = 0;
                for Redeemer { ex_units, .. } in redeemers_vec {
                    mem += ex_units.mem;
                    steps += ex_units.steps;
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

            let ref_scripts = tx_body
                .reference_inputs
                .iter()
                .flatten()
                .filter_map(|x| get_script_hash_from_reference_input(x, utxos));

            let all_scripts_wits: Vec<_> = native_script_wits
                .chain(v1_scripts_wits)
                .chain(v2_scripts_wits)
                .chain(ref_scripts)
                .collect();

            dbg!(&all_scripts_wits);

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
    let tx_hash: &Vec<u8> = &Vec::from(mtx.transaction_body.original_hash().as_ref());
    let tx_body: &TransactionBody = &mtx.transaction_body;
    let tx_wits: &WitnessSet = &mtx.transaction_witness_set;
    let vkey_wits: &Option<Vec<VKeyWitness>> = &tx_wits.vkeywitness;
    check_script_witnesses(tx_body, tx_wits, utxos)?;
    check_required_signers(&tx_body.required_signers, vkey_wits, tx_hash)?;
    check_vkey_input_wits(mtx, &tx_wits.vkeywitness, utxos)
}

// The script half of the witness-set checks: every needed script is present,
// datums match, and redeemers match the phase-2 scripts that need them.
fn check_script_witnesses(
    tx_body: &TransactionBody,
    tx_wits: &WitnessSet,
    utxos: &UTxOs,
) -> ValidationResult {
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
        &reference_scripts,
    )?;
    check_native_scripts(tx_body, tx_wits, utxos)?;
    check_datums(tx_body, utxos, &tx_wits.plutus_data)?;
    // Redeemer pointers are only built for phase-2 scripts, so the Plutus-only
    // view of the reference inputs is what `check_redeemers` needs.
    let plutus_reference_scripts: Vec<PolicyId> =
        get_plutus_reference_script_hashes(tx_body, utxos);
    check_redeemers(
        &plutus_v1_scripts,
        &plutus_v2_scripts,
        &plutus_reference_scripts,
        tx_body,
        tx_wits,
        utxos,
    )
}

// Each minting policy, script hash in a script input address, and script
// credential in a withdrawal or certificate can be matched to a script in the
// transaction witness set, except when it can be found in a reference input
fn check_needed_scripts(
    tx_body: &TransactionBody,
    utxos: &UTxOs,
    native_scripts: &[PolicyId],
    plutus_v1_scripts: &[PolicyId],
    plutus_v2_scripts: &[PolicyId],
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
    check_input_scripts(
        tx_body,
        &mut filtered_native_scripts,
        &mut filtered_plutus_v1_scripts,
        &mut filtered_plutus_v2_scripts,
        reference_scripts,
        utxos,
    )?;
    check_minting_policies(
        tx_body,
        &mut filtered_native_scripts,
        &mut filtered_plutus_v1_scripts,
        &mut filtered_plutus_v2_scripts,
        reference_scripts,
    )?;
    check_withdrawal_and_certificate_scripts(
        tx_body,
        &mut filtered_native_scripts,
        &mut filtered_plutus_v1_scripts,
        &mut filtered_plutus_v2_scripts,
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
    Ok(())
}

/// The reference-script hashes a tx supplies, in reference-input order.
///
/// Native and Plutus scripts alike: this list answers "is this script available
/// to the tx", and a native script reached through a reference input is.
fn get_reference_script_hashes(tx_body: &TransactionBody, utxos: &UTxOs) -> Vec<PolicyId> {
    tx_body
        .reference_inputs
        .iter()
        .flatten()
        .filter_map(|input| get_script_hash_from_reference_input(input, utxos))
        .collect()
}

/// The Plutus reference-script hashes a tx supplies, in reference-input order.
///
/// Native reference scripts are skipped: `is_phase_2_script` matches on hash
/// alone, so a native script in this list would be read as a phase-2 script
/// and get a redeemer pointer it has no redeemer for.
fn get_plutus_reference_script_hashes(tx_body: &TransactionBody, utxos: &UTxOs) -> Vec<PolicyId> {
    tx_body
        .reference_inputs
        .iter()
        .flatten()
        .filter_map(
            |input| match get_script_from_reference_input(input, utxos)? {
                (ScriptKind::Plutus, script_hash) => Some(script_hash),
                (ScriptKind::Native(_), _) => None,
            },
        )
        .collect()
}

fn check_input_scripts(
    tx_body: &TransactionBody,
    native_scripts: &mut [(bool, PolicyId)],
    plutus_v1_scripts: &mut [(bool, PolicyId)],
    plutus_v2_scripts: &mut [(bool, PolicyId)],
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
    }
    for (covered, hash) in needed_input_scripts {
        if !covered && !reference_scripts.contains(&hash) {
            return Err(PostAlonzo(ScriptWitnessMissing));
        }
    }
    Ok(())
}

// Each native script the transaction needs, whether it comes in the witness
// set or by reference input, holds against the vkey witnesses and the validity
// interval. Native scripts are settled here in phase 1: they take no redeemer.
//
// A native script that is not needed is not evaluated. The witness set cannot
// hold one (`check_needed_scripts` rejects it as unneeded), but a reference
// input can carry any script without the transaction using it.
fn check_native_scripts(
    tx_body: &TransactionBody,
    tx_wits: &WitnessSet,
    utxos: &UTxOs,
) -> ValidationResult {
    let needed: Vec<ScriptHash> = get_needed_script_hashes(tx_body, utxos)?;
    let vkey_wits: &[VKeyWitness] = tx_wits.vkeywitness.as_deref().unwrap_or_default();
    let witness_scripts = tx_wits
        .native_script
        .iter()
        .flatten()
        .map(|script| (compute_native_script_hash(script), script.deref()));
    let reference_scripts = tx_body
        .reference_inputs
        .iter()
        .flatten()
        .filter_map(
            |input| match get_script_from_reference_input(input, utxos)? {
                (ScriptKind::Native(script), script_hash) => Some((script_hash, script)),
                (ScriptKind::Plutus, _) => None,
            },
        );
    for (script_hash, script) in witness_scripts.chain(reference_scripts) {
        if needed.contains(&script_hash)
            && !eval_native_script(
                vkey_wits,
                script,
                &tx_body.validity_interval_start,
                &tx_body.ttl,
            )
        {
            return Err(PostAlonzo(ScriptDenial));
        }
    }
    Ok(())
}

// Each script credential a withdrawal or certificate is authorized by must be
// provided, by the witness set or a reference input. Witness-set scripts that
// match are marked as used, so they are not reported as unneeded.
fn check_withdrawal_and_certificate_scripts(
    tx_body: &TransactionBody,
    native_scripts: &mut [(bool, PolicyId)],
    plutus_v1_scripts: &mut [(bool, PolicyId)],
    plutus_v2_scripts: &mut [(bool, PolicyId)],
    reference_scripts: &[PolicyId],
) -> ValidationResult {
    let needed: Vec<ScriptHash> = get_withdrawal_script_hashes(tx_body)?
        .into_iter()
        .chain(get_certificate_script_hashes(tx_body))
        .flatten()
        .collect();
    for hash in needed {
        let mut covered = reference_scripts.contains(&hash);
        for (script_covered, script_hash) in native_scripts
            .iter_mut()
            .chain(plutus_v1_scripts.iter_mut())
            .chain(plutus_v2_scripts.iter_mut())
        {
            if *script_hash == hash {
                covered = true;
                *script_covered = true;
            }
        }
        if !covered {
            return Err(PostAlonzo(ScriptWitnessMissing));
        }
    }
    Ok(())
}

// The script hashes the transaction must satisfy: those locking its spent
// inputs, its minting policies, and the script credentials its withdrawals and
// certificates are authorized by.
fn get_needed_script_hashes(
    tx_body: &TransactionBody,
    utxos: &UTxOs,
) -> Result<Vec<ScriptHash>, ValidationError> {
    let input_scripts = tx_body
        .inputs
        .iter()
        .filter_map(|input| get_script_hash_from_input(input, utxos));
    let minting_policies = tx_body.mint.iter().flat_map(|mint| mint.keys().copied());
    let credential_scripts = get_withdrawal_script_hashes(tx_body)?
        .into_iter()
        .chain(get_certificate_script_hashes(tx_body))
        .flatten();
    Ok(input_scripts
        .chain(minting_policies)
        .chain(credential_scripts)
        .collect())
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
        .and_then(MultiEraOutput::as_babbage)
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

fn get_script_hash_from_reference_input(
    ref_input: &TransactionInput,
    utxos: &UTxOs,
) -> Option<PolicyId> {
    get_script_from_reference_input(ref_input, utxos).map(|(_, script_hash)| script_hash)
}

/// Whether a reference script is evaluated in phase 1 (native) or phase 2
/// (Plutus).
///
/// The kind has to travel with the hash because `is_phase_2_script` matches on
/// hash alone, and a native and a Plutus script are otherwise
/// indistinguishable once hashed into the same list. A native script also
/// carries the script itself, which phase 1 has to evaluate.
enum ScriptKind<'u> {
    Native(&'u NativeScript),
    Plutus,
}

/// The kind and hash of the script a reference input carries, if any.
fn get_script_from_reference_input<'u>(
    ref_input: &'u TransactionInput,
    utxos: &'u UTxOs,
) -> Option<(ScriptKind<'u>, PolicyId)> {
    match utxos
        .get(&MultiEraInput::from_alonzo_compatible(ref_input))
        .and_then(MultiEraOutput::as_babbage)
    {
        Some(TransactionOutput::PostAlonzo(output)) => {
            let script_ref_cborwrap = output.script_ref.as_ref()?;
            // A script hash is Blake2b-224 over the language tag followed by the
            // script's CBOR content.
            let (kind, tag, content): (ScriptKind, u8, &[u8]) = match &script_ref_cborwrap.0 {
                ScriptRef::NativeScript(native_script) => (
                    ScriptKind::Native(native_script),
                    0,
                    native_script.raw_cbor(),
                ),
                ScriptRef::PlutusV1Script(plutus_v1_script) => {
                    (ScriptKind::Plutus, 1, plutus_v1_script.as_ref())
                }
                ScriptRef::PlutusV2Script(plutus_v2_script) => {
                    (ScriptKind::Plutus, 2, plutus_v2_script.as_ref())
                }
            };
            let mut val_to_hash: Vec<u8> = vec![tag];
            val_to_hash.extend_from_slice(content);
            Some((kind, pallas_crypto::hash::Hasher::<224>::hash(&val_to_hash)))
        }
        _ => None,
    }
}

fn check_minting_policies(
    tx_body: &TransactionBody,
    native_scripts: &mut [(bool, PolicyId)],
    plutus_v1_scripts: &mut [(bool, PolicyId)],
    plutus_v2_scripts: &mut [(bool, PolicyId)],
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
    option_plutus_data: &Option<Vec<KeepRaw<PlutusData>>>,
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
        match utxos
            .get(&MultiEraInput::from_alonzo_compatible(input))
            .and_then(MultiEraOutput::as_babbage)
        {
            Some(output) => {
                if let Some(datum_hash) = get_datum_hash(output) {
                    find_plutus_datum_in_witness_set(&datum_hash, plutus_data_hash)?
                }
            }
            None => return Err(PostAlonzo(InputNotInUTxO)),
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
        match babbage_output.deref() {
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
                .and_then(MultiEraOutput::as_babbage)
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
    reference_scripts: &[PolicyId],
    tx_body: &TransactionBody,
    tx_wits: &WitnessSet,
    utxos: &UTxOs,
) -> ValidationResult {
    let redeemer_pointers: Vec<RedeemerPointer> = match &tx_wits.redeemer {
        Some(redeemers) => redeemers
            .iter()
            .map(|x| RedeemerPointer {
                tag: x.tag,
                index: x.index,
            })
            .collect(),
        None => Vec::new(),
    };
    let plutus_scripts: Vec<RedeemerPointer> = mk_plutus_script_redeemer_pointers(
        plutus_v1_scripts,
        plutus_v2_scripts,
        reference_scripts,
        tx_body,
        utxos,
    )?;
    redeemer_pointers_coincide(&redeemer_pointers, &plutus_scripts)
}

// Lexicographical sorting for inputs.
fn sort_inputs(unsorted_inputs: &[TransactionInput]) -> Vec<TransactionInput> {
    let mut res: Vec<TransactionInput> = unsorted_inputs.to_owned();
    res.sort();
    res
}

fn mk_plutus_script_redeemer_pointers(
    plutus_v1_scripts: &[PolicyId],
    plutus_v2_scripts: &[PolicyId],
    reference_scripts: &[PolicyId],
    tx_body: &TransactionBody,
    utxos: &UTxOs,
) -> Result<Vec<RedeemerPointer>, ValidationError> {
    let mut res: Vec<RedeemerPointer> = Vec::new();
    let sorted_inputs: &Vec<TransactionInput> = &sort_inputs(&tx_body.inputs);
    for (index, input) in sorted_inputs.iter().enumerate() {
        if let Some(script_hash) = get_script_hash_from_input(input, utxos) {
            // Only a Plutus-locked input takes a redeemer; a native-script
            // input is settled in phase 1 and has none.
            if is_phase_2_script(
                &script_hash,
                plutus_v1_scripts,
                plutus_v2_scripts,
                reference_scripts,
            ) {
                res.push(RedeemerPointer {
                    tag: RedeemerTag::Spend,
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
                reference_scripts,
            ) {
                res.push(RedeemerPointer {
                    tag: RedeemerTag::Mint,
                    index: index as u32,
                })
            }
        }
    }
    // Withdrawal keys are unique, so a withdrawal's index is its position.
    let withdrawals = get_withdrawal_script_hashes(tx_body)?
        .into_iter()
        .enumerate();
    let certificates = certificate_redeemer_indexes(tx_body)
        .into_iter()
        .zip(get_certificate_script_hashes(tx_body));
    let purposes = withdrawals
        .map(|entry| (RedeemerTag::Reward, entry))
        .chain(certificates.map(|entry| (RedeemerTag::Cert, entry)));
    for (tag, (index, script_hash)) in purposes {
        if let Some(script_hash) = script_hash
            && is_phase_2_script(
                &script_hash,
                plutus_v1_scripts,
                plutus_v2_scripts,
                reference_scripts,
            )
        {
            res.push(RedeemerPointer {
                tag,
                index: index as u32,
            })
        }
    }
    Ok(res)
}

/// The `Cert` redeemer index of each certificate, in certificate order.
///
/// The ledger finds a certificate's index by searching the certificate list
/// for the first equal certificate (`indexOf` over a `StrictSeq`), and Babbage
/// allows a certificate to repeat. A repeated certificate therefore shares the
/// index of its first occurrence, while distinct certificates keep their own
/// positions.
fn certificate_redeemer_indexes(tx_body: &TransactionBody) -> Vec<usize> {
    let certificates: &[Certificate] = tx_body.certificates.as_deref().unwrap_or_default();
    certificates
        .iter()
        .enumerate()
        .map(|(position, certificate)| {
            certificates
                .iter()
                .position(|earlier| earlier == certificate)
                .unwrap_or(position)
        })
        .collect()
}

/// The script credential behind each withdrawal, in the order `Reward`
/// redeemer indexes count in, or `None` for a key credential.
///
/// That order is the ledger's order of reward accounts (`sort_reward_accounts`),
/// not the order of the encoded reward-account bytes the map is keyed by.
fn get_withdrawal_script_hashes(
    tx_body: &TransactionBody,
) -> Result<Vec<Option<ScriptHash>>, ValidationError> {
    let mut reward_accounts: Vec<StakeAddress> = tx_body
        .withdrawals
        .iter()
        .flatten()
        .map(
            |(reward_account, _)| match Address::from_bytes(reward_account) {
                Ok(Address::Stake(stake_address)) => Ok(stake_address),
                _ => Err(PostAlonzo(InputDecoding)),
            },
        )
        .collect::<Result<_, _>>()?;
    reward_accounts.sort_by(sort_reward_accounts);
    Ok(reward_accounts
        .iter()
        .map(|stake_address| match stake_address.payload() {
            StakePayload::Script(script_hash) => Some(*script_hash),
            StakePayload::Stake(_) => None,
        })
        .collect())
}

/// The script credential each certificate needs a witness from, in
/// certificate order, which is the order `Cert` redeemer indexes count in.
///
/// Only stake deregistration and stake delegation are authorized by their
/// credential. Stake registration needs no witness before Conway, and the
/// remaining certificates are signed by pool or genesis keys.
fn get_certificate_script_hashes(tx_body: &TransactionBody) -> Vec<Option<ScriptHash>> {
    tx_body
        .certificates
        .iter()
        .flatten()
        .map(|certificate| match certificate {
            Certificate::StakeDeregistration(StakeCredential::ScriptHash(script_hash))
            | Certificate::StakeDelegation(StakeCredential::ScriptHash(script_hash), _) => {
                Some(*script_hash)
            }
            _ => None,
        })
        .collect()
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
    reference_scripts: &[PolicyId],
) -> bool {
    plutus_v1_scripts
        .iter()
        .any(|v1_script| policy == v1_script)
        || plutus_v2_scripts
            .iter()
            .any(|v2_script| policy == v2_script)
        || reference_scripts
            .iter()
            .any(|ref_script| policy == ref_script)
}

fn redeemer_pointers_coincide(
    redeemers: &[RedeemerPointer],
    plutus_scripts: &[RedeemerPointer],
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
    inputs_and_collaterals.extend(tx_body.inputs.clone());
    if let Some(collaterals) = &tx_body.collateral {
        inputs_and_collaterals.extend(collaterals.clone())
    }
    for input in inputs_and_collaterals.iter() {
        match utxos.get(&MultiEraInput::from_alonzo_compatible(input)) {
            Some(multi_era_output) => {
                if let Some(babbage_output) = MultiEraOutput::as_babbage(multi_era_output) {
                    let address: &Bytes = match babbage_output {
                        TransactionOutput::Legacy(output) => &output.address,
                        TransactionOutput::PostAlonzo(output) => &output.address,
                    };
                    match get_payment_part(address).ok_or(PostAlonzo(InputDecoding))? {
                        ShelleyPaymentPart::Key(payment_key_hash) => {
                            check_vk_wit(&payment_key_hash, vk_wits, tx_hash)?
                        }
                        ShelleyPaymentPart::Script(_) => (),
                    }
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
    for (vkey_wit_covered, vkey_wit) in wits {
        if pallas_crypto::hash::Hasher::<224>::hash(&vkey_wit.vkey.clone()) == *payment_key_hash {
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

fn check_languages(
    mtx: &Tx,
    utxos: &UTxOs,
    network_magic: &u32,
    network_id: &u8,
    block_slot: &u64,
) -> ValidationResult {
    let available_langs: Vec<Language> =
        available_langs(mtx, utxos, network_magic, network_id, block_slot);
    for tx_lang in tx_languages(mtx, utxos).iter() {
        if !available_langs.contains(tx_lang) {
            return Err(PostAlonzo(UnsupportedPlutusLanguage));
        }
    }
    Ok(())
}

fn available_langs(
    mtx: &Tx,
    utxos: &UTxOs,
    network_magic: &u32,
    network_id: &u8,
    block_slot: &u64,
) -> Vec<Language> {
    let block_langs: Vec<Language> = block_langs(*network_magic, *network_id, *block_slot);
    let allowed_langs: Vec<Language> = allowed_langs(mtx, utxos);
    block_langs
        .iter()
        .filter(|&cost_model_language| allowed_langs.contains(cost_model_language))
        .cloned()
        .collect::<Vec<Language>>()
}

fn block_langs(network_magic: u32, network_id: u8, block_slot: u64) -> Vec<Language> {
    if network_magic == 1 && network_id == 0 {
        //Preprod - 3,974,409 is the slot of the first block in epoch 13
        if block_slot >= 3974409 {
            vec![Language::PlutusV1, Language::PlutusV2]
        } else {
            vec![Language::PlutusV1]
        }
    } else if network_magic == 2 && network_id == 0 {
        // Preview - 777,610 is the slot of the first block in epoch 9
        if block_slot >= 777610 {
            vec![Language::PlutusV1, Language::PlutusV2]
        } else {
            vec![Language::PlutusV1]
        }
    } else {
        // Mainnet - 72,748,820 is the slot of the first block in epoch 366
        if block_slot >= 72748820 {
            vec![Language::PlutusV1, Language::PlutusV2]
        } else {
            vec![Language::PlutusV1]
        }
    }
}

fn allowed_langs(mtx: &Tx, utxos: &UTxOs) -> Vec<Language> {
    let all_outputs: Vec<&TransactionOutput> = compute_all_outputs(mtx, utxos);
    if any_byron_addresses(&all_outputs) {
        vec![]
    } else if any_datums_or_script_refs(&all_outputs)
        || any_reference_inputs(&mtx.transaction_body.reference_inputs)
    {
        vec![Language::PlutusV2]
    } else {
        vec![Language::PlutusV1, Language::PlutusV2]
    }
}

fn compute_all_outputs<'a>(mtx: &'a Tx, utxos: &'a UTxOs) -> Vec<&'a TransactionOutput<'a>> {
    let mut res: Vec<&TransactionOutput> = Vec::new();
    for input in mtx.transaction_body.inputs.iter() {
        if let Some(output) = utxos
            .get(&MultiEraInput::from_alonzo_compatible(input))
            .and_then(MultiEraOutput::as_babbage)
        {
            res.push(output)
        }
    }
    if let Some(reference_inputs) = &mtx.transaction_body.reference_inputs {
        for ref_input in reference_inputs.iter() {
            if let Some(output) = utxos
                .get(&MultiEraInput::from_alonzo_compatible(ref_input))
                .and_then(MultiEraOutput::as_babbage)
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

fn tx_languages(mtx: &Tx, utxos: &UTxOs) -> Vec<Language> {
    let mut v1_scripts: bool = false;
    let mut v2_scripts: bool = false;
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
    if let Some(reference_inputs) = &mtx.transaction_body.reference_inputs {
        for ref_input in reference_inputs.iter() {
            if let Some(TransactionOutput::PostAlonzo(output)) = utxos
                .get(&MultiEraInput::from_alonzo_compatible(ref_input))
                .and_then(MultiEraOutput::as_babbage)
                && let Some(script_ref_cborwrap) = &output.script_ref
            {
                match script_ref_cborwrap.clone().unwrap() {
                    ScriptRef::PlutusV1Script(_) => v1_scripts = true,
                    ScriptRef::PlutusV2Script(_) => v2_scripts = true,
                    _ => (),
                }
            }
        }
    }
    if !v1_scripts && !v2_scripts {
        vec![]
    } else if v1_scripts && !v2_scripts {
        vec![Language::PlutusV1]
    } else if !v1_scripts && v2_scripts {
        vec![Language::PlutusV2]
    } else {
        vec![Language::PlutusV1, Language::PlutusV2]
    }
}

// The metadata of the transaction is valid.
fn check_auxiliary_data(tx_body: &TransactionBody, mtx: &Tx) -> ValidationResult {
    match (&tx_body.auxiliary_data_hash, aux_data_from_babbage_tx(mtx)) {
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
    network_magic: &u32,
    network_id: &u8,
    block_slot: &u64,
) -> ValidationResult {
    match tx_body.script_data_hash {
        Some(script_data_hash) => match (
            &mtx.transaction_witness_set.plutus_data,
            &mtx.transaction_witness_set.redeemer,
        ) {
            (Some(plutus_data), Some(redeemer)) => {
                let plutus_data: Vec<PlutusData> = plutus_data
                    .iter()
                    .map(|x| KeepRaw::unwrap(x.clone()))
                    .collect();
                // The Plutus data part of the script integrity hash may either need to be
                // serialized as a indefinite-length array, or a definite-length one.
                // TODO: compute only the correct hash, not both of them.
                let (indefinite_hash, definite_hash) = compute_script_integrity_hash(
                    &tx_languages(mtx, utxos),
                    &plutus_data,
                    redeemer,
                    network_magic,
                    network_id,
                    block_slot,
                );
                if script_data_hash == indefinite_hash || script_data_hash == definite_hash {
                    Ok(())
                } else {
                    Err(PostAlonzo(ScriptIntegrityHash))
                }
            }
            (_, _) => Err(PostAlonzo(ScriptIntegrityHash)),
        },
        None => {
            if option_vec_is_empty(&mtx.transaction_witness_set.plutus_data)
                && option_vec_is_empty(&mtx.transaction_witness_set.redeemer)
            {
                Ok(())
            } else {
                Err(PostAlonzo(ScriptIntegrityHash))
            }
        }
    }
}

// The Plutus data is encoded both as an indefinite-length and a definite-length
// array. Hence, two hashes are computed.
// TODO: compute only the necessary form, which requires knowing the original
// encoding in the MintedWitnessSet.
fn compute_script_integrity_hash(
    tx_languages: &[Language],
    plutus_data: &[PlutusData],
    redeemer: &[Redeemer],
    network_magic: &u32,
    network_id: &u8,
    block_slot: &u64,
) -> (Hash<32>, Hash<32>) {
    // Indefinite Plutus data serialization
    let mut value_to_hash_with_indef: Vec<u8> = Vec::new();
    let _ = encode(redeemer, &mut value_to_hash_with_indef);
    if !plutus_data.is_empty() {
        let mut plutus_data_encoder_indef: Encoder<Vec<u8>> = Encoder::new(Vec::new());
        let _ = plutus_data_encoder_indef.begin_array();
        for single_plutus_data in plutus_data.iter() {
            let _ = plutus_data_encoder_indef.encode(single_plutus_data);
        }
        let _ = plutus_data_encoder_indef.end();
        value_to_hash_with_indef.extend(plutus_data_encoder_indef.writer().clone());
    }
    let cost_model = cost_model_cbor(tx_languages, *network_magic, *network_id, block_slot);
    value_to_hash_with_indef.extend(&cost_model);
    // Definite Plutus data serialization
    let mut value_to_hash_with_def: Vec<u8> = Vec::new();
    let _ = encode(redeemer, &mut value_to_hash_with_def);
    if !plutus_data.is_empty() {
        let mut plutus_data_encoder_def: Encoder<Vec<u8>> = Encoder::new(Vec::new());
        let _ = plutus_data_encoder_def.array(plutus_data.len() as u64);
        for single_plutus_data in plutus_data.iter() {
            let _ = plutus_data_encoder_def.encode(single_plutus_data);
        }
        value_to_hash_with_def.extend(plutus_data_encoder_def.writer().clone());
    }
    value_to_hash_with_def.extend(&cost_model);
    (
        pallas_crypto::hash::Hasher::<256>::hash(&value_to_hash_with_indef),
        pallas_crypto::hash::Hasher::<256>::hash(&value_to_hash_with_def),
    )
}

// Precondition: !tx_languages.is_empty()
fn cost_model_cbor(
    tx_languages: &[Language],
    network_magic: u32,
    network_id: u8,
    block_slot: &u64,
) -> Vec<u8> {
    if network_magic == 1 && network_id == 0 {
        // Preprod
        if *block_slot < 3974409 {
            // Up to end of epoch 12
            hex::decode(
                "a141005901d59f1a000302590001011a00060bc719026d00011a000249f01903e800011a000249f018201a0025cea81971f70419744d186419744d186419744d186419744d186419744d186419744d18641864186419744d18641a000249f018201a000249f018201a000249f018201a000249f01903e800011a000249f018201a000249f01903e800081a000242201a00067e2318760001011a000249f01903e800081a000249f01a0001b79818f7011a000249f0192710011a0002155e19052e011903e81a000249f01903e8011a000249f018201a000249f018201a000249f0182001011a000249f0011a000249f0041a000194af18f8011a000194af18f8011a0002377c190556011a0002bdea1901f1011a000249f018201a000249f018201a000249f018201a000249f018201a000249f018201a000249f018201a000242201a00067e23187600010119f04c192bd200011a000249f018201a000242201a00067e2318760001011a000242201a00067e2318760001011a0025cea81971f704001a000141bb041a000249f019138800011a000249f018201a000302590001011a000249f018201a000249f018201a000249f018201a000249f018201a000249f018201a000249f018201a000249f018201a00330da70101ff"
            ).unwrap()
        } else if (3974409..=20390403).contains(block_slot) {
            // From start of epoch 13 up to end of epoch 50
            if tx_languages.contains(&Language::PlutusV1)
                && !tx_languages.contains(&Language::PlutusV2)
            {
                hex::decode(
                    "a141005901b69f1a0003236119032c01011903e819023b00011903e8195e7104011903e818201a0001ca761928eb041959d818641959d818641959d818641959d818641959d818641959d81864186418641959d81864194c5118201a0002acfa182019b551041a000363151901ff00011a00015c3518201a000797751936f404021a0002ff941a0006ea7818dc0001011903e8196ff604021a0003bd081a00034ec5183e011a00102e0f19312a011a00032e801901a5011a0002da781903e819cf06011a00013a34182019a8f118201903e818201a00013aac0119e143041903e80a1a00030219189c011a00030219189c011a0003207c1901d9011a000330001901ff0119ccf3182019fd40182019ffd5182019581e18201940b318201a00012adf18201a0002ff941a0006ea7818dc0001011a00010f92192da7000119eabb18201a0002ff941a0006ea7818dc0001011a0002ff941a0006ea7818dc0001011a000c504e197712041a001d6af61a0001425b041a00040c660004001a00014fab18201a0003236119032c010119a0de18201a00033d7618201979f41820197fb8182019a95d1820197df718201995aa18201a009063b91903fd0aff"
                ).unwrap()
            } else if !tx_languages.contains(&Language::PlutusV1)
                && tx_languages.contains(&Language::PlutusV2)
            {
                hex::decode(
                    "a10198af1a0003236119032c01011903e819023b00011903e8195e7104011903e818201a0001ca761928eb041959d818641959d818641959d818641959d818641959d818641959d81864186418641959d81864194c5118201a0002acfa182019b551041a000363151901ff00011a00015c3518201a000797751936f404021a0002ff941a0006ea7818dc0001011903e8196ff604021a0003bd081a00034ec5183e011a00102e0f19312a011a00032e801901a5011a0002da781903e819cf06011a00013a34182019a8f118201903e818201a00013aac0119e143041903e80a1a00030219189c011a00030219189c011a0003207c1901d9011a000330001901ff0119ccf3182019fd40182019ffd5182019581e18201940b318201a00012adf18201a0002ff941a0006ea7818dc0001011a00010f92192da7000119eabb18201a0002ff941a0006ea7818dc0001011a0002ff941a0006ea7818dc0001011a0011b22c1a0005fdde00021a000c504e197712041a001d6af61a0001425b041a00040c660004001a00014fab18201a0003236119032c010119a0de18201a00033d7618201979f41820197fb8182019a95d1820197df718201995aa18201b00000004a817c8001b00000004a817c8001a009063b91903fd0a1b00000004a817c800001b00000004a817c800"
                ).unwrap()
            } else {
                hex::decode(
                    "a241005901b69f1a0003236119032c01011903e819023b00011903e8195e7104011903e818201a0001ca761928eb041959d818641959d818641959d818641959d818641959d818641959d81864186418641959d81864194c5118201a0002acfa182019b551041a000363151901ff00011a00015c3518201a000797751936f404021a0002ff941a0006ea7818dc0001011903e8196ff604021a0003bd081a00034ec5183e011a00102e0f19312a011a00032e801901a5011a0002da781903e819cf06011a00013a34182019a8f118201903e818201a00013aac0119e143041903e80a1a00030219189c011a00030219189c011a0003207c1901d9011a000330001901ff0119ccf3182019fd40182019ffd5182019581e18201940b318201a00012adf18201a0002ff941a0006ea7818dc0001011a00010f92192da7000119eabb18201a0002ff941a0006ea7818dc0001011a0002ff941a0006ea7818dc0001011a000c504e197712041a001d6af61a0001425b041a00040c660004001a00014fab18201a0003236119032c010119a0de18201a00033d7618201979f41820197fb8182019a95d1820197df718201995aa18201a009063b91903fd0aff0198af1a0003236119032c01011903e819023b00011903e8195e7104011903e818201a0001ca761928eb041959d818641959d818641959d818641959d818641959d818641959d81864186418641959d81864194c5118201a0002acfa182019b551041a000363151901ff00011a00015c3518201a000797751936f404021a0002ff941a0006ea7818dc0001011903e8196ff604021a0003bd081a00034ec5183e011a00102e0f19312a011a00032e801901a5011a0002da781903e819cf06011a00013a34182019a8f118201903e818201a00013aac0119e143041903e80a1a00030219189c011a00030219189c011a0003207c1901d9011a000330001901ff0119ccf3182019fd40182019ffd5182019581e18201940b318201a00012adf18201a0002ff941a0006ea7818dc0001011a00010f92192da7000119eabb18201a0002ff941a0006ea7818dc0001011a0002ff941a0006ea7818dc0001011a0011b22c1a0005fdde00021a000c504e197712041a001d6af61a0001425b041a00040c660004001a00014fab18201a0003236119032c010119a0de18201a00033d7618201979f41820197fb8182019a95d1820197df718201995aa18201b00000004a817c8001b00000004a817c8001a009063b91903fd0a1b00000004a817c800001b00000004a817c800"
                ).unwrap()
            }
        } else {
            // From start of epoch 51 onwards
            if tx_languages.contains(&Language::PlutusV1)
                && !tx_languages.contains(&Language::PlutusV2)
            {
                hex::decode(
                    "a141005901b69f1a0003236119032c01011903e819023b00011903e8195e7104011903e818201a0001ca761928eb041959d818641959d818641959d818641959d818641959d818641959d81864186418641959d81864194c5118201a0002acfa182019b551041a000363151901ff00011a00015c3518201a000797751936f404021a0002ff941a0006ea7818dc0001011903e8196ff604021a0003bd081a00034ec5183e011a00102e0f19312a011a00032e801901a5011a0002da781903e819cf06011a00013a34182019a8f118201903e818201a00013aac0119e143041903e80a1a00030219189c011a00030219189c011a0003207c1901d9011a000330001901ff0119ccf3182019fd40182019ffd5182019581e18201940b318201a00012adf18201a0002ff941a0006ea7818dc0001011a00010f92192da7000119eabb18201a0002ff941a0006ea7818dc0001011a0002ff941a0006ea7818dc0001011a000c504e197712041a001d6af61a0001425b041a00040c660004001a00014fab18201a0003236119032c010119a0de18201a00033d7618201979f41820197fb8182019a95d1820197df718201995aa18201a0374f693194a1f0aff"
                ).unwrap()
            } else if !tx_languages.contains(&Language::PlutusV1)
                && tx_languages.contains(&Language::PlutusV2)
            {
                hex::decode(
                    "a10198af1a0003236119032c01011903e819023b00011903e8195e7104011903e818201a0001ca761928eb041959d818641959d818641959d818641959d818641959d818641959d81864186418641959d81864194c5118201a0002acfa182019b551041a000363151901ff00011a00015c3518201a000797751936f404021a0002ff941a0006ea7818dc0001011903e8196ff604021a0003bd081a00034ec5183e011a00102e0f19312a011a00032e801901a5011a0002da781903e819cf06011a00013a34182019a8f118201903e818201a00013aac0119e143041903e80a1a00030219189c011a00030219189c011a0003207c1901d9011a000330001901ff0119ccf3182019fd40182019ffd5182019581e18201940b318201a00012adf18201a0002ff941a0006ea7818dc0001011a00010f92192da7000119eabb18201a0002ff941a0006ea7818dc0001011a0002ff941a0006ea7818dc0001011a0011b22c1a0005fdde00021a000c504e197712041a001d6af61a0001425b041a00040c660004001a00014fab18201a0003236119032c010119a0de18201a00033d7618201979f41820197fb8182019a95d1820197df718201995aa18201a0223accc0a1a0374f693194a1f0a1a02515e841980b30a"
                ).unwrap()
            } else {
                hex::decode(
                    "a241005901b69f1a0003236119032c01011903e819023b00011903e8195e7104011903e818201a0001ca761928eb041959d818641959d818641959d818641959d818641959d818641959d81864186418641959d81864194c5118201a0002acfa182019b551041a000363151901ff00011a00015c3518201a000797751936f404021a0002ff941a0006ea7818dc0001011903e8196ff604021a0003bd081a00034ec5183e011a00102e0f19312a011a00032e801901a5011a0002da781903e819cf06011a00013a34182019a8f118201903e818201a00013aac0119e143041903e80a1a00030219189c011a00030219189c011a0003207c1901d9011a000330001901ff0119ccf3182019fd40182019ffd5182019581e18201940b318201a00012adf18201a0002ff941a0006ea7818dc0001011a00010f92192da7000119eabb18201a0002ff941a0006ea7818dc0001011a0002ff941a0006ea7818dc0001011a000c504e197712041a001d6af61a0001425b041a00040c660004001a00014fab18201a0003236119032c010119a0de18201a00033d7618201979f41820197fb8182019a95d1820197df718201995aa18201a0374f693194a1f0aff0198af1a0003236119032c01011903e819023b00011903e8195e7104011903e818201a0001ca761928eb041959d818641959d818641959d818641959d818641959d818641959d81864186418641959d81864194c5118201a0002acfa182019b551041a000363151901ff00011a00015c3518201a000797751936f404021a0002ff941a0006ea7818dc0001011903e8196ff604021a0003bd081a00034ec5183e011a00102e0f19312a011a00032e801901a5011a0002da781903e819cf06011a00013a34182019a8f118201903e818201a00013aac0119e143041903e80a1a00030219189c011a00030219189c011a0003207c1901d9011a000330001901ff0119ccf3182019fd40182019ffd5182019581e18201940b318201a00012adf18201a0002ff941a0006ea7818dc0001011a00010f92192da7000119eabb18201a0002ff941a0006ea7818dc0001011a0002ff941a0006ea7818dc0001011a0011b22c1a0005fdde00021a000c504e197712041a001d6af61a0001425b041a00040c660004001a00014fab18201a0003236119032c010119a0de18201a00033d7618201979f41820197fb8182019a95d1820197df718201995aa18201a0223accc0a1a0374f693194a1f0a1a02515e841980b30a"
                ).unwrap()
            }
        }
    } else if network_magic == 2 && network_id == 0 {
        // Preview
        if *block_slot < 777610 {
            // Up to end of epoch 8
            hex::decode(
                "a141005901d59f1a000302590001011a00060bc719026d00011a000249f01903e800011a000249f018201a0025cea81971f70419744d186419744d186419744d186419744d186419744d186419744d18641864186419744d18641a000249f018201a000249f018201a000249f018201a000249f01903e800011a000249f018201a000249f01903e800081a000242201a00067e2318760001011a000249f01903e800081a000249f01a0001b79818f7011a000249f0192710011a0002155e19052e011903e81a000249f01903e8011a000249f018201a000249f018201a000249f0182001011a000249f0011a000249f0041a000194af18f8011a000194af18f8011a0002377c190556011a0002bdea1901f1011a000249f018201a000249f018201a000249f018201a000249f018201a000249f018201a000249f018201a000242201a00067e23187600010119f04c192bd200011a000249f018201a000242201a00067e2318760001011a000242201a00067e2318760001011a0025cea81971f704001a000141bb041a000249f019138800011a000249f018201a000302590001011a000249f018201a000249f018201a000249f018201a000249f018201a000249f018201a000249f018201a000249f018201a00330da70101ff"
            ).unwrap()
        } else if (777610..1900893).contains(block_slot) {
            // From start of epoch 9 up to end of epoch 21
            if tx_languages.contains(&Language::PlutusV1)
                && !tx_languages.contains(&Language::PlutusV2)
            {
                hex::decode(
                    "a141005901b69f1a0003236119032c01011903e819023b00011903e8195e7104011903e818201a0001ca761928eb041959d818641959d818641959d818641959d818641959d818641959d81864186418641959d81864194c5118201a0002acfa182019b551041a000363151901ff00011a00015c3518201a000797751936f404021a0002ff941a0006ea7818dc0001011903e8196ff604021a0003bd081a00034ec5183e011a00102e0f19312a011a00032e801901a5011a0002da781903e819cf06011a00013a34182019a8f118201903e818201a00013aac0119e143041903e80a1a00030219189c011a00030219189c011a0003207c1901d9011a000330001901ff0119ccf3182019fd40182019ffd5182019581e18201940b318201a00012adf18201a0002ff941a0006ea7818dc0001011a00010f92192da7000119eabb18201a0002ff941a0006ea7818dc0001011a0002ff941a0006ea7818dc0001011a000c504e197712041a001d6af61a0001425b041a00040c660004001a00014fab18201a0003236119032c010119a0de18201a00033d7618201979f41820197fb8182019a95d1820197df718201995aa18201a009063b91903fd0aff"
                ).unwrap()
            } else if !tx_languages.contains(&Language::PlutusV1)
                && tx_languages.contains(&Language::PlutusV2)
            {
                hex::decode(
                    "a10198af1a0003236119032c01011903e819023b00011903e8195e7104011903e818201a0001ca761928eb041959d818641959d818641959d818641959d818641959d818641959d81864186418641959d81864194c5118201a0002acfa182019b551041a000363151901ff00011a00015c3518201a000797751936f404021a0002ff941a0006ea7818dc0001011903e8196ff604021a0003bd081a00034ec5183e011a00102e0f19312a011a00032e801901a5011a0002da781903e819cf06011a00013a34182019a8f118201903e818201a00013aac0119e143041903e80a1a00030219189c011a00030219189c011a0003207c1901d9011a000330001901ff0119ccf3182019fd40182019ffd5182019581e18201940b318201a00012adf18201a0002ff941a0006ea7818dc0001011a00010f92192da7000119eabb18201a0002ff941a0006ea7818dc0001011a0002ff941a0006ea7818dc0001011a0011b22c1a0005fdde00021a000c504e197712041a001d6af61a0001425b041a00040c660004001a00014fab18201a0003236119032c010119a0de18201a00033d7618201979f41820197fb8182019a95d1820197df718201995aa18201b00000004a817c8001b00000004a817c8001a009063b91903fd0a1b00000004a817c800001b00000004a817c800"
                ).unwrap()
            } else {
                hex::decode(
                    "a241005901b69f1a0003236119032c01011903e819023b00011903e8195e7104011903e818201a0001ca761928eb041959d818641959d818641959d818641959d818641959d818641959d81864186418641959d81864194c5118201a0002acfa182019b551041a000363151901ff00011a00015c3518201a000797751936f404021a0002ff941a0006ea7818dc0001011903e8196ff604021a0003bd081a00034ec5183e011a00102e0f19312a011a00032e801901a5011a0002da781903e819cf06011a00013a34182019a8f118201903e818201a00013aac0119e143041903e80a1a00030219189c011a00030219189c011a0003207c1901d9011a000330001901ff0119ccf3182019fd40182019ffd5182019581e18201940b318201a00012adf18201a0002ff941a0006ea7818dc0001011a00010f92192da7000119eabb18201a0002ff941a0006ea7818dc0001011a0002ff941a0006ea7818dc0001011a000c504e197712041a001d6af61a0001425b041a00040c660004001a00014fab18201a0003236119032c010119a0de18201a00033d7618201979f41820197fb8182019a95d1820197df718201995aa18201a009063b91903fd0aff0198af1a0003236119032c01011903e819023b00011903e8195e7104011903e818201a0001ca761928eb041959d818641959d818641959d818641959d818641959d818641959d81864186418641959d81864194c5118201a0002acfa182019b551041a000363151901ff00011a00015c3518201a000797751936f404021a0002ff941a0006ea7818dc0001011903e8196ff604021a0003bd081a00034ec5183e011a00102e0f19312a011a00032e801901a5011a0002da781903e819cf06011a00013a34182019a8f118201903e818201a00013aac0119e143041903e80a1a00030219189c011a00030219189c011a0003207c1901d9011a000330001901ff0119ccf3182019fd40182019ffd5182019581e18201940b318201a00012adf18201a0002ff941a0006ea7818dc0001011a00010f92192da7000119eabb18201a0002ff941a0006ea7818dc0001011a0002ff941a0006ea7818dc0001011a0011b22c1a0005fdde00021a000c504e197712041a001d6af61a0001425b041a00040c660004001a00014fab18201a0003236119032c010119a0de18201a00033d7618201979f41820197fb8182019a95d1820197df718201995aa18201b00000004a817c8001b00000004a817c8001a009063b91903fd0a1b00000004a817c800001b00000004a817c800"
                ).unwrap()
            }
        } else if (1900893..=9244810).contains(block_slot) {
            // From start of epoch 22 up to end of epoch 106
            if tx_languages.contains(&Language::PlutusV1)
                && !tx_languages.contains(&Language::PlutusV2)
            {
                hex::decode(
                    "a141005901b69f1a0003236119032c01011903e819023b00011903e8195e7104011903e818201a0001ca761928eb041959d818641959d818641959d818641959d818641959d818641959d81864186418641959d81864194c5118201a0002acfa182019b551041a000363151901ff00011a00015c3518201a000797751936f404021a0002ff941a0006ea7818dc0001011903e8196ff604021a0003bd081a00034ec5183e011a00102e0f19312a011a00032e801901a5011a0002da781903e819cf06011a00013a34182019a8f118201903e818201a00013aac0119e143041903e80a1a00030219189c011a00030219189c011a0003207c1901d9011a000330001901ff0119ccf3182019fd40182019ffd5182019581e18201940b318201a00012adf18201a0002ff941a0006ea7818dc0001011a00010f92192da7000119eabb18201a0002ff941a0006ea7818dc0001011a0002ff941a0006ea7818dc0001011a000c504e197712041a001d6af61a0001425b041a00040c660004001a00014fab18201a0003236119032c010119a0de18201a00033d7618201979f41820197fb8182019a95d1820197df718201995aa18201a009063b91903fd0aff"
                ).unwrap()
            } else if !tx_languages.contains(&Language::PlutusV1)
                && tx_languages.contains(&Language::PlutusV2)
            {
                hex::decode(
                    "a10198af1a0003236119032c01011903e819023b00011903e8195e7104011903e818201a0001ca761928eb041959d818641959d818641959d818641959d818641959d818641959d81864186418641959d81864194c5118201a0002acfa182019b551041a000363151901ff00011a00015c3518201a000797751936f404021a0002ff941a0006ea7818dc0001011903e8196ff604021a0003bd081a00034ec5183e011a00102e0f19312a011a00032e801901a5011a0002da781903e819cf06011a00013a34182019a8f118201903e818201a00013aac0119e143041903e80a1a00030219189c011a00030219189c011a0003207c1901d9011a000330001901ff0119ccf3182019fd40182019ffd5182019581e18201940b318201a00012adf18201a0002ff941a0006ea7818dc0001011a00010f92192da7000119eabb18201a0002ff941a0006ea7818dc0001011a0002ff941a0006ea7818dc0001011a0011b22c1a0005fdde00021a000c504e197712041a001d6af61a0001425b041a00040c660004001a00014fab18201a0003236119032c010119a0de18201a00033d7618201979f41820197fb8182019a95d1820197df718201995aa18201a0223accc0a1a009063b91903fd0a1a02515e841980b30a"
                ).unwrap()
            } else {
                hex::decode(
                    "a241005901b69f1a0003236119032c01011903e819023b00011903e8195e7104011903e818201a0001ca761928eb041959d818641959d818641959d818641959d818641959d818641959d81864186418641959d81864194c5118201a0002acfa182019b551041a000363151901ff00011a00015c3518201a000797751936f404021a0002ff941a0006ea7818dc0001011903e8196ff604021a0003bd081a00034ec5183e011a00102e0f19312a011a00032e801901a5011a0002da781903e819cf06011a00013a34182019a8f118201903e818201a00013aac0119e143041903e80a1a00030219189c011a00030219189c011a0003207c1901d9011a000330001901ff0119ccf3182019fd40182019ffd5182019581e18201940b318201a00012adf18201a0002ff941a0006ea7818dc0001011a00010f92192da7000119eabb18201a0002ff941a0006ea7818dc0001011a0002ff941a0006ea7818dc0001011a000c504e197712041a001d6af61a0001425b041a00040c660004001a00014fab18201a0003236119032c010119a0de18201a00033d7618201979f41820197fb8182019a95d1820197df718201995aa18201a009063b91903fd0aff0198af1a0003236119032c01011903e819023b00011903e8195e7104011903e818201a0001ca761928eb041959d818641959d818641959d818641959d818641959d818641959d81864186418641959d81864194c5118201a0002acfa182019b551041a000363151901ff00011a00015c3518201a000797751936f404021a0002ff941a0006ea7818dc0001011903e8196ff604021a0003bd081a00034ec5183e011a00102e0f19312a011a00032e801901a5011a0002da781903e819cf06011a00013a34182019a8f118201903e818201a00013aac0119e143041903e80a1a00030219189c011a00030219189c011a0003207c1901d9011a000330001901ff0119ccf3182019fd40182019ffd5182019581e18201940b318201a00012adf18201a0002ff941a0006ea7818dc0001011a00010f92192da7000119eabb18201a0002ff941a0006ea7818dc0001011a0002ff941a0006ea7818dc0001011a0011b22c1a0005fdde00021a000c504e197712041a001d6af61a0001425b041a00040c660004001a00014fab18201a0003236119032c010119a0de18201a00033d7618201979f41820197fb8182019a95d1820197df718201995aa18201a0223accc0a1a009063b91903fd0a1a02515e841980b30a"
                ).unwrap()
            }
        } else {
            // From start of epoch 107 onwards
            if tx_languages.contains(&Language::PlutusV1)
                && !tx_languages.contains(&Language::PlutusV2)
            {
                hex::decode(
                    "a141005901b69f1a0003236119032c01011903e819023b00011903e8195e7104011903e818201a0001ca761928eb041959d818641959d818641959d818641959d818641959d818641959d81864186418641959d81864194c5118201a0002acfa182019b551041a000363151901ff00011a00015c3518201a000797751936f404021a0002ff941a0006ea7818dc0001011903e8196ff604021a0003bd081a00034ec5183e011a00102e0f19312a011a00032e801901a5011a0002da781903e819cf06011a00013a34182019a8f118201903e818201a00013aac0119e143041903e80a1a00030219189c011a00030219189c011a0003207c1901d9011a000330001901ff0119ccf3182019fd40182019ffd5182019581e18201940b318201a00012adf18201a0002ff941a0006ea7818dc0001011a00010f92192da7000119eabb18201a0002ff941a0006ea7818dc0001011a0002ff941a0006ea7818dc0001011a000c504e197712041a001d6af61a0001425b041a00040c660004001a00014fab18201a0003236119032c010119a0de18201a00033d7618201979f41820197fb8182019a95d1820197df718201995aa18201a0374f693194a1f0aff"
                ).unwrap()
            } else if !tx_languages.contains(&Language::PlutusV1)
                && tx_languages.contains(&Language::PlutusV2)
            {
                hex::decode(
                    "a10198af1a0003236119032c01011903e819023b00011903e8195e7104011903e818201a0001ca761928eb041959d818641959d818641959d818641959d818641959d818641959d81864186418641959d81864194c5118201a0002acfa182019b551041a000363151901ff00011a00015c3518201a000797751936f404021a0002ff941a0006ea7818dc0001011903e8196ff604021a0003bd081a00034ec5183e011a00102e0f19312a011a00032e801901a5011a0002da781903e819cf06011a00013a34182019a8f118201903e818201a00013aac0119e143041903e80a1a00030219189c011a00030219189c011a0003207c1901d9011a000330001901ff0119ccf3182019fd40182019ffd5182019581e18201940b318201a00012adf18201a0002ff941a0006ea7818dc0001011a00010f92192da7000119eabb18201a0002ff941a0006ea7818dc0001011a0002ff941a0006ea7818dc0001011a0011b22c1a0005fdde00021a000c504e197712041a001d6af61a0001425b041a00040c660004001a00014fab18201a0003236119032c010119a0de18201a00033d7618201979f41820197fb8182019a95d1820197df718201995aa18201a0223accc0a1a0374f693194a1f0a1a02515e841980b30a"
                ).unwrap()
            } else {
                hex::decode(
                    "a241005901b69f1a0003236119032c01011903e819023b00011903e8195e7104011903e818201a0001ca761928eb041959d818641959d818641959d818641959d818641959d818641959d81864186418641959d81864194c5118201a0002acfa182019b551041a000363151901ff00011a00015c3518201a000797751936f404021a0002ff941a0006ea7818dc0001011903e8196ff604021a0003bd081a00034ec5183e011a00102e0f19312a011a00032e801901a5011a0002da781903e819cf06011a00013a34182019a8f118201903e818201a00013aac0119e143041903e80a1a00030219189c011a00030219189c011a0003207c1901d9011a000330001901ff0119ccf3182019fd40182019ffd5182019581e18201940b318201a00012adf18201a0002ff941a0006ea7818dc0001011a00010f92192da7000119eabb18201a0002ff941a0006ea7818dc0001011a0002ff941a0006ea7818dc0001011a000c504e197712041a001d6af61a0001425b041a00040c660004001a00014fab18201a0003236119032c010119a0de18201a00033d7618201979f41820197fb8182019a95d1820197df718201995aa18201a0374f693194a1f0aff0198af1a0003236119032c01011903e819023b00011903e8195e7104011903e818201a0001ca761928eb041959d818641959d818641959d818641959d818641959d818641959d81864186418641959d81864194c5118201a0002acfa182019b551041a000363151901ff00011a00015c3518201a000797751936f404021a0002ff941a0006ea7818dc0001011903e8196ff604021a0003bd081a00034ec5183e011a00102e0f19312a011a00032e801901a5011a0002da781903e819cf06011a00013a34182019a8f118201903e818201a00013aac0119e143041903e80a1a00030219189c011a00030219189c011a0003207c1901d9011a000330001901ff0119ccf3182019fd40182019ffd5182019581e18201940b318201a00012adf18201a0002ff941a0006ea7818dc0001011a00010f92192da7000119eabb18201a0002ff941a0006ea7818dc0001011a0002ff941a0006ea7818dc0001011a0011b22c1a0005fdde00021a000c504e197712041a001d6af61a0001425b041a00040c660004001a00014fab18201a0003236119032c010119a0de18201a00033d7618201979f41820197fb8182019a95d1820197df718201995aa18201a0223accc0a1a0374f693194a1f0a1a02515e841980b30a"
                ).unwrap()
            }
        }
    } else {
        // All other combinations are assumed to correspond to a mainnet network
        if *block_slot < 72748820 {
            hex::decode(
                "a141005901d59f1a000302590001011a00060bc719026d00011a000249f01903e800011a000249f018201a0025cea81971f70419744d186419744d186419744d186419744d186419744d186419744d18641864186419744d18641a000249f018201a000249f018201a000249f018201a000249f01903e800011a000249f018201a000249f01903e800081a000242201a00067e2318760001011a000249f01903e800081a000249f01a0001b79818f7011a000249f0192710011a0002155e19052e011903e81a000249f01903e8011a000249f018201a000249f018201a000249f0182001011a000249f0011a000249f0041a000194af18f8011a000194af18f8011a0002377c190556011a0002bdea1901f1011a000249f018201a000249f018201a000249f018201a000249f018201a000249f018201a000249f018201a000242201a00067e23187600010119f04c192bd200011a000249f018201a000242201a00067e2318760001011a000242201a00067e2318760001011a0025cea81971f704001a000141bb041a000249f019138800011a000249f018201a000302590001011a000249f018201a000249f018201a000249f018201a000249f018201a000249f018201a000249f018201a000249f018201a00330da70101ff"
            ).unwrap()
        } else if (72748820..84844885).contains(block_slot) {
            // Prior to epoch 394
            if tx_languages.contains(&Language::PlutusV1)
                && !tx_languages.contains(&Language::PlutusV2)
            {
                hex::decode(
                    "a141005901b69f1a0003236119032c01011903e819023b00011903e8195e7104011903e818201a0001ca761928eb041959d818641959d818641959d818641959d818641959d818641959d81864186418641959d81864194c5118201a0002acfa182019b551041a000363151901ff00011a00015c3518201a000797751936f404021a0002ff941a0006ea7818dc0001011903e8196ff604021a0003bd081a00034ec5183e011a00102e0f19312a011a00032e801901a5011a0002da781903e819cf06011a00013a34182019a8f118201903e818201a00013aac0119e143041903e80a1a00030219189c011a00030219189c011a0003207c1901d9011a000330001901ff0119ccf3182019fd40182019ffd5182019581e18201940b318201a00012adf18201a0002ff941a0006ea7818dc0001011a00010f92192da7000119eabb18201a0002ff941a0006ea7818dc0001011a0002ff941a0006ea7818dc0001011a000c504e197712041a001d6af61a0001425b041a00040c660004001a00014fab18201a0003236119032c010119a0de18201a00033d7618201979f41820197fb8182019a95d1820197df718201995aa18201a009063b91903fd0aff"
                ).unwrap()
            } else if !tx_languages.contains(&Language::PlutusV1)
                && tx_languages.contains(&Language::PlutusV2)
            {
                hex::decode(
                    "a10198af1a0003236119032c01011903e819023b00011903e8195e7104011903e818201a0001ca761928eb041959d818641959d818641959d818641959d818641959d818641959d81864186418641959d81864194c5118201a0002acfa182019b551041a000363151901ff00011a00015c3518201a000797751936f404021a0002ff941a0006ea7818dc0001011903e8196ff604021a0003bd081a00034ec5183e011a00102e0f19312a011a00032e801901a5011a0002da781903e819cf06011a00013a34182019a8f118201903e818201a00013aac0119e143041903e80a1a00030219189c011a00030219189c011a0003207c1901d9011a000330001901ff0119ccf3182019fd40182019ffd5182019581e18201940b318201a00012adf18201a0002ff941a0006ea7818dc0001011a00010f92192da7000119eabb18201a0002ff941a0006ea7818dc0001011a0002ff941a0006ea7818dc0001011a0011b22c1a0005fdde00021a000c504e197712041a001d6af61a0001425b041a00040c660004001a00014fab18201a0003236119032c010119a0de18201a00033d7618201979f41820197fb8182019a95d1820197df718201995aa18201b00000004a817c8001b00000004a817c8001a009063b91903fd0a1b00000004a817c800001b00000004a817c800"
                ).unwrap()
            } else {
                // Precondition allows us to conclude both PlutusV1 and PlutusV2 are required by
                // the transaction
                hex::decode(
                    "a241005901b69f1a0003236119032c01011903e819023b00011903e8195e7104011903e818201a0001ca761928eb041959d818641959d818641959d818641959d818641959d818641959d81864186418641959d81864194c5118201a0002acfa182019b551041a000363151901ff00011a00015c3518201a000797751936f404021a0002ff941a0006ea7818dc0001011903e8196ff604021a0003bd081a00034ec5183e011a00102e0f19312a011a00032e801901a5011a0002da781903e819cf06011a00013a34182019a8f118201903e818201a00013aac0119e143041903e80a1a00030219189c011a00030219189c011a0003207c1901d9011a000330001901ff0119ccf3182019fd40182019ffd5182019581e18201940b318201a00012adf18201a0002ff941a0006ea7818dc0001011a00010f92192da7000119eabb18201a0002ff941a0006ea7818dc0001011a0002ff941a0006ea7818dc0001011a000c504e197712041a001d6af61a0001425b041a00040c660004001a00014fab18201a0003236119032c010119a0de18201a00033d7618201979f41820197fb8182019a95d1820197df718201995aa18201a009063b91903fd0aff0198af1a0003236119032c01011903e819023b00011903e8195e7104011903e818201a0001ca761928eb041959d818641959d818641959d818641959d818641959d818641959d81864186418641959d81864194c5118201a0002acfa182019b551041a000363151901ff00011a00015c3518201a000797751936f404021a0002ff941a0006ea7818dc0001011903e8196ff604021a0003bd081a00034ec5183e011a00102e0f19312a011a00032e801901a5011a0002da781903e819cf06011a00013a34182019a8f118201903e818201a00013aac0119e143041903e80a1a00030219189c011a00030219189c011a0003207c1901d9011a000330001901ff0119ccf3182019fd40182019ffd5182019581e18201940b318201a00012adf18201a0002ff941a0006ea7818dc0001011a00010f92192da7000119eabb18201a0002ff941a0006ea7818dc0001011a0002ff941a0006ea7818dc0001011a0011b22c1a0005fdde00021a000c504e197712041a001d6af61a0001425b041a00040c660004001a00014fab18201a0003236119032c010119a0de18201a00033d7618201979f41820197fb8182019a95d1820197df718201995aa18201b00000004a817c8001b00000004a817c8001a009063b91903fd0a1b00000004a817c800001b00000004a817c800"
                ).unwrap()
            }
        } else {
            // Starting from epoch 394
            if tx_languages.contains(&Language::PlutusV1)
                && !tx_languages.contains(&Language::PlutusV2)
            {
                hex::decode(
                    "a141005901b69f1a0003236119032c01011903e819023b00011903e8195e7104011903e818201a0001ca761928eb041959d818641959d818641959d818641959d818641959d818641959d81864186418641959d81864194c5118201a0002acfa182019b551041a000363151901ff00011a00015c3518201a000797751936f404021a0002ff941a0006ea7818dc0001011903e8196ff604021a0003bd081a00034ec5183e011a00102e0f19312a011a00032e801901a5011a0002da781903e819cf06011a00013a34182019a8f118201903e818201a00013aac0119e143041903e80a1a00030219189c011a00030219189c011a0003207c1901d9011a000330001901ff0119ccf3182019fd40182019ffd5182019581e18201940b318201a00012adf18201a0002ff941a0006ea7818dc0001011a00010f92192da7000119eabb18201a0002ff941a0006ea7818dc0001011a0002ff941a0006ea7818dc0001011a000c504e197712041a001d6af61a0001425b041a00040c660004001a00014fab18201a0003236119032c010119a0de18201a00033d7618201979f41820197fb8182019a95d1820197df718201995aa18201a0374f693194a1f0aff"
                ).unwrap()
            } else if !tx_languages.contains(&Language::PlutusV1)
                && tx_languages.contains(&Language::PlutusV2)
            {
                hex::decode(
                    "a10198af1a0003236119032c01011903e819023b00011903e8195e7104011903e818201a0001ca761928eb041959d818641959d818641959d818641959d818641959d818641959d81864186418641959d81864194c5118201a0002acfa182019b551041a000363151901ff00011a00015c3518201a000797751936f404021a0002ff941a0006ea7818dc0001011903e8196ff604021a0003bd081a00034ec5183e011a00102e0f19312a011a00032e801901a5011a0002da781903e819cf06011a00013a34182019a8f118201903e818201a00013aac0119e143041903e80a1a00030219189c011a00030219189c011a0003207c1901d9011a000330001901ff0119ccf3182019fd40182019ffd5182019581e18201940b318201a00012adf18201a0002ff941a0006ea7818dc0001011a00010f92192da7000119eabb18201a0002ff941a0006ea7818dc0001011a0002ff941a0006ea7818dc0001011a0011b22c1a0005fdde00021a000c504e197712041a001d6af61a0001425b041a00040c660004001a00014fab18201a0003236119032c010119a0de18201a00033d7618201979f41820197fb8182019a95d1820197df718201995aa18201a0223accc0a1a0374f693194a1f0a1a02515e841980b30a"
                ).unwrap()
            } else {
                hex::decode(
                    "a241005901b69f1a0003236119032c01011903e819023b00011903e8195e7104011903e818201a0001ca761928eb041959d818641959d818641959d818641959d818641959d818641959d81864186418641959d81864194c5118201a0002acfa182019b551041a000363151901ff00011a00015c3518201a000797751936f404021a0002ff941a0006ea7818dc0001011903e8196ff604021a0003bd081a00034ec5183e011a00102e0f19312a011a00032e801901a5011a0002da781903e819cf06011a00013a34182019a8f118201903e818201a00013aac0119e143041903e80a1a00030219189c011a00030219189c011a0003207c1901d9011a000330001901ff0119ccf3182019fd40182019ffd5182019581e18201940b318201a00012adf18201a0002ff941a0006ea7818dc0001011a00010f92192da7000119eabb18201a0002ff941a0006ea7818dc0001011a0002ff941a0006ea7818dc0001011a000c504e197712041a001d6af61a0001425b041a00040c660004001a00014fab18201a0003236119032c010119a0de18201a00033d7618201979f41820197fb8182019a95d1820197df718201995aa18201a0374f693194a1f0aff0198af1a0003236119032c01011903e819023b00011903e8195e7104011903e818201a0001ca761928eb041959d818641959d818641959d818641959d818641959d818641959d81864186418641959d81864194c5118201a0002acfa182019b551041a000363151901ff00011a00015c3518201a000797751936f404021a0002ff941a0006ea7818dc0001011903e8196ff604021a0003bd081a00034ec5183e011a00102e0f19312a011a00032e801901a5011a0002da781903e819cf06011a00013a34182019a8f118201903e818201a00013aac0119e143041903e80a1a00030219189c011a00030219189c011a0003207c1901d9011a000330001901ff0119ccf3182019fd40182019ffd5182019581e18201940b318201a00012adf18201a0002ff941a0006ea7818dc0001011a00010f92192da7000119eabb18201a0002ff941a0006ea7818dc0001011a0002ff941a0006ea7818dc0001011a0011b22c1a0005fdde00021a000c504e197712041a001d6af61a0001425b041a00040c660004001a00014fab18201a0003236119032c010119a0de18201a00033d7618201979f41820197fb8182019a95d1820197df718201995aa18201a0223accc0a1a0374f693194a1f0a1a02515e841980b30a"
                ).unwrap()
            }
        }
    }
}

fn option_vec_is_empty<T>(option_vec: &Option<Vec<T>>) -> bool {
    match option_vec {
        Some(vec) => vec.is_empty(),
        None => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pallas_codec::minicbor;
    use pallas_codec::utils::CborWrap;
    use pallas_primitives::{ExUnits, alonzo::NativeScript, babbage::PostAlonzoTransactionOutput};
    use std::collections::{BTreeMap, HashMap};

    fn tx_input(byte: u8) -> TransactionInput {
        TransactionInput {
            transaction_id: Hash::from([byte; 32]),
            index: 0,
        }
    }

    // Enterprise mainnet address paying to the given script hash.
    fn script_address(script_hash: &PolicyId) -> Vec<u8> {
        let mut address = vec![0x71];
        address.extend_from_slice(script_hash.as_ref());
        address
    }

    // Enterprise mainnet address paying to a key hash.
    fn key_address() -> Vec<u8> {
        vec![0x61; 29]
    }

    fn output_cbor(address: Vec<u8>, script_ref: Option<ScriptRef>) -> Vec<u8> {
        let output = PostAlonzoTransactionOutput {
            address: Bytes::from(address),
            value: Value::Coin(2_000_000),
            datum_option: None,
            script_ref: script_ref.map(CborWrap),
        };
        let mut buf = Vec::new();
        minicbor::encode(&output, &mut buf).expect("output encodes");
        buf
    }

    // A vkey witness for a test key. `check_script_witnesses` only looks at
    // which keys are present; signatures are verified by the vkey checks.
    fn signer() -> VKeyWitness {
        VKeyWitness {
            vkey: Bytes::from(vec![0x55; 32]),
            signature: Bytes::from(vec![0x00; 64]),
        }
    }

    fn signer_key_hash() -> AddrKeyhash {
        pallas_crypto::hash::Hasher::<224>::hash(&signer().vkey)
    }

    fn native_cbor(script: &NativeScript) -> Vec<u8> {
        let mut buf = Vec::new();
        minicbor::encode(script, &mut buf).expect("native script encodes");
        buf
    }

    // A native script that holds only when `signer()` has witnessed the tx.
    fn native_script_cbor() -> Vec<u8> {
        native_cbor(&NativeScript::ScriptPubkey(signer_key_hash()))
    }

    fn signed(mut wits: WitnessSet<'_>) -> WitnessSet<'_> {
        wits.vkeywitness = Some(vec![signer()]);
        wits
    }

    fn plutus_v2_script() -> PlutusScript<2> {
        PlutusScript::<2>(Bytes::from(vec![0x01, 0x02, 0x03]))
    }

    fn body<'a>(
        inputs: Vec<TransactionInput>,
        reference_inputs: Vec<TransactionInput>,
        mint: Option<Mint>,
    ) -> TransactionBody<'a> {
        TransactionBody {
            inputs,
            outputs: vec![],
            fee: 0,
            ttl: None,
            certificates: None,
            withdrawals: None,
            update: None,
            auxiliary_data_hash: None,
            validity_interval_start: None,
            mint,
            script_data_hash: None,
            collateral: None,
            required_signers: None,
            network_id: None,
            collateral_return: None,
            total_collateral: None,
            reference_inputs: Some(reference_inputs).filter(|refs| !refs.is_empty()),
        }
    }

    fn witnesses<'a>(
        native_script: Option<Vec<KeepRaw<'a, NativeScript>>>,
        redeemer: Option<Vec<Redeemer>>,
    ) -> WitnessSet<'a> {
        WitnessSet {
            vkeywitness: None,
            native_script,
            bootstrap_witness: None,
            plutus_v1_script: None,
            plutus_data: None,
            redeemer,
            plutus_v2_script: None,
        }
    }

    fn redeemer(tag: RedeemerTag, index: u32) -> Redeemer {
        Redeemer {
            tag,
            index,
            data: minicbor::decode(&[0x00]).expect("plutus data decodes"),
            ex_units: ExUnits { mem: 0, steps: 0 },
        }
    }

    fn mint_one(policy: PolicyId) -> Mint {
        BTreeMap::from([(policy, BTreeMap::from([(Bytes::from(vec![0x41]), 1)]))])
    }

    // A native script reached only through a reference input must stay out of
    // the Plutus-only list (no redeemer pointer for it) while remaining in the
    // full list answered by `get_reference_script_hashes`.
    #[test]
    fn plutus_reference_scripts_skip_native() {
        let native_bytes = native_script_cbor();
        let native: KeepRaw<NativeScript> = minicbor::decode(&native_bytes).unwrap();
        let native_hash = compute_native_script_hash(&native);
        let plutus_hash = compute_plutus_v2_script_hash(&plutus_v2_script());

        let native_out_bytes =
            output_cbor(key_address(), Some(ScriptRef::NativeScript(native.clone())));
        let plutus_out_bytes = output_cbor(
            key_address(),
            Some(ScriptRef::PlutusV2Script(plutus_v2_script())),
        );
        let native_out: TransactionOutput = minicbor::decode(&native_out_bytes).unwrap();
        let plutus_out: TransactionOutput = minicbor::decode(&plutus_out_bytes).unwrap();

        let (native_ref, plutus_ref) = (tx_input(0xAA), tx_input(0xBB));
        let utxos: UTxOs = HashMap::from([
            (
                MultiEraInput::from_alonzo_compatible(&native_ref),
                MultiEraOutput::from_babbage(&native_out),
            ),
            (
                MultiEraInput::from_alonzo_compatible(&plutus_ref),
                MultiEraOutput::from_babbage(&plutus_out),
            ),
        ]);
        let tx_body = body(vec![], vec![native_ref.clone(), plutus_ref.clone()], None);

        assert_eq!(
            get_plutus_reference_script_hashes(&tx_body, &utxos),
            vec![plutus_hash],
            "only the Plutus reference script is listed",
        );
        assert_eq!(
            get_reference_script_hashes(&tx_body, &utxos),
            vec![native_hash, plutus_hash],
            "the full list keeps both, in reference-input order",
        );
    }

    // Minting under a native policy supplied by reference input needs no
    // redeemer. Before the fix this failed with `RedeemerMissing`.
    #[test]
    fn native_reference_policy_mints_without_redeemer() {
        let native_bytes = native_script_cbor();
        let native: KeepRaw<NativeScript> = minicbor::decode(&native_bytes).unwrap();
        let policy = compute_native_script_hash(&native);

        let ref_out_bytes = output_cbor(key_address(), Some(ScriptRef::NativeScript(native)));
        let ref_out: TransactionOutput = minicbor::decode(&ref_out_bytes).unwrap();
        let ref_input = tx_input(0xAA);
        let utxos: UTxOs = HashMap::from([(
            MultiEraInput::from_alonzo_compatible(&ref_input),
            MultiEraOutput::from_babbage(&ref_out),
        )]);
        let tx_body = body(vec![], vec![ref_input.clone()], Some(mint_one(policy)));

        let result = check_script_witnesses(&tx_body, &signed(witnesses(None, None)), &utxos);
        assert!(result.is_ok(), "unexpected {result:?}");

        // The policy is still evaluated: without the key it requires, the
        // mint is denied.
        let unsigned = check_script_witnesses(&tx_body, &witnesses(None, None), &utxos);
        assert!(
            matches!(unsigned, Err(PostAlonzo(ScriptDenial))),
            "unexpected {unsigned:?}",
        );
    }

    // A native minting policy in the witness set is evaluated too. Before
    // this check a witness-set policy was accepted on presence alone.
    #[test]
    fn native_witness_policy_is_evaluated() {
        let native_bytes = native_script_cbor();
        let native: KeepRaw<NativeScript> = minicbor::decode(&native_bytes).unwrap();
        let policy = compute_native_script_hash(&native);
        let utxos: UTxOs = HashMap::new();
        let tx_body = body(vec![], vec![], Some(mint_one(policy)));

        let signed_mint = check_script_witnesses(
            &tx_body,
            &signed(witnesses(Some(vec![native.clone()]), None)),
            &utxos,
        );
        assert!(signed_mint.is_ok(), "unexpected {signed_mint:?}");

        let unsigned_mint =
            check_script_witnesses(&tx_body, &witnesses(Some(vec![native]), None), &utxos);
        assert!(
            matches!(unsigned_mint, Err(PostAlonzo(ScriptDenial))),
            "unexpected {unsigned_mint:?}",
        );
    }

    // Spending from a native-script address needs no redeemer, whether the
    // script comes in the witness set or by reference input. Before the fix
    // both failed with `RedeemerMissing`.
    #[test]
    fn native_script_input_spends_without_redeemer() {
        let native_bytes = native_script_cbor();
        let native: KeepRaw<NativeScript> = minicbor::decode(&native_bytes).unwrap();
        let script_hash = compute_native_script_hash(&native);

        let locked_out_bytes = output_cbor(script_address(&script_hash), None);
        let locked_out: TransactionOutput = minicbor::decode(&locked_out_bytes).unwrap();
        let ref_out_bytes =
            output_cbor(key_address(), Some(ScriptRef::NativeScript(native.clone())));
        let ref_out: TransactionOutput = minicbor::decode(&ref_out_bytes).unwrap();

        let (locked_input, ref_input) = (tx_input(0xAA), tx_input(0xBB));
        let utxos: UTxOs = HashMap::from([
            (
                MultiEraInput::from_alonzo_compatible(&locked_input),
                MultiEraOutput::from_babbage(&locked_out),
            ),
            (
                MultiEraInput::from_alonzo_compatible(&ref_input),
                MultiEraOutput::from_babbage(&ref_out),
            ),
        ]);

        let in_witness_set_tx = body(vec![locked_input.clone()], vec![], None);
        let in_witness_set = check_script_witnesses(
            &in_witness_set_tx,
            &signed(witnesses(Some(vec![native.clone()]), None)),
            &utxos,
        );
        assert!(in_witness_set.is_ok(), "witness set: {in_witness_set:?}");

        let by_reference_tx = body(vec![locked_input.clone()], vec![ref_input.clone()], None);
        let by_reference =
            check_script_witnesses(&by_reference_tx, &signed(witnesses(None, None)), &utxos);
        assert!(by_reference.is_ok(), "reference input: {by_reference:?}");

        // Without the key the script requires, the spend is denied in both
        // cases.
        let unsigned_witness_set = check_script_witnesses(
            &in_witness_set_tx,
            &witnesses(Some(vec![native]), None),
            &utxos,
        );
        assert!(
            matches!(unsigned_witness_set, Err(PostAlonzo(ScriptDenial))),
            "unsigned, witness set: {unsigned_witness_set:?}",
        );
        let unsigned_by_reference =
            check_script_witnesses(&by_reference_tx, &witnesses(None, None), &utxos);
        assert!(
            matches!(unsigned_by_reference, Err(PostAlonzo(ScriptDenial))),
            "unsigned, reference input: {unsigned_by_reference:?}",
        );
    }

    // Time locks in a needed native script are checked against the validity
    // interval: `InvalidHereafter(100)` holds only when the tx's ttl is at or
    // before slot 100.
    #[test]
    fn native_script_time_lock_follows_validity_interval() {
        let native_bytes = native_cbor(&NativeScript::InvalidHereafter(100));
        let native: KeepRaw<NativeScript> = minicbor::decode(&native_bytes).unwrap();
        let script_hash = compute_native_script_hash(&native);
        let locked_out_bytes = output_cbor(script_address(&script_hash), None);
        let locked_out: TransactionOutput = minicbor::decode(&locked_out_bytes).unwrap();
        let locked_input = tx_input(0xAA);
        let utxos: UTxOs = HashMap::from([(
            MultiEraInput::from_alonzo_compatible(&locked_input),
            MultiEraOutput::from_babbage(&locked_out),
        )]);
        let wits = witnesses(Some(vec![native]), None);
        let spend_with_ttl = |ttl: Option<u64>| {
            let mut tx_body = body(vec![locked_input.clone()], vec![], None);
            tx_body.ttl = ttl;
            check_script_witnesses(&tx_body, &wits, &utxos)
        };

        let within = spend_with_ttl(Some(100));
        assert!(within.is_ok(), "ttl at the lock: {within:?}");
        let after = spend_with_ttl(Some(101));
        assert!(
            matches!(after, Err(PostAlonzo(ScriptDenial))),
            "ttl after the lock: {after:?}",
        );
        let unbounded = spend_with_ttl(None);
        assert!(
            matches!(unbounded, Err(PostAlonzo(ScriptDenial))),
            "no ttl: {unbounded:?}",
        );
    }

    // A reference input may carry a native script the tx does not use. That
    // script is not evaluated, so one that would fail does not deny the tx.
    #[test]
    fn unused_native_reference_script_is_not_evaluated() {
        let native_bytes = native_script_cbor();
        let native: KeepRaw<NativeScript> = minicbor::decode(&native_bytes).unwrap();
        let ref_out_bytes = output_cbor(key_address(), Some(ScriptRef::NativeScript(native)));
        let ref_out: TransactionOutput = minicbor::decode(&ref_out_bytes).unwrap();
        let ref_input = tx_input(0xBB);
        let utxos: UTxOs = HashMap::from([(
            MultiEraInput::from_alonzo_compatible(&ref_input),
            MultiEraOutput::from_babbage(&ref_out),
        )]);

        // Unsigned, so the script would fail if it were evaluated.
        let result = check_script_witnesses(
            &body(vec![], vec![ref_input.clone()], None),
            &witnesses(None, None),
            &utxos,
        );
        assert!(result.is_ok(), "unexpected {result:?}");
    }

    // The Spend guard must still demand a redeemer for a Plutus-locked input,
    // here with the script supplied by reference input.
    #[test]
    fn plutus_script_input_still_needs_redeemer() {
        let script_hash = compute_plutus_v2_script_hash(&plutus_v2_script());

        let locked_out_bytes = output_cbor(script_address(&script_hash), None);
        let locked_out: TransactionOutput = minicbor::decode(&locked_out_bytes).unwrap();
        let ref_out_bytes = output_cbor(
            key_address(),
            Some(ScriptRef::PlutusV2Script(plutus_v2_script())),
        );
        let ref_out: TransactionOutput = minicbor::decode(&ref_out_bytes).unwrap();

        let (locked_input, ref_input) = (tx_input(0xAA), tx_input(0xBB));
        let utxos: UTxOs = HashMap::from([
            (
                MultiEraInput::from_alonzo_compatible(&locked_input),
                MultiEraOutput::from_babbage(&locked_out),
            ),
            (
                MultiEraInput::from_alonzo_compatible(&ref_input),
                MultiEraOutput::from_babbage(&ref_out),
            ),
        ]);
        let tx_body = body(vec![locked_input.clone()], vec![ref_input.clone()], None);

        let missing = check_script_witnesses(&tx_body, &witnesses(None, None), &utxos);
        assert!(
            matches!(missing, Err(PostAlonzo(RedeemerMissing))),
            "unexpected {missing:?}",
        );

        let with_redeemer = check_script_witnesses(
            &tx_body,
            &witnesses(None, Some(vec![redeemer(RedeemerTag::Spend, 0)])),
            &utxos,
        );
        assert!(with_redeemer.is_ok(), "unexpected {with_redeemer:?}");
    }

    // Mainnet reward account for a script or a key credential.
    fn reward_account(script: bool, hash: &Hash<28>) -> Bytes {
        let mut bytes = vec![if script { 0xF1 } else { 0xE1 }];
        bytes.extend_from_slice(hash.as_ref());
        Bytes::from(bytes)
    }

    fn withdraw_from<'a>(
        accounts: Vec<Bytes>,
        reference_inputs: Vec<TransactionInput>,
    ) -> TransactionBody<'a> {
        let mut tx_body = body(vec![], reference_inputs, None);
        tx_body.withdrawals = Some(accounts.into_iter().map(|account| (account, 0)).collect());
        tx_body
    }

    fn certify<'a>(
        certificates: Vec<Certificate>,
        reference_inputs: Vec<TransactionInput>,
    ) -> TransactionBody<'a> {
        let mut tx_body = body(vec![], reference_inputs, None);
        tx_body.certificates = Some(certificates);
        tx_body
    }

    fn with_plutus_v2(mut wits: WitnessSet<'_>) -> WitnessSet<'_> {
        wits.plutus_v2_script = Some(vec![plutus_v2_script()]);
        wits
    }

    // A Plutus withdrawal validates with its `Reward` redeemer, whether the
    // script comes in the witness set or by reference input, and is rejected
    // without it. Before the fix the first failed with `UnneededPlutusV2Script`
    // and the second with `UnneededRedeemer`.
    #[test]
    fn plutus_withdrawal_needs_its_reward_redeemer() {
        let script_hash = compute_plutus_v2_script_hash(&plutus_v2_script());
        let ref_out_bytes = output_cbor(
            key_address(),
            Some(ScriptRef::PlutusV2Script(plutus_v2_script())),
        );
        let ref_out: TransactionOutput = minicbor::decode(&ref_out_bytes).unwrap();
        let ref_input = tx_input(0xBB);
        let utxos: UTxOs = HashMap::from([(
            MultiEraInput::from_alonzo_compatible(&ref_input),
            MultiEraOutput::from_babbage(&ref_out),
        )]);
        let account = reward_account(true, &script_hash);
        let reward_redeemer = || Some(vec![redeemer(RedeemerTag::Reward, 0)]);

        let in_witness_set = check_script_witnesses(
            &withdraw_from(vec![account.clone()], vec![]),
            &with_plutus_v2(witnesses(None, reward_redeemer())),
            &utxos,
        );
        assert!(in_witness_set.is_ok(), "witness set: {in_witness_set:?}");

        let by_reference_tx = withdraw_from(vec![account], vec![ref_input.clone()]);
        let by_reference = check_script_witnesses(
            &by_reference_tx,
            &witnesses(None, reward_redeemer()),
            &utxos,
        );
        assert!(by_reference.is_ok(), "reference input: {by_reference:?}");

        let missing = check_script_witnesses(&by_reference_tx, &witnesses(None, None), &utxos);
        assert!(
            matches!(missing, Err(PostAlonzo(RedeemerMissing))),
            "unexpected {missing:?}",
        );
    }

    // `Reward` indexes count reward accounts in the ledger's order, where a
    // script credential sorts before a key credential on the same network,
    // although its encoded bytes (0xF1..) sort after (0xE1..).
    #[test]
    fn reward_redeemer_index_follows_ledger_order() {
        let script_hash = compute_plutus_v2_script_hash(&plutus_v2_script());
        let key_account = reward_account(false, &Hash::from([0x22; 28]));
        let script_account = reward_account(true, &script_hash);
        let utxos: UTxOs = HashMap::new();
        let tx_body = withdraw_from(vec![key_account, script_account], vec![]);

        assert_eq!(
            get_withdrawal_script_hashes(&tx_body).unwrap(),
            vec![Some(script_hash), None],
        );

        let index_0 = check_script_witnesses(
            &tx_body,
            &with_plutus_v2(witnesses(
                None,
                Some(vec![redeemer(RedeemerTag::Reward, 0)]),
            )),
            &utxos,
        );
        assert!(index_0.is_ok(), "unexpected {index_0:?}");

        let index_1 = check_script_witnesses(
            &tx_body,
            &with_plutus_v2(witnesses(
                None,
                Some(vec![redeemer(RedeemerTag::Reward, 1)]),
            )),
            &utxos,
        );
        assert!(
            matches!(index_1, Err(PostAlonzo(UnneededRedeemer))),
            "unexpected {index_1:?}",
        );
    }

    // A native-script withdrawal or certificate needs no redeemer, and its
    // script is evaluated. Before the fix a native script in the witness set
    // failed with `UnneededNativeScript`.
    #[test]
    fn native_withdrawal_and_certificate_scripts_are_evaluated() {
        let native_bytes = native_script_cbor();
        let native: KeepRaw<NativeScript> = minicbor::decode(&native_bytes).unwrap();
        let script_hash = compute_native_script_hash(&native);
        let ref_out_bytes =
            output_cbor(key_address(), Some(ScriptRef::NativeScript(native.clone())));
        let ref_out: TransactionOutput = minicbor::decode(&ref_out_bytes).unwrap();
        let ref_input = tx_input(0xBB);
        let utxos: UTxOs = HashMap::from([(
            MultiEraInput::from_alonzo_compatible(&ref_input),
            MultiEraOutput::from_babbage(&ref_out),
        )]);
        let account = reward_account(true, &script_hash);
        let delegation = Certificate::StakeDelegation(
            StakeCredential::ScriptHash(script_hash),
            Hash::from([0x33; 28]),
        );

        let cases = [
            (
                "withdrawal, witness set",
                withdraw_from(vec![account.clone()], vec![]),
                Some(vec![native.clone()]),
            ),
            (
                "withdrawal, reference input",
                withdraw_from(vec![account], vec![ref_input.clone()]),
                None,
            ),
            (
                "certificate, witness set",
                certify(vec![delegation.clone()], vec![]),
                Some(vec![native.clone()]),
            ),
            (
                "certificate, reference input",
                certify(vec![delegation], vec![ref_input.clone()]),
                None,
            ),
        ];
        for (case, tx_body, native_scripts) in cases {
            let signed_result = check_script_witnesses(
                &tx_body,
                &signed(witnesses(native_scripts.clone(), None)),
                &utxos,
            );
            assert!(signed_result.is_ok(), "{case}, signed: {signed_result:?}");

            let unsigned_result =
                check_script_witnesses(&tx_body, &witnesses(native_scripts, None), &utxos);
            assert!(
                matches!(unsigned_result, Err(PostAlonzo(ScriptDenial))),
                "{case}, unsigned: {unsigned_result:?}",
            );
        }
    }

    // `Cert` indexes count every certificate, including ones that need no
    // witness, and a Plutus-authorized certificate needs its redeemer. Before
    // the fix any `Cert` redeemer failed with `UnneededRedeemer`.
    #[test]
    fn plutus_certificate_needs_its_cert_redeemer() {
        let script_hash = compute_plutus_v2_script_hash(&plutus_v2_script());
        let credential = || StakeCredential::ScriptHash(script_hash);
        let utxos: UTxOs = HashMap::new();
        // Registration needs no witness, so only the delegation at index 1
        // takes a redeemer.
        let tx_body = certify(
            vec![
                Certificate::StakeRegistration(credential()),
                Certificate::StakeDelegation(credential(), Hash::from([0x33; 28])),
            ],
            vec![],
        );

        let index_1 = check_script_witnesses(
            &tx_body,
            &with_plutus_v2(witnesses(None, Some(vec![redeemer(RedeemerTag::Cert, 1)]))),
            &utxos,
        );
        assert!(index_1.is_ok(), "unexpected {index_1:?}");

        let index_0 = check_script_witnesses(
            &tx_body,
            &with_plutus_v2(witnesses(None, Some(vec![redeemer(RedeemerTag::Cert, 0)]))),
            &utxos,
        );
        assert!(
            matches!(index_0, Err(PostAlonzo(UnneededRedeemer))),
            "unexpected {index_0:?}",
        );

        let deregistration = certify(vec![Certificate::StakeDeregistration(credential())], vec![]);
        let missing = check_script_witnesses(
            &deregistration,
            &with_plutus_v2(witnesses(None, None)),
            &utxos,
        );
        assert!(
            matches!(missing, Err(PostAlonzo(RedeemerMissing))),
            "unexpected {missing:?}",
        );
    }

    // A certificate repeated in the list shares the `Cert` index of its first
    // occurrence, as the ledger's `indexOf` over the certificate sequence
    // finds the first equal certificate. A certificate that differs, here only
    // in the pool, keeps its own position.
    #[test]
    fn repeated_certificate_shares_first_cert_index() {
        let script_hash = compute_plutus_v2_script_hash(&plutus_v2_script());
        let delegate_to = |pool: u8| {
            Certificate::StakeDelegation(
                StakeCredential::ScriptHash(script_hash),
                Hash::from([pool; 28]),
            )
        };
        let utxos: UTxOs = HashMap::new();
        let tx_body = certify(
            vec![delegate_to(0x33), delegate_to(0x33), delegate_to(0x44)],
            vec![],
        );
        assert_eq!(certificate_redeemer_indexes(&tx_body), vec![0, 0, 2]);

        let with_redeemers = |indexes: &[u32]| {
            let redeemers = indexes
                .iter()
                .map(|index| redeemer(RedeemerTag::Cert, *index))
                .collect();
            check_script_witnesses(
                &tx_body,
                &with_plutus_v2(witnesses(None, Some(redeemers))),
                &utxos,
            )
        };

        let first_and_distinct = with_redeemers(&[0, 2]);
        assert!(
            first_and_distinct.is_ok(),
            "unexpected {first_and_distinct:?}"
        );

        let one_per_position = with_redeemers(&[0, 1, 2]);
        assert!(
            matches!(one_per_position, Err(PostAlonzo(UnneededRedeemer))),
            "unexpected {one_per_position:?}",
        );

        let missing_distinct = with_redeemers(&[0]);
        assert!(
            matches!(missing_distinct, Err(PostAlonzo(RedeemerMissing))),
            "unexpected {missing_distinct:?}",
        );
    }

    // A withdrawal or certificate under a script credential must come with
    // that script. Before the fix both were accepted with no script at all.
    #[test]
    fn script_credential_without_script_is_rejected() {
        let script_hash = Hash::from([0x44; 28]);
        let utxos: UTxOs = HashMap::new();
        let no_scripts = || witnesses(None, None);

        let withdrawal = check_script_witnesses(
            &withdraw_from(vec![reward_account(true, &script_hash)], vec![]),
            &no_scripts(),
            &utxos,
        );
        assert!(
            matches!(withdrawal, Err(PostAlonzo(ScriptWitnessMissing))),
            "withdrawal: {withdrawal:?}",
        );

        let credential = || StakeCredential::ScriptHash(script_hash);
        for certificate in [
            Certificate::StakeDeregistration(credential()),
            Certificate::StakeDelegation(credential(), Hash::from([0x33; 28])),
        ] {
            let result =
                check_script_witnesses(&certify(vec![certificate], vec![]), &no_scripts(), &utxos);
            assert!(
                matches!(result, Err(PostAlonzo(ScriptWitnessMissing))),
                "certificate: {result:?}",
            );
        }

        // Stake registration is not authorized by its credential before Conway.
        let registration = check_script_witnesses(
            &certify(vec![Certificate::StakeRegistration(credential())], vec![]),
            &no_scripts(),
            &utxos,
        );
        assert!(registration.is_ok(), "registration: {registration:?}");
    }
}
