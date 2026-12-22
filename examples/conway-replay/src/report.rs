use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{BufWriter, Write};
use std::path::Path;

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReplayStats {
    pub blocks: u64,
    pub txs: u64,
    pub script_txs: u64,
    pub valid_script_txs: u64,
    pub invalid_script_txs: u64,
    pub valid_ok: u64,
    pub valid_over_budget: u64,
    pub valid_script_fail: u64,
    pub valid_eval_err: u64,
    pub invalid_rejected: u64,
    pub invalid_accepted: u64,
    pub missing_utxo_txs: u64,
    pub missing_utxo_refs: u64,
    pub panics: u64,
    pub redeemers_total: u64,
    pub budget_exact: u64,
    pub budget_under: u64,
    pub budget_over: u64,
    pub redeemers_by_language: BTreeMap<String, u64>,
    pub redeemers_by_tag: BTreeMap<String, u64>,
    pub failures_by_cause: BTreeMap<String, u64>,
}

impl ReplayStats {
    pub fn merge(&mut self, other: &ReplayStats) {
        self.blocks += other.blocks;
        self.txs += other.txs;
        self.script_txs += other.script_txs;
        self.valid_script_txs += other.valid_script_txs;
        self.invalid_script_txs += other.invalid_script_txs;
        self.valid_ok += other.valid_ok;
        self.valid_over_budget += other.valid_over_budget;
        self.valid_script_fail += other.valid_script_fail;
        self.valid_eval_err += other.valid_eval_err;
        self.invalid_rejected += other.invalid_rejected;
        self.invalid_accepted += other.invalid_accepted;
        self.missing_utxo_txs += other.missing_utxo_txs;
        self.missing_utxo_refs += other.missing_utxo_refs;
        self.panics += other.panics;
        self.redeemers_total += other.redeemers_total;
        self.budget_exact += other.budget_exact;
        self.budget_under += other.budget_under;
        self.budget_over += other.budget_over;
        merge_map(
            &mut self.redeemers_by_language,
            &other.redeemers_by_language,
        );
        merge_map(&mut self.redeemers_by_tag, &other.redeemers_by_tag);
        merge_map(&mut self.failures_by_cause, &other.failures_by_cause);
    }
}

