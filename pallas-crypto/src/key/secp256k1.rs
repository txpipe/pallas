//! Secp256k1 ECDSA and BIP-340 Schnorr signature verification.
//!
//! Implements the acceptance rules of CIP-49 on top of `libsecp256k1`:
//!
//! - [`verify_ecdsa`] expects a 33-byte compressed public key, a 32-byte
//!   message digest and a 64-byte compact `(r || s)` signature, and rejects
//!   high-`s` signatures (`Ok(false)`).
//! - [`verify_schnorr`] follows BIP-340 with a 32-byte x-only public key, an
//!   arbitrary-length message and a 64-byte signature.
//!
//! Malformed inputs return [`Err`]; well-formed inputs whose signature fails
//! cryptographic verification return `Ok(false)`.

use secp256k1::{Message, PublicKey, XOnlyPublicKey, ecdsa, schnorr};
use thiserror::Error;

/// Error returned when an input to [`verify_ecdsa`] or [`verify_schnorr`] is
/// malformed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum Error {
    /// Public key has an unexpected length or is not a valid curve point.
    #[error("invalid public key")]
    InvalidPublicKey,
    /// ECDSA message hash is not 32 bytes.
    #[error("invalid message hash")]
    InvalidMessageHash,
    /// Signature has an unexpected length or (for ECDSA) out-of-range scalars.
    #[error("invalid signature")]
    InvalidSignature,
}

/// Verify an ECDSA signature over the secp256k1 curve following CIP-49.
///
/// Expects a 33-byte compressed `public_key` (`0x02`/`0x03` prefix plus
/// big-endian `x`), a 32-byte `message_hash`, and a 64-byte compact
/// `signature` (`r || s`, each in `[0, n - 1]`). Returns `Err` if any input is
/// malformed, `Ok(false)` if the signature does not verify or has a high `s`
/// value, and `Ok(true)` if verification succeeds.
pub fn verify_ecdsa(
    public_key: &[u8],
    message_hash: &[u8],
    signature: &[u8],
) -> Result<bool, Error> {
    let pk_bytes: [u8; 33] = public_key.try_into().map_err(|_| Error::InvalidPublicKey)?;
    let pk =
        PublicKey::from_byte_array_compressed(pk_bytes).map_err(|_| Error::InvalidPublicKey)?;

    let sig = ecdsa::Signature::from_compact(signature).map_err(|_| Error::InvalidSignature)?;

    let msg_bytes: [u8; 32] = message_hash
        .try_into()
        .map_err(|_| Error::InvalidMessageHash)?;
    let msg = Message::from_digest(msg_bytes);

    Ok(pk.verify(msg, &sig).is_ok())
}

/// Verify a BIP-340 Schnorr signature over the secp256k1 curve following CIP-49.
///
/// Expects a 32-byte x-only `public_key`, a `message` of any length, and a
/// 64-byte `signature`. Returns `Err` if `public_key` is not a valid 32-byte
/// x-only curve point or `signature` is not 64 bytes, `Ok(false)` if
/// verification fails, and `Ok(true)` if verification succeeds.
pub fn verify_schnorr(public_key: &[u8], message: &[u8], signature: &[u8]) -> Result<bool, Error> {
    let pk_bytes: [u8; 32] = public_key.try_into().map_err(|_| Error::InvalidPublicKey)?;
    let pk = XOnlyPublicKey::from_byte_array(pk_bytes).map_err(|_| Error::InvalidPublicKey)?;

    let sig_bytes: [u8; 64] = signature.try_into().map_err(|_| Error::InvalidSignature)?;
    let sig = schnorr::Signature::from_byte_array(sig_bytes);

    Ok(pk.verify(message, &sig).is_ok())
}
