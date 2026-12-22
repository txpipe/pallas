use pallas_codec::minicbor;
use pallas_plutus::uplc::{
    Constant, CostModel, Data, ExBudget, Language as PlutusLanguage, ProtocolVersion,
    decode_script,
    flat::{ScopeCheckMode, check_scope},
};
use pallas_primitives::conway::{ExUnits, Language, PlutusData};

use super::error::Error;

pub(crate) enum ScriptInvocation<'a> {
    V1 {
        script: &'a [u8],
        datum: Option<PlutusData>,
        redeemer: PlutusData,
        script_context: PlutusData,
    },
    V2 {
        script: &'a [u8],
        datum: Option<PlutusData>,
        redeemer: PlutusData,
        script_context: PlutusData,
    },
    V3 {
        script: &'a [u8],
        script_context: PlutusData,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ScriptEvalResult {
    pub success: bool,
    pub units: ExUnits,
    pub logs: Vec<String>,
    pub failure_message: Option<String>,
}

pub(crate) fn map_language(language: &Language) -> PlutusLanguage {
    match language {
        Language::PlutusV1 => PlutusLanguage::V1,
        Language::PlutusV2 => PlutusLanguage::V2,
        Language::PlutusV3 => PlutusLanguage::V3,
    }
}

pub(crate) fn eval_script(
    invocation: ScriptInvocation<'_>,
    protocol: ProtocolVersion,
    cost_model: &CostModel,
    budget: ExBudget,
) -> Result<ScriptEvalResult, Error> {
    let (language, script_bytes) = match &invocation {
        ScriptInvocation::V1 { script, .. } => (Language::PlutusV1, *script),
        ScriptInvocation::V2 { script, .. } => (Language::PlutusV2, *script),
        ScriptInvocation::V3 { script, .. } => (Language::PlutusV3, *script),
    };

    // Validate the CBOR byte-string envelope first to keep v1 Error::DecodeError.
    let _: &minicbor::bytes::ByteSlice = minicbor::decode(script_bytes)?;

    let mut program = decode_script(script_bytes, map_language(&language), protocol)
        .map_err(Error::flat_decode)?;

    let scope_mode = if protocol.major >= 12 {
        ScopeCheckMode::Full
    } else {
        ScopeCheckMode::NoCaseConstr
    };
    check_scope(&program.term, scope_mode).map_err(Error::flat_decode)?;

    match invocation {
        ScriptInvocation::V1 {
            datum,
            redeemer,
            script_context,
            ..
        }
        | ScriptInvocation::V2 {
            datum,
            redeemer,
            script_context,
            ..
        } => {
            if let Some(datum) = datum {
                program = program.apply_data(to_uplc_data(datum)?);
            }
            program = program
                .apply_data(to_uplc_data(redeemer)?)
                .apply_data(to_uplc_data(script_context)?);
        }
        ScriptInvocation::V3 { script_context, .. } => {
            program = program.apply_data(to_uplc_data(script_context)?);
        }
    }

    let outcome = program.eval(cost_model, budget);
    let units = budget_to_ex_units(outcome.spent);
    let (success, failure_message) = match outcome.result {
        Ok(value) => {
            let ok = match language {
                Language::PlutusV1 | Language::PlutusV2 => true,
                Language::PlutusV3 => matches!(value.as_constant(), Some(Constant::Unit)),
            };
            (ok, None)
        }
        Err(err) => (false, Some(err.to_string())),
    };

    Ok(ScriptEvalResult {
        success,
        units,
        logs: outcome.logs,
        failure_message,
    })
}

fn to_uplc_data(data: PlutusData) -> Result<Data, Error> {
    Data::try_from(data).map_err(|_| Error::ApplyParamsError)
}

fn budget_to_ex_units(budget: ExBudget) -> ExUnits {
    ExUnits {
        mem: budget.mem.max(0) as u64,
        steps: budget.cpu.max(0) as u64,
    }
}

#[cfg(test)]
mod tests {
    use pallas_codec::utils::Int;
    use pallas_primitives::{BigInt, Constr, PlutusScript};

    use crate::phase2::data::Data as LedgerData;

    use super::*;

    const PROTOCOL: ProtocolVersion = ProtocolVersion::new(9, 0);
    const BUDGET: ExBudget = ExBudget::new(10_000_000_000, 14_000_000);

    // (program 1.1.0 (lam ctx [[(builtin addInteger) (con integer 1)]
    //   [[(force (builtin trace)) (con string "phase2-log")] (con unit ())]]))
    const TRACE_THEN_TYPE_ERROR_V3_FLAT: &str =
        "010100233700900119ab9c49010a7068617365322d6c6f67004981";

    // (program 1.1.0 (lam ctx [(lam discard (con unit ()))
    //   [(builtin serialiseData) (con data (I 0))]]))
    const SERIALISE_DATA_V3_FLAT: &str = "010100232498dd9a6101000001";

    // (program 1.0.0 (lam d (lam r (lam c
    //   [(lam di [(lam lr [(lam bc (con unit ())) [(builtin unBData) c]])
    //     [(builtin unListData) r]]) [(builtin unIData) d]]))))
    const V2_THREE_ARGS_FLAT: &str = "010000222323232498dd70019bac003375a007";

    // (program 1.0.0 (lam r (lam c
    //   [(lam lr [(lam bc (con unit ())) [(builtin unBData) c]])
    //     [(builtin unListData) r]])))
    const V2_TWO_ARGS_FLAT: &str = "010000223232498dd70011bac00201";

    // (program 1.1.0 (lam ctx (con integer 1)))
    const V3_RETURNS_INT_FLAT: &str = "010100248009";

    // (program 1.0.0 (lam r (lam c (con integer 1))))
    const V2_RETURNS_INT_FLAT: &str = "01000022480081";

    // (program 1.1.0 (lam ctx (delay (var 99))))
    const V3_OPEN_DELAY_FLAT: &str = "010100210631";

    // (program 1.1.0 (lam ctx [(lam x [x x]) (lam x [x x])]))
    const V3_OMEGA_LOOP_FLAT: &str = "01010023230010012300100101";

    fn zero_data() -> PlutusData {
        LedgerData::integer(BigInt::Int(Int::from(0i64)))
    }

    fn integer_data(value: i64) -> PlutusData {
        LedgerData::integer(BigInt::Int(Int::from(value)))
    }

    fn list_data(values: impl IntoIterator<Item = i64>) -> PlutusData {
        LedgerData::list(values.into_iter().map(integer_data).collect())
    }

    fn bytes_data(bytes: &[u8]) -> PlutusData {
        LedgerData::bytestring(bytes.to_vec())
    }

    fn script_cbor_from_flat<const V: usize>(flat_hex: &str) -> Vec<u8> {
        let flat_bytes = hex::decode(flat_hex).expect("valid flat hex");
        minicbor::to_vec(PlutusScript::<V>(flat_bytes.into())).expect("cbor encode script")
    }

    fn default_costs(language: Language) -> CostModel {
        CostModel::mainnet_default(map_language(&language), PROTOCOL)
    }

    #[test]
    fn script_cbor_decode_failure_is_typed() {
        let err = eval_script(
            ScriptInvocation::V3 {
                script: &[0x01],
                script_context: zero_data(),
            },
            PROTOCOL,
            &default_costs(Language::PlutusV3),
            BUDGET,
        )
        .unwrap_err();

        assert!(matches!(err, Error::DecodeError(_)), "got {err:?}");
    }

    #[test]
    fn indefinite_cbor_script_envelope_is_rejected() {
        let flat = hex::decode(SERIALISE_DATA_V3_FLAT).unwrap();
        let mut indef = vec![0x5f, 0x40 + flat.len() as u8];
        indef.extend_from_slice(&flat);
        indef.push(0xff);

        let err = eval_script(
            ScriptInvocation::V3 {
                script: &indef,
                script_context: zero_data(),
            },
            PROTOCOL,
            &default_costs(Language::PlutusV3),
            BUDGET,
        )
        .unwrap_err();

        assert!(matches!(err, Error::DecodeError(_)), "got {err:?}");
    }

    #[test]
    fn v3_trailing_cbor_bytes_are_rejected() {
        let mut script = script_cbor_from_flat::<3>(SERIALISE_DATA_V3_FLAT);
        script.push(0x00);

        let err = eval_script(
            ScriptInvocation::V3 {
                script: &script,
                script_context: zero_data(),
            },
            PROTOCOL,
            &default_costs(Language::PlutusV3),
            BUDGET,
        )
        .unwrap_err();

        assert!(matches!(err, Error::FlatDecode(_)), "got {err:?}");
    }

    #[test]
    fn flat_decode_failure_is_typed() {
        let script = minicbor::to_vec(PlutusScript::<3>(vec![0xff].into())).unwrap();

        let err = eval_script(
            ScriptInvocation::V3 {
                script: &script,
                script_context: zero_data(),
            },
            PROTOCOL,
            &default_costs(Language::PlutusV3),
            BUDGET,
        )
        .unwrap_err();

        assert!(matches!(err, Error::FlatDecode(_)), "got {err:?}");
    }

    #[test]
    fn open_term_in_unexecuted_delay_is_rejected_by_scope_check() {
        let script = script_cbor_from_flat::<3>(V3_OPEN_DELAY_FLAT);

        let err = eval_script(
            ScriptInvocation::V3 {
                script: &script,
                script_context: zero_data(),
            },
            PROTOCOL,
            &default_costs(Language::PlutusV3),
            BUDGET,
        )
        .unwrap_err();

        assert!(matches!(err, Error::FlatDecode(_)), "got {err:?}");
    }

    #[test]
    fn malformed_plutus_data_returns_apply_params_error() {
        let script = script_cbor_from_flat::<3>(SERIALISE_DATA_V3_FLAT);
        let malformed = PlutusData::Constr(Constr {
            tag: 999,
            any_constructor: None,
            fields: pallas_codec::utils::MaybeIndefArray::Def(Vec::new()),
        });

        let err = eval_script(
            ScriptInvocation::V3 {
                script: &script,
                script_context: malformed,
            },
            PROTOCOL,
            &default_costs(Language::PlutusV3),
            BUDGET,
        )
        .unwrap_err();

        assert!(matches!(err, Error::ApplyParamsError), "got {err:?}");
    }

    #[test]
    fn machine_failure_keeps_logs() {
        let script = script_cbor_from_flat::<3>(TRACE_THEN_TYPE_ERROR_V3_FLAT);

        let result = eval_script(
            ScriptInvocation::V3 {
                script: &script,
                script_context: zero_data(),
            },
            PROTOCOL,
            &default_costs(Language::PlutusV3),
            BUDGET,
        )
        .unwrap();

        assert!(!result.success, "{result:#?}");
        assert!(
            result.logs.iter().any(|x| x == "phase2-log"),
            "logs were {:?}",
            result.logs
        );
        let message = result
            .failure_message
            .expect("machine failure should be captured");
        assert!(!message.is_empty());
    }

    #[test]
    fn serialise_data_v3_script_evaluates_without_panic() {
        let script = script_cbor_from_flat::<3>(SERIALISE_DATA_V3_FLAT);

        let result = eval_script(
            ScriptInvocation::V3 {
                script: &script,
                script_context: zero_data(),
            },
            PROTOCOL,
            &default_costs(Language::PlutusV3),
            BUDGET,
        )
        .unwrap();

        assert!(result.success, "{result:#?}");
        assert!(result.failure_message.is_none(), "{result:#?}");
    }

    #[test]
    fn plutus_v2_applies_datum_then_redeemer_then_context() {
        let script = script_cbor_from_flat::<2>(V2_THREE_ARGS_FLAT);

        let result = eval_script(
            ScriptInvocation::V2 {
                script: &script,
                datum: Some(integer_data(1)),
                redeemer: list_data([2]),
                script_context: bytes_data(&[3]),
            },
            PROTOCOL,
            &default_costs(Language::PlutusV2),
            BUDGET,
        )
        .unwrap();

        assert!(result.success, "{result:#?}");
        assert!(result.failure_message.is_none(), "{result:#?}");
    }

    #[test]
    fn plutus_v2_skips_missing_datum_and_applies_redeemer_then_context() {
        let script = script_cbor_from_flat::<2>(V2_TWO_ARGS_FLAT);

        let result = eval_script(
            ScriptInvocation::V2 {
                script: &script,
                datum: None,
                redeemer: list_data([2]),
                script_context: bytes_data(&[3]),
            },
            PROTOCOL,
            &default_costs(Language::PlutusV2),
            BUDGET,
        )
        .unwrap();

        assert!(result.success, "{result:#?}");
        assert!(result.failure_message.is_none(), "{result:#?}");
    }

    #[test]
    fn v3_requires_unit_result_while_v2_accepts_any_non_error_value() {
        let v3_script = script_cbor_from_flat::<3>(V3_RETURNS_INT_FLAT);
        let v3_result = eval_script(
            ScriptInvocation::V3 {
                script: &v3_script,
                script_context: zero_data(),
            },
            PROTOCOL,
            &default_costs(Language::PlutusV3),
            BUDGET,
        )
        .unwrap();
        assert!(!v3_result.success, "{v3_result:#?}");
        assert!(v3_result.failure_message.is_none(), "{v3_result:#?}");

        let v2_script = script_cbor_from_flat::<2>(V2_RETURNS_INT_FLAT);
        let v2_result = eval_script(
            ScriptInvocation::V2 {
                script: &v2_script,
                datum: None,
                redeemer: zero_data(),
                script_context: zero_data(),
            },
            PROTOCOL,
            &default_costs(Language::PlutusV2),
            BUDGET,
        )
        .unwrap();
        assert!(v2_result.success, "{v2_result:#?}");
        assert!(v2_result.failure_message.is_none(), "{v2_result:#?}");
    }

    #[test]
    fn non_terminating_script_stops_with_out_of_budget() {
        let script = script_cbor_from_flat::<3>(V3_OMEGA_LOOP_FLAT);

        let result = eval_script(
            ScriptInvocation::V3 {
                script: &script,
                script_context: zero_data(),
            },
            PROTOCOL,
            &default_costs(Language::PlutusV3),
            ExBudget::new(10_000_000, 100_000),
        )
        .unwrap();

        assert!(!result.success, "{result:#?}");
        assert!(result.failure_message.is_some(), "{result:#?}");
    }

    #[test]
    fn plutus_v1_applies_args_in_order_and_accepts_non_unit_value() {
        let three_arg = script_cbor_from_flat::<1>(V2_THREE_ARGS_FLAT);
        let result = eval_script(
            ScriptInvocation::V1 {
                script: &three_arg,
                datum: Some(integer_data(1)),
                redeemer: list_data([2]),
                script_context: bytes_data(&[3]),
            },
            PROTOCOL,
            &default_costs(Language::PlutusV1),
            BUDGET,
        )
        .unwrap();
        assert!(result.success, "{result:#?}");
        assert!(result.failure_message.is_none(), "{result:#?}");

        let returns_int = script_cbor_from_flat::<1>(V2_RETURNS_INT_FLAT);
        let int_result = eval_script(
            ScriptInvocation::V1 {
                script: &returns_int,
                datum: None,
                redeemer: zero_data(),
                script_context: zero_data(),
            },
            PROTOCOL,
            &default_costs(Language::PlutusV1),
            BUDGET,
        )
        .unwrap();
        assert!(int_result.success, "{int_result:#?}");
        assert!(int_result.failure_message.is_none(), "{int_result:#?}");
    }
}
