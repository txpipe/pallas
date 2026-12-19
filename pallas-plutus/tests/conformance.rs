mod common;

use common::{
    CONFORMANCE_SEMANTICS_VARIANT, ExpectedResult, default_cost_model_for_testing,
    load_conformance_cases,
};
use pallas_plutus::uplc::flat::{ScopeCheckMode, check_scope, decode_program_unrestricted};
use pallas_plutus::uplc::{CostModel, DefaultFunction, ExBudget, MachineError, Program};

/// Case folders not yet expected to pass until their built-in functions are implemented.
///
/// Each entry matches either an exact case path or a directory prefix. A pending case
/// whose output and budget both match fails the test so this list only shrinks as builtin
/// groups land.
const PENDING: &[&str] = &[
    // builtin/interleaving cases that saturate a built-in function
    "builtin/interleaving/iteAtIntegerArrowIntegerApplied1",
    "builtin/interleaving/iteAtIntegerArrowIntegerApplied2",
    "builtin/interleaving/iteAtIntegerArrowIntegerAppliedApplied",
    "builtin/interleaving/iteAtIntegerArrowIntegerWithCond",
    "builtin/interleaving/iteForceAppForce",
    "builtin/interleaving/iteForcedWithIntegerAndString",
    "builtin/interleaving/iteStringInteger",
    "builtin/interleaving/iteStringString",
    "builtin/interleaving/iteUnforcedFullyApplied",
    "builtin/interleaving/iteUnforcedWithCond",
    "builtin/interleaving/iteWrongCondTypeFullyAppied",
    "builtin/interleaving/multiplyIntegerForceError3",
    // builtin/semantics folders
    "builtin/semantics/addInteger",
    "builtin/semantics/andByteString",
    "builtin/semantics/appendByteString",
    "builtin/semantics/appendString",
    "builtin/semantics/assetCount",
    "builtin/semantics/bData",
    "builtin/semantics/blake2b_224",
    "builtin/semantics/blake2b_256",
    // BLS12-381 cases awaiting non-BLS builtins (equalsByteString, appendByteString, addInteger, multiplyInteger, mkCons)
    "builtin/semantics/bls12_381-cardano-crypto-tests/G1/arith/add",
    "builtin/semantics/bls12_381-cardano-crypto-tests/G1/arith/neg",
    "builtin/semantics/bls12_381-cardano-crypto-tests/G1/arith/scalarMul",
    "builtin/semantics/bls12_381-cardano-crypto-tests/G2/arith/add",
    "builtin/semantics/bls12_381-cardano-crypto-tests/G2/arith/neg",
    "builtin/semantics/bls12_381-cardano-crypto-tests/G2/arith/scalarMul",
    "builtin/semantics/bls12_381-cardano-crypto-tests/signature/augmented",
    "builtin/semantics/bls12_381-cardano-crypto-tests/signature/large-dst",
    "builtin/semantics/bls12_381_G1_multiScalarMul/multiScalarMul-01",
    "builtin/semantics/bls12_381_G1_multiScalarMul/multiScalarMul-02a",
    "builtin/semantics/bls12_381_G1_multiScalarMul/multiScalarMul-02b",
    "builtin/semantics/bls12_381_G1_multiScalarMul/multiScalarMul-03a",
    "builtin/semantics/bls12_381_G1_multiScalarMul/multiScalarMul-03b",
    "builtin/semantics/bls12_381_G1_multiScalarMul/multiScalarMul-04a",
    "builtin/semantics/bls12_381_G1_multiScalarMul/multiScalarMul-04b",
    "builtin/semantics/bls12_381_G1_multiScalarMul/multiScalarMul-05a",
    "builtin/semantics/bls12_381_G1_multiScalarMul/multiScalarMul-05b",
    "builtin/semantics/bls12_381_G1_multiScalarMul/multiScalarMul-06a",
    "builtin/semantics/bls12_381_G1_multiScalarMul/multiScalarMul-06b",
    "builtin/semantics/bls12_381_G1_multiScalarMul/multiScalarMul-09a",
    "builtin/semantics/bls12_381_G1_multiScalarMul/multiScalarMul-09b",
    "builtin/semantics/bls12_381_G1_multiScalarMul/multiScalarMul-10a",
    "builtin/semantics/bls12_381_G1_multiScalarMul/multiScalarMul-10b",
    "builtin/semantics/bls12_381_G1_multiScalarMul/multiScalarMul-11",
    "builtin/semantics/bls12_381_G1_multiScalarMul/multiScalarMul-12a",
    "builtin/semantics/bls12_381_G1_multiScalarMul/multiScalarMul-12b",
    "builtin/semantics/bls12_381_G1_multiScalarMul/multiScalarMul-13a",
    "builtin/semantics/bls12_381_G1_multiScalarMul/multiScalarMul-13b",
    "builtin/semantics/bls12_381_G1_multiScalarMul/multiScalarMul-13c",
    "builtin/semantics/bls12_381_G1_multiScalarMul/multiScalarMul-13d",
    "builtin/semantics/bls12_381_G1_scalarMul/mulperiodic-01",
    "builtin/semantics/bls12_381_G1_scalarMul/mulperiodic-02",
    "builtin/semantics/bls12_381_G1_scalarMul/mulperiodic-03",
    "builtin/semantics/bls12_381_G1_scalarMul/mulperiodic-04",
    "builtin/semantics/bls12_381_G2_multiScalarMul/multiScalarMul-01",
    "builtin/semantics/bls12_381_G2_multiScalarMul/multiScalarMul-02a",
    "builtin/semantics/bls12_381_G2_multiScalarMul/multiScalarMul-02b",
    "builtin/semantics/bls12_381_G2_multiScalarMul/multiScalarMul-03a",
    "builtin/semantics/bls12_381_G2_multiScalarMul/multiScalarMul-03b",
    "builtin/semantics/bls12_381_G2_multiScalarMul/multiScalarMul-04a",
    "builtin/semantics/bls12_381_G2_multiScalarMul/multiScalarMul-04b",
    "builtin/semantics/bls12_381_G2_multiScalarMul/multiScalarMul-05a",
    "builtin/semantics/bls12_381_G2_multiScalarMul/multiScalarMul-05b",
    "builtin/semantics/bls12_381_G2_multiScalarMul/multiScalarMul-06a",
    "builtin/semantics/bls12_381_G2_multiScalarMul/multiScalarMul-06b",
    "builtin/semantics/bls12_381_G2_multiScalarMul/multiScalarMul-09a",
    "builtin/semantics/bls12_381_G2_multiScalarMul/multiScalarMul-09b",
    "builtin/semantics/bls12_381_G2_multiScalarMul/multiScalarMul-10a",
    "builtin/semantics/bls12_381_G2_multiScalarMul/multiScalarMul-10b",
    "builtin/semantics/bls12_381_G2_multiScalarMul/multiScalarMul-11",
    "builtin/semantics/bls12_381_G2_multiScalarMul/multiScalarMul-12a",
    "builtin/semantics/bls12_381_G2_multiScalarMul/multiScalarMul-12b",
    "builtin/semantics/bls12_381_G2_multiScalarMul/multiScalarMul-13a",
    "builtin/semantics/bls12_381_G2_multiScalarMul/multiScalarMul-13b",
    "builtin/semantics/bls12_381_G2_multiScalarMul/multiScalarMul-13c",
    "builtin/semantics/bls12_381_G2_multiScalarMul/multiScalarMul-13d",
    "builtin/semantics/bls12_381_G2_scalarMul/mulperiodic-01",
    "builtin/semantics/bls12_381_G2_scalarMul/mulperiodic-02",
    "builtin/semantics/bls12_381_G2_scalarMul/mulperiodic-03",
    "builtin/semantics/bls12_381_G2_scalarMul/mulperiodic-04",
    "builtin/semantics/byteStringToInteger",
    "builtin/semantics/chooseDataByteString",
    "builtin/semantics/chooseDataConstr",
    "builtin/semantics/chooseDataInteger",
    "builtin/semantics/chooseDataList",
    "builtin/semantics/chooseDataMap",
    "builtin/semantics/chooseList",
    "builtin/semantics/chooseUnit",
    "builtin/semantics/complementByteString",
    "builtin/semantics/consByteString",
    "builtin/semantics/constrData",
    "builtin/semantics/countSetBits",
    "builtin/semantics/decodeUtf8",
    "builtin/semantics/divideInteger",
    "builtin/semantics/dropList",
    "builtin/semantics/dropPolicies",
    "builtin/semantics/encodeUtf8",
    "builtin/semantics/equalsByteString",
    "builtin/semantics/equalsData",
    "builtin/semantics/equalsInteger",
    "builtin/semantics/equalsString",
    "builtin/semantics/expModInteger",
    "builtin/semantics/findFirstSetBit",
    "builtin/semantics/fstPair",
    "builtin/semantics/headList",
    "builtin/semantics/iData",
    "builtin/semantics/ifThenElse/ifThenElse-01",
    "builtin/semantics/ifThenElse/ifThenElse-02",
    "builtin/semantics/ifThenElse/ifThenElse-03",
    "builtin/semantics/ifThenElse/ifThenElse-bad-cond-01",
    "builtin/semantics/ifThenElse/ifThenElse-bad-cond-02",
    "builtin/semantics/indexArray",
    "builtin/semantics/indexByteString",
    "builtin/semantics/insertCoin",
    "builtin/semantics/integerToByteString",
    "builtin/semantics/keccak_256",
    "builtin/semantics/keepPolicies",
    "builtin/semantics/lengthOfArray",
    "builtin/semantics/lengthOfByteString",
    "builtin/semantics/lessThanByteString",
    "builtin/semantics/lessThanEqualsByteString",
    "builtin/semantics/lessThanEqualsInteger",
    "builtin/semantics/lessThanInteger",
    "builtin/semantics/listData",
    "builtin/semantics/listToArray",
    "builtin/semantics/lookupCoin",
    "builtin/semantics/mapData",
    "builtin/semantics/mkCons",
    "builtin/semantics/mkNilData",
    "builtin/semantics/mkNilPairData",
    "builtin/semantics/mkPairData",
    "builtin/semantics/modInteger",
    "builtin/semantics/multiIndexArray",
    "builtin/semantics/multiplyInteger",
    "builtin/semantics/nullList",
    "builtin/semantics/orByteString",
    "builtin/semantics/policies",
    "builtin/semantics/quotientInteger",
    "builtin/semantics/readBit",
    "builtin/semantics/remainderInteger",
    "builtin/semantics/replicateByte",
    "builtin/semantics/ripemd_160",
    "builtin/semantics/rotateByteString",
    "builtin/semantics/scaleValue",
    "builtin/semantics/sha2_256",
    "builtin/semantics/sha3_256",
    "builtin/semantics/shiftByteString",
    "builtin/semantics/sliceByteString",
    "builtin/semantics/sndPair",
    "builtin/semantics/subtractInteger",
    "builtin/semantics/subtractInteger-non-iter",
    "builtin/semantics/tailList",
    "builtin/semantics/trace",
    "builtin/semantics/unBData",
    "builtin/semantics/unConstrData",
    "builtin/semantics/unIData",
    "builtin/semantics/unListData",
    "builtin/semantics/unMapData",
    "builtin/semantics/unValueData",
    "builtin/semantics/unionValue",
    "builtin/semantics/valueContains",
    "builtin/semantics/valueData",
    "builtin/semantics/verifyEcdsaSecp256k1Signature",
    "builtin/semantics/verifyEd25519Signature",
    "builtin/semantics/verifySchnorrSecp256k1Signature",
    "builtin/semantics/writeBits",
    "builtin/semantics/xorByteString",
    // example cases that saturate a built-in function
    "example/ApplyAdd1",
    "example/ApplyAdd2",
    "example/DivideByZero",
    "example/DivideByZeroDrop",
    "example/IfIntegers",
    "example/NatRoundTrip",
    "example/evenList",
    "example/factorial",
    "example/fibonacci",
    "example/overapplication",
    // term cases that saturate a built-in function
    "term/case/case-03",
    "term/case/case-04",
    "term/unlifting-sat",
];

