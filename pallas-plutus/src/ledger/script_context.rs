use super::{error::Error, to_plutus_data::MintValue};
use itertools::Itertools;
use pallas_addresses::{Address, StakePayload};
use pallas_codec::utils::{Bytes, KeyValuePairs, NonEmptySet, PositiveCoin};
use pallas_crypto::hash::Hash;
use pallas_primitives::{
    alonzo,
    conway::{
        AddrKeyhash, Certificate, Coin, DatumHash, DatumOption, GovAction, GovActionId, Mint,
        NativeScript, PlutusData, PlutusScript, PolicyId, PostAlonzoTransactionOutput,
        ProposalProcedure, Redeemer, RedeemerTag, RedeemersKey, RequiredSigners, RewardAccount,
        ScriptHash, ScriptRef, StakeCredential, TransactionBody, TransactionInput,
        TransactionOutput, Tx, Value, Voter, VotingProcedure, WitnessSet,
    },
};
use pallas_traverse::{ComputeHash, MultiEraTx, OriginalHash, withdrawals::cmp_reward_accounts};
use std::collections::BTreeMap;
use std::{cmp::Ordering, collections::HashMap, ops::Deref};

#[derive(Debug, PartialEq, Clone)]
pub struct ResolvedInput<'a> {
    pub input: TransactionInput,
    pub output: TransactionOutput<'a>,
}

#[derive(Debug, PartialEq, Clone)]
pub struct TxInInfo<'a> {
    pub out_ref: TransactionInput,
    pub resolved: TransactionOutput<'a>,
}

pub fn output_address(output: &TransactionOutput) -> Address {
    match output {
        TransactionOutput::Legacy(x) => Address::from_bytes(&x.address).unwrap(),
        TransactionOutput::PostAlonzo(x) => Address::from_bytes(&x.address).unwrap(),
    }
}

pub fn output_datum<'a>(output: &'a TransactionOutput<'a>) -> Option<DatumOption<'a>> {
    match output {
        TransactionOutput::Legacy(x) => x.datum_hash.map(DatumOption::Hash),
        TransactionOutput::PostAlonzo(x) => x.datum_option.clone().map(|x| x.unwrap()),
    }
}

/// The ScriptPurpose is part of the ScriptContext is the case of Plutus V1 and
/// V2. It is superseded by the ScriptInfo in PlutusV3.
#[derive(Debug, PartialEq, Eq, Clone)]
pub enum ScriptInfo<T> {
    Minting(PolicyId),
    Spending(TransactionInput, T),
    Rewarding(StakeCredential),
    Certifying(usize, Certificate),
    Voting(Voter),
    Proposing(usize, ProposalProcedure),
}

pub type ScriptPurpose = ScriptInfo<()>;

impl ScriptPurpose {
    pub fn into_script_info<T>(self, datum: T) -> ScriptInfo<T> {
        match self {
            Self::Minting(policy_id) => ScriptInfo::Minting(policy_id),
            Self::Spending(transaction_output, ()) => {
                ScriptInfo::Spending(transaction_output, datum)
            }
            Self::Rewarding(stake_credential) => ScriptInfo::Rewarding(stake_credential),
            Self::Certifying(ix, certificate) => ScriptInfo::Certifying(ix, certificate),
            Self::Voting(voter) => ScriptInfo::Voting(voter),
            Self::Proposing(ix, procedure) => ScriptInfo::Proposing(ix, procedure),
        }
    }
}

#[derive(Debug, PartialEq, Clone)]
pub enum ScriptVersion {
    Native(NativeScript),
    V1(PlutusScript<1>),
    V2(PlutusScript<2>),
    V3(PlutusScript<3>),
}

pub struct DataLookupTable {
    datum: HashMap<DatumHash, PlutusData>,
    scripts: HashMap<ScriptHash, ScriptVersion>,
}

impl DataLookupTable {
    pub fn from_transaction(tx: &MultiEraTx, utxos: &[ResolvedInput]) -> DataLookupTable {
        let mut datum = HashMap::new();
        let mut scripts = HashMap::new();

        // discovery in witness set

        for plutus_data in tx.plutus_data() {
            datum.insert(plutus_data.original_hash(), plutus_data.clone().unwrap());
        }

        // `ScriptVersion::Native` holds the script type every era through Conway
        // shares, and phase 2 evaluation covers those eras. A native script of any
        // other shape does not reach the table.
        for script in tx.multi_era_native_scripts() {
            if let Some(native) = script.as_alonzo_compatible() {
                scripts.insert(script.hash(), ScriptVersion::Native(native.clone()));
            }
        }

        for script in tx.plutus_v1_scripts() {
            scripts.insert(script.compute_hash(), ScriptVersion::V1(script.clone()));
        }

        for script in tx.plutus_v2_scripts() {
            scripts.insert(script.compute_hash(), ScriptVersion::V2(script.clone()));
        }

        for script in tx.plutus_v3_scripts() {
            scripts.insert(script.compute_hash(), ScriptVersion::V3(script.clone()));
        }

        // discovery in utxos (script ref)

        for utxo in utxos.iter() {
            match &utxo.output {
                TransactionOutput::Legacy(_) => {}
                TransactionOutput::PostAlonzo(output) => {
                    if let Some(script) = &output.script_ref {
                        match &script.0 {
                            ScriptRef::NativeScript(ns) => {
                                scripts.insert(
                                    ns.original_hash(),
                                    ScriptVersion::Native(ns.clone().unwrap()),
                                );
                            }
                            ScriptRef::PlutusV1Script(v1) => {
                                scripts.insert(v1.compute_hash(), ScriptVersion::V1(v1.clone()));
                            }
                            ScriptRef::PlutusV2Script(v2) => {
                                scripts.insert(v2.compute_hash(), ScriptVersion::V2(v2.clone()));
                            }
                            ScriptRef::PlutusV3Script(v3) => {
                                scripts.insert(v3.compute_hash(), ScriptVersion::V3(v3.clone()));
                            }
                        }
                    }
                }
            }
        }

        DataLookupTable { datum, scripts }
    }
}

impl DataLookupTable {
    pub fn from_parts(
        datum: HashMap<DatumHash, PlutusData>,
        scripts: HashMap<ScriptHash, ScriptVersion>,
    ) -> Self {
        DataLookupTable { datum, scripts }
    }

    pub fn scripts(&self) -> HashMap<ScriptHash, ScriptVersion> {
        self.scripts.clone()
    }

    pub fn drain_datums(&mut self, drain: impl FnMut(&mut PlutusData)) {
        let mut drain = drain;
        for datum in self.datum.values_mut() {
            drain(datum);
        }
    }
}

#[derive(Debug, PartialEq, Clone)]
pub struct TxInfoV1<'a> {
    pub inputs: Vec<TxInInfo<'a>>,
    pub outputs: Vec<TransactionOutput<'a>>,
    pub fee: Value,
    pub mint: MintValue,
    pub certificates: Vec<Certificate>,
    pub withdrawals: Vec<(Address, Coin)>,
    pub valid_range: TimeRange,
    pub signatories: Vec<AddrKeyhash>,
    pub data: Vec<(DatumHash, PlutusData)>,
    pub redeemers: KeyValuePairs<ScriptPurpose, Redeemer>,
    pub id: Hash<32>,
}

impl TxInfoV1<'_> {
    pub fn from_transaction<'a>(
        tx: &'a Tx<'a>,
        utxos: &'a [ResolvedInput<'a>],
        slot_config: &SlotConfig,
    ) -> Result<TxInfo<'a>, Error> {
        Self::from_transaction_inner(tx, utxos, slot_config, true)
    }

    /// Builds a [`TxInfoV1`] while keeping all raw duplicate redeemer entries
    /// instead of applying last-wins deduplication.
    pub fn from_transaction_raw_redeemers<'a>(
        tx: &'a Tx<'a>,
        utxos: &'a [ResolvedInput<'a>],
        slot_config: &SlotConfig,
    ) -> Result<TxInfo<'a>, Error> {
        Self::from_transaction_inner(tx, utxos, slot_config, false)
    }

    fn from_transaction_inner<'a>(
        tx: &'a Tx<'a>,
        utxos: &'a [ResolvedInput<'a>],
        slot_config: &SlotConfig,
        deduplicate_redeemers: bool,
    ) -> Result<TxInfo<'a>, Error> {
        let inputs = get_tx_in_info_v1(&tx.transaction_body.inputs, utxos)?;
        if let Some(refs) = &tx.transaction_body.reference_inputs {
            let _ = get_tx_in_info_v1(&refs[..], utxos)?;
        }
        for output in &tx.transaction_body.outputs[..] {
            validate_tx_out_v1(output)?;
        }
        let certificates = get_certificates_info(&tx.transaction_body.certificates);
        let withdrawals =
            KeyValuePairs::from(try_get_withdrawals_info(&tx.transaction_body.withdrawals)?);
        let mint = get_mint_info(&tx.transaction_body.mint);

        let redeemers = get_redeemers_info_inner(
            &tx.transaction_witness_set,
            script_purpose_builder(&inputs[..], &mint, &certificates, &withdrawals, &[], &[]),
            deduplicate_redeemers,
        )?;

        Ok(TxInfo::V1(TxInfoV1 {
            inputs,
            outputs: get_outputs_info(&tx.transaction_body.outputs[..]),
            fee: Value::Coin(get_fee_info(&tx.transaction_body.fee)),
            mint,
            certificates,
            withdrawals: withdrawals.into(),
            valid_range: get_validity_range_info(&tx.transaction_body, slot_config)?,
            signatories: get_signatories_info(&tx.transaction_body.required_signers),
            data: get_data_info(&tx.transaction_witness_set),
            redeemers,
            id: tx.transaction_body.original_hash(),
        }))
    }
}

#[derive(Debug, PartialEq, Clone)]
pub struct TxInfoV2<'a> {
    pub inputs: Vec<TxInInfo<'a>>,
    pub reference_inputs: Vec<TxInInfo<'a>>,
    pub outputs: Vec<TransactionOutput<'a>>,
    pub fee: Value,
    pub mint: MintValue,
    pub certificates: Vec<Certificate>,
    pub withdrawals: KeyValuePairs<Address, Coin>,
    pub valid_range: TimeRange,
    pub signatories: Vec<AddrKeyhash>,
    pub redeemers: KeyValuePairs<ScriptPurpose, Redeemer>,
    pub data: KeyValuePairs<DatumHash, PlutusData>,
    pub id: Hash<32>,
}

