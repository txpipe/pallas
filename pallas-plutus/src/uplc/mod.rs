//! Syntax of Untyped Plutus Core (UPLC) and ledger version types.
//!
//! Models the abstract syntax in `untyped-grammar.tex`, the default constant
//! universe in `PlutusCore.Default.Universe`, and the built-in functions in
//! `PlutusCore.Default.Builtins` (Plutus tag `1.73.0.0`).

mod builtin;

pub use builtin::{DefaultFunction, UnknownBuiltinName, UnknownBuiltinTag};

use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;

use dashu_int::IBig;
use pallas_primitives::PlutusData;

/// Plutus ledger language version.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Language {
    /// Plutus V1 (introduced in Alonzo).
    V1,
    /// Plutus V2 (introduced in Vasil / Babbage).
    V2,
    /// Plutus V3 (introduced in Chang / Conway).
    V3,
}

/// Cardano protocol version (`major.minor`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ProtocolVersion {
    /// Major protocol version (hard-fork boundary).
    pub major: u32,
    /// Minor protocol version.
    pub minor: u32,
}

impl ProtocolVersion {
    /// Creates a new protocol version.
    pub const fn new(major: u32, minor: u32) -> Self {
        Self { major, minor }
    }
}

impl From<(u32, u32)> for ProtocolVersion {
    fn from((major, minor): (u32, u32)) -> Self {
        Self { major, minor }
    }
}

impl From<ProtocolVersion> for (u32, u32) {
    fn from(version: ProtocolVersion) -> Self {
        (version.major, version.minor)
    }
}

impl fmt::Display for ProtocolVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}", self.major, self.minor)
    }
}

/// A versioned Untyped Plutus Core program.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Program {
    /// Plutus Core language version `(major, minor, patch)`.
    pub version: (u32, u32, u32),
    /// Root term of the program.
    pub term: Term,
}

/// An Untyped Plutus Core term with de Bruijn-indexed variables.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Term {
    /// Variable referenced by its 1-based de Bruijn index.
    Var(usize),
    /// Delayed computation (`delay`).
    Delay(Arc<Term>),
    /// Lambda abstraction (`lam`); the binder is implicit under de Bruijn indexing.
    Lambda(Arc<Term>),
    /// Function application (`[function argument]`).
    Apply {
        /// Term evaluating to a function or builtin.
        function: Arc<Term>,
        /// Argument passed to `function`.
        argument: Arc<Term>,
    },
    /// Literal constant from the default universe (`con`).
    Constant(Arc<Constant>),
    /// Forces a delayed term or instantiates a polymorphic builtin (`force`).
    Force(Arc<Term>),
    /// Evaluation failure (`error`).
    Error,
    /// Reference to a built-in function (`builtin`).
    Builtin(DefaultFunction),
    /// Sum-of-products constructor (`constr`, UPLC 1.1.0+).
    Constr {
        /// 0-based constructor tag (limited to 64 bits in flat serialisation).
        tag: u64,
        /// Constructor field subterms.
        fields: Vec<Arc<Term>>,
    },
    /// Case analysis (`case`, UPLC 1.1.0+).
    Case {
        /// Scrutinee term evaluated to select a branch.
        scrutinee: Arc<Term>,
        /// Candidate branch terms indexed from 0.
        branches: Vec<Arc<Term>>,
    },
}

