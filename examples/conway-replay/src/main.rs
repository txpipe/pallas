mod decode;
mod eval;
mod http;
mod report;
mod utxo;

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use clap::Parser;
use pallas_crypto::hash::Hash;
use pallas_hardano::storage::immutable::chunk;
use pallas_traverse::{MultiEraBlock, MultiEraTx, wellknown::GenesisValues};
use pallas_validate::{
    phase2::script_context::SlotConfig,
    utils::{EraCbor, TxoRef, UtxoMap},
};

use crate::decode::{build_conway_pparams, extract_parent_outputs, multi_era_output_to_era_cbor};
use crate::eval::{ScriptTxJob, evaluate_batch};
use crate::http::{HttpClient, fetch_parallel};
use crate::report::{
    Checkpoint, EpochSummary, EpochTimings, MismatchWriter, ReplayStats, build_summary,
    write_summary,
};
use crate::utxo::UtxoCache;

const BLOCK_BATCH_SIZE: usize = 500;

#[derive(Parser)]
#[command(
    name = "conway-replay",
    about = "Replay mainnet Conway Plutus transactions"
)]
struct Cli {
    /// Local Blockfrost-compatible minibf endpoint.
    #[arg(long, env = "MINIBF_URL", default_value = "http://127.0.0.1:3112")]
    minibf_url: String,
    /// First epoch to replay (inclusive).
    #[arg(long, default_value_t = 507)]
    start_epoch: u64,
    /// Last epoch to replay (inclusive). Defaults to the endpoint's latest epoch.
    #[arg(long)]
    end_epoch: Option<u64>,
    /// Optional ImmutableDB directory for sequential block reads.
    #[arg(long)]
    immutable_dir: Option<PathBuf>,
    /// Machine-readable JSON summary output path.
    #[arg(long, default_value = "conway-replay-summary.json")]
    out: PathBuf,
    /// Optional JSONL log path for mismatches and over-budget transactions.
    #[arg(long)]
    mismatches: Option<PathBuf>,
    /// Per-epoch checkpoint file path. Defaults to `<out>.checkpoint.json` when `--resume` is set.
    #[arg(long)]
    checkpoint: Option<PathBuf>,
    /// Resume from an existing checkpoint.
    #[arg(long)]
    resume: bool,
    /// Number of concurrent keep-alive HTTP workers.
    #[arg(long, default_value_t = 16)]
    http_workers: usize,
    /// Rayon evaluation thread count. Defaults to Rayon's default.
    #[arg(long)]
    threads: Option<usize>,
    /// Approximate memory budget for the cross-epoch live-UTxO cache, in MiB.
    #[arg(long, default_value_t = 1536)]
    utxo_cache_mb: usize,
    /// Per-request HTTP read/write/connect timeout in seconds.
    #[arg(long, default_value_t = 60)]
    http_timeout_secs: u64,
}

struct ImmutableEpochStream {
    dir: PathBuf,
    chunks: Vec<String>,
    next_chunk: usize,
    reader: Option<chunk::Reader>,
    peeked: Option<(u64, Vec<Vec<u8>>)>,
    genesis: GenesisValues,
    last_complete_epoch: u64,
}

impl ImmutableEpochStream {
    fn open(dir: &Path, start_epoch: u64) -> Result<Self> {
        let mut chunks: Vec<String> = fs::read_dir(dir)
            .with_context(|| format!("read immutable dir {}", dir.display()))?
            .filter_map(|e| e.ok())
            .filter(|e| e.path().extension() == Some(OsStr::new("chunk")))
            .filter_map(|e| {
                e.path()
                    .file_stem()
                    .map(|s| s.to_string_lossy().into_owned())
            })
            .collect();
        chunks.sort();
        if chunks.is_empty() {
            bail!("no .chunk files found in {}", dir.display());
        }
        let genesis = GenesisValues::mainnet();

        let last_block_bytes = chunks
            .iter()
            .rev()
            .find_map(|name| {
                chunk::read_blocks(dir, name)
                    .ok()?
                    .filter_map(|b| b.ok())
                    .last()
            })
            .context("immutable directory has no readable blocks")?;
        let last_block = MultiEraBlock::decode(&last_block_bytes)?;
        let last_complete_epoch = last_block.epoch(&genesis).0.saturating_sub(1);

        let mut lo = 0usize;
        let mut hi = chunks.len();
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            let first_epoch = chunk_first_epoch(dir, &chunks[mid], &genesis)?;
            match first_epoch.cmp(&start_epoch) {
                Ordering::Less => lo = mid + 1,
                Ordering::Equal | Ordering::Greater => hi = mid,
            }
        }
        let start_idx = lo.saturating_sub(1);

