use amaru_uplc::flat::FlatDecodeError; // v2: remove amaru-uplc; FlatDecode wraps pallas_plutus::uplc::flat::DecodeError
use pallas_primitives::{
    TransactionInput,
    conway::{ExUnits, Language},
};

#[derive(thiserror::Error, Debug)]
pub enum Error {
    #[error("address error: {0}")]
    Address(#[from] pallas_addresses::Error),
    #[error("only shelley reward addresses can be a part of withdrawals")]
    BadWithdrawalAddress,
    /// Script or flat decoding error; the inner error type changes in v2.
    // v2: remove amaru-uplc; FlatDecode wraps pallas_plutus::uplc::flat::DecodeError
    #[error("flat decode error: {0}")]
    FlatDecode(#[from] FlatDecodeError),
    #[error("fragment decode error: {0}")]
    FragmentDecode(#[from] pallas_primitives::Error),
    #[error(
        "{message}\n{:>13} {}\n{:>13} {}{}",
        "Mem",
        budget.mem,
        "CPU",
        budget.steps,
        format_machine_traces(logs),
    )]
    Machine {
        message: String,
        budget: ExUnits,
        logs: Vec<String>,
    },

    #[error("native script can't be executed in phase-two")]
    NativeScriptPhaseTwo,
    #[error("can't eval without redeemers")]
    NoRedeemers,
    #[error(
        "missing and/or unexpected validator(s) and/or redeemer(s)\n{:>13} {}\n{:>13} {}",
        "Missing",
        if .missing.is_empty() { "ø".to_string() } else { .missing.join(&format!("\n{:>14}", "")) },
        "Unexpected",
        if .extra.is_empty() { "ø".to_string() } else { .extra.join(&format!("\n{:>14}", "")) },
    )]
    RequiredRedeemersMismatch {
        missing: Vec<String>,
        extra: Vec<String>,
    },
    #[error("extraneous redeemer")]
    ExtraneousRedeemer,
    #[error("resolved Input not found")]
    ResolvedInputNotFound(TransactionInput),
    #[error("redeemer points to a non-script withdrawal")]
    NonScriptWithdrawal,
    #[error("stake credential points to a non-script withdrawal")]
    NonScriptStakeCredential,
    #[error("the designated procedure defines no guardrail script")]
    NoGuardrailScriptForProcedure,
    #[error("cost model not found for language\n{:>13} {:?}", "Language", .0)]
    CostModelNotFound(Language),
    #[error("unsupported era, please use Conway")]
    WrongEra(),
    #[error("decoding error\n{:>13} {}", "Decoder error", .0)]
    DecodeError(#[from] pallas_codec::minicbor::decode::Error),
    #[error("byron address not allowed when PlutusV2 scripts are present")]
    ByronAddressNotAllowed,
    #[error("inline datum not allowed when PlutusV1 scripts are present")]
    InlineDatumNotAllowed,
    #[error("script and input reference not allowed in PlutusV1")]
    ScriptAndInputRefNotAllowed,
    #[error("address doesn't contain a payment credential")]
    NoPaymentCredential,
    #[error("missing required datum\n{:>13} {}", "Datum", hash)]
    MissingRequiredDatum { hash: String },
    #[error("missing required script\n{:>13} {}", "Script", hash)]
    MissingRequiredScript { hash: String },
    #[error("missing required inline datum or datum hash in script input")]
    MissingRequiredInlineDatumOrHash,
    #[error("redeemer points to an unsupported certificate type")]
    UnsupportedCertificateType,
    #[error("failed script execution\n{:>13} {}", format!("{}[{}]", tag, index), err)]
    RedeemerError {
        tag: String,
        index: u32,
        err: Box<Error>,
    },
    #[error("missing script for redeemer")]
    MissingScriptForRedeemer,
    #[error("failed to apply parameters to Plutus script")]
    ApplyParamsError,
    #[error("validity start or end too far in the past")]
    SlotTooFarInThePast { oldest_allowed: u64 },
    #[error("could not build script context")]
    ScriptContextBuildError,
}

impl Error {
    pub(crate) fn flat_decode(err: pallas_plutus::uplc::DecodeError) -> Self {
        Self::FlatDecode(FlatDecodeError::Message(err.to_string()))
    }

