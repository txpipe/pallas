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
    AddrKeyhash, Coin, Hash, PlutusData, PlutusScript, PolicyId, PoolKeyhash, PositiveCoin,
    TransactionInput, babbage,
    conway::{
        Certificate, DatumOption, GovAction, Language, LanguageViews, Mint, ProposalProcedure,
        Redeemers, RedeemersKey, RequiredSigners, ScriptRef, TransactionBody, TransactionOutput,
        Tx, VKeyWitness, Value, Voter, WitnessSet,
    },
};
use pallas_traverse::{MultiEraInput, MultiEraOutput, OriginalHash};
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
    check_preservation_of_value(tx_body, utxos, prot_pps)?;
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
fn check_preservation_of_value(
    tx_body: &TransactionBody,
    utxos: &UTxOs,
    prot_pps: &ConwayProtParams,
) -> ValidationResult {
    check_value_balance(tx_body, utxos, &DepositParams::new(prot_pps))
}

/// The deposit amounts in the protocol parameters that the value balance uses.
struct DepositParams {
    /// Paid by each stake credential registration.
    key: Coin,
    /// Paid by each registration of a pool that is not registered yet.
    pool: Coin,
    /// Paid by each DRep registration.
    drep: Coin,
    /// Paid by each governance action proposal.
    gov_action: Coin,
}

impl DepositParams {
    fn new(prot_pps: &ConwayProtParams) -> Self {
        DepositParams {
            key: prot_pps.key_deposit,
            pool: prot_pps.pool_deposit,
            drep: prot_pps.drep_deposit,
            gov_action: prot_pps.governance_action_deposit,
        }
    }
}

/// What a tx's withdrawals, certificates, proposals and treasury donation add
/// to each side of its value balance, in lovelace.
struct BalanceAdjustments {
    /// Withdrawals and deposit refunds, which the tx consumes.
    consumed: Coin,
    /// Certificate and proposal deposits and the treasury donation, which the
    /// tx produces. Pool deposits are left out: see `pool_registrations`.
    produced: Coin,
    /// The number of distinct pools the tx registers. Each pays a pool deposit
    /// only if it is not registered yet, and is otherwise an update.
    pool_registrations: u64,
}

fn add_coins(a: Coin, b: Coin) -> Result<Coin, ValidationError> {
    a.checked_add(b).ok_or(PostAlonzo(NegativeValue))
}

/// The ledger's consumed and produced terms beyond inputs, mint, outputs and
/// fee (`getConsumedConwayValue` and `getProducedConwayValue`).
///
/// Deposits come from the protocol parameters, as in the ledger, which
/// refuses a certificate or proposal whose stated deposit differs from them:
/// each proposal pays the governance action deposit, whatever amount it
/// states (`conwayProposalsDeposits`). A refund is
/// the amount recorded when the credential registered, which phase-1 has no
/// ledger state to look up. It is taken from the certificate when the
/// certificate states it, since the ledger refuses one that states another
/// amount, and from the current key deposit for a `StakeDeregistration`,
/// which states none.
fn balance_adjustments(
    tx_body: &TransactionBody,
    deposits: &DepositParams,
) -> Result<BalanceAdjustments, ValidationError> {
    use pallas_primitives::conway::Certificate::*;

    let mut consumed: Coin = 0;
    let mut produced: Coin = 0;
    let mut pools: Vec<&PoolKeyhash> = Vec::new();

    if let Some(withdrawals) = &tx_body.withdrawals {
        for amount in withdrawals.values() {
            consumed = add_coins(consumed, *amount)?;
        }
    }
    for cert in tx_body.certificates.iter().flat_map(|certs| certs.iter()) {
        match cert {
            StakeRegistration(_)
            | Reg(..)
            | StakeRegDeleg(..)
            | VoteRegDeleg(..)
            | StakeVoteRegDeleg(..) => produced = add_coins(produced, deposits.key)?,
            StakeDeregistration(_) => consumed = add_coins(consumed, deposits.key)?,
            UnReg(_, refund) => consumed = add_coins(consumed, *refund)?,
            RegDRepCert(..) => produced = add_coins(produced, deposits.drep)?,
            UnRegDRepCert(_, refund) => consumed = add_coins(consumed, *refund)?,
            PoolRegistration { operator, .. } => {
                if !pools.contains(&operator) {
                    pools.push(operator);
                }
            }
            StakeDelegation(..)
            | PoolRetirement(..)
            | VoteDeleg(..)
            | StakeVoteDeleg(..)
            | AuthCommitteeHot(..)
            | ResignCommitteeCold(..)
            | UpdateDRepCert(..) => {}
        }
    }
    for _proposal in tx_body.proposal_procedures.iter().flat_map(|ps| ps.iter()) {
        produced = add_coins(produced, deposits.gov_action)?;
    }
    if let Some(donation) = &tx_body.donation {
        produced = add_coins(produced, u64::from(donation))?;
    }

    Ok(BalanceAdjustments {
        consumed,
        produced,
        pool_registrations: pools.len() as u64,
    })
}

/// Consumed equals produced, where the tx consumes its inputs, mint,
/// withdrawals and refunds, and produces its outputs, fee, deposits and
/// treasury donation.
///
/// Whether a pool registration pays a deposit depends on whether the pool is
/// registered already, which phase-1 cannot see without ledger state. The
/// balance is accepted when it holds with any number of the registered pools
/// paying a deposit, from none to all of them.
fn check_value_balance(
    tx_body: &TransactionBody,
    utxos: &UTxOs,
    deposits: &DepositParams,
) -> ValidationResult {
    let adjustments = balance_adjustments(tx_body, deposits)?;

    let mut input: Value = get_consumed(tx_body, utxos)?;
    if let Some(m) = &tx_body.mint {
        input = conway_add_minted_non_zero(&input, m, &PostAlonzo(NegativeValue))?;
    }
    input = conway_add_values(
        &input,
        &Value::Coin(adjustments.consumed),
        &PostAlonzo(NegativeValue),
    )?;

    let produced: Value = get_produced(tx_body)?;
    let mut output: Value = conway_add_values(
        &produced,
        &Value::Coin(add_coins(tx_body.fee, adjustments.produced)?),
        &PostAlonzo(NegativeValue),
    )?;

    for paying_pools in 0..=adjustments.pool_registrations {
        if paying_pools > 0 {
            output = conway_add_values(
                &output,
                &Value::Coin(deposits.pool),
                &PostAlonzo(NegativeValue),
            )?;
        }
        if conway_values_are_equal(&input, &output) {
            return Ok(());
        }
    }
    Err(PostAlonzo(PreservationOfValue))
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
    // A witness script that a withdrawal, certificate, vote or proposal needs
    // is not unneeded. Only inputs and mints are required to have theirs here.
    for needed in get_other_needed_script_hashes(tx_body) {
        for (covered, script_hash) in filtered_native_scripts
            .iter_mut()
            .chain(filtered_plutus_v1_scripts.iter_mut())
            .chain(filtered_plutus_v2_scripts.iter_mut())
            .chain(filtered_plutus_v3_scripts.iter_mut())
        {
            if *script_hash == needed {
                *covered = true;
            }
        }
    }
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
            return Err(PostAlonzo(UnneededPlutusV3Script));
        }
    }
    Ok(())
}

