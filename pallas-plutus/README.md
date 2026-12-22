# Pallas Plutus

`pallas-plutus` evaluates Plutus scripts (Untyped Plutus Core) for Cardano. It is an independent
implementation, written from the Plutus Core specification and checked against the official
conformance suite. Pallas used the `amaru-uplc` crate before. That crate follows the needs of the
Amaru node: a nightly Rust toolchain and the node's own kernel crates. A general-purpose library on
stable Rust has to avoid both, so this crate depends only on Pallas crates and on established
cryptographic libraries.

**Experimental.** Its public API may change in any release, like `pallas-network2`.

## Overview

- `uplc` — Untyped Plutus Core syntax (`Program`, `Term`, `Constant`, `Type`, `DefaultFunction`)
  together with `Language` and `ProtocolVersion`.
- `ledger` — script context construction (`script_context`), `PlutusData` encoding
  (`to_plutus_data`), `Data` helpers (`data`), and ledger error types (`Error`). `pallas-plutus`
  stays experimental while `pallas-validate` retains its own v1 modules unchanged for API
  compatibility.

## Limits and stack safety

Decoding, scope checking, CEK evaluation, discharging, `Data` equality and canonical CBOR
serialisation, and dropping of `Term`, `Type`, `Constant`, `Data`, `CekValue`, and `Env` are
iterative and use heap-backed stacks rather than native call-stack recursion per nesting level.
Deeply nested terms and constants are tested on a 2 MiB thread stack.

Ledger script decoding (`uplc::flat::decode_script` and `uplc::flat::decode_program`) enforces:

- **Maximum Plutus `Data` nesting:** `pallas_codec::tree::MAX_DECODE_DEPTH` (`16,384` enclosing
  nodes; up to `16,383` nested container levels are accepted, and deeper payloads return
  `DecodeError::TooDeep`).
- **Maximum constant type header size:** `MAX_TYPE_HEADER_SIZE` (`32` 4-bit tags per header).
- **Maximum `constr` field count:** `MAX_CONSTR_FIELDS` (`1,024` fields per `constr` term).
- **Maximum `Data` CBOR byte-string / chunk / bignum length:** `64` bytes.

Evaluation in restricting budget mode charges machine step costs in batches of
`uplc::machine::DEFAULT_SLIPPAGE` (`200`) steps.

## Contributor sources

See [`SOURCES.md`](SOURCES.md) for the specification, CIPs, and reference files that contributions to
this crate may consult.