fn merge_map(dst: &mut BTreeMap<String, u64>, src: &BTreeMap<String, u64>) {
    for (k, v) in src {
        *dst.entry(k.clone()).or_default() += v;
    }
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct EpochTimings {
    pub params_secs: f64,
    pub block_read_secs: f64,
    pub parent_fetch_secs: f64,
    pub eval_secs: f64,
    pub total_secs: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EpochSummary {
    pub epoch: u64,
    pub protocol_major: u64,
    pub protocol_minor: u64,
    pub source: String,
    pub stats: ReplayStats,
    pub timings: EpochTimings,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct ProtocolMajorSummary {
    pub epochs: u64,
    pub stats: ReplayStats,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReplaySummary {
    pub start_epoch: u64,
    pub end_epoch: u64,
    pub total_secs: f64,
    pub totals: ReplayStats,
    pub by_protocol_major: BTreeMap<u64, ProtocolMajorSummary>,
    pub epochs: Vec<EpochSummary>,
}

pub fn build_summary(start_epoch: u64, end_epoch: u64, epochs: Vec<EpochSummary>) -> ReplaySummary {
    let mut totals = ReplayStats::default();
    let mut by_protocol_major: BTreeMap<u64, ProtocolMajorSummary> = BTreeMap::new();
    let mut total_secs = 0.0;

    for ep in &epochs {
        totals.merge(&ep.stats);
        total_secs += ep.timings.total_secs;
        let entry = by_protocol_major.entry(ep.protocol_major).or_default();
        entry.epochs += 1;
        entry.stats.merge(&ep.stats);
    }

    ReplaySummary {
        start_epoch,
        end_epoch,
        total_secs,
        totals,
        by_protocol_major,
        epochs,
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Checkpoint {
    pub start_epoch: u64,
    pub last_completed_epoch: u64,
    pub epochs: Vec<EpochSummary>,
}

impl Checkpoint {
    pub fn load(path: &Path) -> Result<Self> {
        let bytes =
            fs::read(path).with_context(|| format!("read checkpoint {}", path.display()))?;
        serde_json::from_slice(&bytes)
            .with_context(|| format!("parse checkpoint {}", path.display()))
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        let bytes = serde_json::to_vec_pretty(self)?;
        write_atomic(path, &bytes)
    }

    pub fn validate_start(&self, start_epoch: u64) -> Result<()> {
        if self.start_epoch != start_epoch {
            bail!(
                "checkpoint start_epoch ({}) does not match requested --start-epoch ({start_epoch})",
                self.start_epoch
            );
        }
        Ok(())
    }
}

pub fn write_summary(path: &Path, summary: &ReplaySummary) -> Result<()> {
    let bytes = serde_json::to_vec_pretty(summary)?;
    write_atomic(path, &bytes)
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, bytes).with_context(|| format!("write temp file {}", tmp.display()))?;
    if let Err(err) = fs::rename(&tmp, path) {
        if path.exists() {
            fs::remove_file(path)?;
            fs::rename(&tmp, path)?;
        } else {
            return Err(err.into());
        }
    }
    Ok(())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RedeemerBudgetDiff {
    pub tag: String,
    pub index: u32,
    pub language: String,
    pub eval_mem: u64,
    pub decl_mem: u64,
    pub eval_steps: u64,
    pub decl_steps: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MismatchRecord {
    pub epoch: u64,
    pub protocol_major: u64,
    pub tx_hash: String,
    pub on_chain_valid: bool,
    pub kind: String,
    pub detail: Option<String>,
    pub over_budget_redeemers: Vec<RedeemerBudgetDiff>,
    pub missing_utxos: Vec<String>,
}

pub struct MismatchWriter {
    writer: BufWriter<File>,
}

impl MismatchWriter {
    pub fn open(path: &Path, append: bool) -> Result<Self> {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)?;
        }
        let file = OpenOptions::new()
            .create(true)
            .write(true)
            .append(append)
            .truncate(!append)
            .open(path)
            .with_context(|| format!("open mismatches file {}", path.display()))?;
        Ok(Self {
            writer: BufWriter::new(file),
        })
    }

    pub fn write(&mut self, record: &MismatchRecord) -> Result<()> {
        serde_json::to_writer(&mut self.writer, record)?;
        self.writer.write_all(b"\n")?;
        Ok(())
    }

    pub fn flush(&mut self) -> Result<()> {
        self.writer.flush()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ep(epoch: u64, major: u64, script_txs: u64, ok: u64, secs: f64) -> EpochSummary {
        EpochSummary {
            epoch,
            protocol_major: major,
            protocol_minor: 0,
            source: "minibf".into(),
            stats: ReplayStats {
                blocks: 10,
                txs: 20,
                script_txs,
                valid_ok: ok,
                ..ReplayStats::default()
            },
            timings: EpochTimings {
                total_secs: secs,
                ..EpochTimings::default()
            },
        }
    }

    #[test]
    fn summary_aggregates_by_protocol_major_and_totals() {
        let summary = build_summary(
            507,
            644,
            vec![
                ep(507, 9, 5, 5, 1.5),
                ep(520, 9, 3, 2, 0.5),
                ep(644, 11, 4, 4, 2.0),
            ],
        );
        assert_eq!(summary.totals.script_txs, 12);
        assert_eq!(summary.totals.valid_ok, 11);
        assert!((summary.total_secs - 4.0).abs() < 1e-9);
        assert_eq!(summary.by_protocol_major[&9].epochs, 2);
        assert_eq!(summary.by_protocol_major[&9].stats.script_txs, 8);
        assert_eq!(summary.by_protocol_major[&11].epochs, 1);
        assert_eq!(summary.by_protocol_major[&11].stats.valid_ok, 4);
    }

    #[test]
    fn checkpoint_round_trip_and_start_epoch_validation() {
        let dir = std::env::temp_dir().join(format!("conway-replay-test-{}", std::process::id()));
        let path = dir.join("checkpoint.json");
        let cp = Checkpoint {
            start_epoch: 507,
            last_completed_epoch: 508,
            epochs: vec![ep(507, 9, 5, 5, 1.0), ep(508, 9, 6, 6, 1.0)],
        };
        cp.save(&path).unwrap();
        let loaded = Checkpoint::load(&path).unwrap();
        assert_eq!(loaded.last_completed_epoch, 508);
        assert_eq!(loaded.epochs.len(), 2);
        assert!(loaded.validate_start(507).is_ok());
        assert!(loaded.validate_start(508).is_err());
        let _ = fs::remove_dir_all(&dir);
    }
}