/// The script hashes that the tx's withdrawals, certificates, votes and
/// proposals need a witness for, as in the ledger's `getConwayScriptsNeeded`.
///
/// - a withdrawal from a script reward account;
/// - a certificate whose credential is a script, except a `StakeRegistration`,
///   which needs no witness, and the pool certificates, whose credential is a
///   key;
/// - a vote by a script committee member or a script DRep;
/// - a parameter change or treasury withdrawal proposal with a policy script.
///
/// A reward account that does not parse is skipped: `check_redeemers` reports
/// it.
fn get_other_needed_script_hashes(tx_body: &TransactionBody) -> Vec<ScriptHash> {
    let mut res: Vec<ScriptHash> = Vec::new();

    for account in tx_body.withdrawals.iter().flat_map(|ws| ws.keys()) {
        if let Ok(Address::Stake(addr)) = Address::from_bytes(account)
            && addr.is_script()
        {
            res.push(*addr.payload().as_hash());
        }
    }
    res.extend(
        certificates(tx_body)
            .iter()
            .filter_map(certificate_script_hash),
    );
    res.extend(
        tx_body
            .voting_procedures
            .iter()
            .flat_map(|vs| vs.keys())
            .filter_map(voter_script_hash),
    );
    res.extend(proposals(tx_body).iter().filter_map(proposal_policy_hash));
    res
}

fn certificates<'a>(tx_body: &'a TransactionBody) -> &'a [Certificate] {
    tx_body.certificates.as_ref().map_or(&[], |certs| certs)
}

fn proposals<'a>(tx_body: &'a TransactionBody) -> &'a [ProposalProcedure] {
    tx_body
        .proposal_procedures
        .as_ref()
        .map_or(&[], |proposals| proposals)
}

/// The script a certificate needs a witness from, as in the ledger's
/// `getScriptWitnessConwayTxCert`: its credential, when that is a script.
///
/// A `StakeRegistration` needs no witness, and the pool certificates have a
/// key credential.
fn certificate_script_hash(cert: &Certificate) -> Option<ScriptHash> {
    use Certificate::*;
    use pallas_primitives::StakeCredential;

    let credential = match cert {
        Reg(cred, _)
        | StakeDeregistration(cred)
        | UnReg(cred, _)
        | StakeDelegation(cred, _)
        | VoteDeleg(cred, _)
        | StakeVoteDeleg(cred, _, _)
        | StakeRegDeleg(cred, _, _)
        | VoteRegDeleg(cred, _, _)
        | StakeVoteRegDeleg(cred, _, _, _)
        | AuthCommitteeHot(cred, _)
        | ResignCommitteeCold(cred, _)
        | RegDRepCert(cred, _, _)
        | UnRegDRepCert(cred, _)
        | UpdateDRepCert(cred, _) => cred,
        StakeRegistration(_) | PoolRegistration { .. } | PoolRetirement(..) => return None,
    };
    match credential {
        StakeCredential::ScriptHash(hash) => Some(*hash),
        StakeCredential::AddrKeyhash(_) => None,
    }
}

/// The script a voter needs a witness from: a script committee member's or a
/// script DRep's. A pool votes with a key.
fn voter_script_hash(voter: &Voter) -> Option<ScriptHash> {
    match voter {
        Voter::ConstitutionalCommitteeScript(hash) | Voter::DRepScript(hash) => Some(*hash),
        Voter::ConstitutionalCommitteeKey(_) | Voter::DRepKey(_) | Voter::StakePoolKey(_) => None,
    }
}

/// The policy script a proposal needs a witness from: that of a parameter
/// change or a treasury withdrawal, when it has one.
fn proposal_policy_hash(proposal: &ProposalProcedure) -> Option<ScriptHash> {
    match &proposal.gov_action {
        GovAction::ParameterChange(_, _, Some(policy))
        | GovAction::TreasuryWithdrawals(_, Some(policy)) => Some(*policy),
        _ => None,
    }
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
    match utxos
        .get(&MultiEraInput::from_alonzo_compatible(ref_input))
        .and_then(MultiEraOutput::as_conway)
    {
        Some(TransactionOutput::Legacy(_)) => None,
        Some(TransactionOutput::PostAlonzo(output)) => {
            let script_ref_cborwrap = output.script_ref.as_ref()?;
            Some(match script_ref_cborwrap.clone().unwrap() {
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
            })
        }
        _ => None,
    }
}

