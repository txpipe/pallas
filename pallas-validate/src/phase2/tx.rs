use crate::utils::{MultiEraProtocolParameters, UtxoMap};

use super::{
    error::Error,
    evaluator::{self, ScriptInvocation},
    script_context::{DataLookupTable, ResolvedInput, SlotConfig},
};
use pallas_codec::utils::{KeyValuePairs, MaybeIndefArray};
use pallas_plutus::{
    ledger::{
        script_context::{
            self as ledger_sc, DataLookupTable as LedgerDataLookupTable,
            ResolvedInput as LedgerResolvedInput, ScriptContext, ScriptInfo, ScriptVersion,
            SlotConfig as LedgerSlotConfig, TxInfo, TxInfoV1, TxInfoV2, TxInfoV3, find_script,
        },
        to_plutus_data::ToPlutusData,
    },
    uplc::{CostModel, ExBudget, ProtocolVersion},
};
use pallas_primitives::{
    ExUnits, PlutusData, alonzo,
    conway::{DatumOption, Language, Redeemer, RedeemerTag, TransactionOutput},
};
use pallas_traverse::{MultiEraRedeemer, MultiEraTx};

use tracing::{debug, instrument};

/// Default restricting execution budget used by [`eval_redeemer`], which does
/// not receive protocol parameters. Matches mainnet Conway epoch 661 limits.
const DEFAULT_EX_BUDGET: ExBudget = ExBudget::new(10_000_000_000, 16_500_000);

#[derive(Debug)]
pub struct TxEvalResult {
    pub tag: RedeemerTag,
    pub index: u32,
    pub units: ExUnits,
    pub success: bool,
    pub logs: Vec<String>,
    pub failure_message: Option<String>,
}

enum CostModelSource<'a> {
    Ledger(LedgerCostModels<'a>),
    MainnetDefault {
        protocol: ProtocolVersion,
        v1: Option<CostModel>,
        v2: Option<CostModel>,
        v3: Option<CostModel>,
    },
}

struct LedgerCostModels<'a> {
    pparams: &'a MultiEraProtocolParameters,
    protocol: ProtocolVersion,
    v1: Option<CostModel>,
    v2: Option<CostModel>,
    v3: Option<CostModel>,
}

impl<'a> LedgerCostModels<'a> {
    fn new(pparams: &'a MultiEraProtocolParameters) -> Self {
        Self {
            pparams,
            protocol: protocol_version_from_pparams(pparams),
            v1: None,
            v2: None,
            v3: None,
        }
    }

    fn get(&mut self, language: Language) -> Result<&CostModel, Error> {
        let slot = match language {
            Language::PlutusV1 => &mut self.v1,
            Language::PlutusV2 => &mut self.v2,
            Language::PlutusV3 => &mut self.v3,
        };
        if slot.is_none() {
            let Some(values) = cost_model_values(self.pparams, &language) else {
                return Err(Error::CostModelNotFound(language));
            };
            let plutus_language = evaluator::map_language(&language);
            let model = CostModel::from_ledger(plutus_language, self.protocol, values)
                .map_err(|_| Error::CostModelNotFound(language))?;
            *slot = Some(model);
        }
        Ok(slot.as_ref().expect("cost model populated above"))
    }
}

impl<'a> CostModelSource<'a> {
    fn from_pparams(pparams: &'a MultiEraProtocolParameters) -> Self {
        Self::Ledger(LedgerCostModels::new(pparams))
    }

    fn mainnet_default(protocol: ProtocolVersion) -> Self {
        Self::MainnetDefault {
            protocol,
            v1: None,
            v2: None,
            v3: None,
        }
    }

    fn protocol(&self) -> ProtocolVersion {
        match self {
            Self::Ledger(ledger) => ledger.protocol,
            Self::MainnetDefault { protocol, .. } => *protocol,
        }
    }

    fn budget(&self) -> ExBudget {
        match self {
            Self::Ledger(ledger) => budget_from_pparams(ledger.pparams),
            Self::MainnetDefault { .. } => DEFAULT_EX_BUDGET,
        }
    }

