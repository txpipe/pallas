//! Cryptographic hash and digital signature built-in functions.
//!
//! Implements `sha2_256`, `sha3_256`, `blake2b_224`, `blake2b_256`, `keccak_256`,
//! `ripemd_160`, `verifyEd25519Signature`, `verifyEcdsaSecp256k1Signature`, and
//! `verifySchnorrSecp256k1Signature` per `PlutusCore.Default.Builtins` and
//! `PlutusCore.Crypto.{Hash,Ed25519,Secp256k1,Utils}` (tag `1.73.0.0`).

use pallas_crypto::hash::{Hasher, digest};
use pallas_crypto::key::{ed25519, secp256k1};

use crate::uplc::cost::SemanticsVariant;
use crate::uplc::cost::size::bytestring_size;
use crate::uplc::{Constant, DefaultFunction};

use super::{BuiltinContext, CekValue, MachineError};

/// Maximum on-chain bytestring length (`maxBoundByteString` in `Universe.Cardano`).
const MAX_BOUND_BYTESTRING: usize = 65_536;

/// Returns `true` for semantics variants that enforce `CByteString` bounds.
const fn ensurable_bytestring(semantics: SemanticsVariant) -> bool {
    matches!(
        semantics,
        SemanticsVariant::D | SemanticsVariant::E | SemanticsVariant::F | SemanticsVariant::G
    )
}

fn unlift_bytestring(val: &CekValue) -> Result<&[u8], MachineError> {
    match val {
        CekValue::Constant(c) => match c.as_ref() {
            Constant::ByteString(bs) => Ok(bs.as_slice()),
            other => Err(MachineError::UnliftingError(format!(
                "expected bytestring, got {:?}",
                other.ty()
            ))),
        },
        _ => Err(MachineError::UnliftingError("not a constant".into())),
    }
}

fn unlift_cbytestring<'a>(
    ctx: &mut BuiltinContext<'_>,
    val: &'a CekValue,
) -> Result<&'a [u8], MachineError> {
    let bs = unlift_bytestring(val)?;
    if ensurable_bytestring(ctx.semantics()) && bs.len() > MAX_BOUND_BYTESTRING {
        ctx.log("ByteString overflow");
        return Err(MachineError::UnliftingError("ByteString overflow".into()));
    }
    Ok(bs)
}

fn fail_crypto(
    ctx: &mut BuiltinContext<'_>,
    builtin: DefaultFunction,
    location: &str,
    reason: &str,
) -> Result<CekValue, MachineError> {
    ctx.log(format!("{location}: {reason}"));
    Err(MachineError::BuiltinFailure {
        builtin,
        message: reason.to_owned(),
    })
}

fn eval_hash<const N: usize>(
    ctx: &mut BuiltinContext<'_>,
    args: Vec<CekValue>,
    fun: DefaultFunction,
    hash_fn: fn(&[u8]) -> [u8; N],
) -> Result<CekValue, MachineError> {
    let [arg] = args.as_slice() else {
        return Err(MachineError::UnliftingError(format!(
            "{fun} expected 1 argument, got {}",
            args.len()
        )));
    };
    let input = unlift_cbytestring(ctx, arg)?;
    let cost = ctx
        .builtin_costs()
        .eval_one(fun, bytestring_size(input))
        .ok_or(MachineError::MissingBuiltinCost(fun))?;
    ctx.spend(cost)?;
    Ok(CekValue::constant(Constant::ByteString(
        hash_fn(input).to_vec(),
    )))
}

pub(super) fn sha2_256(
    ctx: &mut BuiltinContext<'_>,
    args: Vec<CekValue>,
) -> Result<CekValue, MachineError> {
    eval_hash(ctx, args, DefaultFunction::Sha2_256, digest::sha2_256)
}

pub(super) fn sha3_256(
    ctx: &mut BuiltinContext<'_>,
    args: Vec<CekValue>,
) -> Result<CekValue, MachineError> {
    eval_hash(ctx, args, DefaultFunction::Sha3_256, digest::sha3_256)
}

pub(super) fn blake2b_224(
    ctx: &mut BuiltinContext<'_>,
    args: Vec<CekValue>,
) -> Result<CekValue, MachineError> {
    eval_hash(ctx, args, DefaultFunction::Blake2b224, |bs| {
        *Hasher::<224>::hash(bs)
    })
}

pub(super) fn blake2b_256(
    ctx: &mut BuiltinContext<'_>,
    args: Vec<CekValue>,
) -> Result<CekValue, MachineError> {
    eval_hash(ctx, args, DefaultFunction::Blake2b256, |bs| {
        *Hasher::<256>::hash(bs)
    })
}

pub(super) fn keccak_256(
    ctx: &mut BuiltinContext<'_>,
    args: Vec<CekValue>,
) -> Result<CekValue, MachineError> {
    eval_hash(ctx, args, DefaultFunction::Keccak256, digest::keccak_256)
}

