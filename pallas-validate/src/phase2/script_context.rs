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
    pub fn scripts(&self) -> HashMap<ScriptHash, ScriptVersion> {
        self.scripts.clone()
    }

    pub(crate) fn to_ledger(&self) -> pallas_plutus::ledger::script_context::DataLookupTable {
        let scripts = self
            .scripts
            .iter()
            .map(|(hash, version)| {
                let mapped = match version {
                    ScriptVersion::Native(s) => {
                        pallas_plutus::ledger::script_context::ScriptVersion::Native(s.clone())
                    }
                    ScriptVersion::V1(s) => {
                        pallas_plutus::ledger::script_context::ScriptVersion::V1(s.clone())
                    }
                    ScriptVersion::V2(s) => {
                        pallas_plutus::ledger::script_context::ScriptVersion::V2(s.clone())
                    }
                    ScriptVersion::V3(s) => {
                        pallas_plutus::ledger::script_context::ScriptVersion::V3(s.clone())
                    }
                };
                (*hash, mapped)
            })
            .collect();

        pallas_plutus::ledger::script_context::DataLookupTable::from_parts(
            self.datum.clone(),
            scripts,
        )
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
        if tx.transaction_body.reference_inputs.is_some() {
            return Err(Error::ScriptAndInputRefNotAllowed);
        }

        let inputs = get_tx_in_info_v1(&tx.transaction_body.inputs, utxos)?;
        let certificates = get_certificates_info(&tx.transaction_body.certificates);
        let withdrawals =
            KeyValuePairs::from(try_get_withdrawals_info(&tx.transaction_body.withdrawals)?);
        let mint = get_mint_info(&tx.transaction_body.mint);

        let redeemers = get_redeemers_info(
            &tx.transaction_witness_set,
            script_purpose_builder(&inputs[..], &mint, &certificates, &withdrawals, &[], &[]),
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
        let inputs = get_tx_in_info_v2(&tx.transaction_body.inputs, utxos)?;
        let certificates = get_certificates_info(&tx.transaction_body.certificates);
        let withdrawals =
            KeyValuePairs::from(try_get_withdrawals_info(&tx.transaction_body.withdrawals)?);
        let mint = get_mint_info(&tx.transaction_body.mint);

        let redeemers = get_redeemers_info(
            &tx.transaction_witness_set,
            script_purpose_builder(&inputs[..], &mint, &certificates, &withdrawals, &[], &[]),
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
        let inputs = get_tx_in_info_v2(&tx.transaction_body.inputs, utxos)?;

        let certificates = get_certificates_info(&tx.transaction_body.certificates);

        let withdrawals =
            KeyValuePairs::from(try_get_withdrawals_info(&tx.transaction_body.withdrawals)?);

        let mint = get_mint_info(&tx.transaction_body.mint);

        let proposal_procedures =
            get_proposal_procedures_info(&tx.transaction_body.proposal_procedures);

        let votes = get_votes_info(&tx.transaction_body.voting_procedures);

        let redeemers = get_redeemers_info(
            &tx.transaction_witness_set,
            script_purpose_builder(
                &inputs[..],
                &mint,
                &certificates,
                &withdrawals,
                &proposal_procedures,
                &votes.iter().map(|(k, _v)| k).collect_vec()[..],
            ),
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
}

impl Default for SlotConfig {
    fn default() -> Self {
        Self {
            slot_length: 1000,
            zero_slot: 4492800,
            zero_time: 1596059091000,
        }
    }
}

// --------------------- Translations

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

            match &utxo.output {
                TransactionOutput::Legacy(_) => {}
                TransactionOutput::PostAlonzo(output) => {
                    if let Some(DatumOption::Data(_)) =
                        output.datum_option.clone().map(|x| x.unwrap())
                    {
                        return Err(Error::InlineDatumNotAllowed);
                    }

                    if output.script_ref.is_some() {
                        return Err(Error::ScriptAndInputRefNotAllowed);
                    }
                }
            }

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
                .sorted_by(|(accnt_a, _), (accnt_b, _)| cmp_reward_accounts(accnt_a, accnt_b))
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
            return Err(Error::SlotTooFarInThePast {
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
                .sorted()
                .collect()
        })
        .unwrap_or_default()
}

pub fn get_redeemers_info<'a>(
    witness_set: &'a WitnessSet,
    to_script_purpose: impl for<'b> Fn(&'b RedeemersKey) -> Result<ScriptPurpose, Error>,
) -> Result<KeyValuePairs<ScriptPurpose, Redeemer>, Error> {
    Ok(KeyValuePairs::from(
        witness_set
            .redeemer
            .as_deref()
            .map(|m| {
                let redeemers: Vec<(RedeemersKey, &PlutusData, pallas_primitives::ExUnits)> =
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
                                    &r.data,
                                    r.ex_units,
                                )
                            })
                            .collect(),
                        pallas_primitives::conway::Redeemers::Map(arr) => arr
                            .iter()
                            .map(|(k, v)| (k.clone(), &v.data, v.ex_units))
                            .collect(),
                    };

                redeemers
                    .into_iter()
                    .sorted_by(|a, b| sort_redeemers(&a.0, &b.0))
                    .map(|(redeemer_key, data, ex_units)| {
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
                Certificate::StakeDeregistration(stake_credential)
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
                | Certificate::Reg { .. }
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
                // Preserve originally empty policies for v1 compatibility; drop policies emptied by skipping zeros.
                if tokens.is_empty() || !inner_btree.is_empty() {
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
                    inner_btree.insert(asset_name.clone(), *quantity);
                }
                ma_btree.insert(*policy_id, inner_btree);
            }
            Value::Multiasset(*coin, ma_btree)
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

#[deprecated(
    since = "1.6.0",
    note = "use pallas_traverse::withdrawals::cmp_reward_accounts"
)]
pub fn sort_reward_accounts(a: &Bytes, b: &Bytes) -> Ordering {
    cmp_reward_accounts(a, b)
}

