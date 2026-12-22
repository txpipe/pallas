//! Script context construction and `PlutusData` encoding for Cardano transactions.
//!
//! Builds `TxInfo`, `ScriptContext`, and `DataLookupTable` values from ledger
//! transactions and resolved inputs, and encodes them into `PlutusData` for
//! Plutus V1, V2, and V3 scripts.

pub mod data;
pub mod error;
pub mod script_context;
pub mod to_plutus_data;

pub use error::Error;

#[cfg(test)]
mod tests {
    use pallas_codec::minicbor;
    use pallas_codec::utils::{Bytes, CborWrap, KeepRaw};
    use pallas_primitives::{
        PlutusData, PlutusScript,
        conway::{
            DatumOption, PostAlonzoTransactionOutput, ScriptRef, TransactionOutput, Tx, Value,
        },
    };
    use pallas_traverse::MultiEraTx;

    use super::{
        Error,
        script_context::{DataLookupTable, ResolvedInput, SlotConfig, TxInfoV3, find_script},
        to_plutus_data::ToPlutusData,
    };

    fn assert_error_traits<T: std::error::Error + Send + Sync>() {}

    #[test]
    fn error_is_send_sync_std_error() {
        assert_error_traits::<Error>();
    }

    #[test]
    fn builds_v3_script_context_from_conway_fixture() {
        let tx_cbor = hex::decode(include_str!("../../../test_data/conway4.tx").trim()).unwrap();
        let conway_tx: Tx = minicbor::decode(&tx_cbor).unwrap();
        let multi_tx = MultiEraTx::decode(&tx_cbor).unwrap();

        let datum_bytes = hex::decode("d8799f4568656c6c6fff").unwrap();
        let datum_opt = DatumOption::Data(CborWrap(minicbor::decode(&datum_bytes).unwrap()));
        let datum_opt_cbor = minicbor::to_vec(datum_opt).unwrap();
        let datum_opt_raw: KeepRaw<'_, DatumOption> = minicbor::decode(&datum_opt_cbor).unwrap();

        let inputs: Vec<_> = conway_tx.transaction_body.inputs.iter().cloned().collect();
        let refs: Vec<_> = conway_tx
            .transaction_body
            .reference_inputs
            .as_ref()
            .unwrap()
            .iter()
            .cloned()
            .collect();

        let script_bytes = hex::decode(
            "58a701010032323232323225333002323232323253330073370e900118041baa0011323322533300a3370e900018059baa00513232533300f30110021533300c3370e900018069baa00313371e6eb8c040c038dd50039bae3010300e37546020601c6ea800c5858dd7180780098061baa00516300c001300c300d001300937540022c6014601600660120046010004601000260086ea8004526136565734aae7555cf2ab9f5742ae89",
        )
        .unwrap();

        let resolved = vec![
            ResolvedInput {
                input: inputs[1].clone(),
                output: TransactionOutput::PostAlonzo(KeepRaw::from(PostAlonzoTransactionOutput {
                    address: Bytes::from(
                        hex::decode("70faae60072c45d121b6e58ae35c624693ee3dad9ea8ed765eb6f76f9f")
                            .unwrap(),
                    ),
                    value: Value::Coin(100270605),
                    datum_option: Some(datum_opt_raw),
                    script_ref: None,
                })),
            },
            ResolvedInput {
                input: inputs[0].clone(),
                output: TransactionOutput::PostAlonzo(KeepRaw::from(PostAlonzoTransactionOutput {
                    address: Bytes::from(
                        hex::decode(
                            "005c5c318d01f729e205c95eb1b02d623dd10e78ea58f72d0c13f892b2e8904edc699e2f0ce7b72be7cec991df651a222e2ae9244eb5975cba",
                        )
                        .unwrap(),
                    ),
                    value: Value::Coin(2554439518),
                    datum_option: None,
                    script_ref: None,
                })),
            },
            ResolvedInput {
                input: refs[0].clone(),
                output: TransactionOutput::PostAlonzo(KeepRaw::from(PostAlonzoTransactionOutput {
                    address: Bytes::from(
                        hex::decode("70faae60072c45d121b6e58ae35c624693ee3dad9ea8ed765eb6f76f9f")
                            .unwrap(),
                    ),
                    value: Value::Coin(1624870),
                    datum_option: None,
                    script_ref: Some(CborWrap(ScriptRef::PlutusV3Script(PlutusScript::<3>(
                        Bytes::from(script_bytes),
                    )))),
                })),
            },
        ];

        let lookup_table = DataLookupTable::from_transaction(&multi_tx, &resolved);
        let redeemer = multi_tx.redeemers()[0].into_conway_deprecated().unwrap();
        let (_script, datum) =
            find_script(&redeemer, &conway_tx, &resolved, &lookup_table).unwrap();
        let tx_info =
            TxInfoV3::from_transaction(&conway_tx, &resolved, &SlotConfig::default()).unwrap();
        let script_context = tx_info
            .into_script_context(&redeemer, datum.as_ref())
            .expect("script context built");
        let data = script_context.to_plutus_data();
        assert!(matches!(data, PlutusData::Constr(_)));
    }
}
