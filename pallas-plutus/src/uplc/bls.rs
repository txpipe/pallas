//! Validated BLS12-381 constant representations for Untyped Plutus Core.
//!
//! Group elements wrap validated `pallas_crypto::bls12_381` points and compare
//! by curve-point equality rather than compressed bytes. Miller-loop results
//! are ephemeral and expose no parsing or serialisation format.

use std::fmt;
use std::str::FromStr;

use pallas_crypto::bls12_381;

/// Error returned when parsing a textual BLS12-381 constant literal.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ParseBlsElementError {
    /// Input did not begin with the required lowercase `0x` prefix.
    #[error("BLS12-381 constant literal must start with `0x`")]
    MissingPrefix,
    /// Hexadecimal body after `0x` was invalid or had odd length.
    #[error("invalid hexadecimal in BLS12-381 constant literal: {0}")]
    InvalidHex(String),
    /// Decoded bytes did not represent a valid compressed subgroup element.
    #[error(transparent)]
    InvalidPoint(#[from] bls12_381::Error),
}

fn decode_0x_hex(input: &str) -> Result<Vec<u8>, ParseBlsElementError> {
    let body = input
        .strip_prefix("0x")
        .ok_or(ParseBlsElementError::MissingPrefix)?;
    hex::decode(body).map_err(|err| ParseBlsElementError::InvalidHex(err.to_string()))
}

/// Validated BLS12-381 `G1` curve element constant.
#[derive(Clone, Eq)]
pub struct Bls12_381G1Element(Box<bls12_381::G1>);

impl Bls12_381G1Element {
    /// Returns the additive identity (point at infinity) of `G1`.
    pub fn zero() -> Self {
        Self(Box::new(bls12_381::G1::zero()))
    }

    /// Returns the standard generator of `G1`.
    pub fn generator() -> Self {
        Self(Box::new(bls12_381::G1::generator()))
    }

    /// Wraps an already-validated `G1` point.
    pub fn from_point(point: bls12_381::G1) -> Self {
        Self(Box::new(point))
    }

    /// Borrows the underlying validated `G1` point.
    pub fn as_point(&self) -> &bls12_381::G1 {
        &self.0
    }

    /// Decodes and validates a 48-byte Zcash compressed `G1` point.
    pub fn from_compressed(bytes: &[u8]) -> Result<Self, bls12_381::Error> {
        bls12_381::G1::uncompress(bytes).map(Self::from_point)
    }

    /// Returns the 48-byte Zcash compressed representation of this point.
    pub fn to_compressed(&self) -> [u8; bls12_381::G1::COMPRESSED_SIZE] {
        self.0.compress()
    }
}

impl From<bls12_381::G1> for Bls12_381G1Element {
    fn from(point: bls12_381::G1) -> Self {
        Self::from_point(point)
    }
}

impl PartialEq for Bls12_381G1Element {
    fn eq(&self, other: &Self) -> bool {
        self.0.equal(&other.0)
    }
}

impl fmt::Display for Bls12_381G1Element {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "0x{}", hex::encode(self.0.compress()))
    }
}

impl fmt::Debug for Bls12_381G1Element {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Bls12_381G1Element({self})")
    }
}

impl FromStr for Bls12_381G1Element {
    type Err = ParseBlsElementError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let bytes = decode_0x_hex(s)?;
        Ok(Self::from_compressed(&bytes)?)
    }
}

/// Validated BLS12-381 `G2` curve element constant.
#[derive(Clone, Eq)]
pub struct Bls12_381G2Element(Box<bls12_381::G2>);

impl Bls12_381G2Element {
    /// Returns the additive identity (point at infinity) of `G2`.
    pub fn zero() -> Self {
        Self(Box::new(bls12_381::G2::zero()))
    }

    /// Returns the standard generator of `G2`.
    pub fn generator() -> Self {
        Self(Box::new(bls12_381::G2::generator()))
    }

    /// Wraps an already-validated `G2` point.
    pub fn from_point(point: bls12_381::G2) -> Self {
        Self(Box::new(point))
    }

    /// Borrows the underlying validated `G2` point.
    pub fn as_point(&self) -> &bls12_381::G2 {
        &self.0
    }

    /// Decodes and validates a 96-byte Zcash compressed `G2` point.
    pub fn from_compressed(bytes: &[u8]) -> Result<Self, bls12_381::Error> {
        bls12_381::G2::uncompress(bytes).map(Self::from_point)
    }

    /// Returns the 96-byte Zcash compressed representation of this point.
    pub fn to_compressed(&self) -> [u8; bls12_381::G2::COMPRESSED_SIZE] {
        self.0.compress()
    }
}

impl From<bls12_381::G2> for Bls12_381G2Element {
    fn from(point: bls12_381::G2) -> Self {
        Self::from_point(point)
    }
}

impl PartialEq for Bls12_381G2Element {
    fn eq(&self, other: &Self) -> bool {
        self.0.equal(&other.0)
    }
}

impl fmt::Display for Bls12_381G2Element {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "0x{}", hex::encode(self.0.compress()))
    }
}

impl fmt::Debug for Bls12_381G2Element {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Bls12_381G2Element({self})")
    }
}

impl FromStr for Bls12_381G2Element {
    type Err = ParseBlsElementError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let bytes = decode_0x_hex(s)?;
        Ok(Self::from_compressed(&bytes)?)
    }
}

/// Opaque BLS12-381 Miller-loop result constant.
///
/// Values of this type have no serialisation format or concrete syntax and
/// exist only ephemerally during evaluation.
#[derive(Clone, PartialEq, Eq)]
pub struct Bls12_381MlResult(Box<bls12_381::MlResult>);

impl Bls12_381MlResult {
    /// Wraps a Miller-loop result produced during evaluation.
    pub fn from_ml_result(result: bls12_381::MlResult) -> Self {
        Self(Box::new(result))
    }

    /// Borrows the underlying Miller-loop result.
    pub fn as_ml_result(&self) -> &bls12_381::MlResult {
        &self.0
    }
}

impl From<bls12_381::MlResult> for Bls12_381MlResult {
    fn from(result: bls12_381::MlResult) -> Self {
        Self::from_ml_result(result)
    }
}

impl fmt::Display for Bls12_381MlResult {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("<opaque>")
    }
}

impl fmt::Debug for Bls12_381MlResult {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Bls12_381MlResult(<opaque>)")
    }
}