impl TxInfoV2<'_> {
    pub fn from_transaction<'a>(
        tx: &'a Tx<'a>,
        utxos: &'a [ResolvedInput<'a>],
        slot_config: &SlotConfig,
    ) -> Result<TxInfo<'a>, Error> {
        Self::from_transaction_inner(tx, utxos, slot_config, true)
    }

    /// Builds a [`TxInfoV2`] while keeping all raw duplicate redeemer entries
    /// instead of applying last-wins deduplication.
    pub fn from_transaction_raw_redeemers<'a>(
        tx: &'a Tx<'a>,
        utxos: &'a [ResolvedInput<'a>],
        slot_config: &SlotConfig,
    ) -> Result<TxInfo<'a>, Error> {
        Self::from_transaction_inner(tx, utxos, slot_config, false)
    }

    fn from_transaction_inner<'a>(
        tx: &'a Tx<'a>,
        utxos: &'a [ResolvedInput<'a>],
        slot_config: &SlotConfig,
        deduplicate_redeemers: bool,
    ) -> Result<TxInfo<'a>, Error> {
        let inputs = get_tx_in_info_v2(&tx.transaction_body.inputs, utxos)?;
        let certificates = get_certificates_info(&tx.transaction_body.certificates);
        let withdrawals =
            KeyValuePairs::from(try_get_withdrawals_info(&tx.transaction_body.withdrawals)?);
        let mint = get_mint_info(&tx.transaction_body.mint);

        let redeemers = get_redeemers_info_inner(
            &tx.transaction_witness_set,
            script_purpose_builder(&inputs[..], &mint, &certificates, &withdrawals, &[], &[]),
            deduplicate_redeemers,
        )?;

        let reference_inputs = tx
            .transaction_body
            .reference_inputs
            .clone()
            .map(|refs| get_tx_in_info_v2(&refs[..], utxos))
            .transpose()?
            .unwrap_or_default();

        Ok(TxInfo::V2(TxInfoV2 {
            inputs,
            reference_inputs,
            outputs: get_outputs_info(&tx.transaction_body.outputs[..]),
            fee: Value::Coin(get_fee_info(&tx.transaction_body.fee)),
            mint,
            certificates,
            withdrawals,
            valid_range: get_validity_range_info(&tx.transaction_body, slot_config)?,
            signatories: get_signatories_info(&tx.transaction_body.required_signers),
            data: KeyValuePairs::from(get_data_info(&tx.transaction_witness_set)),
            redeemers,
            id: tx.transaction_body.original_hash(),
        }))
    }
}

#[derive(Debug, PartialEq, Clone)]
pub struct TxInfoV3<'a> {
    pub inputs: Vec<TxInInfo<'a>>,
    pub reference_inputs: Vec<TxInInfo<'a>>,
    pub outputs: Vec<TransactionOutput<'a>>,
    pub fee: Coin,
    pub mint: MintValue,
    pub certificates: Vec<Certificate>,
    pub withdrawals: KeyValuePairs<Address, Coin>,
    pub valid_range: TimeRange,
    pub signatories: Vec<AddrKeyhash>,
    pub redeemers: KeyValuePairs<ScriptPurpose, Redeemer>,
    pub data: KeyValuePairs<DatumHash, PlutusData>,
    pub id: Hash<32>,
    pub votes: KeyValuePairs<Voter, KeyValuePairs<GovActionId, VotingProcedure>>,
    pub proposal_procedures: Vec<ProposalProcedure>,
    pub current_treasury_amount: Option<Coin>,
    pub treasury_donation: Option<PositiveCoin>,
}

impl TxInfoV3<'_> {
    pub fn from_transaction<'a>(
        tx: &'a Tx<'a>,
        utxos: &'a [ResolvedInput<'a>],
        slot_config: &SlotConfig,
    ) -> Result<TxInfo<'a>, Error> {
        Self::from_transaction_inner(tx, utxos, slot_config, true)
    }

    /// Builds a [`TxInfoV3`] while keeping all raw duplicate redeemer entries
    /// instead of applying last-wins deduplication.
    pub fn from_transaction_raw_redeemers<'a>(
        tx: &'a Tx<'a>,
        utxos: &'a [ResolvedInput<'a>],
        slot_config: &SlotConfig,
    ) -> Result<TxInfo<'a>, Error> {
        Self::from_transaction_inner(tx, utxos, slot_config, false)
    }

    fn from_transaction_inner<'a>(
        tx: &'a Tx<'a>,
        utxos: &'a [ResolvedInput<'a>],
        slot_config: &SlotConfig,
        deduplicate_redeemers: bool,
    ) -> Result<TxInfo<'a>, Error> {
        let inputs = get_tx_in_info_v2(&tx.transaction_body.inputs, utxos)?;

        let certificates = get_certificates_info(&tx.transaction_body.certificates);

        let withdrawals =
            KeyValuePairs::from(try_get_withdrawals_info(&tx.transaction_body.withdrawals)?);

        let mint = get_mint_info(&tx.transaction_body.mint);

        let proposal_procedures =
            get_proposal_procedures_info(&tx.transaction_body.proposal_procedures);

        let votes = get_votes_info(&tx.transaction_body.voting_procedures);

        let redeemers = get_redeemers_info_inner(
            &tx.transaction_witness_set,
            script_purpose_builder(
                &inputs[..],
                &mint,
                &certificates,
                &withdrawals,
                &proposal_procedures,
                &votes.iter().map(|(k, _v)| k).collect_vec()[..],
            ),
            deduplicate_redeemers,
        )?;

        let reference_inputs = tx
            .transaction_body
            .reference_inputs
            .clone()
            .map(|refs| get_tx_in_info_v2(&refs[..], utxos))
            .transpose()?
            .unwrap_or_default();

        Ok(TxInfo::V3(TxInfoV3 {
            inputs,
            reference_inputs,
            outputs: get_outputs_info(&tx.transaction_body.outputs[..]),
            fee: get_fee_info(&tx.transaction_body.fee),
            mint,
            certificates,
            withdrawals,
            valid_range: get_validity_range_info(&tx.transaction_body, slot_config)?,
            signatories: get_signatories_info(&tx.transaction_body.required_signers),
            data: KeyValuePairs::from(get_data_info(&tx.transaction_witness_set)),
            redeemers,
            proposal_procedures,
            votes,
            current_treasury_amount: get_current_treasury_amount_info(
                &tx.transaction_body.treasury_value,
            ),
            treasury_donation: get_treasury_donation_info(&tx.transaction_body.donation),
            id: tx.transaction_body.original_hash(),
        }))
    }
}

#[derive(Debug, PartialEq, Clone)]
pub enum TxInfo<'a> {
    V1(TxInfoV1<'a>),
    V2(TxInfoV2<'a>),
    V3(TxInfoV3<'a>),
}

impl<'a> TxInfo<'a> {
    pub fn into_script_context(
        self,
        redeemer: &Redeemer,
        datum: Option<&PlutusData>,
    ) -> Option<ScriptContext<'a>> {
        match self {
            TxInfo::V1(TxInfoV1 { ref redeemers, .. })
            | TxInfo::V2(TxInfoV2 { ref redeemers, .. }) => redeemers
                .iter()
                .find_map(move |(purpose, some_redeemer)| {
                    if redeemer == some_redeemer {
                        Some(purpose.clone())
                    } else {
                        None
                    }
                })
                .map(move |purpose| ScriptContext::V1V2 {
                    tx_info: self.into(),
                    purpose: purpose.clone().into(),
                }),

            TxInfo::V3(TxInfoV3 { ref redeemers, .. }) => redeemers
                .iter()
                .find_map(move |(purpose, some_redeemer)| {
                    if redeemer == some_redeemer {
                        Some(purpose.clone())
                    } else {
                        None
                    }
                })
                .map(move |purpose| ScriptContext::V3 {
                    tx_info: self.into(),
                    redeemer: redeemer.data.clone(),
                    purpose: purpose.clone().into_script_info(datum.cloned()).into(),
                }),
        }
    }

    pub fn inputs(&self) -> &[TxInInfo<'_>] {
        match self {
            TxInfo::V1(info) => &info.inputs,
            TxInfo::V2(info) => &info.inputs,
            TxInfo::V3(info) => &info.inputs,
        }
    }

    pub fn mint(&self) -> &MintValue {
        match self {
            TxInfo::V1(info) => &info.mint,
            TxInfo::V2(info) => &info.mint,
            TxInfo::V3(info) => &info.mint,
        }
    }

    pub fn withdrawals(&self) -> &[(Address, Coin)] {
        match self {
            TxInfo::V1(info) => &info.withdrawals[..],
            TxInfo::V2(info) => &info.withdrawals[..],
            TxInfo::V3(info) => &info.withdrawals[..],
        }
    }

    pub fn certificates(&self) -> &[Certificate] {
        match self {
            TxInfo::V1(info) => &info.certificates[..],
            TxInfo::V2(info) => &info.certificates[..],
            TxInfo::V3(info) => &info.certificates[..],
        }
    }
}

#[derive(Debug, PartialEq, Clone)]
pub enum ScriptContext<'a> {
    V1V2 {
        tx_info: Box<TxInfo<'a>>,
        purpose: Box<ScriptPurpose>,
    },
    V3 {
        tx_info: Box<TxInfo<'a>>,
        redeemer: PlutusData,
        purpose: Box<ScriptInfo<Option<PlutusData>>>,
    },
}

//---- Time conversion: slot range => posix time range
#[derive(Debug, PartialEq, Eq, Clone)]
pub struct TimeRange {
    pub lower_bound: Option<u64>,
    pub upper_bound: Option<u64>,
}

#[derive(Debug, PartialEq, Eq, Clone)]
pub struct SlotConfig {
    pub slot_length: u64,
    pub zero_slot: u64,
    pub zero_time: u64,
    /// Duration of a pre-`zero_slot` (Byron-era) slot in milliseconds.
    ///
    /// When `None`, slots earlier than `zero_slot` fail with
    /// [`Error::SlotTooFarInThePast`].
    pub byron_slot_length: Option<u64>,
}

impl Default for SlotConfig {
    fn default() -> Self {
        Self {
            slot_length: 1000,
            zero_slot: 4492800,
            zero_time: 1596059091000,
            byron_slot_length: Some(20_000),
        }
    }
}

// --------------------- Translations

fn validate_tx_out_v1(output: &TransactionOutput) -> Result<(), Error> {
    let address = Address::from_bytes(match output {
        TransactionOutput::Legacy(output) => output.address.as_ref(),
        TransactionOutput::PostAlonzo(output) => output.address.as_ref(),
    })
    .unwrap();

    match address {
        Address::Byron(_) => {
            return Err(Error::ByronAddressNotAllowed);
        }
        Address::Stake(_) => {
            return Err(Error::NoPaymentCredential);
        }
        _ => {}
    };

    if let TransactionOutput::PostAlonzo(output) = output
        && let Some(DatumOption::Data(_)) = output.datum_option.as_deref()
    {
        return Err(Error::InlineDatumNotAllowed);
    }

    Ok(())
}

