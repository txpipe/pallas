//! BLS12-381 elliptic curve group and pairing operations.
//!
//! Provides the prime-order subgroups [`G1`] and [`G2`], the pairing output
//! [`MlResult`], compressed point serialization (Zcash format), RFC 9380
//! hash-to-curve, multi-scalar multiplication, and optimal Ate pairing checks,
//! backed by `blst`.
//!
//! # Portability
//!
//! By default on `x86_64`, `blst` probes the build host for ADX instructions
//! and emits them unconditionally, which crashes with `SIGILL` on older CPUs
//! or VMs without ADX. For portable binaries, enable the `bls12-381-portable`
//! feature (forwards `blst/portable`, incompatible with `blst/force-adx`) or
//! build with `RUSTFLAGS="-C target-cpu=x86-64"`.

use std::fmt;

use blst::{blst_fp12, blst_p1, blst_p2, p1_affines, p2_affines};
use thiserror::Error;

/// Prime order `r` of the BLS12-381 `G1` and `G2` subgroups, big-endian.
///
/// `0x73eda753299d7d483339d80809a1d80553bda402fffe5bfeffffffff00000001`.
pub const SCALAR_PERIOD: [u8; 32] = [
    0x73, 0xed, 0xa7, 0x53, 0x29, 0x9d, 0x7d, 0x48, 0x33, 0x39, 0xd8, 0x08, 0x09, 0xa1, 0xd8, 0x05,
    0x53, 0xbd, 0xa4, 0x02, 0xff, 0xfe, 0x5b, 0xfe, 0xff, 0xff, 0xff, 0xff, 0x00, 0x00, 0x00, 0x01,
];

/// Maximum accepted domain separation tag (DST) length for hash-to-group.
pub const MAX_DST_LEN: usize = 255;

/// Bit length of a reduced scalar (`SCALAR_PERIOD < 2^255`).
const SCALAR_BITS: usize = 255;

/// Errors returned by BLS12-381 decoding and hashing operations.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum Error {
    /// Input byte slice did not match the compressed point size.
    #[error("invalid compressed point length: expected {expected}, got {actual}")]
    InvalidLength {
        /// Expected compressed byte length (48 for `G1`, 96 for `G2`).
        expected: usize,
        /// Actual byte length supplied.
        actual: usize,
    },
    /// Compressed point flags or field coordinates were non-canonical.
    #[error("invalid compressed point encoding")]
    InvalidEncoding,
    /// Decoded x-coordinate does not lie on the curve.
    #[error("point is not on the curve")]
    NotOnCurve,
    /// Point lies on the curve but outside the prime-order subgroup.
    #[error("point is not in the prime-order subgroup")]
    NotInSubgroup,
    /// Domain separation tag exceeded [`MAX_DST_LEN`] bytes.
    #[error("domain separation tag exceeds maximum length of {max} bytes (got {actual})")]
    DstTooLong {
        /// Maximum allowed DST length.
        max: usize,
        /// Actual DST length supplied.
        actual: usize,
    },
}

/// Audited wrappers around `blst` raw FFI bindings that have no safe Rust
/// facade in `blst`.
mod raw {
    use std::ptr;

    use blst::{
        BLST_ERROR, blst_hash_to_g1, blst_hash_to_g2, blst_p1, blst_p1_add_or_double,
        blst_p1_affine, blst_p1_affine_in_g1, blst_p1_cneg, blst_p1_compress, blst_p1_from_affine,
        blst_p1_generator, blst_p1_mult, blst_p1_to_affine, blst_p1_uncompress, blst_p2,
        blst_p2_add_or_double, blst_p2_affine, blst_p2_affine_in_g2, blst_p2_cneg,
        blst_p2_compress, blst_p2_from_affine, blst_p2_generator, blst_p2_mult, blst_p2_to_affine,
        blst_p2_uncompress, blst_scalar, blst_scalar_from_be_bytes,
    };

    use super::{Error, SCALAR_BITS};

    fn map_uncompress_err(err: BLST_ERROR) -> Error {
        match err {
            BLST_ERROR::BLST_POINT_NOT_ON_CURVE => Error::NotOnCurve,
            BLST_ERROR::BLST_POINT_NOT_IN_GROUP => Error::NotInSubgroup,
            _ => Error::InvalidEncoding,
        }
    }