fn get_script_hash_from_reference_input(
    ref_input: &TransactionInput,
    utxos: &UTxOs,
) -> Option<PolicyId> {
    match utxos
        .get(&MultiEraInput::from_alonzo_compatible(ref_input))
        .and_then(MultiEraOutput::as_conway)
    {
        Some(TransactionOutput::Legacy(_)) => None,
        Some(TransactionOutput::PostAlonzo(output)) => {
            if let Some(script_ref_cborwrap) = &output.script_ref {
                match script_ref_cborwrap.clone().unwrap() {
                    ScriptRef::NativeScript(native_script) => {
                        // First, the NativeScript header.
                        let mut val_to_hash: Vec<u8> = vec![0];
                        // Then, the CBOR content.
                        val_to_hash.extend_from_slice(native_script.raw_cbor());
                        return Some(pallas_crypto::hash::Hasher::<224>::hash(&val_to_hash));
                    }
                    ScriptRef::PlutusV1Script(plutus_v1_script) => {
                        // First, the PlutusV1Script header.
                        let mut val_to_hash: Vec<u8> = vec![1];
                        // Then, the CBOR content.
                        val_to_hash.extend_from_slice(plutus_v1_script.as_ref());
                        return Some(pallas_crypto::hash::Hasher::<224>::hash(&val_to_hash));
                    }
                    ScriptRef::PlutusV2Script(plutus_v2_script) => {
                        // First, the PlutusV2Script header.
                        let mut val_to_hash: Vec<u8> = vec![2];
                        // Then, the CBOR content.
                        val_to_hash.extend_from_slice(plutus_v2_script.as_ref());
                        return Some(pallas_crypto::hash::Hasher::<224>::hash(&val_to_hash));
                    }
                    ScriptRef::PlutusV3Script(plutus_v3_script) => {
                        // First, the PlutusV3Script header.
                        let mut val_to_hash: Vec<u8> = vec![3];
                        // Then, the CBOR content.
                        val_to_hash.extend_from_slice(plutus_v3_script.as_ref());
                        return Some(pallas_crypto::hash::Hasher::<224>::hash(&val_to_hash));
                    }
                }
            }
            None
        }
        _ => None,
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
    // Certificates and proposals are ordered sets in the ledger, so an item's
    // index is its position in the tx. Voters are the keys of a map, so a
    // voter's index is its position in the ledger's `Voter` order. `Voter`
    // derives that order (committee before DRep before pool, script before
    // key, then by hash), and `VotingProcedures`, a `BTreeMap`, iterates in it.
    let certificates = first_occurrence_indexes(certificates(tx_body))
        .zip(certificates(tx_body).iter().map(certificate_script_hash))
        .map(|entry| (pallas_primitives::conway::RedeemerTag::Cert, entry));
    let voters = tx_body
        .voting_procedures
        .iter()
        .flat_map(|vs| vs.keys())
        .map(voter_script_hash)
        .enumerate()
        .map(|entry| (pallas_primitives::conway::RedeemerTag::Vote, entry));
    let proposals = first_occurrence_indexes(proposals(tx_body))
        .zip(proposals(tx_body).iter().map(proposal_policy_hash))
        .map(|entry| (pallas_primitives::conway::RedeemerTag::Propose, entry));
    for (tag, (index, script_hash)) in certificates.chain(voters).chain(proposals) {
        if let Some(script_hash) = script_hash
            && is_phase_2_script(
                &script_hash,
                plutus_v1_scripts,
                plutus_v2_scripts,
                plutus_v3_scripts,
                reference_scripts,
            )
        {
            let key = RedeemersKey {
                tag,
                index: index as u32,
            };
            if !res.contains(&key) {
                res.push(key);
            }
        }
    }
    Ok(res)
}

/// The redeemer index of each item, in item order.
///
/// The ledger finds an item's index with `indexOf`, which returns the position
/// of the first equal item. It refuses a tx whose certificates or proposals
/// repeat, so this only matters for such a tx, where a repeated item shares
/// the index of its first occurrence.
fn first_occurrence_indexes<T: PartialEq>(items: &[T]) -> impl Iterator<Item = usize> + '_ {
    items.iter().enumerate().map(|(position, item)| {
        items
            .iter()
            .position(|earlier| earlier == item)
            .unwrap_or(position)
    })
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
            if let Some(TransactionOutput::PostAlonzo(output)) = utxos
                .get(&MultiEraInput::from_alonzo_compatible(ref_input))
                .and_then(MultiEraOutput::as_conway)
                && let Some(script_ref_cborwrap) = &output.script_ref
            {
                match script_ref_cborwrap.clone().unwrap() {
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

    mod value_balance {
        use super::*;
        use pallas_codec::utils::KeepRaw;
        use pallas_primitives::StakeCredential;
        use pallas_primitives::conway::{
            Anchor, Certificate, DRep, GovAction, PostAlonzoTransactionOutput, ProposalProcedure,
        };
        use std::collections::BTreeMap;

        const ADA: Coin = 1_000_000;
        const FEE: Coin = 200_000;

        /// The deposits on preprod in epoch 267, when the tx in
        /// `test_data/conway10.tx` was accepted.
        fn preprod_deposits() -> DepositParams {
            DepositParams {
                key: 2 * ADA,
                pool: 500 * ADA,
                drep: 500 * ADA,
                gov_action: 100_000 * ADA,
            }
        }

        fn coin_output(lovelace: Coin) -> TransactionOutput<'static> {
            TransactionOutput::PostAlonzo(KeepRaw::from(PostAlonzoTransactionOutput {
                address: Bytes::from(vec![0x61; 29]),
                value: Value::Coin(lovelace),
                datum_option: None,
                script_ref: None,
            }))
        }

        /// Balance a tx that spends one input worth `spent` into one output
        /// worth `paid_out`, with a fee of `FEE`, after `edit`.
        fn balance(
            spent: Coin,
            paid_out: Coin,
            edit: impl FnOnce(&mut TransactionBody<'static>),
        ) -> ValidationResult {
            let input = ref_input(0x01, 0);
            let spent_output = coin_output(spent);
            let mut utxos: UTxOs = HashMap::new();
            utxos.insert(
                MultiEraInput::from_alonzo_compatible(&input),
                MultiEraOutput::from_conway(&spent_output),
            );

            let mut body = empty_body();
            body.inputs = Set::from(vec![input.clone()]);
            body.outputs = vec![coin_output(paid_out)];
            body.fee = FEE;
            edit(&mut body);

            check_value_balance(&body, &utxos, &preprod_deposits())
        }

        fn assert_balanced(result: ValidationResult, what: &str) {
            if let Err(err) = result {
                panic!("{what}: expected a balanced tx, got {err:?}");
            }
        }

        fn assert_unbalanced(result: ValidationResult, what: &str) {
            assert!(
                matches!(result, Err(PostAlonzo(PreservationOfValue))),
                "{what}: expected PreservationOfValue, got {result:?}",
            );
        }

        fn key_credential() -> StakeCredential {
            StakeCredential::AddrKeyhash(Hash::from([0x22; 28]))
        }

        fn certificates(certs: Vec<Certificate>) -> Option<NonEmptySet<Certificate>> {
            Some(NonEmptySet::try_from(certs).expect("non-empty"))
        }

        fn anchor() -> Anchor {
            Anchor {
                url: String::from("https://example.com"),
                content_hash: Hash::from([0x33; 32]),
            }
        }

        fn pool_registration(operator: u8) -> Certificate {
            Certificate::PoolRegistration {
                operator: Hash::from([operator; 28]),
                vrf_keyhash: Hash::from([0x44; 32]),
                pledge: 0,
                cost: 170 * ADA,
                margin: pallas_primitives::conway::RationalNumber {
                    numerator: 0,
                    denominator: 1,
                },
                reward_account: Bytes::from(vec![0xe0; 29]),
                pool_owners: Set::from(vec![]),
                relays: vec![],
                pool_metadata: None,
            }
        }

        #[test]
        fn a_tx_without_deposits_balances_as_before() {
            assert_balanced(balance(10 * ADA, 10 * ADA - FEE, |_| {}), "plain");
            assert_unbalanced(balance(10 * ADA, 10 * ADA, |_| {}), "fee left out");
        }

        #[test]
        fn withdrawals_are_consumed() {
            let withdraw = |body: &mut TransactionBody<'static>| {
                let mut withdrawals = BTreeMap::new();
                withdrawals.insert(Bytes::from(vec![0xe0; 29]), 3 * ADA);
                withdrawals.insert(Bytes::from(vec![0xf0; 29]), 2 * ADA);
                body.withdrawals = Some(withdrawals);
            };

            assert_balanced(balance(10 * ADA, 15 * ADA - FEE, withdraw), "both");
            assert_unbalanced(balance(10 * ADA, 13 * ADA - FEE, withdraw), "only one");
            assert_unbalanced(balance(10 * ADA, 10 * ADA - FEE, withdraw), "neither");
        }

        #[test]
        fn stake_registrations_pay_the_key_deposit() {
            let cred = key_credential;
            let pool = Hash::from([0x55; 28]);
            let registrations = [
                Certificate::StakeRegistration(cred()),
                Certificate::Reg(cred(), 2 * ADA),
                Certificate::StakeRegDeleg(cred(), pool, 2 * ADA),
                Certificate::VoteRegDeleg(cred(), DRep::Abstain, 2 * ADA),
                Certificate::StakeVoteRegDeleg(cred(), pool, DRep::Abstain, 2 * ADA),
            ];

            for cert in registrations {
                let what = format!("{cert:?}");
                let register = |body: &mut TransactionBody<'static>| {
                    body.certificates = certificates(vec![cert.clone()]);
                };
                assert_balanced(balance(10 * ADA, 8 * ADA - FEE, register), &what);
                assert_unbalanced(balance(10 * ADA, 10 * ADA - FEE, register), &what);
            }
        }

        /// The deposit comes from the protocol parameters, as in the ledger,
        /// not from the amount the certificate states.
        #[test]
        fn a_registration_pays_the_deposit_of_the_parameters() {
            let register = |body: &mut TransactionBody<'static>| {
                body.certificates = certificates(vec![Certificate::Reg(key_credential(), 5 * ADA)]);
            };

            assert_balanced(balance(10 * ADA, 8 * ADA - FEE, register), "parameters");
            assert_unbalanced(balance(10 * ADA, 5 * ADA - FEE, register), "certificate");
        }

        #[test]
        fn stake_deregistrations_are_refunded() {
            // A legacy deregistration states no amount: the key deposit is refunded.
            let legacy = |body: &mut TransactionBody<'static>| {
                body.certificates =
                    certificates(vec![Certificate::StakeDeregistration(key_credential())]);
            };
            assert_balanced(balance(10 * ADA, 12 * ADA - FEE, legacy), "legacy");
            assert_unbalanced(balance(10 * ADA, 10 * ADA - FEE, legacy), "legacy");

            // A Conway deregistration states the deposit it refunds.
            let conway = |body: &mut TransactionBody<'static>| {
                body.certificates =
                    certificates(vec![Certificate::UnReg(key_credential(), 3 * ADA)]);
            };
            assert_balanced(balance(10 * ADA, 13 * ADA - FEE, conway), "stated");
            assert_unbalanced(balance(10 * ADA, 12 * ADA - FEE, conway), "stated");
        }

        #[test]
        fn drep_registration_pays_the_drep_deposit_and_unregistration_refunds_it() {
            let register = |body: &mut TransactionBody<'static>| {
                body.certificates = certificates(vec![Certificate::RegDRepCert(
                    key_credential(),
                    500 * ADA,
                    Some(anchor()),
                )]);
            };
            assert_balanced(balance(600 * ADA, 100 * ADA - FEE, register), "register");
            assert_unbalanced(balance(600 * ADA, 600 * ADA - FEE, register), "register");

            let unregister = |body: &mut TransactionBody<'static>| {
                body.certificates = certificates(vec![Certificate::UnRegDRepCert(
                    key_credential(),
                    400 * ADA,
                )]);
            };
            assert_balanced(balance(10 * ADA, 410 * ADA - FEE, unregister), "unregister");
            assert_unbalanced(balance(10 * ADA, 510 * ADA - FEE, unregister), "unregister");
        }

        #[test]
        fn a_registration_and_deregistration_in_one_tx_cancel_out() {
            let both = |body: &mut TransactionBody<'static>| {
                body.certificates = certificates(vec![
                    Certificate::Reg(key_credential(), 2 * ADA),
                    Certificate::UnReg(key_credential(), 2 * ADA),
                ]);
            };
            assert_balanced(balance(10 * ADA, 10 * ADA - FEE, both), "cancel out");
        }

        #[test]
        fn certificates_without_deposits_move_no_value() {
            let cred = key_credential;
            let pool = Hash::from([0x55; 28]);
            let certs = vec![
                Certificate::StakeDelegation(cred(), pool),
                Certificate::PoolRetirement(pool, 300),
                Certificate::VoteDeleg(cred(), DRep::NoConfidence),
                Certificate::StakeVoteDeleg(cred(), pool, DRep::Abstain),
                Certificate::AuthCommitteeHot(cred(), cred()),
                Certificate::ResignCommitteeCold(cred(), None),
                Certificate::UpdateDRepCert(cred(), Some(anchor())),
            ];
            let delegate = |body: &mut TransactionBody<'static>| {
                body.certificates = certificates(certs);
            };
            assert_balanced(balance(10 * ADA, 10 * ADA - FEE, delegate), "no deposits");
        }

        fn propose(deposits: &'static [Coin]) -> impl FnOnce(&mut TransactionBody<'static>) {
            move |body: &mut TransactionBody<'static>| {
                let proposals: Vec<ProposalProcedure> = deposits
                    .iter()
                    .map(|deposit| ProposalProcedure {
                        deposit: *deposit,
                        reward_account: Bytes::from(vec![0xe0; 29]),
                        gov_action: GovAction::Information,
                        anchor: anchor(),
                    })
                    .collect();
                body.proposal_procedures =
                    Some(NonEmptySet::try_from(proposals).expect("non-empty"));
            }
        }

        #[test]
        fn proposals_pay_the_governance_action_deposit() {
            let one = propose(&[100_000 * ADA]);
            assert_balanced(balance(100_010 * ADA, 10 * ADA - FEE, one), "deposit");
            let one = propose(&[100_000 * ADA]);
            assert_unbalanced(balance(100_010 * ADA, 100_010 * ADA - FEE, one), "none");

            let two = propose(&[100_000 * ADA, 100_000 * ADA]);
            assert_balanced(balance(200_010 * ADA, 10 * ADA - FEE, two), "two deposits");
        }

        /// The deposit comes from the protocol parameters, as in the ledger's
        /// `conwayProposalsDeposits`, not from the amount the proposal states.
        #[test]
        fn a_proposal_pays_the_deposit_of_the_parameters() {
            let understated = propose(&[ADA]);
            assert_balanced(
                balance(100_010 * ADA, 10 * ADA - FEE, understated),
                "parameters",
            );
            let understated = propose(&[ADA]);
            assert_unbalanced(
                balance(100_010 * ADA, 100_009 * ADA - FEE, understated),
                "stated amount",
            );
        }

        #[test]
        fn the_treasury_donation_is_produced() {
            let donate = |body: &mut TransactionBody<'static>| {
                body.donation = Some(PositiveCoin::try_from(ADA).expect("positive"));
            };
            assert_balanced(balance(10 * ADA, 9 * ADA - FEE, donate), "donated");
            assert_unbalanced(balance(10 * ADA, 10 * ADA - FEE, donate), "kept");
        }

        /// Without ledger state, a pool registration may be a new pool, which
        /// pays a deposit, or an update, which does not.
        #[test]
        fn a_pool_registration_may_pay_a_deposit_or_not() {
            let one_pool = |body: &mut TransactionBody<'static>| {
                body.certificates = certificates(vec![pool_registration(0x66)]);
            };
            assert_balanced(balance(600 * ADA, 600 * ADA - FEE, one_pool), "an update");
            assert_balanced(balance(600 * ADA, 100 * ADA - FEE, one_pool), "a new pool");
            assert_unbalanced(
                balance(600 * ADA, 350 * ADA - FEE, one_pool),
                "half a deposit",
            );

            // The same pool registered twice pays at most one deposit.
            let same_pool_twice = |body: &mut TransactionBody<'static>| {
                body.certificates =
                    certificates(vec![pool_registration(0x66), pool_registration(0x66)]);
            };
            assert_balanced(balance(1100 * ADA, 600 * ADA - FEE, same_pool_twice), "one");
            assert_unbalanced(balance(1100 * ADA, 100 * ADA - FEE, same_pool_twice), "two");

            // Two pools pay none, one or two deposits.
            let two_pools = |body: &mut TransactionBody<'static>| {
                body.certificates =
                    certificates(vec![pool_registration(0x66), pool_registration(0x77)]);
            };
            for deposits in 0..=2 {
                let paid_out = 1600 * ADA - deposits * 500 * ADA - FEE;
                assert_balanced(balance(1600 * ADA, paid_out, two_pools), "two pools");
            }
            assert_unbalanced(balance(1600 * ADA, 100 * ADA - FEE, two_pools), "three");
        }

        /// Preprod tx 7e6700df6212c98e4f5ec6f302dcc06f93f9641098eea2540c5b8cdadbf71a89
        /// registers a Plutus V3 stake credential with `vote_reg_deleg_cert`, paying
        /// the 2 ADA key deposit, and is on chain.
        fn preprod_vote_reg_deleg_tx() -> Tx<'static> {
            let bytes = hex::decode(include_str!("../../../test_data/conway10.tx"))
                .expect("fixture is hex");
            let bytes: &'static [u8] = Box::leak(bytes.into_boxed_slice());
            let tx: Tx<'static> = minicbor::decode(bytes).expect("fixture decodes");
            assert_eq!(
                hex::encode(tx.transaction_body.original_hash()),
                "7e6700df6212c98e4f5ec6f302dcc06f93f9641098eea2540c5b8cdadbf71a89",
            );
            tx
        }

        /// The UTxO the preprod tx spends, as on chain: output 1 of
        /// ca50ae63a4e887487d73955b785a031838b5920282a0011993df5bc31d489a00,
        /// a legacy output holding 5519.301754 ADA and 279717442222 USDCx.
        const PREPROD_SPENT_OUTPUT: &str = "82583900330b9f31f077e9365092258dfcfed7c599f5eae7044a9e459bd7469b048d3354027a3de3f4398934018ff43952e04a76aa1cb170ca72d183821b0000000148f9dc7aa1581c31dde3db98ad05feb688d4dbb146b3b6054e1246cbcef98c79b0bf66a14555534443781b00000041207572ae";

        /// The UTxO the preprod tx gives as collateral, as on chain: output 6
        /// of 5e9a3f5f17dac33d2869222790d24a7129e6fc1cf195c1267028ab0db1db2850, a
        /// legacy output holding 5 ADA at the same key address.
        const PREPROD_COLLATERAL_OUTPUT: &str = "82583900330b9f31f077e9365092258dfcfed7c599f5eae7044a9e459bd7469b048d3354027a3de3f4398934018ff43952e04a76aa1cb170ca72d1831a004c4b40";

        /// An on-chain output, as `hex`, at `tx_id#index`.
        fn preprod_utxo(
            tx_id: &str,
            index: u64,
            hex_output: &str,
        ) -> (MultiEraInput<'static>, MultiEraOutput<'static>) {
            let bytes = hex::decode(hex_output).expect("output is hex");
            let bytes: &'static [u8] = Box::leak(bytes.into_boxed_slice());
            let output: &'static TransactionOutput =
                Box::leak(Box::new(minicbor::decode(bytes).expect("output decodes")));
            let input: &'static TransactionInput = Box::leak(Box::new(TransactionInput {
                transaction_id: tx_id.parse().expect("hash parses"),
                index,
            }));
            (
                MultiEraInput::from_alonzo_compatible(input),
                MultiEraOutput::from_conway(output),
            )
        }

        /// The preprod tx's UTxO set: the output it spends and its collateral.
        fn preprod_utxos(tx: &Tx) -> UTxOs<'static> {
            const SPENT_TX: &str =
                "ca50ae63a4e887487d73955b785a031838b5920282a0011993df5bc31d489a00";
            const COLLATERAL_TX: &str =
                "5e9a3f5f17dac33d2869222790d24a7129e6fc1cf195c1267028ab0db1db2850";
            let ids = |inputs: &[TransactionInput]| {
                inputs
                    .iter()
                    .map(|input| (input.transaction_id.to_string(), input.index))
                    .collect::<Vec<_>>()
            };
            assert_eq!(
                ids(&tx.transaction_body.inputs),
                vec![(SPENT_TX.to_string(), 1)]
            );
            assert_eq!(
                ids(tx
                    .transaction_body
                    .collateral
                    .as_deref()
                    .expect("collateral")),
                vec![(COLLATERAL_TX.to_string(), 6)]
            );

            HashMap::from([
                preprod_utxo(SPENT_TX, 1, PREPROD_SPENT_OUTPUT),
                preprod_utxo(COLLATERAL_TX, 6, PREPROD_COLLATERAL_OUTPUT),
            ])
        }

        #[test]
        fn the_preprod_vote_reg_deleg_tx_balances_with_its_deposit() {
            let tx = preprod_vote_reg_deleg_tx();
            let utxos = preprod_utxos(&tx);

            assert_balanced(
                check_value_balance(&tx.transaction_body, &utxos, &preprod_deposits()),
                "preprod tx",
            );

            let other_key_deposit = DepositParams {
                key: 3 * ADA,
                ..preprod_deposits()
            };
            assert_unbalanced(
                check_value_balance(&tx.transaction_body, &utxos, &other_key_deposit),
                "another key deposit",
            );
        }

        #[test]
        fn the_preprod_vote_reg_deleg_tx_needs_its_script() {
            let tx = preprod_vote_reg_deleg_tx();
            let v3_scripts: Vec<PolicyId> = tx
                .transaction_witness_set
                .plutus_v3_script
                .iter()
                .flat_map(|scripts| scripts.iter())
                .map(compute_plutus_v3_script_hash)
                .collect();
            assert_eq!(v3_scripts.len(), 1, "the tx carries its script inline");

            let utxos: UTxOs = HashMap::new();
            let result = check_needed_scripts(
                &tx.transaction_body,
                &utxos,
                &[],
                &[],
                &[],
                &v3_scripts,
                &[],
            );
            assert!(
                result.is_ok(),
                "expected the script to be needed, got {result:?}"
            );
        }

        /// The tx's one redeemer is a `Cert` redeemer for its certificate, and
        /// its whole witness set checks out.
        #[test]
        fn the_preprod_vote_reg_deleg_tx_has_the_redeemer_its_certificate_needs() {
            let tx = preprod_vote_reg_deleg_tx();
            let utxos = preprod_utxos(&tx);

            let result = check_witness_set(&tx, &utxos);
            assert!(
                result.is_ok(),
                "expected a valid witness set, got {result:?}"
            );
        }
    }

    mod needed_scripts {
        use super::*;
        use pallas_primitives::StakeCredential;
        use pallas_primitives::conway::{
            Certificate, DRep, GovAction, GovActionId, ProposalProcedure, Vote, Voter,
            VotingProcedure,
        };
        use std::collections::BTreeMap;

        const SCRIPT: [u8; 28] = [0x99; 28];

        fn script() -> ScriptHash {
            Hash::from(SCRIPT)
        }

        /// Check a body whose only script witness is a native script with
        /// hash `SCRIPT`, which no input or mint needs.
        fn check_native(body: &TransactionBody) -> ValidationResult {
            let utxos: UTxOs = HashMap::new();
            check_needed_scripts(body, &utxos, &[script()], &[], &[], &[], &[])
        }

        fn assert_needed(result: ValidationResult, what: &str) {
            assert!(
                result.is_ok(),
                "{what}: expected the script to be needed, got {result:?}"
            );
        }

        fn assert_unneeded(result: ValidationResult, what: &str) {
            assert!(
                matches!(result, Err(PostAlonzo(UnneededNativeScript))),
                "{what}: expected UnneededNativeScript, got {result:?}",
            );
        }

        #[test]
        fn a_script_nothing_needs_is_unneeded() {
            assert_unneeded(check_native(&empty_body()), "no use");
        }

        #[test]
        fn a_plutus_v3_script_nothing_needs_is_reported_as_v3() {
            let utxos: UTxOs = HashMap::new();
            let result =
                check_needed_scripts(&empty_body(), &utxos, &[], &[], &[], &[script()], &[]);
            assert!(
                matches!(result, Err(PostAlonzo(UnneededPlutusV3Script))),
                "expected UnneededPlutusV3Script, got {result:?}",
            );
        }

        #[test]
        fn a_withdrawal_from_a_script_account_needs_its_script() {
            let withdraw_from = |header: u8| {
                let mut account = vec![header];
                account.extend_from_slice(&SCRIPT);
                let mut body = empty_body();
                body.withdrawals = Some(BTreeMap::from([(Bytes::from(account), 0)]));
                body
            };

            assert_needed(check_native(&withdraw_from(0xf0)), "script account");
            // The same hash as a key credential is not a script.
            assert_unneeded(check_native(&withdraw_from(0xe0)), "key account");
        }

        #[test]
        fn certificates_with_a_script_credential_need_its_script() {
            let cred = || StakeCredential::ScriptHash(script());
            let pool = Hash::from([0x55; 28]);
            let witnessed = [
                Certificate::Reg(cred(), 2_000_000),
                Certificate::StakeDeregistration(cred()),
                Certificate::UnReg(cred(), 2_000_000),
                Certificate::StakeDelegation(cred(), pool),
                Certificate::VoteDeleg(cred(), DRep::Abstain),
                Certificate::StakeVoteDeleg(cred(), pool, DRep::Abstain),
                Certificate::StakeRegDeleg(cred(), pool, 2_000_000),
                Certificate::VoteRegDeleg(cred(), DRep::Abstain, 2_000_000),
                Certificate::StakeVoteRegDeleg(cred(), pool, DRep::Abstain, 2_000_000),
                Certificate::AuthCommitteeHot(cred(), StakeCredential::AddrKeyhash(pool)),
                Certificate::ResignCommitteeCold(cred(), None),
                Certificate::RegDRepCert(cred(), 500_000_000, None),
                Certificate::UnRegDRepCert(cred(), 500_000_000),
                Certificate::UpdateDRepCert(cred(), None),
            ];

            for cert in witnessed {
                let what = format!("{cert:?}");
                let mut body = empty_body();
                body.certificates = Some(NonEmptySet::try_from(vec![cert]).expect("non-empty"));
                assert_needed(check_native(&body), &what);
            }

            // A legacy registration needs no witness, so not its script.
            let mut body = empty_body();
            body.certificates = Some(
                NonEmptySet::try_from(vec![Certificate::StakeRegistration(cred())])
                    .expect("non-empty"),
            );
            assert_unneeded(check_native(&body), "StakeRegistration");
        }

        #[test]
        fn a_script_voter_needs_its_script() {
            let vote_as = |voter: Voter| {
                let action = GovActionId {
                    transaction_id: Hash::from([0x12; 32]),
                    action_index: 0,
                };
                let procedure = VotingProcedure {
                    vote: Vote::Yes,
                    anchor: None,
                };
                let mut body = empty_body();
                body.voting_procedures = Some(BTreeMap::from([(
                    voter,
                    BTreeMap::from([(action, procedure)]),
                )]));
                body
            };

            assert_needed(
                check_native(&vote_as(Voter::ConstitutionalCommitteeScript(script()))),
                "committee script",
            );
            assert_needed(
                check_native(&vote_as(Voter::DRepScript(script()))),
                "DRep script",
            );
            assert_unneeded(check_native(&vote_as(Voter::DRepKey(script()))), "DRep key");
        }

        #[test]
        fn a_proposal_with_a_policy_needs_its_script() {
            let propose = |gov_action: GovAction| {
                let proposal = ProposalProcedure {
                    deposit: 100_000_000_000,
                    reward_account: Bytes::from(vec![0xe0; 29]),
                    gov_action,
                    anchor: pallas_primitives::conway::Anchor {
                        url: String::from("https://example.com"),
                        content_hash: Hash::from([0x33; 32]),
                    },
                };
                let mut body = empty_body();
                body.proposal_procedures =
                    Some(NonEmptySet::try_from(vec![proposal]).expect("non-empty"));
                body
            };

            assert_needed(
                check_native(&propose(GovAction::TreasuryWithdrawals(
                    BTreeMap::new(),
                    Some(script()),
                ))),
                "treasury withdrawal policy",
            );
            assert_unneeded(
                check_native(&propose(GovAction::TreasuryWithdrawals(
                    BTreeMap::new(),
                    None,
                ))),
                "no policy",
            );
        }
    }

    mod redeemer_pointers {
        use super::*;
        use pallas_primitives::StakeCredential;
        use pallas_primitives::conway::{
            Anchor, DRep, GovActionId, RedeemerTag, Vote, VotingProcedure,
        };
        use std::collections::BTreeMap;

        /// A Plutus V3 script the tx carries.
        fn plutus() -> ScriptHash {
            Hash::from([0x99; 28])
        }

        /// A native script, or any hash that is not a Plutus script's.
        fn native() -> ScriptHash {
            Hash::from([0x11; 28])
        }

        fn key_hash(byte: u8) -> Hash<28> {
            Hash::from([byte; 28])
        }

        fn key(tag: RedeemerTag, index: u32) -> RedeemersKey {
            RedeemersKey { tag, index }
        }

        /// The redeemer pointers of `body` when `plutus()` is a V3 witness
        /// script.
        fn pointers(body: &TransactionBody) -> Vec<RedeemersKey> {
            let utxos: UTxOs = HashMap::new();
            mk_plutus_script_redeemer_pointers(&[], &[], &[plutus()], &[], body, &utxos)
                .expect("pointers")
        }

        fn with_certificates(certs: Vec<Certificate>) -> TransactionBody<'static> {
            let mut body = empty_body();
            body.certificates = Some(NonEmptySet::try_from(certs).expect("non-empty"));
            body
        }

        fn with_voters(voters: Vec<Voter>) -> TransactionBody<'static> {
            let action = GovActionId {
                transaction_id: Hash::from([0x12; 32]),
                action_index: 0,
            };
            let procedure = VotingProcedure {
                vote: Vote::Yes,
                anchor: None,
            };
            let mut body = empty_body();
            body.voting_procedures = Some(
                voters
                    .into_iter()
                    .map(|voter| (voter, BTreeMap::from([(action.clone(), procedure.clone())])))
                    .collect(),
            );
            body
        }

        fn proposal(gov_action: GovAction) -> ProposalProcedure {
            ProposalProcedure {
                deposit: 100_000_000_000,
                reward_account: Bytes::from(vec![0xe0; 29]),
                gov_action,
                anchor: Anchor {
                    url: String::from("https://example.com"),
                    content_hash: Hash::from([0x33; 32]),
                },
            }
        }

        fn with_proposals(proposals: Vec<ProposalProcedure>) -> TransactionBody<'static> {
            let mut body = empty_body();
            body.proposal_procedures = Some(NonEmptySet::try_from(proposals).expect("non-empty"));
            body
        }

        #[test]
        fn a_certificate_with_a_plutus_credential_gets_a_pointer_at_its_position() {
            let pool = key_hash(0x55);
            let body = with_certificates(vec![
                Certificate::StakeRegistration(StakeCredential::AddrKeyhash(key_hash(1))),
                Certificate::StakeDelegation(StakeCredential::ScriptHash(plutus()), pool),
                Certificate::VoteDeleg(StakeCredential::ScriptHash(native()), DRep::Abstain),
                Certificate::UnReg(StakeCredential::ScriptHash(plutus()), 2_000_000),
            ]);

            assert_eq!(
                pointers(&body),
                vec![key(RedeemerTag::Cert, 1), key(RedeemerTag::Cert, 3)]
            );
        }

        #[test]
        fn every_witnessed_certificate_kind_gets_a_pointer() {
            let cred = || StakeCredential::ScriptHash(plutus());
            let pool = key_hash(0x55);
            let certs = vec![
                Certificate::Reg(cred(), 2_000_000),
                Certificate::StakeDeregistration(cred()),
                Certificate::UnReg(cred(), 2_000_000),
                Certificate::StakeDelegation(cred(), pool),
                Certificate::VoteDeleg(cred(), DRep::Abstain),
                Certificate::StakeVoteDeleg(cred(), pool, DRep::Abstain),
                Certificate::StakeRegDeleg(cred(), pool, 2_000_000),
                Certificate::VoteRegDeleg(cred(), DRep::Abstain, 2_000_000),
                Certificate::StakeVoteRegDeleg(cred(), pool, DRep::Abstain, 2_000_000),
                Certificate::AuthCommitteeHot(cred(), StakeCredential::AddrKeyhash(pool)),
                Certificate::ResignCommitteeCold(cred(), None),
                Certificate::RegDRepCert(cred(), 500_000_000, None),
                Certificate::UnRegDRepCert(cred(), 500_000_000),
                Certificate::UpdateDRepCert(cred(), None),
            ];
            let expected: Vec<RedeemersKey> = (0..certs.len() as u32)
                .map(|index| key(RedeemerTag::Cert, index))
                .collect();

            assert_eq!(pointers(&with_certificates(certs)), expected);
        }

        #[test]
        fn a_legacy_registration_gets_no_pointer() {
            let body = with_certificates(vec![Certificate::StakeRegistration(
                StakeCredential::ScriptHash(plutus()),
            )]);

            assert_eq!(pointers(&body), vec![]);
        }

        #[test]
        fn a_plutus_reference_script_gets_a_certificate_pointer() {
            let body = with_certificates(vec![Certificate::Reg(
                StakeCredential::ScriptHash(plutus()),
                2_000_000,
            )]);
            let utxos: UTxOs = HashMap::new();
            let by_reference =
                mk_plutus_script_redeemer_pointers(&[], &[], &[], &[plutus()], &body, &utxos)
                    .expect("pointers");

            assert_eq!(by_reference, vec![key(RedeemerTag::Cert, 0)]);
        }

        #[test]
        fn a_repeated_certificate_points_at_its_first_occurrence() {
            let deleg =
                Certificate::VoteDeleg(StakeCredential::ScriptHash(plutus()), DRep::Abstain);
            let body = with_certificates(vec![
                deleg.clone(),
                Certificate::StakeRegistration(StakeCredential::AddrKeyhash(key_hash(1))),
                deleg,
            ]);

            assert_eq!(pointers(&body), vec![key(RedeemerTag::Cert, 0)]);
        }

        /// The ledger orders voters committee, DRep, pool, and within each a
        /// script before a key, then by hash. The tx lists them in another
        /// order here.
        #[test]
        fn vote_pointers_follow_the_ledger_voter_order() {
            let body = with_voters(vec![
                Voter::StakePoolKey(key_hash(1)),
                Voter::DRepScript(plutus()),
                Voter::DRepKey(key_hash(2)),
                Voter::ConstitutionalCommitteeKey(key_hash(3)),
                Voter::ConstitutionalCommitteeScript(plutus()),
            ]);

            // 0: committee script, 1: committee key, 2: DRep script,
            // 3: DRep key, 4: pool.
            assert_eq!(
                pointers(&body),
                vec![key(RedeemerTag::Vote, 0), key(RedeemerTag::Vote, 2)]
            );
        }

        #[test]
        fn script_voters_of_one_kind_are_ordered_by_hash() {
            // native() sorts before plutus(), so the Plutus DRep is second.
            let body = with_voters(vec![
                Voter::DRepScript(plutus()),
                Voter::DRepScript(native()),
            ]);

            assert_eq!(pointers(&body), vec![key(RedeemerTag::Vote, 1)]);
        }

        #[test]
        fn a_proposal_with_a_plutus_policy_gets_a_pointer_at_its_position() {
            let body = with_proposals(vec![
                proposal(GovAction::Information),
                proposal(GovAction::TreasuryWithdrawals(
                    BTreeMap::new(),
                    Some(plutus()),
                )),
                proposal(GovAction::TreasuryWithdrawals(
                    BTreeMap::new(),
                    Some(native()),
                )),
                proposal(GovAction::TreasuryWithdrawals(BTreeMap::new(), None)),
            ]);

            assert_eq!(pointers(&body), vec![key(RedeemerTag::Propose, 1)]);
        }

        #[test]
        fn certificate_vote_and_proposal_redeemers_must_match_their_pointers() {
            let mut body = with_certificates(vec![Certificate::Reg(
                StakeCredential::ScriptHash(plutus()),
                2_000_000,
            )]);
            body.voting_procedures =
                with_voters(vec![Voter::DRepScript(plutus())]).voting_procedures;
            body.proposal_procedures = with_proposals(vec![proposal(
                GovAction::TreasuryWithdrawals(BTreeMap::new(), Some(plutus())),
            )])
            .proposal_procedures;
            let needed = pointers(&body);
            let all = [
                key(RedeemerTag::Cert, 0),
                key(RedeemerTag::Vote, 0),
                key(RedeemerTag::Propose, 0),
            ];

            assert!(redeemer_key_coincide(&all, &needed).is_ok());
            for missing in &all {
                let given: Vec<RedeemersKey> =
                    all.iter().filter(|k| *k != missing).cloned().collect();
                assert!(
                    matches!(
                        redeemer_key_coincide(&given, &needed),
                        Err(PostAlonzo(RedeemerMissing))
                    ),
                    "without {missing:?}",
                );
            }
            let extra = [all.as_slice(), &[key(RedeemerTag::Vote, 1)]].concat();
            assert!(matches!(
                redeemer_key_coincide(&extra, &needed),
                Err(PostAlonzo(UnneededRedeemer))
            ));
        }
    }

    fn empty_body() -> TransactionBody<'static> {
        TransactionBody {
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
            reference_inputs: None,
            voting_procedures: None,
            proposal_procedures: None,
            treasury_value: None,
            donation: None,
        }
    }
}