        Ok(Self {
            dir: dir.to_path_buf(),
            chunks,
            next_chunk: start_idx,
            reader: None,
            peeked: None,
            genesis,
            last_complete_epoch,
        })
    }

    fn next_block(&mut self) -> Result<Option<(u64, Vec<Vec<u8>>)>> {
        loop {
            if let Some(item) = self.peeked.take() {
                return Ok(Some(item));
            }
            if let Some(reader) = self.reader.as_mut() {
                if let Some(raw) = reader.next() {
                    let bytes = raw?;
                    let block = MultiEraBlock::decode(&bytes)?;
                    let epoch = block.epoch(&self.genesis).0;
                    let txs = block.txs().into_iter().map(|t| t.encode()).collect();
                    return Ok(Some((epoch, txs)));
                }
                self.reader = None;
            }
            if self.next_chunk >= self.chunks.len() {
                return Ok(None);
            }
            let name = &self.chunks[self.next_chunk];
            self.next_chunk += 1;
            self.reader = Some(chunk::read_blocks(&self.dir, name)?);
        }
    }

    fn take_epoch_batch(&mut self, epoch: u64, limit: usize) -> Result<Vec<Vec<Vec<u8>>>> {
        let mut batch = Vec::with_capacity(limit);
        while batch.len() < limit {
            let Some((blk_epoch, txs)) = self.next_block()? else {
                break;
            };
            if blk_epoch < epoch {
                continue;
            }
            if blk_epoch > epoch {
                self.peeked = Some((blk_epoch, txs));
                break;
            }
            batch.push(txs);
        }
        Ok(batch)
    }
}

