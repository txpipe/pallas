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
| `fixtures/conway4_spend_0` | 16.428 µs [16.236, 16.640] | 11.969 µs [11.925, 12.024] | 9.226 µs [9.188, 9.265] | −22.9% | **0.56×** |
| `fixtures/conway5_spend_0` | 14.675 µs [14.614, 14.742] | 12.336 µs [12.037, 12.678] | 9.239 µs [9.200, 9.276] | −25.1% | **0.63×** |
| `fixtures/all` | 31.015 µs [30.721, 31.341] | 24.674 µs [24.307, 25.135] | 18.582 µs [18.521, 18.641] | −24.7% | **0.60×** |
| `conformance/decode_and_eval` | — | 71.713 ms [62.661, 83.086] | 57.042 ms [56.809, 57.254] | −20.5% | — |

The combined fixture median ratio is **0.60×**, well within the 1.5× target.

### Post-Adoption `eval_tx` Comparison

Measured on the same machine, toolchain, and Conway fixtures after switching
`pallas-validate`'s `phase2` evaluator to `pallas-plutus` (with
`CostModel::from_ledger` populated from protocol parameters and `PlutusData`
converted directly to `pallas_plutus::uplc::Data` on every `eval_tx` call):

| Benchmark | Baseline (`eval_tx` on `main`) | Post-adoption `eval_tx` | Ratio vs Baseline |
| --- | --- | --- | --- |
| `conway4_spend_0` | 16.428 µs [16.236, 16.640] | 23.118 µs [22.770, 23.551] | **1.41×** |
| `conway5_spend_0` | 14.675 µs [14.614, 14.742] | 22.166 µs [21.771, 22.626] | **1.51×** |
| `all` | 31.015 µs [30.721, 31.341] | 46.747 µs [46.361, 47.146] | **1.51×** |

Standalone `pallas-plutus` (`cargo bench -p pallas-plutus --bench eval`) on the
same tree measures `9.442 µs` [9.312, 9.627] (`conway4_spend_0`), `9.287 µs`
[9.204, 9.390] (`conway5_spend_0`), and `18.709 µs` [18.559, 18.894] (`all`,
**0.60×** vs baseline). Unlike the `main` baseline—which evaluated with library
defaults and ignored protocol parameter cost models—post-adoption `eval_tx`
loads `CostModel::from_ledger` from `pparams` (~1.4 µs after precomputing
positional layouts) and builds/drops `pallas_plutus::uplc::Data` from the
intermediate `PlutusData` script context on every call.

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
- **Static singletons (`uplc/mod.rs`, `uplc/machine/`, `uplc/flat.rs`, `uplc/data.rs`):** Cached
  shared `LazyLock` `Arc` singletons for `Constant::Unit`, `Constant::Bool`, primitive `Type`
  variants, `Pair(Data, Data)`, small `Data` integers `0..=6`, and empty `Data` byte strings.
- **Flat decoder fast paths (`uplc/flat.rs`):** Pre-allocated the term decoder frame stack, read
  type headers into a 32-byte stack buffer (spilling to `Vec` only if exceeded), fast-pathed
  single-tag primitive types, and decoded version components and integers up to 126 bits directly
  into `u64`/`u128` without allocating temporary `Vec<u8>` or `UBig` buffers.
- **Positional ledger cost-model layout (`uplc/cost/mod.rs`, `uplc/cost/builtins.rs`):** Precomputed
  `LazyLock` index tables mapping `(Language, CostModelVariant)` ledger parameter positions directly
  into `MachineCosts` and `BuiltinCosts`, eliminating per-call key formatting and `HashMap`
  construction in `CostModel::from_ledger`.
- **Direct `PlutusData` conversion (`uplc/data.rs`, `uplc/list.rs`):** Built `ConstantList`
  tail-to-head via `into_cons` while iterating `PlutusData` children in reverse, avoiding
  intermediate `Vec<Data>` / `Vec<(Data, Data)>` allocations per container node.

## Reproducing

```sh
cargo bench -p pallas-plutus --bench eval
```
