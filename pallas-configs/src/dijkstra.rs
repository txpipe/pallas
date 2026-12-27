//! Dijkstra-era genesis configuration.
//!
//! Mirrors `UpgradeDijkstraPParams` in `cardano-ledger`'s
//! `Cardano.Ledger.Dijkstra.PParams`. The Dijkstra era's API is not yet
//! declared stable, so this module's shape may change in a minor release.

use std::num::NonZeroU32;

use pallas_primitives::{Coin, ExUnits, RationalNumber, UnitInterval};
use serde::{Deserialize, Deserializer, de};
use serde_json::value::RawValue;

/// Initial parameter count for PlutusV4 in a Dijkstra genesis file
/// (`costModelInitParamCount PlutusV4` in `Cardano.Ledger.Plutus.CostModels`).
pub const PLUTUS_V4_COST_MODEL_LEN: usize = 369;

/// Maximum decimal exponent allowed by
/// `Cardano.Ledger.BaseTypes.maxDecimalsWord64`.
const MAX_DECIMALS_WORD64: i32 = 19;

/// Scale factor for `Cardano.Ledger.BaseTypes.positiveIntervalEpsilon` (`1 / 10^19`).
const POSITIVE_INTERVAL_EPSILON_SCALE: u128 = 10_000_000_000_000_000_000;

/// Parsed Dijkstra genesis file (`UpgradeDijkstraPParams`).
///
/// The Dijkstra era's API is not yet declared stable, so fields and bounds may
/// change in a minor release.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GenesisFile {
    pub max_ref_script_size_per_block: u32,
    pub max_ref_script_size_per_tx: u32,
    pub ref_script_cost_stride: NonZeroU32,
    #[serde(deserialize_with = "deserialize_positive_interval")]
    pub ref_script_cost_multiplier: RationalNumber,
    #[serde(
        default,
        deserialize_with = "deserialize_optional_non_negative_interval"
    )]
    pub max_pledge_leverage: Option<RationalNumber>,
    #[serde(deserialize_with = "deserialize_unit_interval")]
    pub min_pool_margin: UnitInterval,
    #[serde(deserialize_with = "deserialize_plutus_v4_cost_model")]
    pub plutus_v4_cost_model: Vec<i64>,
    pub leios_announcement_period_length: u32,
    pub leios_vote_period_length: u32,
    pub leios_diffusion_period_length: u32,
    pub leios_committee_size: u16,
    #[serde(deserialize_with = "deserialize_unit_interval")]
    pub leios_quorum_stake_threshold: UnitInterval,
    pub max_endorser_block_references_size: u32,
    pub max_endorser_block_txs_size: u32,
    #[serde(deserialize_with = "deserialize_ex_units")]
    pub max_endorser_block_execution_units: ExUnits,
    pub max_ref_script_size_per_endorser_block: u32,
    pub peras_min_candidate_block_age: u64,
    #[serde(deserialize_with = "deserialize_positive_interval")]
    pub peras_healing_factor: RationalNumber,
    pub peras_cert_boost: u16,
    pub peras_target_committee_size: u16,
    #[serde(deserialize_with = "deserialize_required_nullable_u32")]
    pub peras_bootstrap_round: Option<u32>,
    #[serde(deserialize_with = "deserialize_unit_interval")]
    pub peras_quorum_threshold_safety_margin: UnitInterval,
    pub ref_inputs_cost_per_multi_asset_byte: Coin,
    pub ref_inputs_cost_per_datum_byte: Coin,
}