    pub(super) fn scalar_from_be_bytes(bytes: &[u8]) -> (blst_scalar, bool) {
        if bytes.is_empty() {
            return (blst_scalar::default(), false);
        }
        let mut out = blst_scalar::default();
        // SAFETY: `out` is a valid aligned `blst_scalar` and `bytes` is
        // non-empty, so `bytes.as_ptr()` is valid for `bytes.len()` reads.
        let is_nonzero =
            unsafe { blst_scalar_from_be_bytes(&mut out, bytes.as_ptr(), bytes.len()) };
        (out, is_nonzero)
    }

    pub(super) fn p1_generator() -> blst_p1 {
        // SAFETY: `blst_p1_generator` returns a static non-null pointer to the
        // constant `G1` generator.
        unsafe { *blst_p1_generator() }
    }

    pub(super) fn p1_add(a: &blst_p1, b: &blst_p1) -> blst_p1 {
        let mut out = blst_p1::default();
        // SAFETY: All three pointers reference valid aligned `blst_p1` values.
        unsafe { blst_p1_add_or_double(&mut out, a, b) };
        out
    }

    pub(super) fn p1_neg(a: &blst_p1) -> blst_p1 {
        let mut out = *a;
        // SAFETY: `out` is a valid aligned `blst_p1`.
        unsafe { blst_p1_cneg(&mut out, true) };
        out
    }

    pub(super) fn p1_mult(p: &blst_p1, scalar: &blst_scalar) -> blst_p1 {
        let mut out = blst_p1::default();
        // SAFETY: `out` and `p` are valid aligned `blst_p1` values, and
        // `scalar.b` is 32 bytes, covering `SCALAR_BITS` (255) bits.
        unsafe { blst_p1_mult(&mut out, p, scalar.b.as_ptr(), SCALAR_BITS) };
        out
    }

    pub(super) fn p1_compress(p: &blst_p1) -> [u8; 48] {
        let mut out = [0u8; 48];
        // SAFETY: `out` has room for 48 bytes as required by `blst_p1_compress`,
        // and `p` is a valid aligned `blst_p1`.
        unsafe { blst_p1_compress(out.as_mut_ptr(), p) };
        out
    }

    pub(super) fn p1_uncompress(bytes: &[u8; 48]) -> Result<blst_p1, Error> {
        let mut affine = blst_p1_affine::default();
        // SAFETY: `affine` is valid and aligned; `bytes` has exactly 48 bytes.
        let err = unsafe { blst_p1_uncompress(&mut affine, bytes.as_ptr()) };
        if err != BLST_ERROR::BLST_SUCCESS {
            return Err(map_uncompress_err(err));
        }
        // SAFETY: `affine` was initialized by `blst_p1_uncompress`.
        if !unsafe { blst_p1_affine_in_g1(&affine) } {
            return Err(Error::NotInSubgroup);
        }
        let mut out = blst_p1::default();
        // SAFETY: `out` and `affine` are valid aligned curve points.
        unsafe { blst_p1_from_affine(&mut out, &affine) };
        Ok(out)
    }

    pub(super) fn p1_to_affine(p: &blst_p1) -> blst_p1_affine {
        let mut out = blst_p1_affine::default();
        // SAFETY: `out` and `p` are valid aligned curve points.
        unsafe { blst_p1_to_affine(&mut out, p) };
        out
    }

    pub(super) fn p1_hash_to_group(msg: &[u8], dst: &[u8]) -> blst_p1 {
        let mut out = blst_p1::default();
        let msg_ptr = if msg.is_empty() {
            ptr::null()
        } else {
            msg.as_ptr()
        };
        let dst_ptr = if dst.is_empty() {
            ptr::null()
        } else {
            dst.as_ptr()
        };
        // SAFETY: `out` is valid and aligned; `msg_ptr`/`dst_ptr` are either
        // null with length 0 or valid for their respective slice lengths; `aug`
        // is null with length 0.
        unsafe {
            blst_hash_to_g1(
                &mut out,
                msg_ptr,
                msg.len(),
                dst_ptr,
                dst.len(),
                ptr::null(),
                0,
            );
        }
        out
    }

    pub(super) fn p2_generator() -> blst_p2 {
        // SAFETY: `blst_p2_generator` returns a static non-null pointer to the
        // constant `G2` generator.
        unsafe { *blst_p2_generator() }
    }

    pub(super) fn p2_add(a: &blst_p2, b: &blst_p2) -> blst_p2 {
        let mut out = blst_p2::default();
        // SAFETY: All three pointers reference valid aligned `blst_p2` values.
        unsafe { blst_p2_add_or_double(&mut out, a, b) };
        out
    }

