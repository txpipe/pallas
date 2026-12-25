use std::any::Any;
use std::collections::{HashMap, VecDeque};
use std::panic::{AssertUnwindSafe, catch_unwind};

use pallas_codec::minicbor;
use pallas_crypto::hash::Hash;
use pallas_plutus::ledger::script_context::{
    DataLookupTable, ResolvedInput, ScriptVersion, find_script,
};
use pallas_primitives::ExUnits;
use pallas_traverse::{MultiEraRedeemer, MultiEraRedeemerTag, MultiEraTx};
use pallas_validate::{
    phase2::{script_context::SlotConfig, tx::eval_tx_last_wins},
    utils::{MultiEraProtocolParameters, TxoRef, UtxoMap},
};
use rayon::prelude::*;

use crate::report::{MismatchRecord, RedeemerBudgetDiff, ReplayStats};

pub struct ScriptTxJob {
    pub tx_hash: Hash<32>,
    pub cbor: Vec<u8>,
    pub is_valid: bool,
    pub resolved_utxos: UtxoMap,
    pub missing_refs: Vec<TxoRef>,
}

#[derive(Debug, Clone)]
pub struct RedeemerInfo {
    pub tag: String,
    pub index: u32,
    pub language: String,
    pub declared: ExUnits,
}

#[derive(Debug, Clone)]
pub struct RedeemerEval {
    pub tag: String,
    pub index: u32,
    pub units: ExUnits,
    pub success: bool,
    pub failure_message: Option<String>,
}

#[derive(Debug, Clone)]
pub enum EvalOutcome {
    Ok(Vec<RedeemerEval>),
    Err(String),
    Panic(String),
}

pub struct TxClassification {
    pub stats: ReplayStats,
    pub mismatch: Option<MismatchRecord>,
}

pub fn normalize_cause(raw: &str) -> String {
    let first = raw.lines().next().unwrap_or(raw).trim();
    let mut out = String::with_capacity(first.len());
    let mut hex_run = String::new();
    for ch in first.chars() {
        if ch.is_ascii_hexdigit() {
            hex_run.push(ch);
        } else {
            flush_hex_run(&mut out, &mut hex_run);
            out.push(ch);
        }
    }
    flush_hex_run(&mut out, &mut hex_run);
    if out.len() > 160 {
        out.truncate(160);
    }
    out
}

fn flush_hex_run(out: &mut String, run: &mut String) {
    if run.len() >= 16 {
        out.push_str("<hex>");
    } else {
        out.push_str(run);
    }
    run.clear();
}

fn tag_name(tag: MultiEraRedeemerTag) -> &'static str {
    match tag {
        MultiEraRedeemerTag::Spend => "Spend",
        MultiEraRedeemerTag::Mint => "Mint",
        MultiEraRedeemerTag::Cert => "Cert",
        MultiEraRedeemerTag::Reward => "Reward",
        MultiEraRedeemerTag::Vote => "Vote",
        MultiEraRedeemerTag::Propose => "Propose",
        _ => "Unknown",
    }
}

fn panic_message(payload: Box<dyn Any + Send>) -> String {
    if let Some(s) = payload.downcast_ref::<&str>() {
        (*s).to_string()
    } else if let Some(s) = payload.downcast_ref::<String>() {
        s.clone()
    } else {
        "unknown panic payload".to_string()
    }
}

fn deduplicate_redeemers_last_wins<'a>(
    redeemers: Vec<MultiEraRedeemer<'a>>,
) -> Vec<MultiEraRedeemer<'a>> {
    // Before PV 12, duplicate (tag, index) entries overwrite earlier ones (last-wins).
    let mut deduped: Vec<MultiEraRedeemer<'a>> = Vec::with_capacity(redeemers.len());
    for redeemer in redeemers {
        let key = (redeemer.multi_era_tag(), redeemer.index());
        if let Some(existing) = deduped
            .iter_mut()
            .find(|entry| (entry.multi_era_tag(), entry.index()) == key)
        {
            *existing = redeemer;
        } else {
            deduped.push(redeemer);
        }
    }
    deduped
}