    fn get(&mut self, language: Language) -> Result<&CostModel, Error> {
        match self {
            Self::Ledger(ledger) => ledger.get(language),
            Self::MainnetDefault {
                protocol,
                v1,
                v2,
                v3,
            } => {
                let slot = match language {
                    Language::PlutusV1 => v1,
                    Language::PlutusV2 => v2,
                    Language::PlutusV3 => v3,
                };
                Ok(slot.get_or_insert_with(|| {
                    CostModel::mainnet_default(evaluator::map_language(&language), *protocol)
                }))
            }
        }
    }
}

fn protocol_version_from_pparams(pparams: &MultiEraProtocolParameters) -> ProtocolVersion {
    let (major, minor) = match pparams {
        MultiEraProtocolParameters::Byron(p) => {
            (u64::from(p.block_version.0), u64::from(p.block_version.1))
        }
        MultiEraProtocolParameters::Shelley(p) => p.protocol_version,
        MultiEraProtocolParameters::Alonzo(p) => p.protocol_version,
        MultiEraProtocolParameters::Babbage(p) => p.protocol_version,
        MultiEraProtocolParameters::Conway(p) => p.protocol_version,
    };
    ProtocolVersion::new(
        u32::try_from(major).unwrap_or(u32::MAX),
        u32::try_from(minor).unwrap_or(u32::MAX),
    )
}

fn cost_model_values<'a>(
    pparams: &'a MultiEraProtocolParameters,
    language: &Language,
) -> Option<&'a [i64]> {
    match pparams {
        MultiEraProtocolParameters::Conway(p) => match language {
            Language::PlutusV1 => p.cost_models_for_script_languages.plutus_v1.as_deref(),
            Language::PlutusV2 => p.cost_models_for_script_languages.plutus_v2.as_deref(),
            Language::PlutusV3 => p.cost_models_for_script_languages.plutus_v3.as_deref(),
        },
        MultiEraProtocolParameters::Babbage(p) => match language {
            Language::PlutusV1 => p.cost_models_for_script_languages.plutus_v1.as_deref(),
            Language::PlutusV2 => p.cost_models_for_script_languages.plutus_v2.as_deref(),
            Language::PlutusV3 => None,
        },
        MultiEraProtocolParameters::Alonzo(p) => match language {
            Language::PlutusV1 => p
                .cost_models_for_script_languages
                .get(&alonzo::Language::PlutusV1)
                .map(Vec::as_slice),
            Language::PlutusV2 | Language::PlutusV3 => None,
        },
        MultiEraProtocolParameters::Byron(_) | MultiEraProtocolParameters::Shelley(_) => None,
    }
}

fn budget_from_pparams(pparams: &MultiEraProtocolParameters) -> ExBudget {
    let units = match pparams {
        MultiEraProtocolParameters::Alonzo(p) => p.max_tx_ex_units,
        MultiEraProtocolParameters::Babbage(p) => p.max_tx_ex_units,
        MultiEraProtocolParameters::Conway(p) => p.max_tx_ex_units,
        MultiEraProtocolParameters::Byron(_) | MultiEraProtocolParameters::Shelley(_) => {
            return DEFAULT_EX_BUDGET;
        }
    };
    ExBudget::new(
        i64::try_from(units.steps).unwrap_or(i64::MAX),
        i64::try_from(units.mem).unwrap_or(i64::MAX),
    )
}

pub fn eval_tx(
    tx: &MultiEraTx,
    pparams: &MultiEraProtocolParameters,
    utxos: &UtxoMap,
    slot_config: &SlotConfig,
) -> Result<Vec<TxEvalResult>, Error> {
    let utxos = utxos
        .iter()
        .map(|(txoref, eracbor)| {
            Ok(LedgerResolvedInput {
                input: pallas_primitives::TransactionInput {
                    transaction_id: txoref.0,
                    index: txoref.1.into(),
                },
                output: pallas_codec::minicbor::decode(&eracbor.1)?,
            })
        })
        .collect::<Result<Vec<_>, pallas_codec::minicbor::decode::Error>>()?;

    let lookup_table = DrainLookupTable(LedgerDataLookupTable::from_transaction(tx, &utxos));
    let ledger_slot_config = to_ledger_slot_config(slot_config);
    let mut costs = CostModelSource::from_pparams(pparams);
    let redeemers = tx.redeemers();

    redeemers
        .iter()
        .map(|r| {
            eval_redeemer_inner(
                r,
                tx,
                &utxos,
                &lookup_table.0,
                &ledger_slot_config,
                &mut costs,
            )
        })
        .collect()
}