    pub(super) fn p2_neg(a: &blst_p2) -> blst_p2 {
        let mut out = *a;
        // SAFETY: `out` is a valid aligned `blst_p2`.
        unsafe { blst_p2_cneg(&mut out, true) };
        out
    }

    pub(super) fn p2_mult(p: &blst_p2, scalar: &blst_scalar) -> blst_p2 {
        let mut out = blst_p2::default();
        // SAFETY: `out` and `p` are valid aligned `blst_p2` values, and
        // `scalar.b` is 32 bytes, covering `SCALAR_BITS` (255) bits.
        unsafe { blst_p2_mult(&mut out, p, scalar.b.as_ptr(), SCALAR_BITS) };
        out
    }

    pub(super) fn p2_compress(p: &blst_p2) -> [u8; 96] {
        let mut out = [0u8; 96];
        // SAFETY: `out` has room for 96 bytes as required by `blst_p2_compress`,
        // and `p` is a valid aligned `blst_p2`.
        unsafe { blst_p2_compress(out.as_mut_ptr(), p) };
        out
    }

    pub(super) fn p2_uncompress(bytes: &[u8; 96]) -> Result<blst_p2, Error> {
        let mut affine = blst_p2_affine::default();
        // SAFETY: `affine` is valid and aligned; `bytes` has exactly 96 bytes.
        let err = unsafe { blst_p2_uncompress(&mut affine, bytes.as_ptr()) };
        if err != BLST_ERROR::BLST_SUCCESS {
            return Err(map_uncompress_err(err));
        }
        // SAFETY: `affine` was initialized by `blst_p2_uncompress`.
        if !unsafe { blst_p2_affine_in_g2(&affine) } {
            return Err(Error::NotInSubgroup);
        }
        let mut out = blst_p2::default();
        // SAFETY: `out` and `affine` are valid aligned curve points.
        unsafe { blst_p2_from_affine(&mut out, &affine) };
        Ok(out)
    }

    pub(super) fn p2_to_affine(p: &blst_p2) -> blst_p2_affine {
        let mut out = blst_p2_affine::default();
        // SAFETY: `out` and `p` are valid aligned curve points.
        unsafe { blst_p2_to_affine(&mut out, p) };
        out
    }

    pub(super) fn p2_hash_to_group(msg: &[u8], dst: &[u8]) -> blst_p2 {
        let mut out = blst_p2::default();
        let msg_ptr = if msg.is_empty() {
            ptr::null()
        } else {
            msg.as_ptr()
        };
        let dst_ptr = if dst.is_empty() {
            ptr::null()
        } else {
            dst.as_ptr()
        };
        // SAFETY: `out` is valid and aligned; `msg_ptr`/`dst_ptr` are either
        // null with length 0 or valid for their respective slice lengths; `aug`
        // is null with length 0.
        unsafe {
            blst_hash_to_g2(
                &mut out,
                msg_ptr,
                msg.len(),
                dst_ptr,
                dst.len(),
                ptr::null(),
                0,
            );
        }
        out
    }
}

/// Element of the BLS12-381 `G1` prime-order subgroup.
#[derive(Clone, PartialEq, Eq)]
pub struct G1(blst_p1);

impl fmt::Debug for G1 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "G1(0x{})", hex::encode(self.compress()))
    }
}

impl G1 {
    /// Length in bytes of a compressed `G1` point.
    pub const COMPRESSED_SIZE: usize = 48;

    /// Additive identity (point at infinity) of `G1`.
    pub fn zero() -> Self {
        Self(blst_p1::default())
    }

    /// Standard generator of `G1`.
    pub fn generator() -> Self {
        Self(raw::p1_generator())
    }

    /// Adds two `G1` elements.
    pub fn add(&self, other: &Self) -> Self {
        Self(raw::p1_add(&self.0, &other.0))
    }

    /// Negates a `G1` element.
    pub fn neg(&self) -> Self {
        Self(raw::p1_neg(&self.0))
    }

    /// Checks whether two `G1` elements are equal.
    pub fn equal(&self, other: &Self) -> bool {
        self == other
    }

    /// Multiplies `self` by a big-endian scalar.
    ///
    /// Callers are expected to reduce arbitrary signed integers modulo
    /// [`SCALAR_PERIOD`] before calling this method; any unsigned big-endian
    /// byte slice is accepted and reduced modulo [`SCALAR_PERIOD`].
    pub fn scalar_mul(&self, scalar_be: &[u8]) -> Self {
        let (scalar, is_nonzero) = raw::scalar_from_be_bytes(scalar_be);
        if !is_nonzero {
            return Self::zero();
        }
        Self(raw::p1_mult(&self.0, &scalar))
    }

