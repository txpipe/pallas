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

## Contributor sources

See [`SOURCES.md`](SOURCES.md) for the specification, CIPs, and reference files that contributions to
this crate may consult.