/// Built-in constant types in the Plutus Core default universe.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Type {
    /// Arbitrary-precision signed integer (`integer`, flat tag 0).
    Integer,
    /// Byte sequence (`bytestring`, flat tag 1).
    ByteString,
    /// Unicode string (`string`, flat tag 2).
    String,
    /// Unit type (`unit`, flat tag 3).
    Unit,
    /// Boolean (`bool`, flat tag 4).
    Bool,
    /// Homogeneous list (`list t`, flat tags `[7, 5, ...]`).
    List(Box<Type>),
    /// Heterogeneous pair (`pair t1 t2`, flat tags `[7, 7, 6, ...]`).
    Pair(Box<Type>, Box<Type>),
    /// Plutus `Data` (`data`, flat tag 8).
    Data,
    /// BLS12-381 G1 curve element (`bls12_381_G1_element`, flat tag 9).
    Bls12_381G1Element,
    /// BLS12-381 G2 curve element (`bls12_381_G2_element`, flat tag 10).
    Bls12_381G2Element,
    /// Opaque BLS12-381 Miller-loop result (`bls12_381_mlresult`, flat tag 11).
    Bls12_381MlResult,
    /// Homogeneous array (`array t`, flat tags `[7, 12, ...]`).
    Array(Box<Type>),
    /// Multi-asset Cardano value (`value`, flat tag 13).
    Value,
}

/// Opaque representation of a BLS12-381 G1 curve element (48-byte compressed form).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bls12_381G1Element(Box<[u8; 48]>);

impl Bls12_381G1Element {
    /// Wraps a 48-byte Zcash compressed G1 point.
    pub fn from_compressed(bytes: [u8; 48]) -> Self {
        Self(Box::new(bytes))
    }

    /// Returns the 48-byte compressed representation.
    pub fn as_compressed(&self) -> &[u8; 48] {
        &self.0
    }
}

/// Opaque representation of a BLS12-381 G2 curve element (96-byte compressed form).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bls12_381G2Element(Box<[u8; 96]>);

impl Bls12_381G2Element {
    /// Wraps a 96-byte Zcash compressed G2 point.
    pub fn from_compressed(bytes: [u8; 96]) -> Self {
        Self(Box::new(bytes))
    }

    /// Returns the 96-byte compressed representation.
    pub fn as_compressed(&self) -> &[u8; 96] {
        &self.0
    }
}

/// Opaque representation of a BLS12-381 Miller-loop result.
///
/// Values of this type have no serialisation format or concrete syntax and
/// exist only ephemerally during evaluation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bls12_381MlResult(Box<[u8]>);

impl Bls12_381MlResult {
    /// Wraps raw internal bytes for a Miller-loop result.
    pub fn from_bytes(bytes: impl Into<Box<[u8]>>) -> Self {
        Self(bytes.into())
    }

    /// Returns the underlying opaque bytes.
    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }
}

/// Built-in multi-asset `value` constant (CIP-153).
///
/// Maps currency identifiers (`<= 32` bytes) to maps of token identifiers
/// (`<= 32` bytes) to non-zero signed 128-bit quantities, with no empty inner
/// maps.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Value(BTreeMap<Vec<u8>, BTreeMap<Vec<u8>, i128>>);

impl Value {
    /// Maximum byte length of a currency or token identifier in a `Value`.
    pub const MAX_KEY_LEN: usize = 32;

    /// Creates an empty value (all quantities zero).
    pub fn empty() -> Self {
        Self(BTreeMap::new())
    }

    /// Returns `true` if the value contains no non-zero quantities.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Returns the canonical nested map representation.
    pub fn as_map(&self) -> &BTreeMap<Vec<u8>, BTreeMap<Vec<u8>, i128>> {
        &self.0
    }
}

/// A constant value in the Plutus Core default universe.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Constant {
    /// Arbitrary-precision signed integer.
    Integer(IBig),
    /// Byte sequence.
    ByteString(Vec<u8>),
    /// Unicode string.
    String(String),
    /// Unit value `()`.
    Unit,
    /// Boolean value.
    Bool(bool),
    /// Homogeneous list, tagged with its element type so empty lists stay typed.
    List(Type, Vec<Constant>),
    /// Heterogeneous pair of constants.
    Pair(Box<Constant>, Box<Constant>),
    /// Homogeneous array, tagged with its element type so empty arrays stay typed.
    Array(Type, Vec<Constant>),
    /// Plutus `Data` value.
    Data(PlutusData),
    /// BLS12-381 G1 curve element.
    Bls12_381G1Element(Bls12_381G1Element),
    /// BLS12-381 G2 curve element.
    Bls12_381G2Element(Bls12_381G2Element),
    /// Opaque BLS12-381 Miller-loop result.
    Bls12_381MlResult(Bls12_381MlResult),
    /// Multi-asset Cardano value.
    Value(Value),
}

