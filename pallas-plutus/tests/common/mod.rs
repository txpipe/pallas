//! Shared conformance fixture archive loader for `pallas-plutus` integration tests.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::Read;
use std::path::Path;

use flate2::read::GzDecoder;
use tar::Archive;

/// Relative path from `pallas-plutus/` to the pinned Plutus conformance archive.
pub const CONFORMANCE_ARCHIVE: &str = "tests/data/conformance-1.73.0.0.tar.gz";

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