struct EvalEnv<'a> {
    protocol: ProtocolVersion,
    cost_model: &'a CostModel,
    budget: ExBudget,
}

fn execute_script(
    language: Language,
    tx_info: TxInfo,
    script_bytes: &[u8],
    datum: Option<PlutusData>,
    redeemer: &Redeemer,
    env: EvalEnv<'_>,
) -> Result<TxEvalResult, Error> {
    let mut datum = DrainDatum(datum);
    let script_context =
        DrainScriptContext(tx_info.into_script_context(redeemer, datum.0.as_ref()));
    let script_context_data = script_context
        .0
        .as_ref()
        .ok_or(Error::ScriptContextBuildError)?
        .to_plutus_data();
    drop(script_context);

    let invocation = match language {
        Language::PlutusV1 => ScriptInvocation::V1 {
            script: script_bytes,
            datum: datum.0.take(),
            redeemer: redeemer.to_plutus_data(),
            script_context: script_context_data,
        },
        Language::PlutusV2 => ScriptInvocation::V2 {
            script: script_bytes,
            datum: datum.0.take(),
            redeemer: redeemer.to_plutus_data(),
            script_context: script_context_data,
        },
        Language::PlutusV3 => ScriptInvocation::V3 {
            script: script_bytes,
            script_context: script_context_data,
        },
    };
    drop(datum);

    let result = evaluator::eval_script(invocation, env.protocol, env.cost_model, env.budget)?;

    if let Some(message) = &result.failure_message {
        debug!(
            message = %message,
            logs = ?result.logs,
            "phase-two script execution failed"
        );
    }

    Ok(TxEvalResult {
        tag: redeemer.tag,
        index: redeemer.index,
        success: result.success,
        units: result.units,
        logs: result.logs,
        failure_message: result.failure_message,
    })
}

fn eval_redeemer_inner(
    redeemer: &MultiEraRedeemer,
    tx: &MultiEraTx,
    utxos: &[LedgerResolvedInput],
    lookup_table: &LedgerDataLookupTable,
    slot_config: &LedgerSlotConfig,
    costs: &mut CostModelSource<'_>,
) -> Result<TxEvalResult, Error> {
    // TODO: trickle down the use of MultiEraX structs instead of dealing with
    // primitives directly. For now, we'll just downcast to Conway era.

    let tx = tx.as_conway().ok_or(Error::WrongEra())?;
    let redeemer = DrainRedeemer(redeemer.into_conway_deprecated().ok_or(Error::WrongEra())?);

    debug!("evaluating redeemer");

    let protocol = costs.protocol();
    let budget = costs.budget();

    match find_script(&redeemer.0, tx, utxos, lookup_table).map_err(Error::from_ledger)? {
        (ScriptVersion::Native(_), _) => Err(Error::NativeScriptPhaseTwo),

        (ScriptVersion::V1(script), datum) => {
            let mut datum = DrainDatum(datum);
            let cost_model = costs.get(Language::PlutusV1)?;
            let tx_info =
                TxInfoV1::from_transaction(tx, utxos, slot_config).map_err(Error::from_ledger)?;
            execute_script(
                Language::PlutusV1,
                tx_info,
                script.as_ref(),
                datum.0.take(),
                &redeemer.0,
                EvalEnv {
                    protocol,
                    cost_model,
                    budget,
                },
            )
        }

        (ScriptVersion::V2(script), datum) => {
            let mut datum = DrainDatum(datum);
            let cost_model = costs.get(Language::PlutusV2)?;
            let tx_info =
                TxInfoV2::from_transaction(tx, utxos, slot_config).map_err(Error::from_ledger)?;
            execute_script(
                Language::PlutusV2,
                tx_info,
                script.as_ref(),
                datum.0.take(),
                &redeemer.0,
                EvalEnv {
                    protocol,
                    cost_model,
                    budget,
                },
            )
        }

        (ScriptVersion::V3(script), datum) => {
            let mut datum = DrainDatum(datum);
            let cost_model = costs.get(Language::PlutusV3)?;
            let tx_info =
                TxInfoV3::from_transaction(tx, utxos, slot_config).map_err(Error::from_ledger)?;
            execute_script(
                Language::PlutusV3,
                tx_info,
                script.as_ref(),
                datum.0.take(),
                &redeemer.0,
                EvalEnv {
                    protocol,
                    cost_model,
                    budget,
                },
            )
        }
    }
}