pub fn get_tx_in_info_v1<'a>(
    inputs: &[TransactionInput],
    utxos: &'a [ResolvedInput<'a>],
) -> Result<Vec<TxInInfo<'a>>, Error> {
    inputs
        .iter()
        .sorted()
        .map(|input| {
            let utxo = match utxos.iter().find(|utxo| utxo.input == *input) {
                Some(resolved) => resolved,
                None => return Err(Error::ResolvedInputNotFound(input.clone())),
            };
            validate_tx_out_v1(&utxo.output)?;

            Ok(TxInInfo {
                out_ref: utxo.input.clone(),
                resolved: sort_tx_out_value(&utxo.output),
            })
        })
        .collect()
}

pub fn get_tx_in_info_v2<'a>(
    inputs: &[TransactionInput],
    utxos: &'a [ResolvedInput<'a>],
) -> Result<Vec<TxInInfo<'a>>, Error> {
    inputs
        .iter()
        .sorted()
        .map(|input| {
            let utxo = match utxos.iter().find(|utxo| utxo.input == *input) {
                Some(resolved) => resolved,
                None => return Err(Error::ResolvedInputNotFound(input.clone())),
            };
            let address = Address::from_bytes(match &utxo.output {
                TransactionOutput::Legacy(output) => output.address.as_ref(),
                TransactionOutput::PostAlonzo(output) => output.address.as_ref(),
            })
            .unwrap();

            match address {
                Address::Byron(_) => {
                    return Err(Error::ByronAddressNotAllowed);
                }
                Address::Stake(_) => {
                    return Err(Error::NoPaymentCredential);
                }
                _ => {}
            };

            Ok(TxInInfo {
                out_ref: utxo.input.clone(),
                resolved: sort_tx_out_value(&utxo.output),
            })
        })
        .collect()
}

pub fn get_mint_info(mint: &Option<Mint>) -> MintValue {
    MintValue {
        mint_value: mint.as_ref().map(sort_mint).unwrap_or_default(),
    }
}

pub fn get_outputs_info<'a>(outputs: &'a [TransactionOutput]) -> Vec<TransactionOutput<'a>> {
    outputs
        .iter()
        .map(|output| sort_tx_out_value(output))
        .collect()
}

pub fn get_fee_info(fee: &Coin) -> Coin {
    *fee
}

pub fn get_current_treasury_amount_info(amount: &Option<Coin>) -> Option<Coin> {
    *amount
}

pub fn get_treasury_donation_info(amount: &Option<PositiveCoin>) -> Option<PositiveCoin> {
    *amount
}

pub fn get_certificates_info(certificates: &Option<NonEmptySet<Certificate>>) -> Vec<Certificate> {
    certificates.clone().map(|s| s.to_vec()).unwrap_or_default()
}

pub fn get_proposal_procedures_info(
    proposal_procedures: &Option<NonEmptySet<ProposalProcedure>>,
) -> Vec<ProposalProcedure> {
    proposal_procedures
        .clone()
        .map(|s| s.to_vec())
        .unwrap_or_default()
}

pub fn get_withdrawals_info(
    withdrawals: &Option<BTreeMap<RewardAccount, Coin>>,
) -> Vec<(Address, Coin)> {
    withdrawals
        .as_ref()
        .map(|w| {
            w.iter()
                .sorted_by(|(accnt_a, _), (accnt_b, _)| sort_reward_accounts(accnt_a, accnt_b))
                .map(|(reward_account, coin)| (Address::from_bytes(reward_account).unwrap(), *coin))
                .collect()
        })
        .unwrap_or_default()
}

fn try_get_withdrawals_info(
    withdrawals: &Option<BTreeMap<RewardAccount, Coin>>,
) -> Result<Vec<(Address, Coin)>, Error> {
    let Some(w) = withdrawals.as_ref() else {
        return Ok(Vec::new());
    };

    w.iter()
        .sorted_by(|(accnt_a, _), (accnt_b, _)| cmp_reward_accounts(accnt_a, accnt_b))
        .map(
            |(reward_account, coin)| match Address::from_bytes(reward_account) {
                Ok(addr @ Address::Stake(_)) => Ok((addr, *coin)),
                _ => Err(Error::BadWithdrawalAddress),
            },
        )
        .collect()
}

pub fn get_validity_range_info(
    body: &TransactionBody,
    slot_config: &SlotConfig,
) -> Result<TimeRange, Error> {
    fn slot_to_begin_posix_time(slot: u64, sc: &SlotConfig) -> Result<u64, Error> {
        if slot < sc.zero_slot {
            let Some(byron_slot_length) = sc.byron_slot_length else {
                return Err(Error::SlotTooFarInThePast {
                    oldest_allowed: sc.zero_slot,
                });
            };
            let slots_before = sc.zero_slot - slot;
            let ms_before =
                slots_before
                    .checked_mul(byron_slot_length)
                    .ok_or(Error::SlotTooFarInThePast {
                        oldest_allowed: sc.zero_slot,
                    })?;
            return sc
                .zero_time
                .checked_sub(ms_before)
                .ok_or(Error::SlotTooFarInThePast {
                    oldest_allowed: sc.zero_slot,
                });
        }
        let ms_after_begin = (slot - sc.zero_slot) * sc.slot_length;
        Ok(sc.zero_time + ms_after_begin)
    }

    fn slot_range_to_posix_time_range(
        slot_range: TimeRange,
        sc: &SlotConfig,
    ) -> Result<TimeRange, Error> {
        Ok(TimeRange {
            lower_bound: slot_range
                .lower_bound
                .map(|lower_bound| slot_to_begin_posix_time(lower_bound, sc))
                .transpose()?,
            upper_bound: slot_range
                .upper_bound
                .map(|upper_bound| slot_to_begin_posix_time(upper_bound, sc))
                .transpose()?,
        })
    }

    slot_range_to_posix_time_range(
        TimeRange {
            lower_bound: body.validity_interval_start,
            upper_bound: body.ttl,
        },
        slot_config,
    )
}

pub fn get_signatories_info(signers: &Option<RequiredSigners>) -> Vec<AddrKeyhash> {
    signers
        .as_deref()
        .map(|s| s.iter().cloned().sorted().collect())
        .unwrap_or_default()
}

pub fn get_data_info(witness_set: &WitnessSet) -> Vec<(DatumHash, PlutusData)> {
    witness_set
        .plutus_data
        .as_deref()
        .map(|s| {
            s.iter()
                .map(|d| (d.original_hash(), d.clone().unwrap()))
                .collect::<BTreeMap<_, _>>()
                .into_iter()
                .collect()
        })
        .unwrap_or_default()
}

pub fn get_redeemers_info<'a>(
    witness_set: &'a WitnessSet,
    to_script_purpose: impl for<'b> Fn(&'b RedeemersKey) -> Result<ScriptPurpose, Error>,
) -> Result<KeyValuePairs<ScriptPurpose, Redeemer>, Error> {
    get_redeemers_info_inner(witness_set, to_script_purpose, true)
}

fn get_redeemers_info_inner<'a>(
    witness_set: &'a WitnessSet,
    to_script_purpose: impl for<'b> Fn(&'b RedeemersKey) -> Result<ScriptPurpose, Error>,
    deduplicate_last_wins: bool,
) -> Result<KeyValuePairs<ScriptPurpose, Redeemer>, Error> {
    Ok(KeyValuePairs::from(
        witness_set
            .redeemer
            .as_deref()
            .map(|m| {
                let raw_iter = |m: &'a pallas_primitives::conway::Redeemers| -> Vec<(
                    RedeemersKey,
                    (&'a PlutusData, pallas_primitives::ExUnits),
                )> {
                    match m {
                        pallas_primitives::conway::Redeemers::List(arr) => arr
                            .deref()
                            .iter()
                            .map(|r| {
                                (
                                    RedeemersKey {
                                        tag: r.tag,
                                        index: r.index,
                                    },
                                    (&r.data, r.ex_units),
                                )
                            })
                            .collect(),
                        pallas_primitives::conway::Redeemers::Map(arr) => arr
                            .iter()
                            .map(|(k, v)| (k.clone(), (&v.data, v.ex_units)))
                            .collect(),
                    }
                };

                let entries: Vec<(RedeemersKey, (&PlutusData, pallas_primitives::ExUnits))> =
                    if deduplicate_last_wins {
                        // Before PV 12, Cardano ledger decodes Redeemers via Map.fromList (last-wins on duplicate keys).
                        raw_iter(m)
                            .into_iter()
                            .collect::<BTreeMap<_, _>>()
                            .into_iter()
                            .collect()
                    } else {
                        raw_iter(m)
                    };

                entries
                    .into_iter()
                    .sorted_by(|a, b| sort_redeemers(&a.0, &b.0))
                    .map(|(redeemer_key, (data, ex_units))| {
                        let redeemer = Redeemer {
                            tag: redeemer_key.tag,
                            index: redeemer_key.index,
                            data: data.clone(),
                            ex_units,
                        };

                        to_script_purpose(&redeemer_key).map(|purpose| (purpose, redeemer))
                    })
                    .collect::<Result<Vec<_>, _>>()
            })
            .transpose()?
            .unwrap_or_default(),
    ))
}

pub fn get_votes_info(
    votes: &Option<BTreeMap<Voter, BTreeMap<GovActionId, VotingProcedure>>>,
) -> KeyValuePairs<Voter, KeyValuePairs<GovActionId, VotingProcedure>> {
    KeyValuePairs::from(
        votes
            .as_ref()
            .map(|votes| {
                votes
                    .iter()
                    .sorted_by(|(a, _), (b, _)| sort_voters(a, b))
                    .map(|(voter, actions)| {
                        (
                            voter.clone(),
                            KeyValuePairs::from(
                                actions
                                    .iter()
                                    .sorted_by(|(a, _), (b, _)| sort_gov_action_id(a, b))
                                    .map(|(action_id, procedure)| {
                                        (action_id.clone(), procedure.clone())
                                    })
                                    .collect::<Vec<_>>(),
                            ),
                        )
                    })
                    .collect_vec()
            })
            .unwrap_or_default(),
    )
}