/// Read and parse a Dijkstra genesis JSON file from `path`.
pub fn from_file(path: &std::path::Path) -> Result<GenesisFile, std::io::Error> {
    let file = std::fs::File::open(path)?;
    let reader = std::io::BufReader::new(file);
    let parsed: GenesisFile = serde_json::from_reader(reader)?;

    Ok(parsed)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawExUnits {
    #[serde(default)]
    memory: Option<u64>,
    #[serde(default)]
    ex_units_mem: Option<u64>,
    #[serde(default)]
    steps: Option<u64>,
    #[serde(default)]
    ex_units_steps: Option<u64>,
}

fn deserialize_ex_units<'de, D: Deserializer<'de>>(deserializer: D) -> Result<ExUnits, D::Error> {
    // Read both spellings explicitly so a file carrying both prefers the current name.
    let raw = RawExUnits::deserialize(deserializer)?;
    let mem = raw
        .memory
        .or(raw.ex_units_mem)
        .ok_or_else(|| de::Error::custom("missing field `memory` or `exUnitsMem`"))?;
    let steps = raw
        .steps
        .or(raw.ex_units_steps)
        .ok_or_else(|| de::Error::custom("missing field `steps` or `exUnitsSteps`"))?;
    Ok(ExUnits { mem, steps })
}

fn deserialize_required_nullable_u32<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<u32>, D::Error> {
    Option::<u32>::deserialize(deserializer)
}

fn deserialize_plutus_v4_cost_model<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Vec<i64>, D::Error> {
    let values = Vec::<i64>::deserialize(deserializer)?;
    if values.len() != PLUTUS_V4_COST_MODEL_LEN {
        return Err(de::Error::custom(format!(
            "plutusV4CostModel must have exactly {PLUTUS_V4_COST_MODEL_LEN} entries, got {}",
            values.len()
        )));
    }
    Ok(values)
}

fn gcd_u128(mut a: u128, mut b: u128) -> u128 {
    while b != 0 {
        let r = a % b;
        a = b;
        b = r;
    }
    a
}

fn reduce_rational(numerator: u128, denominator: u128) -> Result<RationalNumber, String> {
    if denominator == 0 {
        return Err("rational denominator cannot be zero".to_string());
    }
    if numerator == 0 {
        return Ok(RationalNumber {
            numerator: 0,
            denominator: 1,
        });
    }
    let g = gcd_u128(numerator, denominator);
    let num = u64::try_from(numerator / g)
        .map_err(|_| format!("rational numerator overflows u64: {numerator}/{denominator}"))?;
    let den = u64::try_from(denominator / g)
        .map_err(|_| format!("rational denominator overflows u64: {numerator}/{denominator}"))?;
    Ok(RationalNumber {
        numerator: num,
        denominator: den,
    })
}

fn parse_non_negative_int(s: &str) -> Result<u128, String> {
    let (is_negative, digits) = match s.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, s),
    };
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return Err(format!("invalid integer in rational: {s}"));
    }
    if digits.bytes().all(|b| b == b'0') {
        return Ok(0);
    }
    if is_negative {
        return Err(format!("negative rational component: {s}"));
    }
    digits
        .parse()
        .map_err(|_| format!("rational component out of range: {s}"))
}