fn to_ledger_slot_config(config: &SlotConfig) -> LedgerSlotConfig {
    let byron_slot_length = match (config.slot_length, config.zero_slot, config.zero_time) {
        // Mainnet, preprod, and legacy testnet (20s Byron slots).
        (1_000, 4_492_800, 1_596_059_091_000)
        | (1_000, 86_400, 1_655_769_600_000)
        | (1_000, 1_598_400, 1_595_967_616_000) => Some(20_000),
        _ => None,
    };

    ledger_sc::SlotConfig {
        slot_length: config.slot_length,
        zero_slot: config.zero_slot,
        zero_time: config.zero_time,
        byron_slot_length,
    }
}

fn to_ledger_utxos<'a>(utxos: &'a [ResolvedInput<'a>]) -> Vec<LedgerResolvedInput<'a>> {
    utxos
        .iter()
        .map(|u| ledger_sc::ResolvedInput {
            input: u.input.clone(),
            output: u.output.clone(),
        })
        .collect()
}

fn eval_redeemer_v1(
    redeemer: &MultiEraRedeemer,
    tx: &MultiEraTx,
    utxos: &[ResolvedInput],
    lookup_table: &DataLookupTable,
    slot_config: &SlotConfig,
    costs: &mut CostModelSource<'_>,
) -> Result<TxEvalResult, Error> {
    let ledger_utxos = DrainResolvedInputs(to_ledger_utxos(utxos));
    let ledger_lookup_table = DrainLookupTable(lookup_table.to_ledger());
    let ledger_slot_config = to_ledger_slot_config(slot_config);
    eval_redeemer_inner(
        redeemer,
        tx,
        &ledger_utxos.0,
        &ledger_lookup_table.0,
        &ledger_slot_config,
        costs,
    )
}

struct DrainLookupTable(LedgerDataLookupTable);

impl Drop for DrainLookupTable {
    fn drop(&mut self) {
        let mut stack = Vec::new();
        self.0.drain_datums(|d| drain_plutus_data(d, &mut stack));
    }
}

struct DrainResolvedInputs<'a>(Vec<LedgerResolvedInput<'a>>);

impl Drop for DrainResolvedInputs<'_> {
    fn drop(&mut self) {
        let mut stack = Vec::new();
        for utxo in &mut self.0 {
            if let TransactionOutput::PostAlonzo(output) = &mut utxo.output
                && let Some(raw_datum) = output.datum_option.take()
                && let DatumOption::Data(wrapped) = raw_datum.unwrap()
            {
                let mut data = wrapped.0.unwrap();
                drain_plutus_data(&mut data, &mut stack);
            }
        }
    }
}

struct DrainRedeemer(Redeemer);

impl Drop for DrainRedeemer {
    fn drop(&mut self) {
        let mut stack = Vec::new();
        drain_plutus_data(&mut self.0.data, &mut stack);
    }
}

struct DrainDatum(Option<PlutusData>);

impl Drop for DrainDatum {
    fn drop(&mut self) {
        if let Some(d) = self.0.as_mut() {
            let mut stack = Vec::new();
            drain_plutus_data(d, &mut stack);
        }
    }
}

struct DrainScriptContext<'a>(Option<ScriptContext<'a>>);

impl Drop for DrainScriptContext<'_> {
    fn drop(&mut self) {
        if let Some(ctx) = self.0.as_mut() {
            drain_script_context(ctx);
        }
    }
}