fn script_purpose_builder<'a>(
    inputs: &'a [TxInInfo],
    mint: &'a MintValue,
    certificates: &'a [Certificate],
    withdrawals: &'a KeyValuePairs<Address, Coin>,
    proposal_procedures: &'a [ProposalProcedure],
    votes: &'a [&'a Voter],
) -> impl for<'b> Fn(&'b RedeemersKey) -> Result<ScriptPurpose, Error> + 'a {
    move |redeemer: &RedeemersKey| {
        let tag = redeemer.tag;
        let index = redeemer.index as usize;

        match tag {
            RedeemerTag::Mint => mint
                .mint_value
                .iter()
                .nth(index)
                .map(|(policy_id, _)| ScriptPurpose::Minting(*policy_id)),

            RedeemerTag::Spend => inputs
                .get(index)
                .cloned()
                .map(|i| ScriptPurpose::Spending(i.out_ref, ())),

            RedeemerTag::Cert => certificates
                .get(index)
                .cloned()
                .map(|c| ScriptPurpose::Certifying(index, c)),

            RedeemerTag::Reward => withdrawals
                .get(index)
                .cloned()
                .map(|(address, _)| match address {
                    Address::Stake(stake_address) => match stake_address.payload() {
                        StakePayload::Script(script_hash) => Ok(ScriptPurpose::Rewarding(
                            StakeCredential::ScriptHash(*script_hash),
                        )),
                        StakePayload::Stake(_) => Err(Error::NonScriptWithdrawal),
                    },
                    _ => Err(Error::BadWithdrawalAddress),
                })
                .transpose()?,

            RedeemerTag::Vote => votes
                .get(index)
                .cloned()
                .cloned()
                .map(ScriptPurpose::Voting),

            RedeemerTag::Propose => proposal_procedures
                .get(index)
                .cloned()
                .map(|p| ScriptPurpose::Proposing(index, p)),
        }
        .ok_or(Error::ExtraneousRedeemer)
    }
}

pub fn find_script(
    redeemer: &Redeemer,
    tx: &Tx,
    utxos: &[ResolvedInput],
    lookup_table: &DataLookupTable,
) -> Result<(ScriptVersion, Option<PlutusData>), Error> {
    let lookup_script = |script_hash: &ScriptHash| match lookup_table.scripts.get(script_hash) {
        Some(s) => Ok((s.clone(), None)),
        None => Err(Error::MissingRequiredScript {
            hash: script_hash.to_string(),
        }),
    };

    let lookup_datum = |datum: Option<DatumOption>| match datum {
        Some(DatumOption::Hash(hash)) => match lookup_table.datum.get(&hash) {
            Some(d) => Ok(Some(d.clone())),
            None => Err(Error::MissingRequiredDatum {
                hash: hash.to_string(),
            }),
        },
        Some(DatumOption::Data(data)) => Ok(Some(data.0.clone().unwrap())),
        None => Ok(None),
    };

    match redeemer.tag {
        RedeemerTag::Mint => get_mint_info(&tx.transaction_body.mint)
            .mint_value
            .iter()
            .nth(redeemer.index as usize)
            .ok_or(Error::MissingScriptForRedeemer)
            .and_then(|(policy_id, _)| {
                let policy_id_array: [u8; 28] = policy_id.to_vec().try_into().unwrap();
                let hash = Hash::from(policy_id_array);
                lookup_script(&hash)
            }),

        RedeemerTag::Reward => try_get_withdrawals_info(&tx.transaction_body.withdrawals)?
            .get(redeemer.index as usize)
            .ok_or(Error::MissingScriptForRedeemer)
            .and_then(|(addr, _)| {
                let Address::Stake(stake_addr) = addr else {
                    return Err(Error::BadWithdrawalAddress);
                };

                if let StakePayload::Script(hash) = stake_addr.payload() {
                    lookup_script(hash)
                } else {
                    Err(Error::NonScriptWithdrawal)
                }
            }),

        RedeemerTag::Cert => get_certificates_info(&tx.transaction_body.certificates)
            .get(redeemer.index as usize)
            .ok_or(Error::MissingScriptForRedeemer)
            .and_then(|cert| match cert {
                Certificate::Reg(stake_credential, _)
                | Certificate::StakeDeregistration(stake_credential)
                | Certificate::UnReg(stake_credential, _)
                | Certificate::VoteDeleg(stake_credential, _)
                | Certificate::VoteRegDeleg(stake_credential, _, _)
                | Certificate::StakeVoteDeleg(stake_credential, _, _)
                | Certificate::StakeRegDeleg(stake_credential, _, _)
                | Certificate::StakeVoteRegDeleg(stake_credential, _, _, _)
                | Certificate::RegDRepCert(stake_credential, _, _)
                | Certificate::UnRegDRepCert(stake_credential, _)
                | Certificate::UpdateDRepCert(stake_credential, _)
                | Certificate::AuthCommitteeHot(stake_credential, _)
                | Certificate::ResignCommitteeCold(stake_credential, _)
                | Certificate::StakeDelegation(stake_credential, _) => match stake_credential {
                    StakeCredential::ScriptHash(hash) => Ok(hash),
                    _ => Err(Error::NonScriptStakeCredential),
                },
                Certificate::StakeRegistration { .. }
                | Certificate::PoolRetirement { .. }
                | Certificate::PoolRegistration { .. } => Err(Error::UnsupportedCertificateType),
            })
            .and_then(lookup_script),

        RedeemerTag::Spend => get_tx_in_info_v2(&tx.transaction_body.inputs, utxos)
            .or_else(|err| {
                if matches!(err, Error::ByronAddressNotAllowed) {
                    get_tx_in_info_v1(&tx.transaction_body.inputs, utxos)
                } else {
                    Err(err)
                }
            })?
            .get(redeemer.index as usize)
            .ok_or(Error::MissingScriptForRedeemer)
            .and_then(|input| match output_address(&input.resolved) {
                Address::Shelley(shelley_address) => {
                    let hash = shelley_address.payment().as_hash();
                    let (script, _) = lookup_script(hash)?;
                    let datum = lookup_datum(output_datum(&input.resolved))?;

                    if datum.is_none()
                        && matches!(script, ScriptVersion::V1(..) | ScriptVersion::V2(..))
                    {
                        return Err(Error::MissingRequiredInlineDatumOrHash);
                    }

                    Ok((script, datum))
                }
                _ => Err(Error::NonScriptStakeCredential),
            }),

        RedeemerTag::Vote => get_votes_info(&tx.transaction_body.voting_procedures)
            .get(redeemer.index as usize)
            .ok_or(Error::MissingScriptForRedeemer)
            .and_then(|(voter, _)| match voter {
                Voter::ConstitutionalCommitteeScript(hash) => Ok(hash),
                Voter::ConstitutionalCommitteeKey(..) => Err(Error::NonScriptStakeCredential),
                Voter::DRepScript(hash) => Ok(hash),
                Voter::DRepKey(..) => Err(Error::NonScriptStakeCredential),
                Voter::StakePoolKey(..) => Err(Error::NonScriptStakeCredential),
            })
            .and_then(lookup_script),

        RedeemerTag::Propose => {
            get_proposal_procedures_info(&tx.transaction_body.proposal_procedures)
                .get(redeemer.index as usize)
                .ok_or(Error::MissingScriptForRedeemer)
                .and_then(|procedure| match procedure.gov_action {
                    GovAction::ParameterChange(_, _, Some(ref hash)) => Ok(hash),
                    GovAction::TreasuryWithdrawals(_, Some(ref hash)) => Ok(hash),
                    GovAction::HardForkInitiation(..)
                    | GovAction::Information
                    | GovAction::NewConstitution(..)
                    | GovAction::TreasuryWithdrawals(..)
                    | GovAction::ParameterChange(..)
                    | GovAction::NoConfidence(..)
                    | GovAction::UpdateCommittee(..) => Err(Error::NoGuardrailScriptForProcedure),
                })
                .and_then(lookup_script)
        }
    }
}

pub fn from_alonzo_value(value: &alonzo::Value) -> Value {
    match value {
        alonzo::Value::Coin(coin) => Value::Coin(*coin),
        alonzo::Value::Multiasset(coin, assets) if assets.is_empty() => Value::Coin(*coin),
        alonzo::Value::Multiasset(coin, assets) => {
            let mut ma_btree = BTreeMap::new();

            for (policy_id, tokens) in assets.iter() {
                let mut inner_btree = BTreeMap::new();
                for (asset_name, quantity) in tokens.iter() {
                    if let Ok(positive) = PositiveCoin::try_from(*quantity) {
                        inner_btree.insert(asset_name.clone(), positive);
                    }
                }
                if !inner_btree.is_empty() {
                    ma_btree.insert(*policy_id, inner_btree);
                }
            }

            if ma_btree.is_empty() {
                Value::Coin(*coin)
            } else {
                Value::Multiasset(*coin, ma_btree)
            }
        }
    }
}

pub fn from_alonzo_output(output: &alonzo::TransactionOutput) -> TransactionOutput<'_> {
    TransactionOutput::PostAlonzo(
        PostAlonzoTransactionOutput {
            address: output.address.clone(),
            value: from_alonzo_value(&output.amount),
            datum_option: output.datum_hash.map(DatumOption::Hash).map(|x| x.into()),
            script_ref: None,
        }
        .into(),
    )
}

// --------------------- Sorting

fn sort_tx_out_value<'a>(tx_output: &'a TransactionOutput<'a>) -> TransactionOutput<'a> {
    match tx_output {
        TransactionOutput::Legacy(output) => {
            let new_output = PostAlonzoTransactionOutput {
                address: output.address.clone(),
                value: sort_value(&from_alonzo_value(&output.amount)),
                datum_option: output.datum_hash.map(DatumOption::Hash).map(|x| x.into()),
                script_ref: None,
            };
            TransactionOutput::PostAlonzo(new_output.into())
        }
        TransactionOutput::PostAlonzo(output) => {
            let mut new_output = output.clone();
            new_output.value = sort_value(&output.value);
            TransactionOutput::PostAlonzo(new_output)
        }
    }
}

fn sort_mint(mint: &Mint) -> Mint {
    let mut mint_btree = BTreeMap::new();

    for m in mint.iter().sorted() {
        let mut inner_btree = BTreeMap::new();
        for (policy_id, tokens) in m.1.iter().sorted() {
            inner_btree.insert(policy_id.clone(), *tokens);
        }
        mint_btree.insert(*m.0, inner_btree);
    }

    mint_btree
}

fn sort_value(value: &Value) -> Value {
    match value {
        Value::Coin(_) => value.clone(),
        Value::Multiasset(coin, ma) => {
            let mut ma_btree = BTreeMap::new();
            for (policy_id, tokens) in ma.iter().sorted() {
                let mut inner_btree = BTreeMap::new();
                for (asset_name, quantity) in tokens.iter().sorted() {
                    if u64::from(*quantity) != 0 {
                        inner_btree.insert(asset_name.clone(), *quantity);
                    }
                }
                if !inner_btree.is_empty() {
                    ma_btree.insert(*policy_id, inner_btree);
                }
            }
            if ma_btree.is_empty() {
                Value::Coin(*coin)
            } else {
                Value::Multiasset(*coin, ma_btree)
            }
        }
    }
}