/// Parse a non-negative decimal or scientific JSON number lexeme into an exact
/// reduced [`RationalNumber`], matching `fromScientificBoundedRatioWord64`.
fn parse_non_negative_decimal(s: &str) -> Result<RationalNumber, String> {
    let (is_negative, unsigned) = match s.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, s),
    };

    let (mantissa, exp10): (&str, i32) = match unsigned.find(['e', 'E']) {
        Some(pos) => {
            let exp: i32 = unsigned[pos + 1..]
                .parse()
                .map_err(|_| format!("invalid exponent in rational: {s}"))?;
            (&unsigned[..pos], exp)
        }
        None => (unsigned, 0),
    };

    let (int_part, frac_part) = match mantissa.split_once('.') {
        Some((i, f)) => {
            if i.is_empty() || f.is_empty() {
                return Err(format!("invalid decimal rational: {s}"));
            }
            (i, f)
        }
        None => {
            if mantissa.is_empty() {
                return Err(format!("invalid decimal rational: {s}"));
            }
            (mantissa, "")
        }
    };

    if !int_part.bytes().all(|b| b.is_ascii_digit())
        || !frac_part.bytes().all(|b| b.is_ascii_digit())
    {
        return Err(format!("invalid decimal rational: {s}"));
    }

    let digits = format!("{int_part}{frac_part}");
    let trimmed_leading = digits.trim_start_matches('0');
    // Accept zero regardless of sign or exponent, matching the ledger parser.
    if trimmed_leading.is_empty() {
        return Ok(RationalNumber {
            numerator: 0,
            denominator: 1,
        });
    }

    if is_negative {
        return Err(format!("negative rational value: {s}"));
    }

    // Normalize trailing zeros before checking the 19-decimal bound.
    let significant = trimmed_leading.trim_end_matches('0');
    let trailing_zeros = i32::try_from(trimmed_leading.len() - significant.len())
        .map_err(|_| format!("decimal rational has too many digits: {s}"))?;

    let frac_len = i32::try_from(frac_part.len())
        .map_err(|_| format!("decimal rational has too many digits: {s}"))?;
    let total_exp = exp10
        .checked_sub(frac_len)
        .and_then(|e| e.checked_add(trailing_zeros))
        .ok_or_else(|| format!("decimal rational exponent out of range: {s}"))?;

    if total_exp < -MAX_DECIMALS_WORD64 {
        return Err(format!("decimal rational too precise: {s}"));
    }
    if total_exp > MAX_DECIMALS_WORD64 {
        return Err(format!("decimal rational too large: {s}"));
    }

    let coeff: u128 = significant
        .parse()
        .map_err(|_| format!("decimal rational mantissa out of range: {s}"))?;

    if total_exp >= 0 {
        let scale = 10u128
            .checked_pow(total_exp as u32)
            .ok_or_else(|| format!("decimal rational too large: {s}"))?;
        let num = coeff
            .checked_mul(scale)
            .ok_or_else(|| format!("decimal rational too large: {s}"))?;
        reduce_rational(num, 1)
    } else {
        let den = 10u128
            .checked_pow(total_exp.unsigned_abs())
            .ok_or_else(|| format!("decimal rational too precise: {s}"))?;
        reduce_rational(coeff, den)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawFraction {
    numerator: Box<RawValue>,
    denominator: Box<RawValue>,
}

struct NonNegativeRational(RationalNumber);

impl<'de> Deserialize<'de> for NonNegativeRational {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        // Capture the original JSON token so decimals never round through f64.
        let raw = Box::<RawValue>::deserialize(deserializer)?;
        let token = raw.get().trim();

        let value = if token.starts_with('{') {
            let frac: RawFraction = serde_json::from_str(token).map_err(de::Error::custom)?;
            let numerator =
                parse_non_negative_int(frac.numerator.get().trim()).map_err(de::Error::custom)?;
            let denominator =
                parse_non_negative_int(frac.denominator.get().trim()).map_err(de::Error::custom)?;
            reduce_rational(numerator, denominator).map_err(de::Error::custom)?
        } else if token.starts_with('-') || token.as_bytes().first().is_some_and(u8::is_ascii_digit)
        {
            parse_non_negative_decimal(token).map_err(de::Error::custom)?
        } else {
            return Err(de::Error::custom(
                "expected a non-negative JSON number or {numerator, denominator} object",
            ));
        };

        Ok(NonNegativeRational(value))
    }
}

fn deserialize_optional_non_negative_interval<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<RationalNumber>, D::Error> {
    Ok(Option::<NonNegativeRational>::deserialize(deserializer)?.map(|r| r.0))
}

fn deserialize_positive_interval<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<RationalNumber, D::Error> {
    let r = NonNegativeRational::deserialize(deserializer)?.0;
    if r.numerator == 0 {
        return Err(de::Error::custom("positive interval must be > 0"));
    }
    if u128::from(r.numerator) * POSITIVE_INTERVAL_EPSILON_SCALE < u128::from(r.denominator) {
        return Err(de::Error::custom(format!(
            "positive interval below minimum bound (1e-19), got {}/{}",
            r.numerator, r.denominator
        )));
    }
    Ok(r)
}

