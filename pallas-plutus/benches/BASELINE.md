# `pallas-plutus` Evaluation Benchmarks

## Environment

- **Machine:** Apple M4 (`arm64`)
- **OS:** macOS 26.7.3 (25G342)
- **Toolchain:** `rustc 1.98.0 (88d9e12ae 2026-08-18)`, `cargo 1.98.0 (797e8a9bc 2026-08-05)`
- **Benchmark harness:** Criterion 0.8 (`cargo bench -p pallas-plutus --bench eval`)

## Methodology

The baseline times `pallas_validate::phase2::tx::eval_tx` on `main` (`27e23a3d`) against the two
Conway Plutus V3 fixture transactions used by `pallas-validate/tests/conway.rs`:

- `test_data/conway4.tx` (`Spend` index 0, tx hash
  `b41ebebf5234b645f9b0767ac541e1d9ea680b763d9b105554ef3b41acdbd36f`)
- `test_data/conway5.tx` (`Spend` index 0, tx hash
  `3e1ae85c08b610d5d03e67cf90e78980d1d2f54ffc50c21672e24180b450d354`)

`eval_tx` includes transaction UTxO decoding, lookup-table construction, script-context encoding,
and script evaluation. `pallas-plutus/benches/eval.rs` extracts each script, its `ScriptContext`
`Data`, and the ledger `CostModel` once during setup (asserting semantic equality of both script
contexts and exact `ExBudget` parity of `6_218_182` CPU steps and `19_728` memory units with
`eval_tx`), then times `decode_script` + `apply_data` + `eval`.

The `conformance/decode_and_eval` benchmark loads `tests/data/conformance-1.73.0.0.tar.gz` and
`tests/data/default-cost-model-params-1.73.0.0.txt` in setup, then times
`decode_program_unrestricted` + `check_scope` + `eval_counting` across all 992 cases (20 samples).

## Results (Criterion Medians)

All fixture values are reported as `median` `[low, high]`. Ratios compare `pallas-plutus` median
divided by the `eval_tx` baseline median.

| Benchmark | Baseline (`eval_tx` on `main`) | `pallas-plutus` (pre-tuning) | `pallas-plutus` (post-tuning) | Tuning Δ | Ratio vs Baseline |
| --- | --- | --- | --- | --- | --- |
| `fixtures/conway4_spend_0` | 16.428 µs [16.236, 16.640] | 11.969 µs [11.925, 12.024] | 10.181 µs [9.815, 10.570] | −14.9% | **0.62×** |
| `fixtures/conway5_spend_0` | 14.675 µs [14.614, 14.742] | 12.336 µs [12.037, 12.678] | 9.936 µs [9.776, 10.130] | −19.5% | **0.68×** |
| `fixtures/all` | 31.015 µs [30.721, 31.341] | 24.674 µs [24.307, 25.135] | 19.396 µs [19.054, 19.879] | −21.4% | **0.63×** |
| `conformance/decode_and_eval` | — | 71.713 ms [62.661, 83.086] | 57.838 ms [57.579, 58.084] | −19.3% | — |

The combined fixture median ratio is **0.63×**, well within the 1.5× target.

## Tuning Summary

Pre-tuning profiling showed fixture time split roughly evenly between flat decoding (~5.2 µs) and
CEK evaluation (~6.4 µs). Changes stay strictly inside `pallas-plutus/src/`:

- **Borrowed CEK execution (`uplc/machine/mod.rs`):** Introduced `TermRef<'a>` so `run_cek` borrows
  the root program AST directly instead of cloning it into a new `Arc<Term>` and avoids `Arc::clone`
  on borrowed `Apply`, `Force`, `Constr`, and `Case` transitions. Pre-allocated the machine stack
  (`with_capacity(16)`). Updated partial and saturated builtin argument accumulation to mutate or
  unwrap unshared `Vec<CekValue>` storage in place instead of reallocating on every argument.
- **Environment lifecycle (`uplc/machine/env.rs`):** Added `Env::into_cons` to consume the parent
  environment without an extra refcount bump in `apply_value`. Added a fast path in `Env::drop` and
  `CekValue::drop` so unique single-node environments and constants do not allocate a `Vec<DropWork>`.
- **Static singletons (`uplc/mod.rs`, `uplc/machine/`, `uplc/flat.rs`):** Cached shared `LazyLock`
  `Arc` singletons for `Constant::Unit`, `Constant::Bool`, primitive `Type` variants, and
  `Pair(Data, Data)`.
- **Flat decoder fast paths (`uplc/flat.rs`):** Pre-allocated the term decoder frame stack, read
  type headers into a 32-byte stack buffer (spilling to `Vec` only if exceeded), fast-pathed
  single-tag primitive types, and decoded version components and integers up to 126 bits directly
  into `u64`/`u128` without allocating temporary `Vec<u8>` or `UBig` buffers.

## Reproducing

```sh
cargo bench -p pallas-plutus --bench eval
```