pub(super) fn ripemd_160(
    ctx: &mut BuiltinContext<'_>,
    args: Vec<CekValue>,
) -> Result<CekValue, MachineError> {
    eval_hash(ctx, args, DefaultFunction::Ripemd160, digest::ripemd_160)
}

pub(super) fn verify_ed25519_signature(
    ctx: &mut BuiltinContext<'_>,
    args: Vec<CekValue>,
) -> Result<CekValue, MachineError> {
    let fun = DefaultFunction::VerifyEd25519Signature;
    let [pk_val, msg_val, sig_val] = args.as_slice() else {
        return Err(MachineError::UnliftingError(format!(
            "{fun} expected 3 arguments, got {}",
            args.len()
        )));
    };
    let pk = unlift_bytestring(pk_val)?;
    let msg = unlift_cbytestring(ctx, msg_val)?;
    let sig = unlift_bytestring(sig_val)?;
    let cost = ctx
        .builtin_costs()
        .eval_three(
            fun,
            bytestring_size(pk),
            bytestring_size(msg),
            bytestring_size(sig),
        )
        .ok_or(MachineError::MissingBuiltinCost(fun))?;
    ctx.spend(cost)?;

    const LOC: &str = "Ed25519 signature verification";
    let Ok(pk) = ed25519::PublicKey::try_from(pk) else {
        return fail_crypto(ctx, fun, LOC, "Invalid verification key.");
    };
    let Ok(sig) = ed25519::Signature::try_from(sig) else {
        return fail_crypto(ctx, fun, LOC, "Invalid signature.");
    };
    // Matches libsodium / Cardano.Crypto.DSIGN.Ed25519 across all semantics variants.
    Ok(CekValue::constant(Constant::Bool(
        pk.verify_strict(msg, &sig),
    )))
}

pub(super) fn verify_ecdsa_secp256k1_signature(
    ctx: &mut BuiltinContext<'_>,
    args: Vec<CekValue>,
) -> Result<CekValue, MachineError> {
    let fun = DefaultFunction::VerifyEcdsaSecp256k1Signature;
    let [pk_val, msg_val, sig_val] = args.as_slice() else {
        return Err(MachineError::UnliftingError(format!(
            "{fun} expected 3 arguments, got {}",
            args.len()
        )));
    };
    let pk = unlift_bytestring(pk_val)?;
    // ECDSA takes a plain ByteString (not CByteString) in every semantics variant.
    let msg = unlift_bytestring(msg_val)?;
    let sig = unlift_bytestring(sig_val)?;
    let cost = ctx
        .builtin_costs()
        .eval_three(
            fun,
            bytestring_size(pk),
            bytestring_size(msg),
            bytestring_size(sig),
        )
        .ok_or(MachineError::MissingBuiltinCost(fun))?;
    ctx.spend(cost)?;

    const LOC: &str = "ECDSA SECP256k1 signature verification";
    match secp256k1::verify_ecdsa(pk, msg, sig) {
        Ok(valid) => Ok(CekValue::constant(Constant::Bool(valid))),
        Err(secp256k1::Error::InvalidPublicKey) => {
            fail_crypto(ctx, fun, LOC, "Invalid verification key.")
        }
        Err(secp256k1::Error::InvalidSignature) => fail_crypto(ctx, fun, LOC, "Invalid signature."),
        Err(secp256k1::Error::InvalidMessageHash) => {
            fail_crypto(ctx, fun, LOC, "Invalid message hash.")
        }
        Err(other) => fail_crypto(ctx, fun, LOC, &other.to_string()),
    }
}

pub(super) fn verify_schnorr_secp256k1_signature(
    ctx: &mut BuiltinContext<'_>,
    args: Vec<CekValue>,
) -> Result<CekValue, MachineError> {
    let fun = DefaultFunction::VerifySchnorrSecp256k1Signature;
    let [pk_val, msg_val, sig_val] = args.as_slice() else {
        return Err(MachineError::UnliftingError(format!(
            "{fun} expected 3 arguments, got {}",
            args.len()
        )));
    };
    let pk = unlift_bytestring(pk_val)?;
    let msg = unlift_cbytestring(ctx, msg_val)?;
    let sig = unlift_bytestring(sig_val)?;
    let cost = ctx
        .builtin_costs()
        .eval_three(
            fun,
            bytestring_size(pk),
            bytestring_size(msg),
            bytestring_size(sig),
        )
        .ok_or(MachineError::MissingBuiltinCost(fun))?;
    ctx.spend(cost)?;

    const LOC: &str = "Schnorr SECP256k1 signature verification";
    match secp256k1::verify_schnorr(pk, msg, sig) {
        Ok(valid) => Ok(CekValue::constant(Constant::Bool(valid))),
        Err(secp256k1::Error::InvalidPublicKey) => {
            fail_crypto(ctx, fun, LOC, "Invalid verification key.")
        }
        Err(secp256k1::Error::InvalidSignature) => fail_crypto(ctx, fun, LOC, "Invalid signature."),
        Err(other) => fail_crypto(ctx, fun, LOC, &other.to_string()),
    }
}