// PlutusData's derived Drop recurses per nesting level (kept on v1 for API
// compatibility). Dismantle cloned PlutusData trees iteratively before drop.
fn drain_plutus_data(root: &mut PlutusData, pending: &mut Vec<PlutusData>) {
    match root {
        PlutusData::Array(MaybeIndefArray::Def(xs) | MaybeIndefArray::Indef(xs)) => {
            pending.append(xs);
        }
        PlutusData::Map(KeyValuePairs::Def(kvs) | KeyValuePairs::Indef(kvs)) => {
            for (k, v) in std::mem::take(kvs) {
                pending.push(k);
                pending.push(v);
            }
        }
        PlutusData::Constr(c) => match &mut c.fields {
            MaybeIndefArray::Def(xs) | MaybeIndefArray::Indef(xs) => pending.append(xs),
        },
        PlutusData::BigInt(_) | PlutusData::BoundedBytes(_) => return,
    }

    while let Some(node) = pending.pop() {
        match node {
            PlutusData::Array(MaybeIndefArray::Def(xs) | MaybeIndefArray::Indef(xs)) => {
                pending.extend(xs);
            }
            PlutusData::Map(KeyValuePairs::Def(kvs) | KeyValuePairs::Indef(kvs)) => {
                for (k, v) in kvs {
                    pending.push(k);
                    pending.push(v);
                }
            }
            PlutusData::Constr(c) => match c.fields {
                MaybeIndefArray::Def(xs) | MaybeIndefArray::Indef(xs) => pending.extend(xs),
            },
            PlutusData::BigInt(_) | PlutusData::BoundedBytes(_) => {}
        }
    }
}

fn drain_script_context(ctx: &mut ScriptContext<'_>) {
    let mut stack = Vec::new();
    match ctx {
        ScriptContext::V1V2 { tx_info, .. } => drain_tx_info(tx_info, &mut stack),
        ScriptContext::V3 {
            tx_info,
            redeemer,
            purpose,
        } => {
            drain_tx_info(tx_info, &mut stack);
            drain_plutus_data(redeemer, &mut stack);
            if let ScriptInfo::Spending(_, Some(d)) = purpose.as_mut() {
                drain_plutus_data(d, &mut stack);
            }
        }
    }
}

fn drain_kv_pairs<K: Clone, V: Clone>(pairs: &mut KeyValuePairs<K, V>, mut f: impl FnMut(&mut V)) {
    let items = match pairs {
        KeyValuePairs::Def(xs) | KeyValuePairs::Indef(xs) => xs,
    };
    for (_, v) in items {
        f(v);
    }
}

fn drain_tx_info(tx_info: &mut TxInfo<'_>, stack: &mut Vec<PlutusData>) {
    match tx_info {
        TxInfo::V1(info) => {
            drain_kv_pairs(&mut info.redeemers, |r| {
                drain_plutus_data(&mut r.data, stack)
            });
            for (_, d) in &mut info.data {
                drain_plutus_data(d, stack);
            }
        }
        TxInfo::V2(info) => {
            drain_kv_pairs(&mut info.redeemers, |r| {
                drain_plutus_data(&mut r.data, stack)
            });
            drain_kv_pairs(&mut info.data, |d| drain_plutus_data(d, stack));
        }
        TxInfo::V3(info) => {
            drain_kv_pairs(&mut info.redeemers, |r| {
                drain_plutus_data(&mut r.data, stack)
            });
            drain_kv_pairs(&mut info.data, |d| drain_plutus_data(d, stack));
        }
    }
}

/// Evaluates a single redeemer using the mainnet default cost models for
/// `protocol_version_major`.
///
/// Prefer [`eval_redeemer_with_costs`] when the protocol parameters in force
/// are available.
#[instrument(skip_all, fields(tag = ?redeemer.multi_era_tag(), index = redeemer.index()))]
pub fn eval_redeemer(
    redeemer: &MultiEraRedeemer,
    tx: &MultiEraTx,
    utxos: &[ResolvedInput],
    lookup_table: &DataLookupTable,
    slot_config: &SlotConfig,
    protocol_version_major: u32,
) -> Result<TxEvalResult, Error> {
    let mut costs =
        CostModelSource::mainnet_default(ProtocolVersion::new(protocol_version_major, 0));
    eval_redeemer_v1(redeemer, tx, utxos, lookup_table, slot_config, &mut costs)
}

/// Evaluates a single redeemer using the cost models, protocol version, and
/// execution budget from `pparams`.
#[instrument(skip_all, fields(tag = ?redeemer.multi_era_tag(), index = redeemer.index()))]
pub fn eval_redeemer_with_costs(
    redeemer: &MultiEraRedeemer,
    tx: &MultiEraTx,
    utxos: &[ResolvedInput],
    lookup_table: &DataLookupTable,
    slot_config: &SlotConfig,
    pparams: &MultiEraProtocolParameters,
) -> Result<TxEvalResult, Error> {
    let mut costs = CostModelSource::from_pparams(pparams);
    eval_redeemer_v1(redeemer, tx, utxos, lookup_table, slot_config, &mut costs)
}