fn sort_redeemers(a: &RedeemersKey, b: &RedeemersKey) -> Ordering {
    fn redeemer_tag_as_usize(tag: &RedeemerTag) -> usize {
        match tag {
            RedeemerTag::Spend => 0,
            RedeemerTag::Mint => 1,
            RedeemerTag::Cert => 2,
            RedeemerTag::Reward => 3,
            RedeemerTag::Vote => 4,
            RedeemerTag::Propose => 5,
        }
    }

    if a.tag == b.tag {
        a.index.cmp(&b.index)
    } else {
        redeemer_tag_as_usize(&a.tag).cmp(&redeemer_tag_as_usize(&b.tag))
    }
}

pub fn sort_voters(a: &Voter, b: &Voter) -> Ordering {
    fn explode(voter: &Voter) -> (usize, &Hash<28>) {
        match voter {
            Voter::ConstitutionalCommitteeScript(hash) => (0, hash),
            Voter::ConstitutionalCommitteeKey(hash) => (1, hash),
            Voter::DRepScript(hash) => (2, hash),
            Voter::DRepKey(hash) => (3, hash),
            Voter::StakePoolKey(hash) => (4, hash),
        }
    }

    let (tag_a, hash_a) = explode(a);
    let (tag_b, hash_b) = explode(b);

    if tag_a == tag_b {
        hash_a.cmp(hash_b)
    } else {
        tag_a.cmp(&tag_b)
    }
}

fn sort_gov_action_id(a: &GovActionId, b: &GovActionId) -> Ordering {
    if a.transaction_id == b.transaction_id {
        a.action_index.cmp(&b.action_index)
    } else {
        a.transaction_id.cmp(&b.transaction_id)
    }
}

pub fn sort_reward_accounts(a: &Bytes, b: &Bytes) -> Ordering {
    cmp_reward_accounts(a, b)
}

#[cfg(test)]
mod tests {
    use super::{
        DataLookupTable, Hash, NativeScript, PostAlonzoTransactionOutput, ResolvedInput, ScriptRef,
        TransactionInput, TransactionOutput, Value,
    };
    use pallas_codec::utils::{CborWrap, KeepRaw};
    use pallas_crypto::hash::Hasher;
    use pallas_traverse::{ComputeHash, Era, MultiEraTx};

    /// `ScriptAll` over one `ScriptPubkey`, with the child list written as an
    /// indefinite length array. The decoder accepts it and the encoder writes a
    /// definite one, so the two hashes differ.
    const COMMITTED_SCRIPT: [u8; 36] = [
        0x82, 0x01, 0x9f, 0x82, 0x00, 0x58, 0x1c, 0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07,
        0x08, 0x09, 0x0a, 0x0b, 0x0c, 0x0d, 0x0e, 0x0f, 0x10, 0x11, 0x12, 0x13, 0x14, 0x15, 0x16,
        0x17, 0x18, 0x19, 0x1a, 0x1b, 0xff,
    ];

    fn conway_tx_witnessing(script: &[u8]) -> Vec<u8> {
        let mut cbor = vec![
            0x84, // transaction
            0xa3, 0x00, 0x80, 0x01, 0x80, 0x02, 0x00, // body, no inputs, no outputs, no fee
            0xa1, 0x01, 0x81, // witness set, one native script
        ];
        cbor.extend_from_slice(script);
        cbor.extend_from_slice(&[0xf5, 0xf6]); // valid, no auxiliary data
        cbor
    }

    #[test]
    fn a_native_script_is_keyed_by_the_hash_of_the_bytes_it_arrived_in() {
        let cbor = conway_tx_witnessing(&COMMITTED_SCRIPT);
        let tx = MultiEraTx::decode_for_era(Era::Conway, &cbor).unwrap();

        let witness = &tx
            .as_conway()
            .expect("a Conway transaction")
            .transaction_witness_set
            .native_script
            .as_ref()
            .expect("one native script")[0];

        let committed = Hasher::<224>::hash_tagged(&COMMITTED_SCRIPT, 0);
        let re_encoded = witness.compute_hash();
        assert_ne!(
            committed, re_encoded,
            "this script re encodes to its own bytes, so the key cannot tell the two apart"
        );

        let keys: Vec<_> = DataLookupTable::from_transaction(&tx, &[])
            .scripts()
            .into_keys()
            .collect();

        assert_eq!(keys, vec![committed]);
    }

    fn conway_tx_outputting(script: &[u8]) -> Vec<u8> {
        let mut script_ref = vec![0x82, 0x00]; // script reference, native script
        script_ref.extend_from_slice(script);

        let mut output = vec![
            0xa3, 0x00, 0x41, 0x00, // output, one byte of address
            0x01, 0x00, // no value
            0x03, 0xd8, 0x18, 0x58, // script reference, wrapped in cbor
        ];
        output.push(script_ref.len() as u8);
        output.extend_from_slice(&script_ref);

        let mut cbor = vec![
            0x84, // transaction
            0xa3, 0x00, 0x80, 0x01, 0x81, // body, no inputs, one output
        ];
        cbor.extend_from_slice(&output);
        cbor.extend_from_slice(&[0x02, 0x00]); // no fee
        cbor.extend_from_slice(&[0xa0, 0xf5, 0xf6]); // no witnesses, valid, no auxiliary data
        cbor
    }

    #[test]
    fn a_reference_native_script_is_keyed_by_the_hash_of_the_bytes_it_arrived_in() {
        let cbor = conway_tx_outputting(&COMMITTED_SCRIPT);
        let tx = MultiEraTx::decode_for_era(Era::Conway, &cbor).unwrap();

        let output = tx
            .as_conway()
            .expect("a Conway transaction")
            .transaction_body
            .outputs[0]
            .clone();

        let TransactionOutput::PostAlonzo(post_alonzo) = &output else {
            panic!("a post Alonzo output")
        };
        let ScriptRef::NativeScript(reference) = &post_alonzo
            .script_ref
            .as_ref()
            .expect("a script reference")
            .0
        else {
            panic!("a native script reference")
        };

        let committed = Hasher::<224>::hash_tagged(&COMMITTED_SCRIPT, 0);
        let re_encoded = reference.compute_hash();
        assert_ne!(
            committed, re_encoded,
            "this script re encodes to its own bytes, so the key cannot tell the two apart"
        );

        let utxos = [ResolvedInput {
            input: TransactionInput {
                transaction_id: Hash::new([0; 32]),
                index: 0,
            },
            output,
        }];

        let keys: Vec<_> = DataLookupTable::from_transaction(&tx, &utxos)
            .scripts()
            .into_keys()
            .collect();

        assert_eq!(keys, vec![committed]);
    }

    #[test]
    fn a_built_reference_native_script_is_keyed_by_the_hash_of_its_original_bytes() {
        let key: Hash<28> = "40e3e9c3dcde34a83552f8ef5adc959553603b462eae174fa66d7514"
            .parse()
            .unwrap();
        let script = NativeScript::ScriptAll(vec![NativeScript::ScriptPubkey(key)]);
        let output = TransactionOutput::PostAlonzo(KeepRaw::from(PostAlonzoTransactionOutput {
            address: vec![0x00].into(),
            value: Value::Coin(0),
            datum_option: None,
            script_ref: Some(CborWrap(ScriptRef::NativeScript(KeepRaw::from(script)))),
        }));
        let utxos = [ResolvedInput {
            input: TransactionInput {
                transaction_id: Hash::new([0; 32]),
                index: 0,
            },
            output,
        }];

        let no_bytes: Hash<28> = "0d94e174732ef9aae73f395ab44507bfa983d65023c11a951f0c32e4"
            .parse()
            .unwrap();
        let cbor = conway_tx_outputting(&COMMITTED_SCRIPT);
        let tx = MultiEraTx::decode_for_era(Era::Conway, &cbor).unwrap();

        let keys: Vec<_> = DataLookupTable::from_transaction(&tx, &utxos)
            .scripts()
            .into_keys()
            .collect();

        assert_eq!(
            keys,
            vec![no_bytes],
            "a script built in code holds no original bytes"
        );
    }

    use super::{
        Certificate, DatumOption, Error, RedeemerTag, ScriptVersion, SlotConfig, StakeCredential,
        TxInfoV1, find_script, from_alonzo_value, get_data_info, get_withdrawals_info,
        sort_reward_accounts,
    };
    use pallas_codec::minicbor;
    use pallas_codec::utils::{Bytes, PositiveCoin};
    use pallas_primitives::{
        ExUnits, PlutusData, alonzo,
        conway::{BigInt, PlutusScript, Redeemer as ConwayRedeemer, Redeemers, Tx, WitnessSet},
    };
    use pallas_traverse::OriginalHash;
    use std::collections::{BTreeMap, HashMap};

    const EMPTY_CONWAY_TX_CBOR: [u8; 11] = [
        0x84, // tx
        0xa3, 0x00, 0x80, 0x01, 0x80, 0x02, 0x00, // body: inputs, outputs, fee
        0xa0, // empty witness set
        0xf5, 0xf6, // valid, no aux
    ];

    fn shelley_payment_address() -> Bytes {
        let mut addr = vec![0x61];
        addr.extend_from_slice(&[0xaa; 28]);
        addr.into()
    }

    fn byron_address() -> Bytes {
        // Minimal valid Byron address bytes accepted by pallas-addresses.
        hex::decode(
            "82d818582183581c00000000000000000000000000000000000000000000000000000000a0001a81462e8e",
        )
        .unwrap()
        .into()
    }

