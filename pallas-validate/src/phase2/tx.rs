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
        #[cfg(feature = "dijkstra")]
        MultiEraProtocolParameters::Dijkstra(p) => p.protocol_version,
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
        #[cfg(feature = "dijkstra")]
        MultiEraProtocolParameters::Dijkstra(p) => match language {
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
        #[cfg(feature = "dijkstra")]
        MultiEraProtocolParameters::Dijkstra(p) => p.max_tx_ex_units,
        MultiEraProtocolParameters::Byron(_) | MultiEraProtocolParameters::Shelley(_) => {
            return DEFAULT_EX_BUDGET;
        }
    };
    ExBudget::new(
        i64::try_from(units.steps).unwrap_or(i64::MAX),
        i64::try_from(units.mem).unwrap_or(i64::MAX),
    )
}

fn deduplicate_redeemers_last_wins<'a>(
    redeemers: Vec<MultiEraRedeemer<'a>>,
) -> Vec<MultiEraRedeemer<'a>> {
    // Before PV 12, duplicate (tag, index) entries overwrite earlier ones (last-wins).
    let mut deduped: Vec<MultiEraRedeemer<'a>> = Vec::with_capacity(redeemers.len());
    for redeemer in redeemers {
        let key = (redeemer.multi_era_tag(), redeemer.index());
        if let Some(existing) = deduped
            .iter_mut()
            .find(|entry| (entry.multi_era_tag(), entry.index()) == key)
        {
            *existing = redeemer;
        } else {
            deduped.push(redeemer);
        }
    }
    deduped
}

pub fn eval_tx(
    tx: &MultiEraTx,
    pparams: &MultiEraProtocolParameters,
    utxos: &UtxoMap,
    slot_config: &SlotConfig,
) -> Result<Vec<TxEvalResult>, Error> {
    eval_tx_inner(tx, pparams, utxos, slot_config, false)
}

/// Evaluates a transaction while deduplicating duplicate `(tag, index)` redeemer
/// keys with last-wins semantics for both evaluation and `txInfoRedeemers`,
/// matching Cardano ledger decoding prior to protocol version 12.
pub fn eval_tx_last_wins(
    tx: &MultiEraTx,
    pparams: &MultiEraProtocolParameters,
    utxos: &UtxoMap,
    slot_config: &SlotConfig,
) -> Result<Vec<TxEvalResult>, Error> {
    eval_tx_inner(tx, pparams, utxos, slot_config, true)
}