fn chunk_first_epoch(dir: &Path, name: &str, genesis: &GenesisValues) -> Result<u64> {
    let mut reader = chunk::read_blocks(dir, name)?;
    let raw = reader
        .next()
        .with_context(|| format!("empty chunk {name}"))??;
    Ok(MultiEraBlock::decode(&raw)?.epoch(genesis).0)
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    if let Some(threads) = cli.threads {
        rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .build_global()
            .context("configure rayon thread pool")?;
    }

    let timeout = Duration::from_secs(cli.http_timeout_secs);
    let mut control = HttpClient::new(&cli.minibf_url, timeout)?;
    let (end_epoch, mut latest_epoch) = match cli.end_epoch {
        Some(e) => (e, None),
        None => {
            let latest = control.fetch_latest_epoch()?;
            (latest, Some(latest))
        }
    };
    if cli.start_epoch > end_epoch {
        bail!(
            "start epoch ({}) is greater than end epoch ({end_epoch})",
            cli.start_epoch
        );
    }

    let checkpoint_path = cli.checkpoint.clone().or_else(|| {
        cli.resume
            .then(|| cli.out.with_extension("checkpoint.json"))
    });

    let (
        mut committed_epochs,
        mut committed_last_epoch,
        mut committed_mismatches_bytes,
        resume_from,
        resume_mismatches_offset,
    ) = if cli.resume {
        let cp_path = checkpoint_path.as_ref().expect("checkpoint path set");
        let cp = Checkpoint::load(cp_path)?;
        cp.validate_range(cli.start_epoch, end_epoch)?;
        let next = cp.next_epoch()?;
        let resume_offset = if cli.mismatches.is_some() {
            match cp.mismatches_bytes {
                Some(offset) => Some(offset),
                None if cp.epochs.is_empty() => Some(0),
                None => bail!(
                    "checkpoint {} is missing mismatches_bytes; cannot safely resume --mismatches",
                    cp_path.display()
                ),
            }
        } else {
            None
        };
        match cp.last_completed_epoch {
            Some(last) => eprintln!(
                "resuming from checkpoint {} (completed through epoch {last})",
                cp_path.display()
            ),
            None => eprintln!(
                "resuming from checkpoint {} (no finalized epochs yet)",
                cp_path.display()
            ),
        }
        (
            cp.epochs,
            cp.last_completed_epoch,
            resume_offset.or(cp.mismatches_bytes),
            next,
            resume_offset,
        )
    } else {
        (
            Vec::new(),
            None,
            cli.mismatches.as_ref().map(|_| 0),
            cli.start_epoch,
            None,
        )
    };

    let mut mismatch_writer = match &cli.mismatches {
        Some(p) => Some(MismatchWriter::open(p, resume_mismatches_offset)?),
        None => None,
    };

    if latest_epoch.is_none() && resume_from <= end_epoch {
        latest_epoch = control.fetch_latest_epoch_optional()?;
    }

    let mut open_epochs: Vec<EpochSummary> = Vec::new();

    let mut imm = match &cli.immutable_dir {
        Some(dir) if resume_from <= end_epoch => {
            let stream = ImmutableEpochStream::open(dir, resume_from)?;
            eprintln!(
                "immutable snapshot {} covers complete epochs through {}",
                dir.display(),
                stream.last_complete_epoch
            );
            Some(stream)
        }
        _ => None,
    };

    let mut utxo_cache = UtxoCache::new(cli.utxo_cache_mb.saturating_mul(1024 * 1024));
    let slot_config = SlotConfig::default();

    for epoch in resume_from..=end_epoch {
        let ep_start = Instant::now();
        let params_start = Instant::now();
        let params = control.fetch_epoch_parameters(epoch)?;
        let pparams = build_conway_pparams(&params)?;
        let params_secs = params_start.elapsed().as_secs_f64();

        let use_imm = imm.as_ref().is_some_and(|s| epoch <= s.last_complete_epoch);
        let source = if use_imm { "immutable" } else { "minibf" };

        let mut stats = ReplayStats::default();
        let mut timings = EpochTimings {
            params_secs,
            ..EpochTimings::default()
        };

        let block_hashes = if use_imm {
            Vec::new()
        } else {
            let t = Instant::now();
            let hashes = control.fetch_epoch_blocks(epoch)?;
            timings.block_read_secs += t.elapsed().as_secs_f64();
            hashes
        };
        let mut hash_cursor = 0usize;

        loop {
            let read_start = Instant::now();
            let batch_blocks: Vec<Vec<Vec<u8>>> = if use_imm {
                imm.as_mut()
                    .expect("imm present")
                    .take_epoch_batch(epoch, BLOCK_BATCH_SIZE)?
            } else {
                if hash_cursor >= block_hashes.len() {
                    break;
                }
                let end = (hash_cursor + BLOCK_BATCH_SIZE).min(block_hashes.len());
                let slice = &block_hashes[hash_cursor..end];
                hash_cursor = end;
                fetch_parallel(&cli.minibf_url, timeout, cli.http_workers, slice, |c, h| {
                    c.fetch_block_txs_cbor(h)
                })?
            };
            timings.block_read_secs += read_start.elapsed().as_secs_f64();
            if batch_blocks.is_empty() {
                break;
            }

            let mut jobs = Vec::new();
            let mut needed_parent_txs: HashSet<Hash<32>> = HashSet::new();
            let mut batch_consumed: HashSet<TxoRef> = HashSet::new();

            for block_txs in batch_blocks {
                stats.blocks += 1;
                for tx_cbor in block_txs {
                    stats.txs += 1;
                    let tx = MultiEraTx::decode(&tx_cbor)
                        .with_context(|| format!("decode tx in epoch {epoch}"))?;
                    if !tx.redeemers().is_empty() {
                        let mut resolved = UtxoMap::new();
                        let mut missing = Vec::new();
                        let mut seen = HashSet::new();
                        for input in tx.requires() {
                            let txoref = TxoRef(*input.hash(), input.index() as u32);
                            if !seen.insert(txoref.clone()) {
                                continue;
                            }
                            if let Some(eracbor) = utxo_cache.get(&txoref) {
                                resolved.insert(txoref, eracbor.clone());
                            } else {
                                needed_parent_txs.insert(txoref.0);
                                missing.push(txoref);
                            }
                        }
                        jobs.push(ScriptTxJob {
                            tx_hash: tx.hash(),
                            cbor: tx_cbor.clone(),
                            is_valid: tx.is_valid(),
                            resolved_utxos: resolved,
                            missing_refs: missing,
                        });
                    }
                    for consumed in tx.consumes() {
                        let txoref = TxoRef(*consumed.hash(), consumed.index() as u32);
                        utxo_cache.remove(&txoref);
                        batch_consumed.insert(txoref);
                    }
                    let tx_hash = tx.hash();
                    for (idx, out) in tx.produces() {
                        if let Ok(eracbor) = multi_era_output_to_era_cbor(&out) {
                            utxo_cache.insert(TxoRef(tx_hash, idx as u32), eracbor);
                        }
                    }
                }
            }

            if !needed_parent_txs.is_empty() {
                let fetch_start = Instant::now();
                let parent_hashes: Vec<Hash<32>> = needed_parent_txs.into_iter().collect();
                let fetched = fetch_parallel(
                    &cli.minibf_url,
                    timeout,
                    cli.http_workers,
                    &parent_hashes,
                    |c, h| c.fetch_tx_cbor(&hex::encode(h)),
                )?;
                let mut fetched_map: HashMap<TxoRef, EraCbor> = HashMap::new();
                for (hash, maybe_cbor) in parent_hashes.into_iter().zip(fetched) {
                    let Some(cbor) = maybe_cbor else {
                        continue;
                    };
                    if let Ok(outputs) = extract_parent_outputs(&cbor) {
                        for (idx, eracbor) in outputs {
                            let txoref = TxoRef(hash, idx);
                            if !batch_consumed.contains(&txoref) {
                                utxo_cache.insert(txoref.clone(), eracbor.clone());
                            }
                            fetched_map.insert(txoref, eracbor);
                        }
                    }
                }
                for job in &mut jobs {
                    let mut still_missing = Vec::new();
                    for txoref in job.missing_refs.drain(..) {
                        if let Some(eracbor) = fetched_map.get(&txoref) {
                            job.resolved_utxos.insert(txoref, eracbor.clone());
                        } else {
                            still_missing.push(txoref);
                        }
                    }
                    job.missing_refs = still_missing;
                }
                timings.parent_fetch_secs += fetch_start.elapsed().as_secs_f64();
            }

            if !jobs.is_empty() {
                let eval_start = Instant::now();
                let results = evaluate_batch(
                    jobs,
                    epoch,
                    params.protocol_major_ver,
                    &pparams,
                    &slot_config,
                );
                for res in results {
                    stats.merge(&res.stats);
                    if let (Some(w), Some(m)) = (mismatch_writer.as_mut(), res.mismatch.as_ref()) {
                        w.write(m)?;
                    }
                }
                timings.eval_secs += eval_start.elapsed().as_secs_f64();
            }
        }

        let flushed_bytes = match mismatch_writer.as_mut() {
            Some(w) => Some(w.flush()?),
            None => None,
        };
        let is_closed = use_imm || latest_epoch.is_none_or(|latest| epoch < latest);
        timings.total_secs = ep_start.elapsed().as_secs_f64();
        eprintln!(
            "epoch {epoch} (PV {}.{}, {source}): {} blocks, {} script txs, {} ok, {} over, {} fail, {} err, {} missing, {:.2}s",
            params.protocol_major_ver,
            params.protocol_minor_ver,
            stats.blocks,
            stats.script_txs,
            stats.valid_ok,
            stats.valid_over_budget,
            stats.valid_script_fail,
            stats.valid_eval_err,
            stats.missing_utxo_refs,
            timings.total_secs,
        );

        let ep_summary = EpochSummary {
            epoch,
            protocol_major: params.protocol_major_ver,
            protocol_minor: params.protocol_minor_ver,
            source: source.to_string(),
            stats,
            timings,
        };

        if is_closed {
            committed_epochs.push(ep_summary);
            committed_last_epoch = Some(epoch);
            committed_mismatches_bytes = flushed_bytes;
        } else {
            eprintln!(
                "epoch {epoch} is still open at the endpoint; included in summary but not finalized in checkpoint"
            );
            open_epochs.push(ep_summary);
        }

        if let Some(cp_path) = &checkpoint_path {
            let cp = Checkpoint {
                start_epoch: cli.start_epoch,
                last_completed_epoch: committed_last_epoch,
                mismatches_bytes: committed_mismatches_bytes,
                epochs: committed_epochs.clone(),
            };
            cp.save(cp_path)?;
        }
        let mut all_epochs = committed_epochs.clone();
        all_epochs.extend(open_epochs.iter().cloned());
        write_summary(
            &cli.out,
            &build_summary(cli.start_epoch, end_epoch, all_epochs),
        )?;
    }

    if (committed_epochs.is_empty() && open_epochs.is_empty()) || resume_from > end_epoch {
        let mut all_epochs = committed_epochs;
        all_epochs.extend(open_epochs);
        write_summary(
            &cli.out,
            &build_summary(cli.start_epoch, end_epoch, all_epochs),
        )?;
    }
    Ok(())
}