fn deserialize_unit_interval<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<UnitInterval, D::Error> {
    let r = NonNegativeRational::deserialize(deserializer)?.0;
    if r.numerator > r.denominator {
        return Err(de::Error::custom(format!(
            "unit interval must be <= 1, got {}/{}",
            r.numerator, r.denominator
        )));
    }
    Ok(r)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

    fn temp_json_path(label: &str) -> PathBuf {
        let id = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!(
            "pallas-configs-dijkstra-{label}-{}-{id}.json",
            std::process::id()
        ))
    }

    fn preview_fixture_path() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("test_data")
            .join("preview-dijkstra-genesis.json")
    }

    fn sample_cost_model() -> Vec<i64> {
        (0..PLUTUS_V4_COST_MODEL_LEN as i64)
            .map(|i| if i % 7 == 0 { -i } else { i * 100 + 1 })
            .collect()
    }

    fn sample_json() -> serde_json::Value {
        serde_json::json!({
            "maxRefScriptSizePerBlock": 1_048_576,
            "maxRefScriptSizePerTx": 204_800,
            "refScriptCostStride": 25_600,
            "refScriptCostMultiplier": 1.2,
            "refInputsCostPerMultiAssetByte": 0,
            "refInputsCostPerDatumByte": 0,
            "maxPledgeLeverage": null,
            "minPoolMargin": 0,
            "plutusV4CostModel": sample_cost_model(),
            "leiosAnnouncementPeriodLength": 1_000,
            "leiosVotePeriodLength": 4_000,
            "leiosDiffusionPeriodLength": 7_000,
            "leiosCommitteeSize": 600,
            "leiosQuorumStakeThreshold": 0.75,
            "maxEndorserBlockReferencesSize": 40_000,
            "maxEndorserBlockTxsSize": 260_000,
            "maxEndorserBlockExecutionUnits": {
                "memory": 720_000_000,
                "steps": 200_000_000_000u64
            },
            "maxRefScriptSizePerEndorserBlock": 4_000_000,
            "perasMinCandidateBlockAge": 90,
            "perasHealingFactor": 0.5,
            "perasCertBoost": 15,
            "perasTargetCommitteeSize": 800,
            "perasBootstrapRound": null,
            "perasQuorumThresholdSafetyMargin": 0.05
        })
    }

    fn raw_json_with(replacements: &[(&str, &str)]) -> String {
        let mut s = serde_json::to_string(&sample_json()).unwrap();
        for (field, raw_value) in replacements {
            let needle = format!("\"{field}\":");
            let start = s.find(&needle).unwrap() + needle.len();
            let rest = &s[start..];
            let end_offset = if rest.starts_with('{') {
                rest.find('}').unwrap() + 1
            } else {
                rest.find([',', '}']).unwrap()
            };
            s.replace_range(start..start + end_offset, raw_value);
        }
        s
    }

    fn expected_preview_cost_model() -> Vec<i64> {
        vec![
            100788, 420, 1, 1, 1000, 173, 0, 1, 1000, 59957, 4, 1, 11183, 32, 201305, 8356, 4,
            16000, 100, 16000, 100, 16000, 100, 16000, 100, 16000, 100, 16000, 100, 100, 100,
            16000, 100, 94375, 32, 132994, 32, 61462, 4, 72010, 178, 0, 1, 22151, 32, 91189, 769,
            4, 2, 85848, 123203, 7305, -900, 1716, 960, 57, 85848, 0, 1, 1, 1000, 42921, 4, 2,
            30623, 28755, 75, 1, 898148, 27279, 1, 51775, 558, 1, 39184, 1000, 60594, 1, 141895,
            32, 83150, 32, 15299, 32, 76049, 1, 13169, 4, 22100, 10, 28999, 74, 1, 28999, 74, 1,
            43285, 552, 1, 44749, 541, 1, 33852, 32, 68246, 32, 72362, 32, 7243, 32, 7391, 32,
            11546, 32, 85848, 123203, 7305, -900, 1716, 960, 57, 85848, 0, 1, 90434, 519, 0, 1,
            74433, 32, 85848, 123203, 7305, -900, 1716, 960, 57, 85848, 0, 1, 1, 85848, 123203,
            7305, -900, 1716, 960, 57, 85848, 0, 1, 955506, 213312, 0, 2, 270652, 22588, 4,
            1457325, 64566, 4, 20467, 1, 4, 0, 141992, 32, 100788, 420, 1, 1, 81663, 32, 59498, 32,
            20142, 32, 24588, 32, 20744, 32, 25933, 32, 24623, 32, 43053543, 10, 53384111, 14333,
            10, 43574283, 26308, 10, 16000, 100, 16000, 100, 962335, 18, 2780678, 6, 442008, 1,
            52538055, 3756, 18, 267929, 18, 76433006, 8868, 18, 52948122, 18, 1995836, 36, 3227919,
            12, 901022, 1, 166917843, 4307, 36, 284546, 36, 158221314, 26549, 36, 74698472, 36,
            333849714, 1, 254006273, 72, 2174038, 72, 2261318, 64571, 4, 207616, 8310, 4, 1293828,
            28716, 63, 0, 1, 1006041, 43623, 251, 0, 1, 100181, 726, 719, 0, 1, 100181, 726, 719,
            0, 1, 100181, 726, 719, 0, 1, 107878, 680, 0, 1, 95336, 1, 281145, 18848, 0, 1, 180194,
            159, 1, 1, 158519, 8942, 0, 1, 159378, 8813, 0, 1, 107490, 3298, 1, 106057, 655, 1,
            1964219, 24520, 3, 607153, 231697, 53144, 0, 1, 116711, 1957, 4, 231883, 10, 1000,
            24838, 7, 1, 232010, 32, 321837444, 25087669, 18, 617887431, 67302824, 36, 390841,
            30257, 47, 27, 219951, 9444, 1, 1000, 228052, 228052, 3, 26, 29, 213283, 618401, 1998,
            28258, 1, 1000, 38159, 2, 22, 1000, 128595, 1, 14, 18, 1000, 383231, 14, 29, 326163,
            12304, 2, 4, 3, 129043, 10, 930912, 13220, 4, 3, 335279, 57077, 32, 32, 345402, 57932,
            32, 36,
        ]
    }

    #[test]
    fn preview_genesis_loads_every_field() {
        let parsed = from_file(&preview_fixture_path()).unwrap();
        let cost_model = expected_preview_cost_model();
        assert_eq!(cost_model.len(), PLUTUS_V4_COST_MODEL_LEN);

        let expected = GenesisFile {
            max_ref_script_size_per_block: 1_048_576,
            max_ref_script_size_per_tx: 204_800,
            ref_script_cost_stride: NonZeroU32::new(25_600).unwrap(),
            ref_script_cost_multiplier: RationalNumber {
                numerator: 6,
                denominator: 5,
            },
            max_pledge_leverage: None,
            min_pool_margin: RationalNumber {
                numerator: 0,
                denominator: 1,
            },
            plutus_v4_cost_model: cost_model,
            leios_announcement_period_length: 1_000,
            leios_vote_period_length: 4_000,
            leios_diffusion_period_length: 7_000,
            leios_committee_size: 600,
            leios_quorum_stake_threshold: RationalNumber {
                numerator: 3,
                denominator: 4,
            },
            max_endorser_block_references_size: 40_000,
            max_endorser_block_txs_size: 260_000,
            max_endorser_block_execution_units: ExUnits {
                mem: 720_000_000,
                steps: 200_000_000_000,
            },
            max_ref_script_size_per_endorser_block: 4_000_000,
            peras_min_candidate_block_age: 90,
            peras_healing_factor: RationalNumber {
                numerator: 1,
                denominator: 2,
            },
            peras_cert_boost: 15,
            peras_target_committee_size: 800,
            peras_bootstrap_round: None,
            peras_quorum_threshold_safety_margin: RationalNumber {
                numerator: 1,
                denominator: 20,
            },
            ref_inputs_cost_per_multi_asset_byte: 0,
            ref_inputs_cost_per_datum_byte: 0,
        };

        assert_eq!(parsed, expected);
    }

    #[test]
    fn custom_file_parses_non_null_nullables_distinct_costs_and_high_precision_rationals() {
        let raw = raw_json_with(&[
            ("minPoolMargin", "0.99999999999999999"),
            ("leiosQuorumStakeThreshold", "0.9999999999999999999"),
            ("perasQuorumThresholdSafetyMargin", "1e-19"),
            ("refScriptCostMultiplier", "1.234567890123456789e1"),
            ("perasHealingFactor", "0.500000000000000000000000"),
            ("maxPledgeLeverage", "18446744073709551615"),
            ("perasBootstrapRound", "42"),
            ("refInputsCostPerMultiAssetByte", "15"),
            ("refInputsCostPerDatumByte", "27"),
        ]);

        let path = temp_json_path("custom");
        std::fs::write(&path, raw.as_bytes()).unwrap();
        let parsed = from_file(&path);
        let _ = std::fs::remove_file(&path);
        let g = parsed.unwrap();

        assert_eq!(
            g.min_pool_margin,
            RationalNumber {
                numerator: 99_999_999_999_999_999,
                denominator: 100_000_000_000_000_000,
            }
        );
        assert_eq!(
            g.leios_quorum_stake_threshold,
            RationalNumber {
                numerator: 9_999_999_999_999_999_999,
                denominator: 10_000_000_000_000_000_000,
            }
        );
        assert_eq!(
            g.peras_quorum_threshold_safety_margin,
            RationalNumber {
                numerator: 1,
                denominator: 10_000_000_000_000_000_000,
            }
        );
        assert_eq!(
            g.ref_script_cost_multiplier,
            RationalNumber {
                numerator: 1_234_567_890_123_456_789,
                denominator: 100_000_000_000_000_000,
            }
        );
        assert_eq!(
            g.peras_healing_factor,
            RationalNumber {
                numerator: 1,
                denominator: 2,
            }
        );
        assert_eq!(
            g.max_pledge_leverage,
            Some(RationalNumber {
                numerator: u64::MAX,
                denominator: 1,
            })
        );
        assert_eq!(g.peras_bootstrap_round, Some(42));
        assert_eq!(g.ref_inputs_cost_per_multi_asset_byte, 15);
        assert_eq!(g.ref_inputs_cost_per_datum_byte, 27);
        assert_eq!(g.plutus_v4_cost_model, sample_cost_model());

        // Object rationals reduce and both ex-units spellings are accepted.
        let mut json = sample_json();
        json["refScriptCostMultiplier"] = serde_json::json!({"numerator": 12, "denominator": 10});
        json["maxEndorserBlockExecutionUnits"] =
            serde_json::json!({"exUnitsMem": 100, "exUnitsSteps": 200});
        let g: GenesisFile = serde_json::from_value(json).unwrap();
        assert_eq!(
            g.ref_script_cost_multiplier,
            RationalNumber {
                numerator: 6,
                denominator: 5,
            }
        );
        assert_eq!(
            g.max_endorser_block_execution_units,
            ExUnits {
                mem: 100,
                steps: 200,
            }
        );

        // When both ex-units spellings appear, the current names win.
        let mut json = sample_json();
        json["maxEndorserBlockExecutionUnits"] = serde_json::json!({
            "memory": 300,
            "exUnitsMem": 100,
            "steps": 400,
            "exUnitsSteps": 200
        });
        let g: GenesisFile = serde_json::from_value(json).unwrap();
        assert_eq!(
            g.max_endorser_block_execution_units,
            ExUnits {
                mem: 300,
                steps: 400,
            }
        );
    }

    #[test]
    fn keeps_null_apart_from_absent_for_nullable_fields() {
        let mut json = sample_json();
        json["maxPledgeLeverage"] = serde_json::Value::Null;
        json["perasBootstrapRound"] = serde_json::Value::Null;
        let g: GenesisFile = serde_json::from_value(json).unwrap();
        assert_eq!(g.max_pledge_leverage, None);
        assert_eq!(g.peras_bootstrap_round, None);

        let mut omitted_leverage = sample_json();
        omitted_leverage
            .as_object_mut()
            .unwrap()
            .remove("maxPledgeLeverage");
        let g: GenesisFile = serde_json::from_value(omitted_leverage).unwrap();
        assert_eq!(g.max_pledge_leverage, None);

        let mut omitted_bootstrap = sample_json();
        omitted_bootstrap
            .as_object_mut()
            .unwrap()
            .remove("perasBootstrapRound");
        let err = serde_json::from_value::<GenesisFile>(omitted_bootstrap).unwrap_err();
        assert!(err.to_string().contains("perasBootstrapRound"), "{err}");
    }

    #[test]
    fn accepts_unit_interval_upper_bound() {
        let raw = raw_json_with(&[
            ("minPoolMargin", "1"),
            ("leiosQuorumStakeThreshold", "1.0"),
            (
                "perasQuorumThresholdSafetyMargin",
                r#"{"numerator": 2, "denominator": 2}"#,
            ),
        ]);
        let g: GenesisFile = serde_json::from_str(&raw).unwrap();

        for interval in [
            g.min_pool_margin,
            g.leios_quorum_stake_threshold,
            g.peras_quorum_threshold_safety_margin,
        ] {
            assert_eq!(
                interval,
                RationalNumber {
                    numerator: 1,
                    denominator: 1,
                }
            );
        }
    }

    #[test]
    fn accepts_negative_zero_and_refuses_other_negatives() {
        let zero = RationalNumber {
            numerator: 0,
            denominator: 1,
        };

        for token in [
            "-0",
            "-0.0",
            "-0.000",
            "-0e5",
            "-0.0e-25",
            r#"{"numerator": -0, "denominator": 1}"#,
        ] {
            let raw = raw_json_with(&[("minPoolMargin", token), ("maxPledgeLeverage", token)]);
            let g: GenesisFile = serde_json::from_str(&raw)
                .unwrap_or_else(|e| panic!("expected {token} to parse as zero: {e}"));
            assert_eq!(g.min_pool_margin, zero, "{token}");
            assert_eq!(g.max_pledge_leverage, Some(zero.clone()), "{token}");
        }

        for field in ["refScriptCostMultiplier", "perasHealingFactor"] {
            for token in ["-0", "-0.0"] {
                let raw = raw_json_with(&[(field, token)]);
                assert!(
                    serde_json::from_str::<GenesisFile>(&raw).is_err(),
                    "expected error for {field}={token}"
                );
            }
        }

        for (field, bad) in [
            ("minPoolMargin", "-1"),
            ("minPoolMargin", "-0.1"),
            ("minPoolMargin", "-1e-19"),
            ("minPoolMargin", "-1e-20"),
            ("maxPledgeLeverage", "-1"),
            ("minPoolMargin", r#"{"numerator": -1, "denominator": 2}"#),
            ("minPoolMargin", r#"{"numerator": 1, "denominator": -2}"#),
            ("refInputsCostPerDatumByte", "-1"),
            ("perasBootstrapRound", "-1"),
        ] {
            let raw = raw_json_with(&[(field, bad)]);
            assert!(
                serde_json::from_str::<GenesisFile>(&raw).is_err(),
                "expected error for {field}={bad}"
            );
        }
    }

    #[test]
    fn rejects_wrong_plutus_v4_cost_model_length() {
        for bad_len in [
            0,
            3,
            PLUTUS_V4_COST_MODEL_LEN - 1,
            PLUTUS_V4_COST_MODEL_LEN + 1,
        ] {
            let mut json = sample_json();
            json["plutusV4CostModel"] = serde_json::json!(vec![1i64; bad_len]);
            let err = serde_json::from_value::<GenesisFile>(json).unwrap_err();
            assert!(
                err.to_string().contains("369"),
                "unexpected error for len {bad_len}: {err}"
            );
        }
    }

    #[test]
    fn rejects_too_many_decimals_and_invalid_bounds() {
        for (field, bad) in [
            ("perasQuorumThresholdSafetyMargin", "1e-20"),
            ("perasQuorumThresholdSafetyMargin", "0.00000000000000000001"),
            ("maxPledgeLeverage", "18446744073709551616"),
            ("refScriptCostMultiplier", "1e20"),
            ("minPoolMargin", "1.1"),
            ("minPoolMargin", "1.00000000000000001"),
            ("minPoolMargin", r#"{"numerator": 3, "denominator": 2}"#),
            ("refScriptCostMultiplier", "0"),
            (
                "refScriptCostMultiplier",
                r#"{"numerator": 0, "denominator": 1}"#,
            ),
            (
                "refScriptCostMultiplier",
                r#"{"numerator": 1, "denominator": 10000000000000000001}"#,
            ),
            (
                "perasHealingFactor",
                r#"{"numerator": 1, "denominator": 0}"#,
            ),
            ("refScriptCostStride", "0"),
            ("minPoolMargin", r#""0.5""#),
            (
                "minPoolMargin",
                r#"{"numerator": 1, "denominator": 2, "extra": 3}"#,
            ),
        ] {
            let raw = raw_json_with(&[(field, bad)]);
            assert!(
                serde_json::from_str::<GenesisFile>(&raw).is_err(),
                "expected error for {field}={bad}"
            );
        }

        let mut missing_mem = sample_json();
        missing_mem["maxEndorserBlockExecutionUnits"] = serde_json::json!({"steps": 10});
        let err = serde_json::from_value::<GenesisFile>(missing_mem).unwrap_err();
        assert!(err.to_string().contains("memory"), "{err}");
        assert!(err.to_string().contains("exUnitsMem"), "{err}");
    }
}