#[cfg(test)]
mod tests {
    use super::{
        Address, BTreeMap, Bytes, DataLookupTable, Hash, NativeScript, PostAlonzoTransactionOutput,
        ResolvedInput, ScriptRef, TransactionInput, TransactionOutput, Value, cmp_reward_accounts,
        get_withdrawals_info,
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

    #[test]
    fn from_alonzo_value_prunes_zero_quantities_and_empty_policies() {
        use super::from_alonzo_value;
        use pallas_codec::utils::PositiveCoin;
        use pallas_primitives::alonzo;
        use std::collections::BTreeMap;

        let p1 = Hash::new([1; 28]);
        let p2 = Hash::new([2; 28]);
        let a_zero = pallas_codec::utils::Bytes::from(b"zero".to_vec());
        let a_pos = pallas_codec::utils::Bytes::from(b"pos".to_vec());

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
        assert_eq!(
            from_alonzo_value(&mixed),
            Value::Multiasset(
                1_500_000,
                BTreeMap::from([(
                    p1,
                    BTreeMap::from([(a_pos, PositiveCoin::try_from(42).unwrap())])
                )]),
            )
        );

        let all_zero = alonzo::Value::Multiasset(
            2_000_000,
            BTreeMap::from([(p2, BTreeMap::from([(a_zero, 0)]))]),
        );
        assert_eq!(from_alonzo_value(&all_zero), Value::Coin(2_000_000));
    }

    #[test]
    fn from_alonzo_value_preserves_originally_empty_policies() {
        use super::from_alonzo_value;
        use pallas_codec::utils::PositiveCoin;
        use pallas_primitives::alonzo;
        use std::collections::BTreeMap;

        let p1 = Hash::new([1; 28]);
        let p2 = Hash::new([2; 28]);
        let a_zero = pallas_codec::utils::Bytes::from(b"zero".to_vec());
        let a_pos = pallas_codec::utils::Bytes::from(b"pos".to_vec());

        let empty_policy =
            alonzo::Value::Multiasset(1_500_000, BTreeMap::from([(p1, BTreeMap::new())]));
        assert_eq!(
            from_alonzo_value(&empty_policy),
            Value::Multiasset(1_500_000, BTreeMap::from([(p1, BTreeMap::new())]))
        );

        let empty_and_positive = alonzo::Value::Multiasset(
            1_500_000,
            BTreeMap::from([
                (p1, BTreeMap::new()),
                (p2, BTreeMap::from([(a_pos.clone(), 42)])),
            ]),
        );
        assert_eq!(
            from_alonzo_value(&empty_and_positive),
            Value::Multiasset(
                1_500_000,
                BTreeMap::from([
                    (p1, BTreeMap::new()),
                    (
                        p2,
                        BTreeMap::from([(a_pos, PositiveCoin::try_from(42).unwrap())])
                    ),
                ]),
            )
        );

        let empty_and_zero_only = alonzo::Value::Multiasset(
            1_500_000,
            BTreeMap::from([(p1, BTreeMap::new()), (p2, BTreeMap::from([(a_zero, 0)]))]),
        );
        assert_eq!(
            from_alonzo_value(&empty_and_zero_only),
            Value::Multiasset(1_500_000, BTreeMap::from([(p1, BTreeMap::new())]))
        );

        let empty_outer = alonzo::Value::Multiasset(1_500_000, BTreeMap::new());
        assert_eq!(from_alonzo_value(&empty_outer), Value::Coin(1_500_000));
    }

    fn reward_account(header: u8) -> Bytes {
        let mut account = vec![7; 29];
        account[0] = header;
        Bytes::from(account)
    }

    #[test]
    fn withdrawals_list_a_script_account_before_a_key_account() {
        let withdrawals = BTreeMap::from([(reward_account(0xe1), 1), (reward_account(0xf1), 2)]);

        let expected = [(0xf1, 2), (0xe1, 1)].map(|(header, coin)| {
            let account = Address::from_bytes(&reward_account(header)).unwrap();
            (account, coin)
        });

        assert_eq!(get_withdrawals_info(&Some(withdrawals)), expected);
    }

    #[test]
    #[allow(deprecated)]
    fn the_deprecated_reward_account_order_agrees_with_the_traverse_one() {
        let accounts = [0xe0, 0xf0, 0xe1, 0xf1].map(reward_account);

        for a in &accounts {
            for b in &accounts {
                assert_eq!(super::sort_reward_accounts(a, b), cmp_reward_accounts(a, b));
            }
        }
    }

    fn shelley_payment_address() -> Bytes {
        let mut addr = vec![0x61];
        addr.extend_from_slice(&[0xaa; 28]);
        addr.into()
    }

    fn byron_address() -> Bytes {
        hex::decode(
            "82d818582183581c00000000000000000000000000000000000000000000000000000000a0001a81462e8e",
        )
        .unwrap()
        .into()
    }

    fn reward_redeemer() -> super::Redeemer {
        use pallas_primitives::{
            ExUnits, PlutusData,
            conway::{BigInt, RedeemerTag},
        };

        super::Redeemer {
            tag: RedeemerTag::Reward,
            index: 0,
            data: PlutusData::BigInt(BigInt::Int(0_i64.into())),
            ex_units: ExUnits { mem: 0, steps: 0 },
        }
    }

    fn conway_tx_bytes_with_withdrawals(
        withdrawals: BTreeMap<Bytes, super::Coin>,
        with_redeemer: bool,
    ) -> Vec<u8> {
        use pallas_codec::minicbor;
        use pallas_primitives::conway::{Redeemers, Tx, WitnessSet};

        const EMPTY_CONWAY_TX_CBOR: [u8; 11] = [
            0x84, // tx
            0xa3, 0x00, 0x80, 0x01, 0x80, 0x02, 0x00, // body: inputs, outputs, fee
            0xa0, // empty witness set
            0xf5, 0xf6, // valid, no aux
        ];

        let mut tx: Tx<'_> = minicbor::decode(&EMPTY_CONWAY_TX_CBOR).unwrap();
        let mut body = (*tx.transaction_body).clone();
        body.withdrawals = Some(withdrawals);
        let body_bytes = minicbor::to_vec(&body).unwrap();
        tx.transaction_body = minicbor::decode(&body_bytes).unwrap();

        let ws_bytes;
        if with_redeemer {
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
            ws_bytes = minicbor::to_vec(&ws).unwrap();
            tx.transaction_witness_set = minicbor::decode(&ws_bytes).unwrap();
        }

        minicbor::to_vec(&tx).unwrap()
    }

    #[test]
    fn malformed_withdrawal_keys_return_bad_withdrawal_address() {
        use super::{Error, HashMap, SlotConfig, TxInfoV1, TxInfoV2, TxInfoV3, find_script};
        use pallas_codec::minicbor;
        use pallas_primitives::conway::Tx;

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

        let table = DataLookupTable {
            datum: HashMap::new(),
            scripts: HashMap::new(),
        };
        let redeemer = reward_redeemer();
        let valid_script = reward_account(0xf1);

        for (label, key) in [
            ("short", short_key),
            ("payment", payment_key),
            ("byron", byron_key),
        ] {
            for withdrawals in [
                BTreeMap::from([(key.clone(), 1)]),
                BTreeMap::from([(key.clone(), 1), (valid_script.clone(), 2)]),
            ] {
                let tx_bytes = conway_tx_bytes_with_withdrawals(withdrawals, true);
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
            }
        }
    }

    #[test]
    fn tx_info_v3_withdrawals_preserve_ledger_order() {
        use super::{SlotConfig, TxInfo, TxInfoV3};
        use pallas_codec::minicbor;
        use pallas_primitives::conway::Tx;

        let pair = BTreeMap::from([(reward_account(0xe1), 1), (reward_account(0xf1), 2)]);
        let expected = get_withdrawals_info(&Some(pair.clone()));

        let tx_bytes = conway_tx_bytes_with_withdrawals(pair, false);
        let tx: Tx<'_> = minicbor::decode(&tx_bytes).unwrap();
        let TxInfo::V3(info) =
            TxInfoV3::from_transaction(&tx, &[], &SlotConfig::default()).unwrap()
        else {
            panic!("expected TxInfo::V3");
        };
        assert_eq!(info.withdrawals.as_slice(), expected.as_slice());
    }
}
