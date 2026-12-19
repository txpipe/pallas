//! Shared conformance fixture archive loader for `pallas-plutus` integration tests.

#![allow(dead_code)]

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::Read;
use std::path::Path;

use flate2::read::GzDecoder;
use pallas_plutus::uplc::cost::CostModelVariant;
use pallas_plutus::uplc::{CostModel, SemanticsVariant};
use tar::Archive;

/// Relative path from `pallas-plutus/` to the pinned Plutus conformance archive.
pub const CONFORMANCE_ARCHIVE: &str = "tests/data/conformance-1.73.0.0.tar.gz";

/// Relative path from `pallas-plutus/` to the generated `defaultCostModelParamsForTesting`
/// fixture (produced by `tests/data/update-cost-models.sh`).
pub const DEFAULT_COST_MODEL_PARAMS_FILE: &str =
    "tests/data/default-cost-model-params-1.73.0.0.txt";

/// Semantics variant used by `plutus-conformance/haskell/Spec.hs` (`Default` = `G`).
pub const CONFORMANCE_SEMANTICS_VARIANT: SemanticsVariant = SemanticsVariant::G;

/// Loads the generated `defaultCostModelParamsForTesting` `(name, value)` pairs.
pub fn load_default_cost_model_params_for_testing() -> Vec<(String, i64)> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(DEFAULT_COST_MODEL_PARAMS_FILE);
    let text = fs::read_to_string(&path)
        .unwrap_or_else(|err| panic!("failed to read {}: {err}", path.display()));
    let mut seen = BTreeSet::new();
    let mut params = Vec::new();
    for (idx, raw_line) in text.lines().enumerate() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (name, raw_value) = line
            .split_once(' ')
            .unwrap_or_else(|| panic!("{}:{}: expected `<name> <value>`", path.display(), idx + 1));
        assert!(
            seen.insert(name.to_owned()),
            "{}:{}: duplicate parameter `{name}`",
            path.display(),
            idx + 1
        );
        let value: i64 = raw_value.parse().unwrap_or_else(|err| {
            panic!(
                "{}:{}: invalid i64 `{raw_value}` for `{name}`: {err}",
                path.display(),
                idx + 1
            )
        });
        params.push((name.to_owned(), value));
    }
    params
}

/// Builds the reference testing `CostModel` (`defaultCostModelParamsForTesting` with
/// [`CONFORMANCE_SEMANTICS_VARIANT`]).
pub fn default_cost_model_for_testing() -> CostModel {
    let params = load_default_cost_model_params_for_testing();
    let variant: CostModelVariant = CONFORMANCE_SEMANTICS_VARIANT.cost_model_variant();
    let model = CostModel::from_named_params(variant, params.iter().map(|(k, v)| (k.as_str(), *v)))
        .expect("generated testing cost model parameters must be valid")
        .with_semantics(CONFORMANCE_SEMANTICS_VARIANT);
    assert!(
        model.builtins.is_complete(),
        "testing cost model must populate every builtin"
    );
    model
}

/// Expected outcome recorded in a `<case>.flat.expected` golden file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExpectedResult {
    /// Expected to fail decoding or scope checking (`"parse/decode error"` or `"parse error"`).
    ParseError,
    /// Expected to decode cleanly and fail evaluation (`"evaluation failure"`).
    EvaluationFailure,
    /// Expected to evaluate to this flat-encoded UPLC program.
    ProgramFlat(Vec<u8>),
}

/// One flat-format conformance test case loaded from the fixture archive.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConformanceCase {
    /// Case directory path relative to `plutus-conformance/test-cases/uplc/evaluation/`.
    pub name: String,
    /// Raw flat-encoded input program (`<name>.flat`).
    pub input_flat: Vec<u8>,
    /// Expected outcome (`<name>.flat.expected`).
    pub expected: ExpectedResult,
    /// Raw expected budget file (`<name>.budget.expected`), if present.
    pub expected_budget: Option<String>,
}

#[derive(Default)]
struct RawCase {
    input_flat: Option<Vec<u8>>,
    expected_flat: Option<Vec<u8>>,
    expected_budget: Option<String>,
}

/// Loads every conformance case that has a `.flat` input from
/// `tests/data/conformance-1.73.0.0.tar.gz`, sorted deterministically by case name.
pub fn load_conformance_cases() -> Vec<ConformanceCase> {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let archive_path = manifest_dir.join(CONFORMANCE_ARCHIVE);
    let file = File::open(&archive_path)
        .unwrap_or_else(|err| panic!("failed to open {}: {err}", archive_path.display()));
    let mut archive = Archive::new(GzDecoder::new(file));

    let mut cases: BTreeMap<String, RawCase> = BTreeMap::new();

    for entry in archive
        .entries()
        .expect("read conformance tar archive entries")
    {
        let mut entry = entry.expect("read conformance tar entry");
        if !entry.header().entry_type().is_file() {
            continue;
        }
        let path = entry.path().expect("read entry path").into_owned();
        let Some(parent) = path.parent() else {
            continue;
        };
        let Some(file_name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let case_name = parent.to_string_lossy().replace('\\', "/");
        let mut buf = Vec::new();
        entry.read_to_end(&mut buf).expect("read entry contents");

        let slot = cases.entry(case_name).or_default();
        if file_name.ends_with(".flat.expected") {
            slot.expected_flat = Some(buf);
        } else if file_name.ends_with(".flat") {
            slot.input_flat = Some(buf);
        } else if file_name.ends_with(".budget.expected") {
            let text = String::from_utf8(buf).expect("budget.expected must be valid UTF-8");
            slot.expected_budget = Some(text);
        }
    }

    cases
        .into_iter()
        .filter_map(|(name, raw)| {
            let input_flat = raw.input_flat?;
            let expected_bytes = raw
                .expected_flat
                .unwrap_or_else(|| panic!("case {name} has .flat input without .flat.expected"));
            let expected = parse_expected_flat(expected_bytes);
            Some(ConformanceCase {
                name,
                input_flat,
                expected,
                expected_budget: raw.expected_budget,
            })
        })
        .collect()
}

fn parse_expected_flat(bytes: Vec<u8>) -> ExpectedResult {
    if let Ok(text) = std::str::from_utf8(&bytes) {
        match text.trim() {
            "parse/decode error" | "parse error" => return ExpectedResult::ParseError,
            "evaluation failure" => return ExpectedResult::EvaluationFailure,
            _ => {}
        }
    }
    ExpectedResult::ProgramFlat(bytes)
}