impl Constant {
    /// Returns the Plutus Core [`Type`] of this constant.
    pub fn ty(&self) -> Type {
        match self {
            Self::Integer(_) => Type::Integer,
            Self::ByteString(_) => Type::ByteString,
            Self::String(_) => Type::String,
            Self::Unit => Type::Unit,
            Self::Bool(_) => Type::Bool,
            Self::List(elem, _) => Type::List(Box::new(elem.clone())),
            Self::Pair(fst, snd) => Type::Pair(Box::new(fst.ty()), Box::new(snd.ty())),
            Self::Array(elem, _) => Type::Array(Box::new(elem.clone())),
            Self::Data(_) => Type::Data,
            Self::Bls12_381G1Element(_) => Type::Bls12_381G1Element,
            Self::Bls12_381G2Element(_) => Type::Bls12_381G2Element,
            Self::Bls12_381MlResult(_) => Type::Bls12_381MlResult,
            Self::Value(_) => Type::Value,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pallas_primitives::{BigInt, Int};

    fn assert_send_sync<T: Send + Sync>() {}

    #[test]
    fn uplc_types_are_send_and_sync() {
        assert_send_sync::<Program>();
        assert_send_sync::<Term>();
        assert_send_sync::<Constant>();
        assert_send_sync::<Type>();
        assert_send_sync::<DefaultFunction>();
        assert_send_sync::<Language>();
        assert_send_sync::<ProtocolVersion>();
        assert_send_sync::<Value>();
    }

    #[test]
    fn constant_ty_matches_every_variant() {
        assert_eq!(Constant::Integer(IBig::from(42)).ty(), Type::Integer);
        assert_eq!(Constant::ByteString(vec![1, 2]).ty(), Type::ByteString);
        assert_eq!(Constant::String("hi".into()).ty(), Type::String);
        assert_eq!(Constant::Unit.ty(), Type::Unit);
        assert_eq!(Constant::Bool(true).ty(), Type::Bool);
        assert_eq!(
            Constant::List(Type::Integer, vec![]).ty(),
            Type::List(Box::new(Type::Integer))
        );
        assert_eq!(
            Constant::Array(Type::ByteString, vec![]).ty(),
            Type::Array(Box::new(Type::ByteString))
        );
        assert_eq!(
            Constant::Pair(Box::new(Constant::Bool(false)), Box::new(Constant::Unit)).ty(),
            Type::Pair(Box::new(Type::Bool), Box::new(Type::Unit))
        );
        assert_eq!(
            Constant::Data(PlutusData::BigInt(BigInt::Int(Int::from(7)))).ty(),
            Type::Data
        );
        assert_eq!(
            Constant::Bls12_381G1Element(Bls12_381G1Element::from_compressed([0; 48])).ty(),
            Type::Bls12_381G1Element
        );
        assert_eq!(
            Constant::Bls12_381G2Element(Bls12_381G2Element::from_compressed([0; 96])).ty(),
            Type::Bls12_381G2Element
        );
        assert_eq!(
            Constant::Bls12_381MlResult(Bls12_381MlResult::from_bytes(vec![])).ty(),
            Type::Bls12_381MlResult
        );
        assert_eq!(Constant::Value(Value::empty()).ty(), Type::Value);
    }

    #[test]
    fn protocol_version_roundtrips_and_orders() {
        let pv = ProtocolVersion::from((11, 0));
        assert_eq!(pv, ProtocolVersion::new(11, 0));
        assert_eq!(<(u32, u32)>::from(pv), (11, 0));
        assert_eq!(pv.to_string(), "11.0");
        assert!(ProtocolVersion::new(10, 0) < pv);
        assert!(Language::V1 < Language::V2 && Language::V2 < Language::V3);
    }
}