fn redeemer_infos(tx: &MultiEraTx, utxos: &UtxoMap) -> Vec<RedeemerInfo> {
    let resolved: Vec<ResolvedInput> = utxos
        .iter()
        .filter_map(|(txoref, eracbor)| {
            let output = minicbor::decode(&eracbor.1).ok()?;
            Some(ResolvedInput {
                input: pallas_primitives::TransactionInput {
                    transaction_id: txoref.0,
                    index: txoref.1.into(),
                },
                output,
            })
        })
        .collect();
    let table = DataLookupTable::from_transaction(tx, &resolved);
    let conway_tx = tx.as_conway();

    deduplicate_redeemers_last_wins(tx.redeemers())
        .into_iter()
        .map(|r| {
            let language = conway_tx
                .and_then(|ctx| {
                    let cr = r.into_conway_deprecated()?;
                    match find_script(&cr, ctx, &resolved, &table).ok()?.0 {
                        ScriptVersion::V1(_) => Some("PlutusV1"),
                        ScriptVersion::V2(_) => Some("PlutusV2"),
                        ScriptVersion::V3(_) => Some("PlutusV3"),
                        ScriptVersion::Native(_) => Some("Native"),
                    }
                })
                .unwrap_or("Unknown")
                .to_string();
            RedeemerInfo {
                tag: tag_name(r.multi_era_tag()).to_string(),
                index: r.index(),
                language,
                declared: r.ex_units(),
            }
        })
        .collect()
}

pub fn classify_and_record(
    epoch: u64,
    protocol_major: u64,
    tx_hash: String,
    on_chain_valid: bool,
    redeemers: &[RedeemerInfo],
    outcome: EvalOutcome,
    missing_refs: Vec<String>,
) -> TxClassification {
    let mut stats = ReplayStats {
        script_txs: 1,
        valid_script_txs: u64::from(on_chain_valid),
        invalid_script_txs: u64::from(!on_chain_valid),
        redeemers_total: redeemers.len() as u64,
        ..ReplayStats::default()
    };
    for r in redeemers {
        *stats
            .redeemers_by_language
            .entry(r.language.clone())
            .or_default() += 1;
        *stats.redeemers_by_tag.entry(r.tag.clone()).or_default() += 1;
    }

    let make_mismatch =
        |kind: &str, detail: Option<String>, over: Vec<RedeemerBudgetDiff>| MismatchRecord {
            epoch,
            protocol_major,
            tx_hash: tx_hash.clone(),
            on_chain_valid,
            kind: kind.to_string(),
            detail,
            over_budget_redeemers: over,
            missing_utxos: missing_refs.clone(),
        };

    if !missing_refs.is_empty() {
        stats.missing_utxo_txs = 1;
        stats.missing_utxo_refs = missing_refs.len() as u64;
        return TxClassification {
            stats,
            mismatch: Some(make_mismatch(
                "missing_utxo",
                Some(format!("{} missing parent UTxO ref(s)", missing_refs.len())),
                Vec::new(),
            )),
        };
    }

    match outcome {
        EvalOutcome::Panic(msg) => {
            stats.panics = 1;
            let cause = format!("panic: {}", normalize_cause(&msg));
            *stats.failures_by_cause.entry(cause).or_default() += 1;
            TxClassification {
                stats,
                mismatch: Some(make_mismatch("panic", Some(msg), Vec::new())),
            }
        }
        EvalOutcome::Err(msg) => {
            if on_chain_valid {
                stats.valid_eval_err = 1;
                let cause = format!("eval_err: {}", normalize_cause(&msg));
                *stats.failures_by_cause.entry(cause).or_default() += 1;
                TxClassification {
                    stats,
                    mismatch: Some(make_mismatch("valid_eval_err", Some(msg), Vec::new())),
                }
            } else {
                stats.invalid_rejected = 1;
                TxClassification {
                    stats,
                    mismatch: None,
                }
            }
        }
        EvalOutcome::Ok(evals) => {
            let positional = redeemers.len() == evals.len()
                && redeemers
                    .iter()
                    .zip(evals.iter())
                    .all(|(r, ev)| r.tag == ev.tag && r.index == ev.index);
            let mut decl_queues: HashMap<(&str, u32), VecDeque<&RedeemerInfo>> = HashMap::new();
            if !positional {
                for r in redeemers {
                    decl_queues
                        .entry((r.tag.as_str(), r.index))
                        .or_default()
                        .push_back(r);
                }
            }
            let mut any_script_fail = false;
            let mut first_fail_msg = None;
            let mut over_diffs = Vec::new();

            for (pos, ev) in evals.iter().enumerate() {
                if !ev.success {
                    any_script_fail = true;
                    if first_fail_msg.is_none() {
                        first_fail_msg = ev.failure_message.clone();
                    }
                }
                let matched = if positional {
                    redeemers.get(pos)
                } else {
                    decl_queues
                        .get_mut(&(ev.tag.as_str(), ev.index))
                        .and_then(VecDeque::pop_front)
                };
                if let Some(info) = matched {
                    let over_mem = ev.units.mem > info.declared.mem;
                    let over_steps = ev.units.steps > info.declared.steps;
                    if over_mem || over_steps {
                        stats.budget_over += 1;
                        over_diffs.push(RedeemerBudgetDiff {
                            tag: ev.tag.clone(),
                            index: ev.index,
                            language: info.language.clone(),
                            eval_mem: ev.units.mem,
                            decl_mem: info.declared.mem,
                            eval_steps: ev.units.steps,
                            decl_steps: info.declared.steps,
                        });
                    } else if ev.units.mem == info.declared.mem
                        && ev.units.steps == info.declared.steps
                    {
                        stats.budget_exact += 1;
                    } else {
                        stats.budget_under += 1;
                    }
                }
            }

            if on_chain_valid {
                if any_script_fail {
                    stats.valid_script_fail = 1;
                    let msg = first_fail_msg.unwrap_or_else(|| "script failed".to_string());
                    let cause = format!("script_fail: {}", normalize_cause(&msg));
                    *stats.failures_by_cause.entry(cause).or_default() += 1;
                    TxClassification {
                        stats,
                        mismatch: Some(make_mismatch("valid_script_fail", Some(msg), over_diffs)),
                    }
                } else if !over_diffs.is_empty() {
                    stats.valid_over_budget = 1;
                    *stats
                        .failures_by_cause
                        .entry("over_budget".to_string())
                        .or_default() += 1;
                    TxClassification {
                        stats,
                        mismatch: Some(make_mismatch(
                            "valid_over_budget",
                            Some(format!(
                                "{} redeemer(s) over declared budget",
                                over_diffs.len()
                            )),
                            over_diffs,
                        )),
                    }
                } else {
                    stats.valid_ok = 1;
                    TxClassification {
                        stats,
                        mismatch: None,
                    }
                }
            } else if any_script_fail || !over_diffs.is_empty() {
                stats.invalid_rejected = 1;
                let mismatch = if !over_diffs.is_empty() {
                    let detail = if any_script_fail {
                        format!(
                            "{} redeemer(s) over declared budget (script also failed: {})",
                            over_diffs.len(),
                            first_fail_msg.unwrap_or_else(|| "script failed".to_string())
                        )
                    } else {
                        format!("{} redeemer(s) over declared budget", over_diffs.len())
                    };
                    Some(make_mismatch(
                        "invalid_over_budget",
                        Some(detail),
                        over_diffs,
                    ))
                } else {
                    None
                };
                TxClassification { stats, mismatch }
            } else {
                stats.invalid_accepted = 1;
                *stats
                    .failures_by_cause
                    .entry("invalid_accepted".to_string())
                    .or_default() += 1;
                TxClassification {
                    stats,
                    mismatch: Some(make_mismatch(
                        "invalid_accepted",
                        Some("invalid on-chain tx succeeded within budget".to_string()),
                        Vec::new(),
                    )),
                }
            }
        }
    }
}