    /// Computes the multi-scalar multiplication `sum_i scalars[i] * points[i]`.
    ///
    /// If the slices differ in length, the longer slice is truncated to
    /// `min(scalars.len(), points.len())`. Empty inputs return [`G1::zero`].
    /// Each scalar is an unsigned big-endian integer reduced modulo
    /// [`SCALAR_PERIOD`].
    pub fn multi_scalar_mul<S: AsRef<[u8]>>(scalars: &[S], points: &[Self]) -> Self {
        let len = scalars.len().min(points.len());
        if len == 0 {
            return Self::zero();
        }

        let zero = Self::zero();
        let mut active_points = Vec::with_capacity(len);
        let mut scalars_le = Vec::with_capacity(len * 32);
        let mut single_scalar = None;

        for (scalar_be, point) in scalars.iter().zip(points.iter()).take(len) {
            if *point == zero {
                continue;
            }
            let (scalar, is_nonzero) = raw::scalar_from_be_bytes(scalar_be.as_ref());
            if !is_nonzero {
                continue;
            }
            scalars_le.extend_from_slice(&scalar.b);
            if active_points.is_empty() {
                single_scalar = Some(scalar);
            }
            active_points.push(point.0);
        }

        match active_points.len() {
            0 => zero,
            1 => Self(raw::p1_mult(&active_points[0], &single_scalar.unwrap())),
            _ => Self(p1_affines::from(&active_points).mult(&scalars_le, SCALAR_BITS)),
        }
    }

    /// Serializes a `G1` element in 48-byte Zcash compressed form.
    pub fn compress(&self) -> [u8; Self::COMPRESSED_SIZE] {
        raw::p1_compress(&self.0)
    }

    /// Decodes a 48-byte Zcash compressed `G1` element.
    ///
    /// Rejects inputs with the wrong length, non-canonical flags or field
    /// coordinates, points off the curve, and points outside the prime-order
    /// subgroup.
    pub fn uncompress(bytes: &[u8]) -> Result<Self, Error> {
        let fixed: &[u8; Self::COMPRESSED_SIZE] =
            bytes.try_into().map_err(|_| Error::InvalidLength {
                expected: Self::COMPRESSED_SIZE,
                actual: bytes.len(),
            })?;
        raw::p1_uncompress(fixed).map(Self)
    }

    /// Hashes `message` with domain separation tag `dst` into `G1` using RFC
    /// 9380 suite `BLS12381G1_XMD:SHA-256_SSWU_RO_`.
    ///
    /// Returns [`Error::DstTooLong`] if `dst.len() > MAX_DST_LEN` (255).
    pub fn hash_to_group(message: &[u8], dst: &[u8]) -> Result<Self, Error> {
        if dst.len() > MAX_DST_LEN {
            return Err(Error::DstTooLong {
                max: MAX_DST_LEN,
                actual: dst.len(),
            });
        }
        Ok(Self(raw::p1_hash_to_group(message, dst)))
    }
}

/// Element of the BLS12-381 `G2` prime-order subgroup.
#[derive(Clone, PartialEq, Eq)]
pub struct G2(blst_p2);

impl fmt::Debug for G2 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "G2(0x{})", hex::encode(self.compress()))
    }
}

impl G2 {
    /// Length in bytes of a compressed `G2` point.
    pub const COMPRESSED_SIZE: usize = 96;

    /// Additive identity (point at infinity) of `G2`.
    pub fn zero() -> Self {
        Self(blst_p2::default())
    }

    /// Standard generator of `G2`.
    pub fn generator() -> Self {
        Self(raw::p2_generator())
    }

    /// Adds two `G2` elements.
    pub fn add(&self, other: &Self) -> Self {
        Self(raw::p2_add(&self.0, &other.0))
    }

    /// Negates a `G2` element.
    pub fn neg(&self) -> Self {
        Self(raw::p2_neg(&self.0))
    }

    /// Checks whether two `G2` elements are equal.
    pub fn equal(&self, other: &Self) -> bool {
        self == other
    }