    fn empty_conway_tx() -> Tx<'static> {
        minicbor::decode(&EMPTY_CONWAY_TX_CBOR[..11]).unwrap()
    }

    #[test]
    fn tx_info_v1_allows_reference_inputs_and_script_refs_but_rejects_inline_datums_and_byron() {
        let script = PlutusScript::<1>(Bytes::from(vec![0x01, 0x00, 0x00, 0x20]));
        let script_ref = Some(CborWrap(ScriptRef::PlutusV1Script(script)));
        let spent_in = TransactionInput {
            transaction_id: Hash::new([1; 32]),
            index: 0,
        };
        let ref_in = TransactionInput {
            transaction_id: Hash::new([2; 32]),
            index: 0,
        };

        fn make_utxo<'a>(
            input: &TransactionInput,
            address: Bytes,
            datum_option: Option<KeepRaw<'a, DatumOption<'a>>>,
            sref: Option<CborWrap<ScriptRef<'a>>>,
        ) -> ResolvedInput<'a> {
            let out = TransactionOutput::PostAlonzo(KeepRaw::from(PostAlonzoTransactionOutput {
                address,
                value: Value::Coin(2_000_000),
                datum_option,
                script_ref: sref,
            }));
            ResolvedInput {
                input: input.clone(),
                output: out,
            }
        }

        // Valid: reference inputs and script_ref on spent input, ref input, and output.
        let mut tx = empty_conway_tx();
        let mut body = (*tx.transaction_body).clone();
        body.inputs = pallas_codec::utils::Set::from(vec![spent_in.clone()]);
        body.reference_inputs = pallas_codec::utils::NonEmptySet::from_vec(vec![ref_in.clone()]);
        body.outputs = vec![TransactionOutput::PostAlonzo(KeepRaw::from(
            PostAlonzoTransactionOutput {
                address: shelley_payment_address(),
                value: Value::Coin(1_000_000),
                datum_option: None,
                script_ref: script_ref.clone(),
            },
        ))];
        let body_bytes = minicbor::to_vec(&body).unwrap();
        let decoded_body: KeepRaw<'_, super::TransactionBody<'_>> =
            minicbor::decode(&body_bytes).unwrap();
        tx.transaction_body = decoded_body;

        let ok_utxos = vec![
            make_utxo(
                &spent_in,
                shelley_payment_address(),
                None,
                script_ref.clone(),
            ),
            make_utxo(&ref_in, shelley_payment_address(), None, script_ref.clone()),
        ];
        let info = TxInfoV1::from_transaction(&tx, &ok_utxos, &SlotConfig::default())
            .expect("Conway PlutusV1 should accept reference inputs and script refs");
        let super::TxInfo::V1(v1) = info else {
            panic!("expected TxInfo::V1");
        };
        assert_eq!(v1.inputs.len(), 1);
        assert_eq!(v1.outputs.len(), 1);

        let inline_datum_bytes = minicbor::to_vec(DatumOption::Data(CborWrap(KeepRaw::from(
            PlutusData::BigInt(BigInt::Int(0_i64.into())),
        ))))
        .unwrap();
        let inline_datum: KeepRaw<'_, DatumOption<'_>> =
            minicbor::decode(&inline_datum_bytes).unwrap();

        // Inline datum on spent input rejected.
        let bad_spent = vec![
            make_utxo(
                &spent_in,
                shelley_payment_address(),
                Some(inline_datum.clone()),
                None,
            ),
            make_utxo(&ref_in, shelley_payment_address(), None, script_ref.clone()),
        ];
        assert!(matches!(
            TxInfoV1::from_transaction(&tx, &bad_spent, &SlotConfig::default()),
            Err(Error::InlineDatumNotAllowed)
        ));

        // Inline datum on reference input rejected.
        let bad_ref = vec![
            make_utxo(&spent_in, shelley_payment_address(), None, None),
            make_utxo(
                &ref_in,
                shelley_payment_address(),
                Some(inline_datum.clone()),
                script_ref.clone(),
            ),
        ];
        assert!(matches!(
            TxInfoV1::from_transaction(&tx, &bad_ref, &SlotConfig::default()),
            Err(Error::InlineDatumNotAllowed)
        ));

        // Inline datum on output rejected.
        let mut body_inline_out = body.clone();
        body_inline_out.outputs = vec![TransactionOutput::PostAlonzo(KeepRaw::from(
            PostAlonzoTransactionOutput {
                address: shelley_payment_address(),
                value: Value::Coin(1_000_000),
                datum_option: Some(inline_datum),
                script_ref: None,
            },
        ))];
        let mut tx_inline_out = empty_conway_tx();
        let inline_out_bytes = minicbor::to_vec(&body_inline_out).unwrap();
        tx_inline_out.transaction_body = minicbor::decode(&inline_out_bytes).unwrap();
        assert!(matches!(
            TxInfoV1::from_transaction(&tx_inline_out, &ok_utxos, &SlotConfig::default()),
            Err(Error::InlineDatumNotAllowed)
        ));

        // Byron address on spent input, ref input, and output rejected.
        let bad_byron_spent = vec![
            make_utxo(&spent_in, byron_address(), None, None),
            make_utxo(&ref_in, shelley_payment_address(), None, None),
        ];
        assert!(matches!(
            TxInfoV1::from_transaction(&tx, &bad_byron_spent, &SlotConfig::default()),
            Err(Error::ByronAddressNotAllowed)
        ));
        let bad_byron_ref = vec![
            make_utxo(&spent_in, shelley_payment_address(), None, None),
            make_utxo(&ref_in, byron_address(), None, None),
        ];
        assert!(matches!(
            TxInfoV1::from_transaction(&tx, &bad_byron_ref, &SlotConfig::default()),
            Err(Error::ByronAddressNotAllowed)
        ));
        let mut body_byron_out = body;
        body_byron_out.outputs = vec![TransactionOutput::PostAlonzo(KeepRaw::from(
            PostAlonzoTransactionOutput {
                address: byron_address(),
                value: Value::Coin(1_000_000),
                datum_option: None,
                script_ref: None,
            },
        ))];
        let mut tx_byron_out = empty_conway_tx();
        let byron_out_bytes = minicbor::to_vec(&body_byron_out).unwrap();
        tx_byron_out.transaction_body = minicbor::decode(&byron_out_bytes).unwrap();
        assert!(matches!(
            TxInfoV1::from_transaction(&tx_byron_out, &ok_utxos, &SlotConfig::default()),
            Err(Error::ByronAddressNotAllowed)
        ));
    }

    #[test]
    fn find_script_handles_conway_reg_cert() {
        let script_hash = Hash::new([0x11; 28]);
        let key_hash = Hash::new([0x22; 28]);
        let script = PlutusScript::<3>(Bytes::from(vec![0x01, 0x00, 0x00]));
        let mut scripts = HashMap::new();
        scripts.insert(script_hash, ScriptVersion::V3(script.clone()));
        let table = DataLookupTable::from_parts(HashMap::new(), scripts);

        let redeemer = ConwayRedeemer {
            tag: RedeemerTag::Cert,
            index: 0,
            data: PlutusData::BigInt(BigInt::Int(0_i64.into())),
            ex_units: ExUnits { mem: 1, steps: 1 },
        };

        let run_for = |cert: Certificate| {
            let mut tx = empty_conway_tx();
            let mut body = (*tx.transaction_body).clone();
            body.certificates = pallas_codec::utils::NonEmptySet::from_vec(vec![cert]);
            let body_bytes = minicbor::to_vec(&body).unwrap();
            tx.transaction_body = minicbor::decode(&body_bytes).unwrap();
            find_script(&redeemer, &tx, &[], &table)
        };

        let (found, datum) = run_for(Certificate::Reg(
            StakeCredential::ScriptHash(script_hash),
            2_000_000,
        ))
        .expect("Certificate::Reg with script credential should resolve script");
        assert_eq!(found, ScriptVersion::V3(script));
        assert!(datum.is_none());

        assert!(matches!(
            run_for(Certificate::Reg(
                StakeCredential::AddrKeyhash(key_hash),
                2_000_000,
            )),
            Err(Error::NonScriptStakeCredential)
        ));

        assert!(matches!(
            run_for(Certificate::StakeRegistration(StakeCredential::ScriptHash(
                script_hash
            ))),
            Err(Error::UnsupportedCertificateType)
        ));
    }

    #[test]
    fn from_alonzo_value_prunes_zero_quantities_and_empty_policies() {
        let p1 = Hash::new([1; 28]);
        let p2 = Hash::new([2; 28]);
        let a_zero = Bytes::from(b"zero".to_vec());
        let a_pos = Bytes::from(b"pos".to_vec());

        // Mix of zero and positive within one policy, plus an all-zero policy.
        let mixed = alonzo::Value::Multiasset(
            1_500_000,
            BTreeMap::from([
                (
                    p1,
                    BTreeMap::from([(a_zero.clone(), 0), (a_pos.clone(), 42)]),
                ),
                (p2, BTreeMap::from([(a_zero.clone(), 0)])),
            ]),
        );
        let converted = from_alonzo_value(&mixed);
        let Value::Multiasset(coin, map) = converted else {
            panic!("expected Multiasset");
        };
        assert_eq!(coin, 1_500_000);
        assert_eq!(map.len(), 1);
        let inner = map.get(&p1).expect("p1 retained");
        assert_eq!(inner.len(), 1);
        assert_eq!(
            inner.get(&a_pos),
            Some(&PositiveCoin::try_from(42).unwrap())
        );

        // All-zero policies collapse to Value::Coin.
        let all_zero = alonzo::Value::Multiasset(
            2_000_000,
            BTreeMap::from([(p2, BTreeMap::from([(a_zero, 0)]))]),
        );
        assert_eq!(from_alonzo_value(&all_zero), Value::Coin(2_000_000));
    }

    #[test]
    fn get_data_info_deduplicates_and_sorts_witness_datums() {
        let d0 = PlutusData::BigInt(BigInt::Int(0_i64.into()));
        let d1 = PlutusData::BigInt(BigInt::Int(1_i64.into()));
        let d0_bytes = minicbor::to_vec(&d0).unwrap();
        let d1_bytes = minicbor::to_vec(&d1).unwrap();
        let k0: KeepRaw<'_, PlutusData> = minicbor::decode(&d0_bytes).unwrap();
        let k0_dup: KeepRaw<'_, PlutusData> = minicbor::decode(&d0_bytes).unwrap();
        let k1: KeepRaw<'_, PlutusData> = minicbor::decode(&d1_bytes).unwrap();

        let h0 = k0.original_hash();
        let h1 = k1.original_hash();

        let ws = WitnessSet {
            vkeywitness: None,
            native_script: None,
            bootstrap_witness: None,
            plutus_v1_script: None,
            plutus_data: pallas_codec::utils::NonEmptySet::from_vec(vec![k0, k1, k0_dup])
                .map(KeepRaw::from),
            redeemer: None::<KeepRaw<'_, Redeemers>>,
            plutus_v2_script: None,
            plutus_v3_script: None,
        };
        let info = get_data_info(&ws);
        let mut expected = vec![(h0, d0), (h1, d1)];
        expected.sort_by_key(|(h, _)| *h);
        assert_eq!(info, expected);
    }

    #[test]
    fn get_validity_range_info_translates_byron_and_shelley_slots() {
        use super::{TimeRange, get_validity_range_info};

        let sc = SlotConfig::default();
        let eval_range = |start: Option<u64>, ttl: Option<u64>, config: &SlotConfig| {
            let tx = empty_conway_tx();
            let mut body = (*tx.transaction_body).clone();
            body.validity_interval_start = start;
            body.ttl = ttl;
            get_validity_range_info(&body, config)
        };

        for (slot, expected_ms) in [
            (0, 1_506_203_091_000),
            (1_000, 1_506_223_091_000),
            (58_312, 1_507_369_331_000),
            (4_492_799, 1_596_059_071_000),
            (4_492_800, 1_596_059_091_000),
            (4_492_801, 1_596_059_092_000),
        ] {
            let range = eval_range(Some(slot), Some(slot), &sc).expect("valid slot");
            assert_eq!(
                range,
                TimeRange {
                    lower_bound: Some(expected_ms),
                    upper_bound: Some(expected_ms),
                },
                "slot={slot}"
            );
        }

        // Disabled Byron translation rejects slots before zero_slot.
        let no_byron = SlotConfig {
            byron_slot_length: None,
            ..sc.clone()
        };
        assert!(matches!(
            eval_range(Some(1_000), None, &no_byron),
            Err(Error::SlotTooFarInThePast {
                oldest_allowed: 4_492_800
            })
        ));

        // Multiplication overflow returns SlotTooFarInThePast instead of panicking.
        let mul_overflow = SlotConfig {
            slot_length: 1_000,
            zero_slot: u64::MAX,
            zero_time: 1_596_059_091_000,
            byron_slot_length: Some(20_000),
        };
        assert!(matches!(
            eval_range(Some(0), None, &mul_overflow),
            Err(Error::SlotTooFarInThePast {
                oldest_allowed: u64::MAX
            })
        ));

        // Subtraction underflow returns SlotTooFarInThePast instead of panicking.
        let sub_underflow = SlotConfig {
            slot_length: 1_000,
            zero_slot: 100,
            zero_time: 1_000,
            byron_slot_length: Some(20_000),
        };
        assert!(matches!(
            eval_range(Some(0), None, &sub_underflow),
            Err(Error::SlotTooFarInThePast {
                oldest_allowed: 100
            })
        ));
    }

    #[test]
    fn sort_value_prunes_zero_quantities_and_empty_policies() {
        use super::sort_value;

        let zero: PositiveCoin = minicbor::decode(&[0x00]).unwrap();
        let pos = PositiveCoin::try_from(42).unwrap();
        let p1 = Hash::new([1; 28]);
        let p2 = Hash::new([2; 28]);
        let p3 = Hash::new([3; 28]);
        let a_zero = Bytes::from(b"zero".to_vec());
        let a_pos = Bytes::from(b"pos".to_vec());

        // Mixed policy keeps only positive asset; all-zero and empty policies are dropped.
        let mixed = Value::Multiasset(
            1_500_000,
            BTreeMap::from([
                (
                    p1,
                    BTreeMap::from([(a_zero.clone(), zero), (a_pos.clone(), pos)]),
                ),
                (p2, BTreeMap::from([(a_zero.clone(), zero)])),
                (p3, BTreeMap::new()),
            ]),
        );
        assert_eq!(
            sort_value(&mixed),
            Value::Multiasset(
                1_500_000,
                BTreeMap::from([(p1, BTreeMap::from([(a_pos, pos)]))])
            )
        );

        // All-zero multiasset collapses to Value::Coin.
        let all_zero = Value::Multiasset(
            2_000_000,
            BTreeMap::from([(p2, BTreeMap::from([(a_zero, zero)]))]),
        );
        assert_eq!(sort_value(&all_zero), Value::Coin(2_000_000));

        // Empty policy map collapses to Value::Coin.
        let empty = Value::Multiasset(3_000_000, BTreeMap::new());
        assert_eq!(sort_value(&empty), Value::Coin(3_000_000));
    }

    fn encode_raw_redeemer_map(entries: &[(RedeemerTag, u32, PlutusData, ExUnits)]) -> Vec<u8> {
        let mut buf = Vec::new();
        let mut enc = minicbor::Encoder::new(&mut buf);
        enc.map(entries.len() as u64).unwrap();
        for (tag, index, data, ex_units) in entries {
            enc.array(2).unwrap();
            enc.encode(tag).unwrap();
            enc.u32(*index).unwrap();
            enc.array(2).unwrap();
            enc.encode(data).unwrap();
            enc.encode(ex_units).unwrap();
        }
        buf
    }

    #[test]
    fn get_redeemers_info_deduplicates_list_last_wins() {
        use super::{ScriptPurpose, get_redeemers_info};

        let p_mint = Hash::new([0xaa; 28]);
        let p_cert =
            Certificate::StakeRegistration(StakeCredential::AddrKeyhash(Hash::new([0xbb; 28])));
        let to_purpose = |k: &super::RedeemersKey| match k.tag {
            RedeemerTag::Mint => Ok(ScriptPurpose::Minting(p_mint)),
            RedeemerTag::Cert => Ok(ScriptPurpose::Certifying(k.index as usize, p_cert.clone())),
            _ => Err(Error::ExtraneousRedeemer),
        };

        let d1 = PlutusData::BigInt(BigInt::Int(1_i64.into()));
        let d2 = PlutusData::BigInt(BigInt::Int(2_i64.into()));
        let d3 = PlutusData::BigInt(BigInt::Int(3_i64.into()));

        // Earlier smaller budget + later larger budget, plus an unsorted Cert entry.
        let ws_grow = WitnessSet {
            vkeywitness: None,
            native_script: None,
            bootstrap_witness: None,
            plutus_v1_script: None,
            plutus_data: None,
            redeemer: Some(KeepRaw::from(Redeemers::List(vec![
                ConwayRedeemer {
                    tag: RedeemerTag::Mint,
                    index: 0,
                    data: d1.clone(),
                    ex_units: ExUnits { mem: 10, steps: 20 },
                },
                ConwayRedeemer {
                    tag: RedeemerTag::Cert,
                    index: 0,
                    data: d3.clone(),
                    ex_units: ExUnits { mem: 30, steps: 40 },
                },
                ConwayRedeemer {
                    tag: RedeemerTag::Mint,
                    index: 0,
                    data: d2.clone(),
                    ex_units: ExUnits {
                        mem: 100,
                        steps: 200,
                    },
                },
            ]))),
            plutus_v2_script: None,
            plutus_v3_script: None,
        };
        let info_grow = get_redeemers_info(&ws_grow, to_purpose).unwrap();
        assert_eq!(info_grow.len(), 2);
        assert_eq!(info_grow[0].0, ScriptPurpose::Minting(p_mint));
        assert_eq!(info_grow[0].1.data, d2);
        assert_eq!(
            info_grow[0].1.ex_units,
            ExUnits {
                mem: 100,
                steps: 200
            }
        );
        assert_eq!(info_grow[1].0, ScriptPurpose::Certifying(0, p_cert.clone()));
        assert_eq!(info_grow[1].1.data, d3);

        // Earlier larger budget + later smaller budget.
        let ws_shrink = WitnessSet {
            vkeywitness: None,
            native_script: None,
            bootstrap_witness: None,
            plutus_v1_script: None,
            plutus_data: None,
            redeemer: Some(KeepRaw::from(Redeemers::List(vec![
                ConwayRedeemer {
                    tag: RedeemerTag::Mint,
                    index: 0,
                    data: d1,
                    ex_units: ExUnits {
                        mem: 500,
                        steps: 900,
                    },
                },
                ConwayRedeemer {
                    tag: RedeemerTag::Mint,
                    index: 0,
                    data: d2.clone(),
                    ex_units: ExUnits { mem: 50, steps: 90 },
                },
            ]))),
            plutus_v2_script: None,
            plutus_v3_script: None,
        };
        let info_shrink = get_redeemers_info(&ws_shrink, to_purpose).unwrap();
        assert_eq!(info_shrink.len(), 1);
        assert_eq!(info_shrink[0].0, ScriptPurpose::Minting(p_mint));
        assert_eq!(info_shrink[0].1.data, d2);
        assert_eq!(info_shrink[0].1.ex_units, ExUnits { mem: 50, steps: 90 });
    }

    #[test]
    fn get_redeemers_info_deduplicates_map_last_wins() {
        use super::{ScriptPurpose, get_redeemers_info};

        let p_mint = Hash::new([0xcc; 28]);
        let to_purpose = |_: &super::RedeemersKey| Ok(ScriptPurpose::Minting(p_mint));

        let d1 = PlutusData::BigInt(BigInt::Int(11_i64.into()));
        let d2 = PlutusData::BigInt(BigInt::Int(22_i64.into()));

        for (first_units, second_units) in [
            (
                ExUnits { mem: 10, steps: 20 },
                ExUnits {
                    mem: 100,
                    steps: 200,
                },
            ),
            (
                ExUnits {
                    mem: 500,
                    steps: 900,
                },
                ExUnits { mem: 50, steps: 90 },
            ),
        ] {
            let redeemer_map_cbor = encode_raw_redeemer_map(&[
                (RedeemerTag::Mint, 0, d1.clone(), first_units),
                (RedeemerTag::Mint, 0, d2.clone(), second_units),
            ]);
            let mut ws_cbor = vec![0xa1, 0x05]; // { 5: <redeemers> }
            ws_cbor.extend_from_slice(&redeemer_map_cbor);
            let ws: WitnessSet<'_> = minicbor::decode(&ws_cbor).unwrap();

            let info = get_redeemers_info(&ws, to_purpose).unwrap();
            assert_eq!(info.len(), 1);
            assert_eq!(info[0].0, ScriptPurpose::Minting(p_mint));
            assert_eq!(info[0].1.data, d2);
            assert_eq!(info[0].1.ex_units, second_units);
        }
    }

    #[test]
    fn tx_info_v2_redeemers_contains_one_last_entry_per_purpose() {
        use super::{MintValue, ScriptPurpose, TxInfo, TxInfoV2};
        use pallas_primitives::NonZeroInt;

        let policy_id = Hash::new([0xdd; 28]);
        let asset_name = Bytes::from(b"tok".to_vec());
        let mut mint_assets = BTreeMap::new();
        mint_assets.insert(asset_name, NonZeroInt::try_from(1).unwrap());
        let mut mint = BTreeMap::new();
        mint.insert(policy_id, mint_assets);

        let mut tx = empty_conway_tx();
        let mut body = (*tx.transaction_body).clone();
        body.mint = Some(mint.clone());
        let body_bytes = minicbor::to_vec(&body).unwrap();
        tx.transaction_body = minicbor::decode(&body_bytes).unwrap();

        let d1 = PlutusData::BigInt(BigInt::Int(1_i64.into()));
        let d2 = PlutusData::BigInt(BigInt::Int(2_i64.into()));
        let ws = WitnessSet {
            vkeywitness: None,
            native_script: None,
            bootstrap_witness: None,
            plutus_v1_script: None,
            plutus_data: None,
            redeemer: Some(KeepRaw::from(Redeemers::List(vec![
                ConwayRedeemer {
                    tag: RedeemerTag::Mint,
                    index: 0,
                    data: d1,
                    ex_units: ExUnits { mem: 10, steps: 20 },
                },
                ConwayRedeemer {
                    tag: RedeemerTag::Mint,
                    index: 0,
                    data: d2.clone(),
                    ex_units: ExUnits {
                        mem: 100,
                        steps: 200,
                    },
                },
            ]))),
            plutus_v2_script: None,
            plutus_v3_script: None,
        };
        let ws_bytes = minicbor::to_vec(&ws).unwrap();
        tx.transaction_witness_set = minicbor::decode(&ws_bytes).unwrap();

        let TxInfo::V2(info) =
            TxInfoV2::from_transaction(&tx, &[], &SlotConfig::default()).unwrap()
        else {
            panic!("expected TxInfo::V2");
        };
        assert_eq!(info.mint, MintValue { mint_value: mint });
        assert_eq!(info.redeemers.len(), 1);
        assert_eq!(info.redeemers[0].0, ScriptPurpose::Minting(policy_id));
        assert_eq!(info.redeemers[0].1.data, d2);
        assert_eq!(
            info.redeemers[0].1.ex_units,
            ExUnits {
                mem: 100,
                steps: 200
            }
        );
    }

    #[test]
    fn get_redeemers_info_raw_preserves_duplicates_for_list_and_map() {
        use super::{ScriptPurpose, get_redeemers_info, get_redeemers_info_inner};

        let p_mint = Hash::new([0xee; 28]);
        let to_purpose = |_: &super::RedeemersKey| Ok(ScriptPurpose::Minting(p_mint));

        let d1 = PlutusData::BigInt(BigInt::Int(1_i64.into()));
        let d2 = PlutusData::BigInt(BigInt::Int(2_i64.into()));
        let u1 = ExUnits { mem: 10, steps: 20 };
        let u2 = ExUnits {
            mem: 100,
            steps: 200,
        };

        let list_ws = WitnessSet {
            vkeywitness: None,
            native_script: None,
            bootstrap_witness: None,
            plutus_v1_script: None,
            plutus_data: None,
            redeemer: Some(KeepRaw::from(Redeemers::List(vec![
                ConwayRedeemer {
                    tag: RedeemerTag::Mint,
                    index: 0,
                    data: d1.clone(),
                    ex_units: u1,
                },
                ConwayRedeemer {
                    tag: RedeemerTag::Mint,
                    index: 0,
                    data: d2.clone(),
                    ex_units: u2,
                },
            ]))),
            plutus_v2_script: None,
            plutus_v3_script: None,
        };
        let list_raw = get_redeemers_info_inner(&list_ws, to_purpose, false).unwrap();
        assert_eq!(list_raw.len(), 2);
        assert_eq!(list_raw[0].1.data, d1);
        assert_eq!(list_raw[0].1.ex_units, u1);
        assert_eq!(list_raw[1].1.data, d2);
        assert_eq!(list_raw[1].1.ex_units, u2);
        let list_dedup = get_redeemers_info(&list_ws, to_purpose).unwrap();
        assert_eq!(list_dedup.len(), 1);
        assert_eq!(list_dedup[0].1.data, d2);
        assert_eq!(list_dedup[0].1.ex_units, u2);

        let redeemer_map_cbor = encode_raw_redeemer_map(&[
            (RedeemerTag::Mint, 0, d1.clone(), u1),
            (RedeemerTag::Mint, 0, d2.clone(), u2),
        ]);
        let mut ws_cbor = vec![0xa1, 0x05];
        ws_cbor.extend_from_slice(&redeemer_map_cbor);
        let map_ws: WitnessSet<'_> = minicbor::decode(&ws_cbor).unwrap();

        // Redeemers::Map decodes into a BTreeMap, so duplicate map keys are
        // already collapsed last-wins during CBOR decoding.
        let map_raw = get_redeemers_info_inner(&map_ws, to_purpose, false).unwrap();
        assert_eq!(map_raw.len(), 1);
        assert_eq!(map_raw[0].1.data, d2);
        assert_eq!(map_raw[0].1.ex_units, u2);
        let map_dedup = get_redeemers_info(&map_ws, to_purpose).unwrap();
        assert_eq!(map_dedup.len(), 1);
        assert_eq!(map_dedup[0].1.data, d2);
        assert_eq!(map_dedup[0].1.ex_units, u2);
    }

    fn reward_account(header: u8, fill: u8) -> Bytes {
        let mut account = vec![fill; 29];
        account[0] = header;
        Bytes::from(account)
    }

    fn reward_redeemer() -> ConwayRedeemer {
        ConwayRedeemer {
            tag: RedeemerTag::Reward,
            index: 0,
            data: PlutusData::BigInt(BigInt::Int(0_i64.into())),
            ex_units: ExUnits { mem: 0, steps: 0 },
        }
    }

    fn conway_tx_bytes_with_withdrawals(withdrawals: BTreeMap<Bytes, super::Coin>) -> Vec<u8> {
        let mut tx = empty_conway_tx();
        let mut body = (*tx.transaction_body).clone();
        body.withdrawals = Some(withdrawals);
        let body_bytes = minicbor::to_vec(&body).unwrap();
        tx.transaction_body = minicbor::decode(&body_bytes).unwrap();

        let ws = WitnessSet {
            vkeywitness: None,
            native_script: None,
            bootstrap_witness: None,
            plutus_v1_script: None,
            plutus_data: None,
            redeemer: Some(KeepRaw::from(Redeemers::List(vec![reward_redeemer()]))),
            plutus_v2_script: None,
            plutus_v3_script: None,
        };
        let ws_bytes = minicbor::to_vec(&ws).unwrap();
        tx.transaction_witness_set = minicbor::decode(&ws_bytes).unwrap();

        minicbor::to_vec(&tx).unwrap()
    }

    #[test]
    fn malformed_withdrawal_keys_return_bad_withdrawal_address() {
        use super::{Address, TxInfoV2, TxInfoV3};

        let short_key = Bytes::from(vec![1, 2, 3, 4, 5]);
        let payment_key = shelley_payment_address();
        let byron_key = byron_address();

        assert!(Address::from_bytes(&short_key).is_err());
        assert!(matches!(
            Address::from_bytes(&payment_key),
            Ok(Address::Shelley(_))
        ));
        assert!(matches!(
            Address::from_bytes(&byron_key),
            Ok(Address::Byron(_))
        ));

        let table = DataLookupTable::from_parts(HashMap::new(), HashMap::new());
        let redeemer = reward_redeemer();
        let valid_script = reward_account(0xf1, 0x07);

        for (label, key) in [
            ("short", short_key),
            ("payment", payment_key),
            ("byron", byron_key),
        ] {
            for withdrawals in [
                BTreeMap::from([(key.clone(), 1)]),
                BTreeMap::from([(key.clone(), 1), (valid_script.clone(), 2)]),
            ] {
                let tx_bytes = conway_tx_bytes_with_withdrawals(withdrawals);
                let tx: Tx<'_> = minicbor::decode(&tx_bytes).unwrap();

                assert!(
                    matches!(
                        find_script(&redeemer, &tx, &[], &table),
                        Err(Error::BadWithdrawalAddress)
                    ),
                    "find_script should reject {label} withdrawal key"
                );
                assert!(
                    matches!(
                        TxInfoV1::from_transaction(&tx, &[], &SlotConfig::default()),
                        Err(Error::BadWithdrawalAddress)
                    ),
                    "TxInfoV1 should reject {label} withdrawal key"
                );
                assert!(
                    matches!(
                        TxInfoV2::from_transaction(&tx, &[], &SlotConfig::default()),
                        Err(Error::BadWithdrawalAddress)
                    ),
                    "TxInfoV2 should reject {label} withdrawal key"
                );
                assert!(
                    matches!(
                        TxInfoV3::from_transaction(&tx, &[], &SlotConfig::default()),
                        Err(Error::BadWithdrawalAddress)
                    ),
                    "TxInfoV3 should reject {label} withdrawal key"
                );
                assert!(
                    matches!(
                        TxInfoV3::from_transaction_raw_redeemers(&tx, &[], &SlotConfig::default()),
                        Err(Error::BadWithdrawalAddress)
                    ),
                    "TxInfoV3 (raw redeemers) should reject {label} withdrawal key"
                );
            }
        }
    }

    #[test]
    fn valid_withdrawals_preserve_ledger_order() {
        use super::{Address, TxInfo, TxInfoV3};
        use std::cmp::Ordering;

        let script_low = reward_account(0xf1, 0x01);
        let script_high = reward_account(0xf1, 0x02);
        let key_mainnet = reward_account(0xe1, 0x00);
        let key_testnet = reward_account(0xe0, 0xff);

        assert_eq!(
            sort_reward_accounts(&key_testnet, &script_low),
            Ordering::Less
        );
        assert_eq!(
            sort_reward_accounts(&script_low, &key_mainnet),
            Ordering::Less
        );
        assert_eq!(
            sort_reward_accounts(&script_low, &script_high),
            Ordering::Less
        );

        let pair = BTreeMap::from([(key_mainnet.clone(), 1), (script_low.clone(), 2)]);
        let expected = [
            (Address::from_bytes(&script_low).unwrap(), 2),
            (Address::from_bytes(&key_mainnet).unwrap(), 1),
        ];
        assert_eq!(get_withdrawals_info(&Some(pair.clone())), expected);

        let tx_bytes = conway_tx_bytes_with_withdrawals(pair);
        let tx: Tx<'_> = minicbor::decode(&tx_bytes).unwrap();
        let ws = WitnessSet {
            vkeywitness: None,
            native_script: None,
            bootstrap_witness: None,
            plutus_v1_script: None,
            plutus_data: None,
            redeemer: None,
            plutus_v2_script: None,
            plutus_v3_script: None,
        };
        let mut tx = tx;
        let ws_bytes = minicbor::to_vec(&ws).unwrap();
        tx.transaction_witness_set = minicbor::decode(&ws_bytes).unwrap();

        let TxInfo::V3(info) =
            TxInfoV3::from_transaction(&tx, &[], &SlotConfig::default()).unwrap()
        else {
            panic!("expected TxInfo::V3");
        };
        assert_eq!(info.withdrawals.as_slice(), &expected);
    }
}