fn matches_pending_entry(case_name: &str, entry: &str) -> bool {
    case_name == entry
        || case_name
            .strip_prefix(entry)
            .is_some_and(|rest| rest.starts_with('/'))
}

fn is_pending(case_name: &str) -> bool {
    PENDING
        .iter()
        .any(|entry| matches_pending_entry(case_name, entry))
}

#[derive(Debug)]
enum ActualOutcome {
    ParseError,
    EvaluationFailure,
    BuiltinNotImplemented(DefaultFunction),
    Program { program: Program, spent: ExBudget },
}

#[derive(Debug, PartialEq, Eq)]
enum ExpectedBudget {
    ParseError,
    EvaluationFailure,
    Budget(ExBudget),
}

fn evaluate_case(costs: &CostModel, input_flat: &[u8]) -> ActualOutcome {
    let program = match decode_program_unrestricted(input_flat)
        .and_then(|prog| check_scope(&prog.term, ScopeCheckMode::Full).map(|()| prog))
    {
        Ok(program) => program,
        Err(_) => return ActualOutcome::ParseError,
    };

    let outcome = program.eval(costs, ExBudget::MAX);
    match outcome.result {
        Ok(value) => ActualOutcome::Program {
            program: Program {
                version: program.version,
                term: value.discharge(),
            },
            spent: outcome.spent,
        },
        Err(MachineError::BuiltinNotImplemented(fun)) => ActualOutcome::BuiltinNotImplemented(fun),
        Err(_) => ActualOutcome::EvaluationFailure,
    }
}