fn eval_tx_inner(
    tx: &MultiEraTx,
    pparams: &MultiEraProtocolParameters,
    utxos: &UtxoMap,
    slot_config: &SlotConfig,
    deduplicate_redeemers: bool,
) -> Result<Vec<TxEvalResult>, Error> {
    if !matches!(
        tx,
        MultiEraTx::Byron(_)
            | MultiEraTx::AlonzoCompatible(..)
            | MultiEraTx::Babbage(_)
            | MultiEraTx::Conway(_)
    ) {
        return Err(Error::WrongEra());
    }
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
    let redeemers = if deduplicate_redeemers {
        deduplicate_redeemers_last_wins(tx.redeemers())
    } else {
        tx.redeemers()
    };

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
                deduplicate_redeemers,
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
    deduplicate_redeemers: bool,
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
            let tx_info = if deduplicate_redeemers {
                TxInfoV1::from_transaction(tx, utxos, slot_config)
            } else {
                TxInfoV1::from_transaction_raw_redeemers(tx, utxos, slot_config)
            }
            .map_err(Error::from_ledger)?;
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
            let tx_info = if deduplicate_redeemers {
                TxInfoV2::from_transaction(tx, utxos, slot_config)
            } else {
                TxInfoV2::from_transaction_raw_redeemers(tx, utxos, slot_config)
            }
            .map_err(Error::from_ledger)?;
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
            let tx_info = if deduplicate_redeemers {
                TxInfoV3::from_transaction(tx, utxos, slot_config)
            } else {
                TxInfoV3::from_transaction_raw_redeemers(tx, utxos, slot_config)
            }
            .map_err(Error::from_ledger)?;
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
        false,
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

#[cfg(test)]
mod tests {
    use super::deduplicate_redeemers_last_wins;
    use pallas_codec::minicbor;
    use pallas_primitives::{
        ExUnits, PlutusData,
        conway::{BigInt, Redeemer, RedeemerTag, Redeemers, Tx},
    };
    use pallas_traverse::{MultiEraRedeemerTag, MultiEraTx};

    const EMPTY_CONWAY_TX_CBOR: [u8; 11] = [
        0x84, // tx
        0xa3, 0x00, 0x80, 0x01, 0x80, 0x02, 0x00, // body: inputs, outputs, fee
        0xa0, // empty witness set
        0xf5, 0xf6, // valid, no aux
    ];

    fn tx_with_list_redeemers(redeemers: Vec<Redeemer>) -> Vec<u8> {
        let mut tx: Tx<'_> = minicbor::decode(&EMPTY_CONWAY_TX_CBOR).unwrap();
        let mut ws = (*tx.transaction_witness_set).clone();
        ws.redeemer = Some(pallas_codec::utils::KeepRaw::from(Redeemers::List(
            redeemers,
        )));
        let ws_bytes = minicbor::to_vec(&ws).unwrap();
        tx.transaction_witness_set = minicbor::decode(&ws_bytes).unwrap();
        minicbor::to_vec(&tx).unwrap()
    }

    fn tx_with_raw_map_redeemers(entries: &[(RedeemerTag, u32, PlutusData, ExUnits)]) -> Vec<u8> {
        let mut map_bytes = Vec::new();
        let mut enc = minicbor::Encoder::new(&mut map_bytes);
        enc.map(entries.len() as u64).unwrap();
        for (tag, index, data, ex_units) in entries {
            enc.array(2).unwrap();
            enc.encode(tag).unwrap();
            enc.u32(*index).unwrap();
            enc.array(2).unwrap();
            enc.encode(data).unwrap();
            enc.encode(ex_units).unwrap();
        }
        let mut cbor = vec![
            0x84, // tx
            0xa3, 0x00, 0x80, 0x01, 0x80, 0x02, 0x00, // body
            0xa1, 0x05, // witness set { 5: <redeemers> }
        ];
        cbor.extend_from_slice(&map_bytes);
        cbor.extend_from_slice(&[0xf5, 0xf6]);
        cbor
    }

    #[test]
    fn deduplicate_list_redeemers_both_directions_and_order() {
        let d1 = PlutusData::BigInt(BigInt::Int(1_i64.into()));
        let d2 = PlutusData::BigInt(BigInt::Int(2_i64.into()));
        let d3 = PlutusData::BigInt(BigInt::Int(3_i64.into()));

        // Earlier smaller + later larger budget.
        let grow_cbor = tx_with_list_redeemers(vec![
            Redeemer {
                tag: RedeemerTag::Mint,
                index: 0,
                data: d1.clone(),
                ex_units: ExUnits { mem: 10, steps: 20 },
            },
            Redeemer {
                tag: RedeemerTag::Mint,
                index: 0,
                data: d2.clone(),
                ex_units: ExUnits {
                    mem: 100,
                    steps: 200,
                },
            },
        ]);
        let grow_tx = MultiEraTx::decode(&grow_cbor).unwrap();
        let grow = deduplicate_redeemers_last_wins(grow_tx.redeemers());
        assert_eq!(grow.len(), 1);
        assert_eq!(grow[0].multi_era_tag(), MultiEraRedeemerTag::Mint);
        assert_eq!(grow[0].index(), 0);
        assert_eq!(grow[0].data(), &d2);
        assert_eq!(
            grow[0].ex_units(),
            ExUnits {
                mem: 100,
                steps: 200
            }
        );

        // Earlier larger + later smaller budget, with interleaved distinct key preserving order.
        let shrink_cbor = tx_with_list_redeemers(vec![
            Redeemer {
                tag: RedeemerTag::Mint,
                index: 0,
                data: d1,
                ex_units: ExUnits {
                    mem: 500,
                    steps: 900,
                },
            },
            Redeemer {
                tag: RedeemerTag::Cert,
                index: 0,
                data: d3.clone(),
                ex_units: ExUnits { mem: 30, steps: 40 },
            },
            Redeemer {
                tag: RedeemerTag::Mint,
                index: 0,
                data: d2.clone(),
                ex_units: ExUnits { mem: 50, steps: 90 },
            },
        ]);
        let shrink_tx = MultiEraTx::decode(&shrink_cbor).unwrap();
        let shrink = deduplicate_redeemers_last_wins(shrink_tx.redeemers());
        assert_eq!(shrink.len(), 2);
        assert_eq!(shrink[0].multi_era_tag(), MultiEraRedeemerTag::Mint);
        assert_eq!(shrink[0].index(), 0);
        assert_eq!(shrink[0].data(), &d2);
        assert_eq!(shrink[0].ex_units(), ExUnits { mem: 50, steps: 90 });
        assert_eq!(shrink[1].multi_era_tag(), MultiEraRedeemerTag::Cert);
        assert_eq!(shrink[1].index(), 0);
        assert_eq!(shrink[1].data(), &d3);
    }

    #[test]
    fn deduplicate_map_redeemers_last_wins() {
        let d1 = PlutusData::BigInt(BigInt::Int(1_i64.into()));
        let d2 = PlutusData::BigInt(BigInt::Int(2_i64.into()));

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
            let cbor = tx_with_raw_map_redeemers(&[
                (RedeemerTag::Mint, 0, d1.clone(), first_units),
                (RedeemerTag::Mint, 0, d2.clone(), second_units),
            ]);
            let tx = MultiEraTx::decode(&cbor).unwrap();
            let deduped = deduplicate_redeemers_last_wins(tx.redeemers());
            assert_eq!(deduped.len(), 1);
            assert_eq!(deduped[0].multi_era_tag(), MultiEraRedeemerTag::Mint);
            assert_eq!(deduped[0].index(), 0);
            assert_eq!(deduped[0].data(), &d2);
            assert_eq!(deduped[0].ex_units(), second_units);
        }
    }

    fn minimal_conway_pparams() -> crate::utils::MultiEraProtocolParameters {
        use crate::utils::{ConwayProtParams, MultiEraProtocolParameters};
        use pallas_primitives::{
            ExUnitPrices, RationalNumber,
            conway::{CostModels, DRepVotingThresholds, PoolVotingThresholds},
        };

        let half = RationalNumber {
            numerator: 1,
            denominator: 2,
        };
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
            protocol_version: (10, 0),
            min_pool_cost: 170000000,
            ada_per_utxo_byte: 4310,
            cost_models_for_script_languages: CostModels {
                plutus_v1: None,
                plutus_v2: None,
                plutus_v3: None,
                unknown: Default::default(),
            },
            execution_costs: ExUnitPrices {
                mem_price: RationalNumber {
                    numerator: 577,
                    denominator: 10000,
                },
                step_price: RationalNumber {
                    numerator: 721,
                    denominator: 10000000,
                },
            },
            max_tx_ex_units: ExUnits {
                mem: 16_500_000,
                steps: 10_000_000_000,
            },
            max_block_ex_units: ExUnits {
                mem: 72_000_000,
                steps: 20_000_000_000,
            },
            max_value_size: 5000,
            collateral_percentage: 150,
            max_collateral_inputs: 3,
            expansion_rate: RationalNumber {
                numerator: 3,
                denominator: 1000,
            },
            treasury_growth_rate: RationalNumber {
                numerator: 2,
                denominator: 10,
            },
            maximum_epoch: 18,
            pool_pledge_influence: RationalNumber {
                numerator: 3,
                denominator: 10,
            },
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
            minfee_refscript_cost_per_byte: RationalNumber {
                numerator: 15,
                denominator: 1,
            },
        })
    }

    #[test]
    fn evaluate_tx_rejects_malformed_withdrawal_keys() {
        use super::{Error, SlotConfig, UtxoMap};
        use pallas_addresses::Address;
        use pallas_codec::utils::Bytes;
        use std::collections::BTreeMap;

        let short_key = Bytes::from(vec![1, 2, 3, 4, 5]);
        let mut payment_bytes = vec![0x61];
        payment_bytes.extend_from_slice(&[0xaa; 28]);
        let payment_key = Bytes::from(payment_bytes);
        let byron_key = Bytes::from(
            hex::decode(
                "82d818582183581c00000000000000000000000000000000000000000000000000000000a0001a81462e8e",
            )
            .unwrap(),
        );
        let mut valid_script_bytes = vec![0xf1];
        valid_script_bytes.extend_from_slice(&[0x07; 28]);
        let valid_script = Bytes::from(valid_script_bytes);

        assert!(Address::from_bytes(&short_key).is_err());
        assert!(matches!(
            Address::from_bytes(&payment_key),
            Ok(Address::Shelley(_))
        ));
        assert!(matches!(
            Address::from_bytes(&byron_key),
            Ok(Address::Byron(_))
        ));

        let pparams = minimal_conway_pparams();
        let utxos = UtxoMap::new();
        let slot_config = SlotConfig::default();

        for (label, key) in [
            ("short", short_key),
            ("payment", payment_key),
            ("byron", byron_key),
        ] {
            for withdrawals in [
                BTreeMap::from([(key.clone(), 1)]),
                BTreeMap::from([(key.clone(), 1), (valid_script.clone(), 2)]),
            ] {
                let mut tx: Tx<'_> = minicbor::decode(&EMPTY_CONWAY_TX_CBOR).unwrap();
                let mut body = (*tx.transaction_body).clone();
                body.withdrawals = Some(withdrawals);
                let body_bytes = minicbor::to_vec(&body).unwrap();
                tx.transaction_body = minicbor::decode(&body_bytes).unwrap();

                let mut ws = (*tx.transaction_witness_set).clone();
                ws.redeemer = Some(pallas_codec::utils::KeepRaw::from(Redeemers::List(vec![
                    Redeemer {
                        tag: RedeemerTag::Reward,
                        index: 0,
                        data: PlutusData::BigInt(BigInt::Int(0_i64.into())),
                        ex_units: ExUnits { mem: 0, steps: 0 },
                    },
                ])));
                let ws_bytes = minicbor::to_vec(&ws).unwrap();
                tx.transaction_witness_set = minicbor::decode(&ws_bytes).unwrap();

                let tx_bytes = minicbor::to_vec(&tx).unwrap();
                let multi_tx = MultiEraTx::decode(&tx_bytes).unwrap();

                assert!(
                    matches!(
                        crate::phase2::evaluate_tx(&multi_tx, &pparams, &utxos, &slot_config),
                        Err(Error::BadWithdrawalAddress)
                    ),
                    "evaluate_tx should reject {label} withdrawal key"
                );
            }
        }
    }
}