pub fn evaluate_batch(
    jobs: Vec<ScriptTxJob>,
    epoch: u64,
    protocol_major: u64,
    pparams: &MultiEraProtocolParameters,
    slot_config: &SlotConfig,
) -> Vec<TxClassification> {
    jobs.into_par_iter()
        .map(|job| {
            let tx_hash_hex = hex::encode(job.tx_hash);
            let missing_strs: Vec<String> = job
                .missing_refs
                .iter()
                .map(|r| format!("{}#{}", hex::encode(r.0), r.1))
                .collect();

            if !missing_strs.is_empty() {
                let infos = MultiEraTx::decode(&job.cbor)
                    .map(|tx| redeemer_infos(&tx, &job.resolved_utxos))
                    .unwrap_or_default();
                return classify_and_record(
                    epoch,
                    protocol_major,
                    tx_hash_hex,
                    job.is_valid,
                    &infos,
                    EvalOutcome::Err("missing parent UTxO".to_string()),
                    missing_strs,
                );
            }

            let caught = catch_unwind(AssertUnwindSafe(|| {
                let tx = MultiEraTx::decode(&job.cbor).map_err(|e| format!("decode tx: {e}"))?;
                let infos = redeemer_infos(&tx, &job.resolved_utxos);
                let eval_res = eval_tx_last_wins(&tx, pparams, &job.resolved_utxos, slot_config)
                    .map(|results| {
                        results
                            .into_iter()
                            .map(|r| RedeemerEval {
                                tag: format!("{:?}", r.tag),
                                index: r.index,
                                units: r.units,
                                success: r.success,
                                failure_message: r.failure_message,
                            })
                            .collect()
                    })
                    .map_err(|e| e.to_string());
                Ok::<_, String>((infos, eval_res))
            }));

            let (infos, outcome) = match caught {
                Ok(Ok((infos, Ok(evals)))) => (infos, EvalOutcome::Ok(evals)),
                Ok(Ok((infos, Err(err)))) => (infos, EvalOutcome::Err(err)),
                Ok(Err(err)) => (Vec::new(), EvalOutcome::Err(err)),
                Err(payload) => (Vec::new(), EvalOutcome::Panic(panic_message(payload))),
            };

            classify_and_record(
                epoch,
                protocol_major,
                tx_hash_hex,
                job.is_valid,
                &infos,
                outcome,
                Vec::new(),
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(tag: &str, index: u32, mem: u64, steps: u64) -> RedeemerInfo {
        RedeemerInfo {
            tag: tag.to_string(),
            index,
            language: "PlutusV2".to_string(),
            declared: ExUnits { mem, steps },
        }
    }

    fn eval(tag: &str, index: u32, mem: u64, steps: u64, success: bool) -> RedeemerEval {
        RedeemerEval {
            tag: tag.to_string(),
            index,
            units: ExUnits { mem, steps },
            success,
            failure_message: (!success).then(|| "explicit error".to_string()),
        }
    }

    #[test]
    fn verdict_and_one_sided_budget_comparison() {
        let r = [info("Spend", 0, 100, 1000)];

        let exact = classify_and_record(
            520,
            9,
            "t1".into(),
            true,
            &r,
            EvalOutcome::Ok(vec![eval("Spend", 0, 100, 1000, true)]),
            vec![],
        );
        assert_eq!(exact.stats.valid_ok, 1);
        assert_eq!(exact.stats.budget_exact, 1);
        assert!(exact.mismatch.is_none());

        let under = classify_and_record(
            520,
            9,
            "t2".into(),
            true,
            &r,
            EvalOutcome::Ok(vec![eval("Spend", 0, 80, 999, true)]),
            vec![],
        );
        assert_eq!(under.stats.valid_ok, 1);
        assert_eq!(under.stats.budget_under, 1);
        assert!(under.mismatch.is_none());

        let over_mem = classify_and_record(
            520,
            9,
            "t3".into(),
            true,
            &r,
            EvalOutcome::Ok(vec![eval("Spend", 0, 101, 900, true)]),
            vec![],
        );
        assert_eq!(over_mem.stats.valid_over_budget, 1);
        assert_eq!(over_mem.stats.budget_over, 1);
        assert_eq!(over_mem.mismatch.unwrap().kind, "valid_over_budget");

        let over_steps = classify_and_record(
            520,
            9,
            "t4".into(),
            true,
            &r,
            EvalOutcome::Ok(vec![eval("Spend", 0, 100, 1001, true)]),
            vec![],
        );
        assert_eq!(over_steps.stats.valid_over_budget, 1);
        assert_eq!(over_steps.mismatch.unwrap().kind, "valid_over_budget");

        let script_fail = classify_and_record(
            520,
            9,
            "t5".into(),
            true,
            &r,
            EvalOutcome::Ok(vec![eval("Spend", 0, 50, 500, false)]),
            vec![],
        );
        assert_eq!(script_fail.stats.valid_script_fail, 1);
        assert_eq!(script_fail.mismatch.unwrap().kind, "valid_script_fail");

        let eval_err = classify_and_record(
            520,
            9,
            "t6".into(),
            true,
            &r,
            EvalOutcome::Err("bad script".into()),
            vec![],
        );
        assert_eq!(eval_err.stats.valid_eval_err, 1);
        assert_eq!(eval_err.mismatch.unwrap().kind, "valid_eval_err");

        let panic_valid = classify_and_record(
            520,
            9,
            "t7".into(),
            true,
            &r,
            EvalOutcome::Panic("boom".into()),
            vec![],
        );
        assert_eq!(panic_valid.stats.panics, 1);
        assert_eq!(panic_valid.mismatch.unwrap().kind, "panic");

        let inv_fail = classify_and_record(
            600,
            10,
            "t8".into(),
            false,
            &r,
            EvalOutcome::Ok(vec![eval("Spend", 0, 50, 500, false)]),
            vec![],
        );
        assert_eq!(inv_fail.stats.invalid_rejected, 1);
        assert!(inv_fail.mismatch.is_none());

        let inv_err = classify_and_record(
            600,
            10,
            "t9".into(),
            false,
            &r,
            EvalOutcome::Err("err".into()),
            vec![],
        );
        assert_eq!(inv_err.stats.invalid_rejected, 1);
        assert!(inv_err.mismatch.is_none());

        let inv_over = classify_and_record(
            600,
            10,
            "t10".into(),
            false,
            &r,
            EvalOutcome::Ok(vec![eval("Spend", 0, 101, 500, true)]),
            vec![],
        );
        assert_eq!(inv_over.stats.invalid_rejected, 1);
        assert_eq!(inv_over.stats.budget_over, 1);
        let inv_over_m = inv_over
            .mismatch
            .expect("every over-budget tx must have a JSONL record");
        assert_eq!(inv_over_m.kind, "invalid_over_budget");
        assert!(!inv_over_m.on_chain_valid);
        assert_eq!(inv_over_m.over_budget_redeemers.len(), 1);
        assert_eq!(inv_over_m.over_budget_redeemers[0].eval_mem, 101);
        assert_eq!(inv_over_m.over_budget_redeemers[0].decl_mem, 100);

        let inv_over_steps = classify_and_record(
            600,
            10,
            "t10b".into(),
            false,
            &r,
            EvalOutcome::Ok(vec![eval("Spend", 0, 100, 1001, true)]),
            vec![],
        );
        assert_eq!(inv_over_steps.stats.invalid_rejected, 1);
        assert_eq!(inv_over_steps.stats.budget_over, 1);
        let inv_over_steps_m = inv_over_steps
            .mismatch
            .expect("invalid steps overrun must have a JSONL record");
        assert_eq!(inv_over_steps_m.kind, "invalid_over_budget");
        assert!(!inv_over_steps_m.on_chain_valid);
        assert_eq!(inv_over_steps_m.over_budget_redeemers.len(), 1);
        assert_eq!(inv_over_steps_m.over_budget_redeemers[0].eval_steps, 1001);
        assert_eq!(inv_over_steps_m.over_budget_redeemers[0].decl_steps, 1000);

        let inv_fail_and_over = classify_and_record(
            600,
            10,
            "t10c".into(),
            false,
            &r,
            EvalOutcome::Ok(vec![eval("Spend", 0, 101, 1001, false)]),
            vec![],
        );
        assert_eq!(inv_fail_and_over.stats.invalid_rejected, 1);
        assert_eq!(inv_fail_and_over.stats.budget_over, 1);
        let inv_fail_and_over_m = inv_fail_and_over
            .mismatch
            .expect("invalid script failure with overrun must have a JSONL record");
        assert_eq!(inv_fail_and_over_m.kind, "invalid_over_budget");
        assert!(!inv_fail_and_over_m.on_chain_valid);
        assert_eq!(inv_fail_and_over_m.over_budget_redeemers.len(), 1);
        assert!(
            inv_fail_and_over_m
                .detail
                .as_deref()
                .is_some_and(|d| d.contains("script also failed"))
        );

        let inv_accepted = classify_and_record(
            600,
            10,
            "t11".into(),
            false,
            &r,
            EvalOutcome::Ok(vec![eval("Spend", 0, 100, 1000, true)]),
            vec![],
        );
        assert_eq!(inv_accepted.stats.invalid_accepted, 1);
        assert_eq!(inv_accepted.mismatch.unwrap().kind, "invalid_accepted");

        let inv_panic = classify_and_record(
            600,
            10,
            "t12".into(),
            false,
            &r,
            EvalOutcome::Panic("boom".into()),
            vec![],
        );
        assert_eq!(inv_panic.stats.panics, 1);
        assert_eq!(inv_panic.mismatch.unwrap().kind, "panic");

        let missing = classify_and_record(
            600,
            10,
            "t13".into(),
            true,
            &r,
            EvalOutcome::Err("unused".into()),
            vec!["abc#0".into()],
        );
        assert_eq!(missing.stats.missing_utxo_txs, 1);
        assert_eq!(missing.stats.missing_utxo_refs, 1);
        assert_eq!(missing.mismatch.unwrap().kind, "missing_utxo");
    }

    #[test]
    fn normalize_cause_collapses_hex_runs() {
        let s = "missing datum 0123456789abcdef0123456789abcdef\nsecond line";
        assert_eq!(normalize_cause(s), "missing datum <hex>");
    }

    #[test]
    fn duplicate_redeemer_keys_match_positionally() {
        let r = [info("Mint", 0, 500, 5000), info("Mint", 0, 100, 1000)];

        let ok = classify_and_record(
            509,
            9,
            "dup-ok".into(),
            true,
            &r,
            EvalOutcome::Ok(vec![
                eval("Mint", 0, 400, 4000, true),
                eval("Mint", 0, 100, 1000, true),
            ]),
            vec![],
        );
        assert_eq!(ok.stats.valid_ok, 1);
        assert_eq!(ok.stats.valid_over_budget, 0);
        assert_eq!(ok.stats.budget_under, 1);
        assert_eq!(ok.stats.budget_exact, 1);
        assert_eq!(ok.stats.budget_over, 0);
        assert!(ok.mismatch.is_none());

        let over = classify_and_record(
            509,
            9,
            "dup-over".into(),
            true,
            &r,
            EvalOutcome::Ok(vec![
                eval("Mint", 0, 501, 4000, true),
                eval("Mint", 0, 100, 1000, true),
            ]),
            vec![],
        );
        assert_eq!(over.stats.valid_over_budget, 1);
        assert_eq!(over.stats.budget_over, 1);
        assert_eq!(over.stats.budget_exact, 1);
        let mismatch = over.mismatch.expect("expected valid_over_budget mismatch");
        assert_eq!(mismatch.kind, "valid_over_budget");
        assert_eq!(mismatch.over_budget_redeemers.len(), 1);
        assert_eq!(mismatch.over_budget_redeemers[0].decl_mem, 500);
        assert_eq!(mismatch.over_budget_redeemers[0].eval_mem, 501);
    }

    #[test]
    fn duplicate_redeemer_keys_fallback_to_fifo_queue() {
        let r = [
            info("Mint", 0, 500, 5000),
            info("Spend", 0, 200, 2000),
            info("Mint", 0, 100, 1000),
        ];

        let res = classify_and_record(
            509,
            9,
            "dup-fifo".into(),
            true,
            &r,
            EvalOutcome::Ok(vec![
                eval("Spend", 0, 200, 2000, true),
                eval("Mint", 0, 400, 4000, true),
                eval("Mint", 0, 100, 1000, true),
            ]),
            vec![],
        );
        assert_eq!(res.stats.valid_ok, 1);
        assert_eq!(res.stats.valid_over_budget, 0);
        assert_eq!(res.stats.budget_exact, 2);
        assert_eq!(res.stats.budget_under, 1);
        assert_eq!(res.stats.budget_over, 0);
        assert!(res.mismatch.is_none());
    }

    const EMPTY_CONWAY_TX_CBOR: [u8; 11] = [
        0x84, // tx
        0xa3, 0x00, 0x80, 0x01, 0x80, 0x02, 0x00, // body: inputs, outputs, fee
        0xa0, // empty witness set
        0xf5, 0xf6, // valid, no aux
    ];

    fn empty_conway_tx() -> pallas_primitives::conway::Tx<'static> {
        minicbor::decode(&EMPTY_CONWAY_TX_CBOR).unwrap()
    }

    #[test]
    fn redeemer_infos_classifies_conway_reg_certificate() {
        use pallas_codec::utils::{Bytes, KeepRaw, NonEmptySet};
        use pallas_primitives::conway::{
            BigInt, Certificate, PlutusData, PlutusScript, Redeemer, RedeemerTag, Redeemers,
            StakeCredential, WitnessSet,
        };
        use pallas_traverse::ComputeHash;

        let script = PlutusScript::<3>(Bytes::from(vec![0x01, 0x00, 0x00]));
        let script_hash = script.compute_hash();

        let mut tx = empty_conway_tx();
        let mut body = (*tx.transaction_body).clone();
        body.certificates = NonEmptySet::from_vec(vec![Certificate::Reg(
            StakeCredential::ScriptHash(script_hash),
            2_000_000,
        )]);
        let body_bytes = minicbor::to_vec(&body).unwrap();
        tx.transaction_body = minicbor::decode(&body_bytes).unwrap();

        let redeemer = Redeemer {
            tag: RedeemerTag::Cert,
            index: 0,
            data: PlutusData::BigInt(BigInt::Int(0_i64.into())),
            ex_units: ExUnits { mem: 10, steps: 20 },
        };
        let ws = WitnessSet {
            vkeywitness: None,
            native_script: None,
            bootstrap_witness: None,
            plutus_v1_script: None,
            plutus_data: None,
            redeemer: Some(KeepRaw::from(Redeemers::List(vec![redeemer]))),
            plutus_v2_script: None,
            plutus_v3_script: NonEmptySet::from_vec(vec![script]),
        };
        let ws_bytes = minicbor::to_vec(&ws).unwrap();
        tx.transaction_witness_set = minicbor::decode(&ws_bytes).unwrap();

        let tx_cbor = minicbor::to_vec(&tx).unwrap();
        let multi_tx = MultiEraTx::decode(&tx_cbor).unwrap();
        let infos = redeemer_infos(&multi_tx, &UtxoMap::new());
        assert_eq!(infos.len(), 1);
        assert_eq!(infos[0].tag, "Cert");
        assert_eq!(infos[0].index, 0);
        assert_eq!(infos[0].language, "PlutusV3");
    }

    #[test]
    fn redeemer_infos_handles_legacy_zero_quantity_native_asset() {
        use std::collections::BTreeMap;

        use pallas_codec::utils::{Bytes, KeepRaw, NonEmptySet, Set};
        use pallas_primitives::{
            alonzo,
            conway::{
                BigInt, PlutusData, PlutusScript, Redeemer, RedeemerTag, Redeemers,
                TransactionInput, TransactionOutput, WitnessSet,
            },
        };
        use pallas_traverse::{ComputeHash, Era, OriginalHash};
        use pallas_validate::utils::EraCbor;

        let script = PlutusScript::<2>(Bytes::from(vec![0x01, 0x00, 0x00]));
        let script_hash = script.compute_hash();

        let datum = PlutusData::BigInt(BigInt::Int(0_i64.into()));
        let datum_bytes = minicbor::to_vec(&datum).unwrap();
        let datum_raw: KeepRaw<'_, PlutusData> = minicbor::decode(&datum_bytes).unwrap();
        let datum_hash = datum_raw.original_hash();

        let spent_in = TransactionInput {
            transaction_id: Hash::new([0x42; 32]),
            index: 0,
        };

        let mut tx = empty_conway_tx();
        let mut body = (*tx.transaction_body).clone();
        body.inputs = Set::from(vec![spent_in.clone()]);
        let body_bytes = minicbor::to_vec(&body).unwrap();
        tx.transaction_body = minicbor::decode(&body_bytes).unwrap();

        let redeemer = Redeemer {
            tag: RedeemerTag::Spend,
            index: 0,
            data: PlutusData::BigInt(BigInt::Int(0_i64.into())),
            ex_units: ExUnits { mem: 10, steps: 20 },
        };
        let ws = WitnessSet {
            vkeywitness: None,
            native_script: None,
            bootstrap_witness: None,
            plutus_v1_script: None,
            plutus_data: NonEmptySet::from_vec(vec![datum_raw]).map(KeepRaw::from),
            redeemer: Some(KeepRaw::from(Redeemers::List(vec![redeemer]))),
            plutus_v2_script: NonEmptySet::from_vec(vec![script]),
            plutus_v3_script: None,
        };
        let ws_bytes = minicbor::to_vec(&ws).unwrap();
        tx.transaction_witness_set = minicbor::decode(&ws_bytes).unwrap();

        let mut addr = vec![0x71];
        addr.extend_from_slice(script_hash.as_ref());
        let assets = BTreeMap::from([(Bytes::from(b"ZERO".to_vec()), 0u64)]);
        let multiasset = BTreeMap::from([(Hash::new([0xaa; 28]), assets)]);
        let legacy_out = TransactionOutput::Legacy(KeepRaw::from(alonzo::TransactionOutput {
            address: Bytes::from(addr),
            amount: alonzo::Value::Multiasset(2_000_000, multiasset),
            datum_hash: Some(datum_hash),
        }));
        let out_cbor = minicbor::to_vec(&legacy_out).unwrap();
        let mut utxos = UtxoMap::new();
        utxos.insert(
            TxoRef(spent_in.transaction_id, spent_in.index as u32),
            EraCbor(Era::Alonzo, out_cbor),
        );

        let tx_cbor = minicbor::to_vec(&tx).unwrap();
        let multi_tx = MultiEraTx::decode(&tx_cbor).unwrap();
        let infos = redeemer_infos(&multi_tx, &utxos);
        assert_eq!(infos.len(), 1);
        assert_eq!(infos[0].tag, "Spend");
        assert_eq!(infos[0].index, 0);
        assert_eq!(infos[0].language, "PlutusV2");
    }

    #[test]
    fn redeemer_infos_deduplicates_list_and_map_last_wins() {
        use pallas_codec::utils::KeepRaw;
        use pallas_primitives::conway::{BigInt, PlutusData, Redeemer, RedeemerTag, Redeemers};

        let make_list_tx = |redeemers: Vec<Redeemer>| {
            let mut tx = empty_conway_tx();
            let mut ws = (*tx.transaction_witness_set).clone();
            ws.redeemer = Some(KeepRaw::from(Redeemers::List(redeemers)));
            let ws_bytes = minicbor::to_vec(&ws).unwrap();
            tx.transaction_witness_set = minicbor::decode(&ws_bytes).unwrap();
            minicbor::to_vec(&tx).unwrap()
        };

        let d0 = PlutusData::BigInt(BigInt::Int(0_i64.into()));

        // Smaller then larger budget.
        let grow_cbor = make_list_tx(vec![
            Redeemer {
                tag: RedeemerTag::Mint,
                index: 0,
                data: d0.clone(),
                ex_units: ExUnits { mem: 10, steps: 20 },
            },
            Redeemer {
                tag: RedeemerTag::Mint,
                index: 0,
                data: d0.clone(),
                ex_units: ExUnits {
                    mem: 100,
                    steps: 200,
                },
            },
        ]);
        let grow_infos = redeemer_infos(&MultiEraTx::decode(&grow_cbor).unwrap(), &UtxoMap::new());
        assert_eq!(grow_infos.len(), 1);
        assert_eq!(grow_infos[0].tag, "Mint");
        assert_eq!(grow_infos[0].index, 0);
        assert_eq!(
            grow_infos[0].declared,
            ExUnits {
                mem: 100,
                steps: 200
            }
        );

        // Larger then smaller budget, with interleaved distinct key preserving order.
        let shrink_cbor = make_list_tx(vec![
            Redeemer {
                tag: RedeemerTag::Mint,
                index: 0,
                data: d0.clone(),
                ex_units: ExUnits {
                    mem: 500,
                    steps: 900,
                },
            },
            Redeemer {
                tag: RedeemerTag::Cert,
                index: 0,
                data: d0.clone(),
                ex_units: ExUnits { mem: 30, steps: 40 },
            },
            Redeemer {
                tag: RedeemerTag::Mint,
                index: 0,
                data: d0.clone(),
                ex_units: ExUnits { mem: 50, steps: 90 },
            },
        ]);
        let shrink_infos =
            redeemer_infos(&MultiEraTx::decode(&shrink_cbor).unwrap(), &UtxoMap::new());
        assert_eq!(shrink_infos.len(), 2);
        assert_eq!(shrink_infos[0].tag, "Mint");
        assert_eq!(shrink_infos[0].index, 0);
        assert_eq!(shrink_infos[0].declared, ExUnits { mem: 50, steps: 90 });
        assert_eq!(shrink_infos[1].tag, "Cert");
        assert_eq!(shrink_infos[1].index, 0);
        assert_eq!(shrink_infos[1].declared, ExUnits { mem: 30, steps: 40 });

        // Raw CBOR map with duplicate keys.
        for (first_units, second_units) in [
            (
                ExUnits { mem: 10, steps: 20 },
                ExUnits {
                    mem: 100,
                    steps: 200,
                },
            ),
            (
                ExUnits {
                    mem: 500,
                    steps: 900,
                },
                ExUnits { mem: 50, steps: 90 },
            ),
        ] {
            let mut map_bytes = Vec::new();
            let mut enc = minicbor::Encoder::new(&mut map_bytes);
            enc.map(2).unwrap();
            for units in [first_units, second_units] {
                enc.array(2).unwrap();
                enc.encode(RedeemerTag::Mint).unwrap();
                enc.u32(0).unwrap();
                enc.array(2).unwrap();
                enc.encode(&d0).unwrap();
                enc.encode(units).unwrap();
            }
            let mut cbor = vec![0x84, 0xa3, 0x00, 0x80, 0x01, 0x80, 0x02, 0x00, 0xa1, 0x05];
            cbor.extend_from_slice(&map_bytes);
            cbor.extend_from_slice(&[0xf5, 0xf6]);
            let infos = redeemer_infos(&MultiEraTx::decode(&cbor).unwrap(), &UtxoMap::new());
            assert_eq!(infos.len(), 1);
            assert_eq!(infos[0].tag, "Mint");
            assert_eq!(infos[0].index, 0);
            assert_eq!(infos[0].declared, second_units);
        }
    }
}