/// Parses a conformance `.budget.expected` file (`({cpu: <n>\n| mem: <m>})` or a failure marker).
fn parse_expected_budget(text: &str) -> Result<ExpectedBudget, String> {
    let trimmed = text.trim();
    match trimmed {
        "parse/decode error" | "parse error" => return Ok(ExpectedBudget::ParseError),
        "evaluation failure" => return Ok(ExpectedBudget::EvaluationFailure),
        _ => {}
    }
    let malformed = || format!("malformed .budget.expected: {trimmed:?}");
    let inner = trimmed
        .strip_prefix("({")
        .and_then(|s| s.strip_suffix("})"))
        .ok_or_else(malformed)?;
    let (cpu_part, mem_part) = inner.split_once('|').ok_or_else(malformed)?;
    let cpu = cpu_part
        .trim()
        .strip_prefix("cpu:")
        .ok_or_else(malformed)?
        .trim()
        .parse()
        .map_err(|_| malformed())?;
    let mem = mem_part
        .trim()
        .strip_prefix("mem:")
        .ok_or_else(malformed)?
        .trim()
        .parse()
        .map_err(|_| malformed())?;
    Ok(ExpectedBudget::Budget(ExBudget::new(cpu, mem)))
}

fn matches_expected(
    actual: &ActualOutcome,
    expected: &ExpectedResult,
    expected_budget_text: Option<&str>,
) -> Result<(), String> {
    match (actual, expected) {
        (ActualOutcome::ParseError, ExpectedResult::ParseError)
        | (ActualOutcome::EvaluationFailure, ExpectedResult::EvaluationFailure) => {}
        (ActualOutcome::Program { program, .. }, ExpectedResult::ProgramFlat(expected_flat)) => {
            let expected_prog = decode_program_unrestricted(expected_flat)
                .and_then(|prog| check_scope(&prog.term, ScopeCheckMode::Full).map(|()| prog))
                .map_err(|err| format!("failed to decode expected flat output: {err}"))?;
            if *program != expected_prog {
                return Err(format!(
                    "output mismatch:\n  actual:   {program:?}\n  expected: {expected_prog:?}"
                ));
            }
        }
        (ActualOutcome::BuiltinNotImplemented(fun), _) => {
            return Err(format!("builtin `{fun}` not implemented"));
        }
        (actual, expected) => {
            return Err(format!(
                "outcome mismatch: actual={actual:?}, expected={expected:?}"
            ));
        }
    }

    let budget_text =
        expected_budget_text.ok_or_else(|| "missing .budget.expected file".to_owned())?;
    let expected_budget = parse_expected_budget(budget_text)?;
    match (actual, expected_budget) {
        (ActualOutcome::ParseError, ExpectedBudget::ParseError)
        | (ActualOutcome::EvaluationFailure, ExpectedBudget::EvaluationFailure) => Ok(()),
        (ActualOutcome::Program { spent, .. }, ExpectedBudget::Budget(expected))
            if *spent == expected =>
        {
            Ok(())
        }
        (ActualOutcome::Program { spent, .. }, ExpectedBudget::Budget(expected)) => Err(format!(
            "budget mismatch: actual={spent:?}, expected={expected:?}"
        )),
        (actual, expected) => Err(format!(
            "budget outcome mismatch: actual={actual:?}, expected={expected:?}"
        )),
    }
}

