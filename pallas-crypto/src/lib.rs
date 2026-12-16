//! Cryptographic primitives required to participate in the Cardano protocol.
//!
//! Blake2b hashing, Ed25519 signing (regular and BIP32-extended), VRF, KES
//! forward-secure signatures, and the nonce evolution used by the Ouroboros
//! leader-selection schedule. Algorithm choices follow the ones made by the
//! Cardano protocol.
//!
//! # Usage
//!
//! ```
//! use pallas_crypto::hash::Hasher;
//!
//! let mut h = Hasher::<256>::new();
//! h.input(b"hello");
//! let digest = h.finalize();
//! println!("blake2b-256 = {}", digest);
//! ```
//!
//! # Overview
//!
//! - [`hash`] — `Hash<N>` and `Hasher<N>` over Blake2b, plus one-shot
//!   [`hash::digest`] functions (SHA2-256, SHA3-256, Keccak-256, RIPEMD-160).
//!   The const generic on `Hasher<N>` is in bits, so `Hasher::<224>` and
//!   `Hasher::<256>` cover the common Cardano digest sizes.
//! - [`key::ed25519`] — regular and extended Ed25519 key pairs, signing and
//!   verification.
//! - `key::secp256k1` — ECDSA and BIP-340 Schnorr signature verification
//!   (feature `secp256k1`).
//! - `kes` — KES (Key Evolving Signature) primitives used by block
//!   producers (feature `kes`).
//! - `bls12_381` — BLS12-381 group and pairing operations (feature `bls12-381`).
//! - [`nonce`] — epoch / chain-nonce evolution helpers.
//! - [`memsec`] — secure-memory utilities used to wipe key material.
//!
//! # Status
//!
//! - [x] Blake2b 256
//! - [x] Blake2b 224
//! - [x] Ed25519 asymmetric key pair and EdDSA
//! - [x] Ed25519 Extended asymmetric key pair
//! - [ ] BIP32-Ed25519 key derivation
//! - [ ] BIP39 mnemonics
//! - [x] VRF
//! - [x] KES
//! - [x] SECP256k1
//! - [x] Nonce calculations
//!
//! # Feature flags
//!
//! - `kes` — pulls in the `kes` module and its KES (Key Evolving
//!   Signature) primitives.
//! - `relaxed` — relax some validation checks; useful when round-tripping
//!   non-canonical historical artifacts.
//! - `secp256k1` — pulls in `key::secp256k1` for ECDSA and BIP-340 Schnorr
//!   signature verification.
//! - `bls12-381` — pulls in the `bls12_381` module and its BLS12-381 curve
//!   and pairing primitives backed by `blst`. On `x86_64`, `blst` detects
//!   host ADX support at compile time unless `RUSTFLAGS="-C target-cpu=x86-64"`
//!   or `bls12-381-portable` is used.
//! - `bls12-381-portable` — enables `bls12-381` with `blst`'s `portable`
//!   feature for binaries portable across `x86_64` CPUs without ADX
//!   (incompatible with `blst/force-adx`).
//!
//! # Usage as part of `pallas`
//!
//! When depending on the umbrella [`pallas`] crate, this crate is re-exported
//! as `pallas::crypto`.
//!
//! [`pallas`]: https://crates.io/crates/pallas

extern crate core;

#[cfg(feature = "bls12-381")]
pub mod bls12_381;
/// Fixed-size byte hashes used throughout Cardano (Blake2b-224, Blake2b-256, …).
pub mod hash;
/// KES (Key Evolving Signature) primitives used by block producers.
pub mod kes;
/// Ed25519 keys and signatures used by wallets, witnesses, and operational certificates.
pub mod key;
/// Secure-memory utilities used to wipe key material.
pub mod memsec;
/// Nonce derivation utilities used by the Ouroboros leader-selection schedule.
pub mod nonce;