    /// Multiplies `self` by a big-endian scalar.
    ///
    /// Callers are expected to reduce arbitrary signed integers modulo
    /// [`SCALAR_PERIOD`] before calling this method; any unsigned big-endian
    /// byte slice is accepted and reduced modulo [`SCALAR_PERIOD`].
    pub fn scalar_mul(&self, scalar_be: &[u8]) -> Self {
        let (scalar, is_nonzero) = raw::scalar_from_be_bytes(scalar_be);
        if !is_nonzero {
            return Self::zero();
        }
        Self(raw::p2_mult(&self.0, &scalar))
    }

    /// Computes the multi-scalar multiplication `sum_i scalars[i] * points[i]`.
    ///
    /// If the slices differ in length, the longer slice is truncated to
    /// `min(scalars.len(), points.len())`. Empty inputs return [`G2::zero`].
    /// Each scalar is an unsigned big-endian integer reduced modulo
    /// [`SCALAR_PERIOD`].
    pub fn multi_scalar_mul<S: AsRef<[u8]>>(scalars: &[S], points: &[Self]) -> Self {
        let len = scalars.len().min(points.len());
        if len == 0 {
            return Self::zero();
        }

        let zero = Self::zero();
        let mut active_points = Vec::with_capacity(len);
        let mut scalars_le = Vec::with_capacity(len * 32);
        let mut single_scalar = None;

        for (scalar_be, point) in scalars.iter().zip(points.iter()).take(len) {
            if *point == zero {
                continue;
            }
            let (scalar, is_nonzero) = raw::scalar_from_be_bytes(scalar_be.as_ref());
            if !is_nonzero {
                continue;
            }
            scalars_le.extend_from_slice(&scalar.b);
            if active_points.is_empty() {
                single_scalar = Some(scalar);
            }
            active_points.push(point.0);
        }

        match active_points.len() {
            0 => zero,
            1 => Self(raw::p2_mult(&active_points[0], &single_scalar.unwrap())),
            _ => Self(p2_affines::from(&active_points).mult(&scalars_le, SCALAR_BITS)),
        }
    }

    /// Serializes a `G2` element in 96-byte Zcash compressed form.
    pub fn compress(&self) -> [u8; Self::COMPRESSED_SIZE] {
        raw::p2_compress(&self.0)
    }

    /// Decodes a 96-byte Zcash compressed `G2` element.
    ///
    /// Rejects inputs with the wrong length, non-canonical flags or field
    /// coordinates, points off the curve, and points outside the prime-order
    /// subgroup.
    pub fn uncompress(bytes: &[u8]) -> Result<Self, Error> {
        let fixed: &[u8; Self::COMPRESSED_SIZE] =
            bytes.try_into().map_err(|_| Error::InvalidLength {
                expected: Self::COMPRESSED_SIZE,
                actual: bytes.len(),
            })?;
        raw::p2_uncompress(fixed).map(Self)
    }

    /// Hashes `message` with domain separation tag `dst` into `G2` using RFC
    /// 9380 suite `BLS12381G2_XMD:SHA-256_SSWU_RO_`.
    ///
    /// Returns [`Error::DstTooLong`] if `dst.len() > MAX_DST_LEN` (255).
    pub fn hash_to_group(message: &[u8], dst: &[u8]) -> Result<Self, Error> {
        if dst.len() > MAX_DST_LEN {
            return Err(Error::DstTooLong {
                max: MAX_DST_LEN,
                actual: dst.len(),
            });
        }
        Ok(Self(raw::p2_hash_to_group(message, dst)))
    }
}

/// Opaque result of a BLS12-381 Miller loop evaluation in `Fp12`.
#[derive(Clone, PartialEq, Eq)]
pub struct MlResult(blst_fp12);

impl fmt::Debug for MlResult {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("MlResult(<opaque>)")
    }
}

impl MlResult {
    /// Multiplies two Miller loop results in `Fp12`.
    pub fn mul(&self, other: &Self) -> Self {
        Self(self.0 * other.0)
    }
}

/// Evaluates the optimal Ate Miller loop for `g1` and `g2`.
pub fn miller_loop(g1: &G1, g2: &G2) -> MlResult {
    let p = raw::p1_to_affine(&g1.0);
    let q = raw::p2_to_affine(&g2.0);
    MlResult(blst_fp12::miller_loop(&q, &p))
}

/// Checks whether two Miller loop results map to the same `GT` element after
/// final exponentiation (`final_exp(a * b^-1) == 1`).
pub fn final_verify(a: &MlResult, b: &MlResult) -> bool {
    blst_fp12::finalverify(&a.0, &b.0)
}