#[test]
fn uplc_conformance() {
    let costs = default_cost_model_for_testing();
    assert_eq!(costs.semantics, CONFORMANCE_SEMANTICS_VARIANT);
    let cases = load_conformance_cases();
    assert!(
        cases.len() >= 900,
        "expected full conformance archive, got {} cases",
        cases.len()
    );

    let mut unexpected_failures = Vec::new();
    let mut unexpected_passes = Vec::new();
    let mut checked_non_pending = 0usize;

    for case in &cases {
        let actual = evaluate_case(&costs, &case.input_flat);
        let verdict = matches_expected(&actual, &case.expected, case.expected_budget.as_deref());
        let pending = is_pending(&case.name);

        if !pending {
            checked_non_pending += 1;
        }
        match (pending, verdict) {
            (false, Ok(())) | (true, Err(_)) => {}
            (false, Err(reason)) => unexpected_failures.push(format!("{}: {reason}", case.name)),
            (true, Ok(())) => unexpected_passes.push(case.name.clone()),
        }
    }
    assert!(checked_non_pending > 0, "expected non-pending cases");

    let stale_pending: Vec<&&str> = PENDING
        .iter()
        .filter(|entry| !cases.iter().any(|c| matches_pending_entry(&c.name, entry)))
        .collect();

    assert!(
        stale_pending.is_empty() && unexpected_passes.is_empty() && unexpected_failures.is_empty(),
        "conformance harness mismatch:\n\
         stale PENDING entries ({}): {:?}\n\
         unexpectedly passing PENDING cases ({}): {:?}\n\
         unexpected failures ({}):\n{}",
        stale_pending.len(),
        stale_pending,
        unexpected_passes.len(),
        unexpected_passes,
        unexpected_failures.len(),
        unexpected_failures.join("\n"),
    );
}