    pub(crate) fn from_ledger(err: pallas_plutus::ledger::Error) -> Self {
        match err {
            pallas_plutus::ledger::Error::BadWithdrawalAddress => Self::BadWithdrawalAddress,
            pallas_plutus::ledger::Error::ExtraneousRedeemer => Self::ExtraneousRedeemer,
            pallas_plutus::ledger::Error::ResolvedInputNotFound(input) => {
                Self::ResolvedInputNotFound(input)
            }
            pallas_plutus::ledger::Error::NonScriptWithdrawal => Self::NonScriptWithdrawal,
            pallas_plutus::ledger::Error::NonScriptStakeCredential => {
                Self::NonScriptStakeCredential
            }
            pallas_plutus::ledger::Error::NoGuardrailScriptForProcedure => {
                Self::NoGuardrailScriptForProcedure
            }
            pallas_plutus::ledger::Error::ByronAddressNotAllowed => Self::ByronAddressNotAllowed,
            pallas_plutus::ledger::Error::InlineDatumNotAllowed => Self::InlineDatumNotAllowed,
            pallas_plutus::ledger::Error::ScriptAndInputRefNotAllowed => {
                Self::ScriptAndInputRefNotAllowed
            }
            pallas_plutus::ledger::Error::NoPaymentCredential => Self::NoPaymentCredential,
            pallas_plutus::ledger::Error::MissingRequiredDatum { hash } => {
                Self::MissingRequiredDatum { hash }
            }
            pallas_plutus::ledger::Error::MissingRequiredScript { hash } => {
                Self::MissingRequiredScript { hash }
            }
            pallas_plutus::ledger::Error::MissingRequiredInlineDatumOrHash => {
                Self::MissingRequiredInlineDatumOrHash
            }
            pallas_plutus::ledger::Error::UnsupportedCertificateType => {
                Self::UnsupportedCertificateType
            }
            pallas_plutus::ledger::Error::MissingScriptForRedeemer => {
                Self::MissingScriptForRedeemer
            }
            pallas_plutus::ledger::Error::SlotTooFarInThePast { oldest_allowed } => {
                Self::SlotTooFarInThePast { oldest_allowed }
            }
        }
    }
}

fn format_machine_traces(logs: &[String]) -> String {
    logs.iter()
        .map(|trace| format!("\n{:>13} {}", "Trace", indent_trace(trace)))
        .collect::<Vec<_>>()
        .join("")
}

fn indent_trace(trace: &str) -> String {
    if !trace.contains('\n') {
        return trace.to_string();
    }

    trace
        .lines()
        .enumerate()
        .map(|(ix, row)| {
            if ix == 0 {
                row.to_string()
            } else {
                format!("{:>13} {}", "", row)
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use pallas_crypto::hash::Hash;
    use pallas_plutus::ledger::Error as LedgerError;
    use pallas_primitives::TransactionInput;

    use super::Error;

    #[test]
    fn from_ledger_maps_all_variants_and_preserves_display() {
        let input = TransactionInput {
            transaction_id: Hash::new([1; 32]),
            index: 7,
        };
        let cases = vec![
            (
                LedgerError::BadWithdrawalAddress,
                Error::BadWithdrawalAddress,
            ),
            (LedgerError::ExtraneousRedeemer, Error::ExtraneousRedeemer),
            (
                LedgerError::ResolvedInputNotFound(input.clone()),
                Error::ResolvedInputNotFound(input),
            ),
            (LedgerError::NonScriptWithdrawal, Error::NonScriptWithdrawal),
            (
                LedgerError::NonScriptStakeCredential,
                Error::NonScriptStakeCredential,
            ),
            (
                LedgerError::NoGuardrailScriptForProcedure,
                Error::NoGuardrailScriptForProcedure,
            ),
            (
                LedgerError::ByronAddressNotAllowed,
                Error::ByronAddressNotAllowed,
            ),
            (
                LedgerError::InlineDatumNotAllowed,
                Error::InlineDatumNotAllowed,
            ),
            (
                LedgerError::ScriptAndInputRefNotAllowed,
                Error::ScriptAndInputRefNotAllowed,
            ),
            (LedgerError::NoPaymentCredential, Error::NoPaymentCredential),
            (
                LedgerError::MissingRequiredDatum {
                    hash: "aa".to_string(),
                },
                Error::MissingRequiredDatum {
                    hash: "aa".to_string(),
                },
            ),
            (
                LedgerError::MissingRequiredScript {
                    hash: "bb".to_string(),
                },
                Error::MissingRequiredScript {
                    hash: "bb".to_string(),
                },
            ),
            (
                LedgerError::MissingRequiredInlineDatumOrHash,
                Error::MissingRequiredInlineDatumOrHash,
            ),
            (
                LedgerError::UnsupportedCertificateType,
                Error::UnsupportedCertificateType,
            ),
            (
                LedgerError::MissingScriptForRedeemer,
                Error::MissingScriptForRedeemer,
            ),
            (
                LedgerError::SlotTooFarInThePast { oldest_allowed: 42 },
                Error::SlotTooFarInThePast { oldest_allowed: 42 },
            ),
        ];

        for (ledger_err, expected) in cases {
            let expected_msg = expected.to_string();
            let ledger_msg = ledger_err.to_string();
            let mapped = Error::from_ledger(ledger_err);
            assert_eq!(mapped.to_string(), ledger_msg);
            assert_eq!(mapped.to_string(), expected_msg);
            assert_eq!(
                std::mem::discriminant(&mapped),
                std::mem::discriminant(&expected)
            );
        }
    }
}
