pub mod data;
pub mod error;
mod evaluator;
pub mod script_context;
pub mod to_plutus_data;
pub mod tx;

use error::Error;
use pallas_traverse::MultiEraTx;
use script_context::SlotConfig;

use crate::utils::{MultiEraProtocolParameters, UtxoMap};

pub type EvalReport = Vec<tx::TxEvalResult>;

pub fn evaluate_tx(
    tx: &MultiEraTx,
    pparams: &MultiEraProtocolParameters,
    utxos: &UtxoMap,
    slot_config: &SlotConfig,
) -> Result<EvalReport, Error> {
    tx::eval_tx(tx, pparams, utxos, slot_config)
}

/// Evaluates a transaction while deduplicating duplicate `(tag, index)` redeemer
/// keys with last-wins semantics for both evaluation and `txInfoRedeemers`,
/// matching Cardano ledger decoding prior to protocol version 12.
pub fn evaluate_tx_last_wins(
    tx: &MultiEraTx,
    pparams: &MultiEraProtocolParameters,
    utxos: &UtxoMap,
    slot_config: &SlotConfig,
) -> Result<EvalReport, Error> {
    tx::eval_tx_last_wins(tx, pparams, utxos, slot_config)
}
