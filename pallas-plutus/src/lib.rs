//! `pallas-plutus` evaluates Plutus scripts (Untyped Plutus Core) for Cardano. It is an independent
//! implementation, written from the Plutus Core specification and checked against the official
//! conformance suite. Pallas used the `amaru-uplc` crate before. That crate follows the needs of the
//! Amaru node: a nightly Rust toolchain and the node's own kernel crates. A general-purpose library on
//! stable Rust has to avoid both, so this crate depends only on Pallas crates and on established
//! cryptographic libraries.
//!
//! **Experimental.** Its public API may change in any release, like `pallas-network2`.
//!
//! # Overview
//!
//! - [`uplc`] — Untyped Plutus Core syntax (`Program`, `Term`, `Constant`, `Type`,
//!   `DefaultFunction`), ledger [`uplc::Language`], [`uplc::ProtocolVersion`], flat/script
//!   deserialisation in [`uplc::flat`], [`uplc::cost`] (costing functions, value size
//!   measures, `BuiltinCosts`, and `CostModel`), and the CEK evaluator in [`uplc::machine`].
//! - [`ledger`] — script context construction (`TxInfo`, `ScriptContext`, `DataLookupTable`),
//!   `ToPlutusData` encoding, and `Data` helpers. `pallas-plutus` remains experimental while
//!   `pallas-validate` retains its own v1 modules unchanged.

/// Script context construction and `PlutusData` encoding for Cardano transactions.
pub mod ledger;

/// Untyped Plutus Core syntax, constant universe, and built-in functions.
pub mod uplc;
