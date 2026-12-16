# Pallas Crypto

Cryptographic primitives required to participate in the Cardano protocol:
Blake2b hashing, Ed25519 signing (regular and BIP32-extended), VRF, KES
forward-secure signatures, and nonce evolution.

## Usage

```rust
use pallas_crypto::hash::Hasher;

let mut h = Hasher::<256>::new();
h.input(b"hello");
let digest = h.finalize();
println!("blake2b-256 = {}", digest);
```

## Overview

- `hash` — `Hash<N>` and `Hasher<N>` over Blake2b, plus one-shot `hash::digest`
  functions (SHA2-256, SHA3-256, Keccak-256, RIPEMD-160). The const generic on
  `Hasher<N>` is in bits, so `Hasher::<224>` and `Hasher::<256>` cover the
  common Cardano digest sizes.
- `key::ed25519` — regular and extended Ed25519 key pairs, signing and
  verification.
- `key::secp256k1` — ECDSA and BIP-340 Schnorr signature verification
  (feature `secp256k1`).
- `kes` — KES (Key Evolving Signature) primitives used by block producers.
- `nonce` — epoch / chain-nonce evolution helpers.
- `memsec` — secure-memory utilities used to wipe key material.

## Status

- [x] Blake2b 256
- [x] Blake2b 224
- [x] Ed25519 asymmetric key pair and EdDSA
- [x] Ed25519 Extended asymmetric key pair
- [ ] BIP32-Ed25519 key derivation
- [ ] BIP39 mnemonics
- [x] VRF
- [x] KES
- [x] SECP256k1
- [x] Nonce calculations

## Further reading

- [`src/kes/README.md`](src/kes/README.md) — KES design notes and
  interoperability considerations.
