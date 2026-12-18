//! Syntax of Untyped Plutus Core (UPLC) and ledger version types.
//!
//! Models the abstract syntax in `untyped-grammar.tex`, the default constant
//! universe in `PlutusCore.Default.Universe`, and the built-in functions in
//! `PlutusCore.Default.Builtins` (Plutus tag `1.73.0.0`).

mod builtin;
pub mod cost;
pub mod flat;
mod list;
pub mod machine;
mod traits;

pub use builtin::{DefaultFunction, UnknownBuiltinName, UnknownBuiltinTag};
pub use cost::{BuiltinCosts, CostModel, ExBudget, MachineCosts, SemanticsVariant};
pub use flat::{DecodeError, decode_program, decode_script};
pub use list::{ConstantList, ConstantListIter};
pub use machine::{CekValue, EvalOutcome, MachineError};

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
#[derive(Clone, Eq)]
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
#[derive(Clone, Eq)]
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
    List(Arc<Type>),
    /// Heterogeneous pair (`pair t1 t2`, flat tags `[7, 7, 6, ...]`).
    Pair(Arc<Type>, Arc<Type>),
    /// Plutus `Data` (`data`, flat tag 8).
    Data,
    /// BLS12-381 G1 curve element (`bls12_381_G1_element`, flat tag 9).
    Bls12_381G1Element,
    /// BLS12-381 G2 curve element (`bls12_381_G2_element`, flat tag 10).
    Bls12_381G2Element,
    /// Opaque BLS12-381 Miller-loop result (`bls12_381_mlresult`, flat tag 11).
    Bls12_381MlResult,
    /// Homogeneous array (`array t`, flat tags `[7, 12, ...]`).
    Array(Arc<Type>),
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

    pub(crate) fn from_validated_map(map: BTreeMap<Vec<u8>, BTreeMap<Vec<u8>, i128>>) -> Self {
        debug_assert!(map.iter().all(|(currency, tokens)| {
            currency.len() <= Self::MAX_KEY_LEN
                && !tokens.is_empty()
                && tokens
                    .iter()
                    .all(|(token, &qty)| token.len() <= Self::MAX_KEY_LEN && qty != 0)
        }));
        Self(map)
    }
}

/// A constant value in the Plutus Core default universe.
#[derive(Eq)]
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
    List(Arc<Type>, ConstantList),
    /// Heterogeneous pair of constants.
    Pair(Arc<Constant>, Arc<Constant>),
    /// Homogeneous array, tagged with its element type so empty arrays stay typed.
    Array(Arc<Type>, Vec<Constant>),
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
        enum Frame<'a> {
            Fst { snd: &'a Constant },
            Snd { fst_ty: Type },
        }

        let mut stack: Vec<Frame<'_>> = Vec::new();
        let mut cursor = self;
        loop {
            let mut ty = match cursor {
                Self::Integer(_) => Type::Integer,
                Self::ByteString(_) => Type::ByteString,
                Self::String(_) => Type::String,
                Self::Unit => Type::Unit,
                Self::Bool(_) => Type::Bool,
                Self::List(elem, _) => Type::List(Arc::clone(elem)),
                Self::Array(elem, _) => Type::Array(Arc::clone(elem)),
                Self::Data(_) => Type::Data,
                Self::Bls12_381G1Element(_) => Type::Bls12_381G1Element,
                Self::Bls12_381G2Element(_) => Type::Bls12_381G2Element,
                Self::Bls12_381MlResult(_) => Type::Bls12_381MlResult,
                Self::Value(_) => Type::Value,
                Self::Pair(fst, snd) => {
                    stack.push(Frame::Fst { snd });
                    cursor = fst;
                    continue;
                }
            };

            loop {
                match stack.pop() {
                    None => return ty,
                    Some(Frame::Fst { snd }) => {
                        stack.push(Frame::Snd { fst_ty: ty });
                        cursor = snd;
                        break;
                    }
                    Some(Frame::Snd { fst_ty }) => {
                        ty = Type::Pair(Arc::new(fst_ty), Arc::new(ty));
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};

    use pallas_codec::tree::MAX_DECODE_DEPTH;
    use pallas_codec::utils::{KeyValuePairs, MaybeIndefArray};
    use pallas_primitives::{BigInt, Constr, Int};

    use super::*;

    fn assert_send_sync<T: Send + Sync>() {}

    fn hash_of<T: Hash>(value: &T) -> u64 {
        let mut hasher = DefaultHasher::new();
        value.hash(&mut hasher);
        hasher.finish()
    }

    fn run_on_2mib_stack(f: impl FnOnce() + Send + 'static) {
        std::thread::Builder::new()
            .stack_size(2 * 1024 * 1024)
            .spawn(f)
            .expect("spawn 2 MiB test thread")
            .join()
            .expect("2 MiB stack test panicked");
    }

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
            Constant::List(Arc::new(Type::Integer), vec![].into()).ty(),
            Type::List(Arc::new(Type::Integer))
        );
        assert_eq!(
            Constant::Array(Arc::new(Type::ByteString), vec![]).ty(),
            Type::Array(Arc::new(Type::ByteString))
        );
        assert_eq!(
            Constant::Pair(Arc::new(Constant::Bool(false)), Arc::new(Constant::Unit)).ty(),
            Type::Pair(Arc::new(Type::Bool), Arc::new(Type::Unit))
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

    #[test]
    fn shared_arc_type_is_reused_across_nested_lists_and_arrays() {
        let mut tree = Arc::new(Type::Integer);
        for _ in 0..11 {
            tree = Arc::new(Type::Pair(Arc::clone(&tree), Arc::clone(&tree)));
        }

        let inner_list_ty = Arc::new(Type::List(Arc::clone(&tree)));
        let outer_list = Constant::List(
            Arc::clone(&inner_list_ty),
            (0..30_000)
                .map(|_| Constant::List(Arc::clone(&tree), Vec::new().into()))
                .collect(),
        );
        match &outer_list.ty() {
            Type::List(elem) => assert!(Arc::ptr_eq(elem, &inner_list_ty)),
            other => panic!("expected Type::List, got {other:?}"),
        }
        let cloned_list = outer_list.clone();
        match (&outer_list, &cloned_list) {
            (Constant::List(lt, litems), Constant::List(rt, ritems)) => {
                assert!(Arc::ptr_eq(lt, rt));
                assert_eq!(litems.len(), 30_000);
                for (a, b) in litems.iter().zip(ritems.iter()) {
                    match (a, b) {
                        (Constant::List(at, _), Constant::List(bt, _)) => {
                            assert!(Arc::ptr_eq(at, &tree));
                            assert!(Arc::ptr_eq(bt, &tree));
                        }
                        _ => unreachable!(),
                    }
                }
            }
            _ => unreachable!(),
        }

        let outer_list_debug = format!("{outer_list:?}");
        assert!(outer_list_debug.len() < 1024 * 1024);
        assert!(outer_list_debug.starts_with("List(List(Pair("));
        assert!(outer_list_debug.contains("[List([]), List([]),"));

        let inner_arr_ty = Arc::new(Type::Array(Arc::clone(&tree)));
        let outer_arr = Constant::Array(
            Arc::clone(&inner_arr_ty),
            vec![Constant::Array(Arc::clone(&tree), Vec::new()); 128],
        );
        match &outer_arr.ty() {
            Type::Array(elem) => assert!(Arc::ptr_eq(elem, &inner_arr_ty)),
            other => panic!("expected Type::Array, got {other:?}"),
        }
        let cloned_arr = outer_arr.clone();
        assert_eq!(outer_arr, cloned_arr);
        let outer_arr_debug = format!("{outer_arr:?}");
        assert!(outer_arr_debug.len() < 1024 * 1024);
        assert!(outer_arr_debug.starts_with("Array(Array(Pair("));
        assert!(outer_arr_debug.contains("[Array([]), Array([]),"));
    }

    #[test]
    fn constant_debug_elides_matching_nested_types_and_preserves_mismatches() {
        // Standalone containers print their element type.
        let standalone_list = Constant::List(
            Arc::new(Type::Integer),
            vec![
                Constant::Integer(IBig::from(1)),
                Constant::Integer(IBig::from(2)),
            ]
            .into(),
        );
        assert_eq!(
            format!("{standalone_list:?}"),
            "List(Integer, [Integer(1), Integer(2)])"
        );
        let standalone_arr = Constant::Array(
            Arc::new(Type::Bool),
            vec![Constant::Bool(true), Constant::Bool(false)],
        );
        assert_eq!(
            format!("{standalone_arr:?}"),
            "Array(Bool, [Bool(true), Bool(false)])"
        );

        // Shared Arc<Type> matching the enclosing List/Array/Pair type is elided.
        let int_ty = Arc::new(Type::Integer);
        let bool_ty = Arc::new(Type::Bool);
        let nested_list = Constant::List(
            Arc::new(Type::List(Arc::clone(&int_ty))),
            vec![
                Constant::List(
                    Arc::clone(&int_ty),
                    vec![Constant::Integer(IBig::from(1))].into(),
                ),
                Constant::List(Arc::clone(&int_ty), vec![].into()),
            ]
            .into(),
        );
        assert_eq!(
            format!("{nested_list:?}"),
            "List(List(Integer), [List([Integer(1)]), List([])])"
        );

        let nested_arr = Constant::Array(
            Arc::new(Type::Array(Arc::clone(&bool_ty))),
            vec![Constant::Array(
                Arc::clone(&bool_ty),
                vec![Constant::Bool(true)],
            )],
        );
        assert_eq!(
            format!("{nested_arr:?}"),
            "Array(Array(Bool), [Array([Bool(true)])])"
        );

        let pair_elem_ty = Arc::new(Type::Pair(
            Arc::new(Type::List(Arc::clone(&int_ty))),
            Arc::new(Type::Array(Arc::clone(&bool_ty))),
        ));
        let list_of_pairs = Constant::List(
            pair_elem_ty,
            vec![Constant::Pair(
                Arc::new(Constant::List(
                    Arc::clone(&int_ty),
                    vec![Constant::Integer(IBig::from(9))].into(),
                )),
                Arc::new(Constant::Array(
                    Arc::clone(&bool_ty),
                    vec![Constant::Bool(false)],
                )),
            )]
            .into(),
        );
        assert_eq!(
            format!("{list_of_pairs:?}"),
            "List(Pair(List(Integer), Array(Bool)), [Pair(List([Integer(9)]), Array([Bool(false)]))])"
        );

        // Ill-typed, mismatched, or wrong-container nested types stay explicit.
        let ill_typed = Constant::List(
            Arc::new(Type::Integer),
            vec![Constant::List(Arc::new(Type::Bool), vec![].into())].into(),
        );
        assert_eq!(format!("{ill_typed:?}"), "List(Integer, [List(Bool, [])])");

        let mismatched_elem = Constant::List(
            Arc::new(Type::List(Arc::new(Type::Bool))),
            vec![Constant::List(Arc::new(Type::Integer), vec![].into())].into(),
        );
        assert_eq!(
            format!("{mismatched_elem:?}"),
            "List(List(Bool), [List(Integer, [])])"
        );

        let wrong_container = Constant::List(
            Arc::new(Type::List(Arc::clone(&int_ty))),
            vec![Constant::Array(Arc::clone(&int_ty), vec![])].into(),
        );
        assert_eq!(
            format!("{wrong_container:?}"),
            "List(List(Integer), [Array(Integer, [])])"
        );

        let wrong_container_in_arr = Constant::Array(
            Arc::new(Type::Array(Arc::clone(&int_ty))),
            vec![Constant::List(Arc::clone(&int_ty), vec![].into())],
        );
        assert_eq!(
            format!("{wrong_container_in_arr:?}"),
            "Array(Array(Integer), [List(Integer, [])])"
        );

        let mismatched_arr_elem = Constant::Array(
            Arc::new(Type::Array(Arc::new(Type::Bool))),
            vec![Constant::Array(Arc::new(Type::Integer), vec![])],
        );
        assert_eq!(
            format!("{mismatched_arr_elem:?}"),
            "Array(Array(Bool), [Array(Integer, [])])"
        );

        // Structurally equal unshared Arc<Type> is elided identically to shared Arc<Type>.
        let shared_inner = Constant::List(
            Arc::new(Type::List(Arc::clone(&int_ty))),
            vec![Constant::List(Arc::clone(&int_ty), vec![].into())].into(),
        );
        let unshared_inner = Constant::List(
            Arc::new(Type::List(Arc::new(Type::Integer))),
            vec![Constant::List(Arc::new(Type::Integer), vec![].into())].into(),
        );
        assert_eq!(shared_inner, unshared_inner);
        assert_eq!(
            format!("{unshared_inner:?}"),
            "List(List(Integer), [List([])])"
        );
        assert_eq!(format!("{shared_inner:?}"), format!("{unshared_inner:?}"));

        let unshared_arr = Constant::Array(
            Arc::new(Type::Array(Arc::new(Type::Bool))),
            vec![Constant::Array(Arc::new(Type::Bool), vec![])],
        );
        assert_eq!(
            format!("{unshared_arr:?}"),
            "Array(Array(Bool), [Array([])])"
        );

        let unshared_pair_list = Constant::List(
            Arc::new(Type::Pair(
                Arc::new(Type::List(Arc::new(Type::Integer))),
                Arc::new(Type::Array(Arc::new(Type::Bool))),
            )),
            vec![Constant::Pair(
                Arc::new(Constant::List(
                    Arc::new(Type::Integer),
                    vec![Constant::Integer(IBig::from(9))].into(),
                )),
                Arc::new(Constant::Array(
                    Arc::new(Type::Bool),
                    vec![Constant::Bool(false)],
                )),
            )]
            .into(),
        );
        assert_eq!(list_of_pairs, unshared_pair_list);
        assert_eq!(
            format!("{list_of_pairs:?}"),
            format!("{unshared_pair_list:?}")
        );

        // Consecutive identical compound-type mismatches must both print their
        // explicit type (proving TypeEqCache rollback does not poison `seen`),
        // while surrounding matching elements still elide cleanly.
        let expected_compound = Arc::new(Type::List(Arc::new(Type::Pair(
            Arc::new(Type::Integer),
            Arc::new(Type::Bool),
        ))));
        let matching_compound = Arc::new(Type::List(Arc::new(Type::Pair(
            Arc::new(Type::Integer),
            Arc::new(Type::Bool),
        ))));
        let bad_compound = Arc::new(Type::List(Arc::new(Type::Pair(
            Arc::new(Type::Integer),
            Arc::new(Type::Unit),
        ))));
        let consecutive_mismatched_lists = Constant::List(
            Arc::new(Type::List(Arc::clone(&expected_compound))),
            vec![
                Constant::List(Arc::clone(&matching_compound), vec![].into()),
                Constant::List(Arc::clone(&bad_compound), vec![].into()),
                Constant::List(Arc::clone(&bad_compound), vec![].into()),
                Constant::List(Arc::clone(&matching_compound), vec![].into()),
            ]
            .into(),
        );
        assert_eq!(
            format!("{consecutive_mismatched_lists:?}"),
            "List(List(List(Pair(Integer, Bool))), [List([]), List(List(Pair(Integer, Unit)), []), List(List(Pair(Integer, Unit)), []), List([])])"
        );

        let consecutive_mismatched_arrays = Constant::Array(
            Arc::new(Type::Array(Arc::clone(&expected_compound))),
            vec![
                Constant::Array(Arc::clone(&matching_compound), vec![]),
                Constant::Array(Arc::clone(&bad_compound), vec![]),
                Constant::Array(Arc::clone(&bad_compound), vec![]),
                Constant::Array(Arc::clone(&matching_compound), vec![]),
            ],
        );
        assert_eq!(
            format!("{consecutive_mismatched_arrays:?}"),
            "Array(Array(List(Pair(Integer, Bool))), [Array([]), Array(List(Pair(Integer, Unit)), []), Array(List(Pair(Integer, Unit)), []), Array([])])"
        );

        // First-child Pair mismatch leaves the second child queued in `pending`;
        // subsequent matching elements must still elide without stale pending pairs.
        let bad_fst_compound = Arc::new(Type::List(Arc::new(Type::Pair(
            Arc::new(Type::Unit),
            Arc::new(Type::String),
        ))));
        let fst_mismatch_then_match_lists = Constant::List(
            Arc::new(Type::List(Arc::clone(&expected_compound))),
            vec![
                Constant::List(Arc::clone(&bad_fst_compound), vec![].into()),
                Constant::List(Arc::clone(&matching_compound), vec![].into()),
            ]
            .into(),
        );
        assert_eq!(
            format!("{fst_mismatch_then_match_lists:?}"),
            "List(List(List(Pair(Integer, Bool))), [List(List(Pair(Unit, String)), []), List([])])"
        );

        let fst_mismatch_then_match_arrays = Constant::Array(
            Arc::new(Type::Array(Arc::clone(&expected_compound))),
            vec![
                Constant::Array(Arc::clone(&bad_fst_compound), vec![]),
                Constant::Array(Arc::clone(&matching_compound), vec![]),
            ],
        );
        assert_eq!(
            format!("{fst_mismatch_then_match_arrays:?}"),
            "Array(Array(List(Pair(Integer, Bool))), [Array(List(Pair(Unit, String)), []), Array([])])"
        );

        let standalone_pair = Constant::Pair(
            Arc::new(Constant::List(Arc::clone(&int_ty), vec![].into())),
            Arc::new(Constant::Array(Arc::clone(&bool_ty), vec![])),
        );
        assert_eq!(
            format!("{standalone_pair:?}"),
            "Pair(List(Integer, []), Array(Bool, []))"
        );
    }

    #[test]
    fn constant_debug_elides_mkcons_unshared_arcs_within_budget() {
        fn build_tree(height: usize, leaf: Type) -> Arc<Type> {
            if height == 0 {
                return Arc::new(leaf);
            }
            let left = build_tree(height - 1, leaf.clone());
            let right = build_tree(height - 1, leaf);
            Arc::new(Type::Pair(left, right))
        }

        let outer_tree = build_tree(11, Type::Integer);
        let elem_tree = build_tree(11, Type::Integer);
        assert!(!Arc::ptr_eq(&outer_tree, &elem_tree));

        let unshared_list = Constant::List(
            Arc::new(Type::List(Arc::clone(&outer_tree))),
            vec![Constant::List(Arc::clone(&elem_tree), Vec::new().into()); 50_000].into(),
        );
        let unshared_list_debug = format!("{unshared_list:?}");
        assert!(unshared_list_debug.len() < 1024 * 1024);
        assert!(unshared_list_debug.starts_with("List(List(Pair("));
        assert!(unshared_list_debug.contains("[List([]), List([]),"));

        let shared_list = Constant::List(
            Arc::new(Type::List(Arc::clone(&outer_tree))),
            vec![Constant::List(Arc::clone(&outer_tree), Vec::new().into()); 50_000].into(),
        );
        assert_eq!(unshared_list, shared_list);
        assert_eq!(unshared_list_debug, format!("{shared_list:?}"));

        let unshared_arr = Constant::Array(
            Arc::new(Type::Array(Arc::clone(&outer_tree))),
            vec![Constant::Array(Arc::clone(&elem_tree), Vec::new()); 50_000],
        );
        let unshared_arr_debug = format!("{unshared_arr:?}");
        assert!(unshared_arr_debug.len() < 1024 * 1024);
        assert!(unshared_arr_debug.starts_with("Array(Array(Pair("));
        assert!(unshared_arr_debug.contains("[Array([]), Array([]),"));

        let shared_arr = Constant::Array(
            Arc::new(Type::Array(Arc::clone(&outer_tree))),
            vec![Constant::Array(Arc::clone(&outer_tree), Vec::new()); 50_000],
        );
        assert_eq!(unshared_arr, shared_arr);
        assert_eq!(unshared_arr_debug, format!("{shared_arr:?}"));
    }

    #[test]
    fn constant_eq_caches_repeated_types_across_distinct_arcs() {
        fn build_tree(height: usize, leaf: Type) -> Arc<Type> {
            if height == 0 {
                return Arc::new(leaf);
            }
            let left = build_tree(height - 1, leaf.clone());
            let right = build_tree(height - 1, leaf);
            Arc::new(Type::Pair(left, right))
        }

        fn build_outer_list(leaf: Type, count: usize) -> Constant {
            let tree = build_tree(11, leaf);
            let inner_list_ty = Arc::new(Type::List(Arc::clone(&tree)));
            Constant::List(
                inner_list_ty,
                (0..count)
                    .map(|_| Constant::List(Arc::clone(&tree), Vec::new().into()))
                    .collect(),
            )
        }

        let a = build_outer_list(Type::Integer, 30_000);
        let b = build_outer_list(Type::Integer, 30_000);
        let diff_ty = build_outer_list(Type::Bool, 30_000);
        assert_eq!(a, b);
        assert_ne!(a, diff_ty);

        let arr_tree_a = build_tree(11, Type::ByteString);
        let arr_tree_b = build_tree(11, Type::ByteString);
        let arr_a = Constant::Array(
            Arc::new(Type::Array(Arc::clone(&arr_tree_a))),
            vec![Constant::Array(Arc::clone(&arr_tree_a), Vec::new()); 10_000],
        );
        let arr_b = Constant::Array(
            Arc::new(Type::Array(Arc::clone(&arr_tree_b))),
            vec![Constant::Array(Arc::clone(&arr_tree_b), Vec::new()); 10_000],
        );
        assert_eq!(arr_a, arr_b);

        // Exercise every Type variant through cached equality with distinct Arc allocations.
        let all_types = || {
            vec![
                Type::Integer,
                Type::ByteString,
                Type::String,
                Type::Unit,
                Type::Bool,
                Type::Data,
                Type::Bls12_381G1Element,
                Type::Bls12_381G2Element,
                Type::Bls12_381MlResult,
                Type::Value,
                Type::List(Arc::new(Type::Integer)),
                Type::Array(Arc::new(Type::Integer)),
                Type::Pair(Arc::new(Type::Integer), Arc::new(Type::Bool)),
            ]
        };
        for (i, ta) in all_types().into_iter().enumerate() {
            for (j, tb) in all_types().into_iter().enumerate() {
                let ca = Constant::List(Arc::new(ta.clone()), Vec::new().into());
                let cb = Constant::List(Arc::new(tb), Vec::new().into());
                assert_eq!(ca == cb, i == j);
            }
        }

        // Compound type mismatches in fst, snd, List, Array, and later inner items.
        assert_ne!(
            Constant::List(
                Arc::new(Type::Pair(Arc::new(Type::Integer), Arc::new(Type::Bool))),
                Vec::new().into(),
            ),
            Constant::List(
                Arc::new(Type::Pair(Arc::new(Type::Integer), Arc::new(Type::Unit))),
                Vec::new().into(),
            ),
        );
        assert_ne!(
            Constant::List(
                Arc::new(Type::Pair(Arc::new(Type::Integer), Arc::new(Type::Bool))),
                Vec::new().into(),
            ),
            Constant::List(
                Arc::new(Type::Pair(Arc::new(Type::Unit), Arc::new(Type::Bool))),
                Vec::new().into(),
            ),
        );
        assert_ne!(
            Constant::List(
                Arc::new(Type::List(Arc::new(Type::Integer))),
                Vec::new().into()
            ),
            Constant::List(
                Arc::new(Type::List(Arc::new(Type::Bool))),
                Vec::new().into()
            ),
        );
        assert_ne!(
            Constant::List(
                Arc::new(Type::Array(Arc::new(Type::Integer))),
                Vec::new().into()
            ),
            Constant::List(
                Arc::new(Type::Array(Arc::new(Type::Bool))),
                Vec::new().into()
            ),
        );
        let shared_inner = Constant::List(
            Arc::new(Type::List(Arc::new(Type::Integer))),
            vec![
                Constant::List(Arc::new(Type::Integer), Vec::new().into()),
                Constant::List(Arc::new(Type::Integer), Vec::new().into()),
            ]
            .into(),
        );
        let mismatched_second_inner = Constant::List(
            Arc::new(Type::List(Arc::new(Type::Integer))),
            vec![
                Constant::List(Arc::new(Type::Integer), Vec::new().into()),
                Constant::List(Arc::new(Type::Bool), Vec::new().into()),
            ]
            .into(),
        );
        assert_ne!(shared_inner, mismatched_second_inner);
    }

    #[test]
    fn term_eq_covers_all_variants_fields_and_mismatches() {
        // Term::Constant with distinct Arc<Constant> allocations.
        let c1 = Term::Constant(Arc::new(Constant::Integer(IBig::from(42))));
        let c2 = Term::Constant(Arc::new(Constant::Integer(IBig::from(42))));
        let c3 = Term::Constant(Arc::new(Constant::Integer(IBig::from(43))));
        assert_eq!(c1, c2);
        assert_ne!(c1, c3);

        // Term::Builtin equality and inequality.
        assert_eq!(
            Term::Builtin(DefaultFunction::AddInteger),
            Term::Builtin(DefaultFunction::AddInteger)
        );
        assert_ne!(
            Term::Builtin(DefaultFunction::AddInteger),
            Term::Builtin(DefaultFunction::SubtractInteger)
        );

        // Term::Apply function vs argument inequality.
        let app = Term::Apply {
            function: Arc::new(Term::Var(1)),
            argument: Arc::new(Term::Var(2)),
        };
        assert_eq!(
            app,
            Term::Apply {
                function: Arc::new(Term::Var(1)),
                argument: Arc::new(Term::Var(2)),
            }
        );
        assert_ne!(
            app,
            Term::Apply {
                function: Arc::new(Term::Var(9)),
                argument: Arc::new(Term::Var(2)),
            }
        );
        assert_ne!(
            app,
            Term::Apply {
                function: Arc::new(Term::Var(1)),
                argument: Arc::new(Term::Var(9)),
            }
        );

        // Term::Constr tag, field count, and multi-field order.
        let constr = Term::Constr {
            tag: 1,
            fields: vec![Arc::new(Term::Var(1)), Arc::new(Term::Var(2))],
        };
        assert_eq!(
            constr,
            Term::Constr {
                tag: 1,
                fields: vec![Arc::new(Term::Var(1)), Arc::new(Term::Var(2))],
            }
        );
        assert_ne!(
            constr,
            Term::Constr {
                tag: 2,
                fields: vec![Arc::new(Term::Var(1)), Arc::new(Term::Var(2))],
            }
        );
        assert_ne!(
            constr,
            Term::Constr {
                tag: 1,
                fields: vec![Arc::new(Term::Var(1))],
            }
        );
        assert_ne!(
            constr,
            Term::Constr {
                tag: 1,
                fields: vec![Arc::new(Term::Var(2)), Arc::new(Term::Var(1))],
            }
        );

        // Term::Case scrutinee, branch count, and multi-branch order.
        let case = Term::Case {
            scrutinee: Arc::new(Term::Var(1)),
            branches: vec![Arc::new(Term::Var(2)), Arc::new(Term::Var(3))],
        };
        assert_eq!(
            case,
            Term::Case {
                scrutinee: Arc::new(Term::Var(1)),
                branches: vec![Arc::new(Term::Var(2)), Arc::new(Term::Var(3))],
            }
        );
        assert_ne!(
            case,
            Term::Case {
                scrutinee: Arc::new(Term::Var(9)),
                branches: vec![Arc::new(Term::Var(2)), Arc::new(Term::Var(3))],
            }
        );
        assert_ne!(
            case,
            Term::Case {
                scrutinee: Arc::new(Term::Var(1)),
                branches: vec![Arc::new(Term::Var(2))],
            }
        );
        assert_ne!(
            case,
            Term::Case {
                scrutinee: Arc::new(Term::Var(1)),
                branches: vec![Arc::new(Term::Var(3)), Arc::new(Term::Var(2))],
            }
        );

        // Cross-variant inequality.
        let variants = [
            Term::Var(1),
            Term::Delay(Arc::new(Term::Var(1))),
            Term::Lambda(Arc::new(Term::Var(1))),
            Term::Force(Arc::new(Term::Var(1))),
            Term::Apply {
                function: Arc::new(Term::Var(1)),
                argument: Arc::new(Term::Var(1)),
            },
            Term::Constant(Arc::new(Constant::Unit)),
            Term::Error,
            Term::Builtin(DefaultFunction::AddInteger),
            Term::Constr {
                tag: 0,
                fields: Vec::new(),
            },
            Term::Case {
                scrutinee: Arc::new(Term::Error),
                branches: Vec::new(),
            },
        ];
        for (i, a) in variants.iter().enumerate() {
            for (j, b) in variants.iter().enumerate() {
                assert_eq!(a == b, i == j);
            }
        }
    }

    #[test]
    fn type_hash_distinguishes_variants_and_pair_order() {
        let list_int = Type::List(Arc::new(Type::Integer));
        let arr_int = Type::Array(Arc::new(Type::Integer));
        assert_ne!(hash_of(&list_int), hash_of(&arr_int));

        let pair_ib = Type::Pair(Arc::new(Type::Integer), Arc::new(Type::Bool));
        let pair_bi = Type::Pair(Arc::new(Type::Bool), Arc::new(Type::Integer));
        assert_ne!(hash_of(&pair_ib), hash_of(&pair_bi));

        let distinct_types = [
            Type::Integer,
            Type::ByteString,
            Type::String,
            Type::Unit,
            Type::Bool,
            Type::Data,
            Type::Bls12_381G1Element,
            Type::Bls12_381G2Element,
            Type::Bls12_381MlResult,
            Type::Value,
            list_int,
            arr_int,
            pair_ib,
            pair_bi,
        ];
        let hashes: HashSet<u64> = distinct_types.iter().map(hash_of).collect();
        assert_eq!(hashes.len(), distinct_types.len());
    }

    #[test]
    fn constant_eq_covers_all_variants_types_lengths_and_order() {
        // List: element type, length, and multi-element order.
        let list_12 = Constant::List(
            Arc::new(Type::Integer),
            vec![
                Constant::Integer(IBig::from(1)),
                Constant::Integer(IBig::from(2)),
            ]
            .into(),
        );
        assert_eq!(
            list_12,
            Constant::List(
                Arc::new(Type::Integer),
                vec![
                    Constant::Integer(IBig::from(1)),
                    Constant::Integer(IBig::from(2)),
                ]
                .into(),
            )
        );
        assert_ne!(
            list_12,
            Constant::List(
                Arc::new(Type::Integer),
                vec![
                    Constant::Integer(IBig::from(2)),
                    Constant::Integer(IBig::from(1)),
                ]
                .into(),
            )
        );
        assert_ne!(
            list_12,
            Constant::List(
                Arc::new(Type::Integer),
                vec![Constant::Integer(IBig::from(1))].into(),
            )
        );
        assert_ne!(
            Constant::List(Arc::new(Type::Integer), vec![].into()),
            Constant::List(Arc::new(Type::Bool), vec![].into()),
        );

        // Array: element type, length, and multi-element order.
        let arr_12 = Constant::Array(
            Arc::new(Type::Integer),
            vec![
                Constant::Integer(IBig::from(1)),
                Constant::Integer(IBig::from(2)),
            ],
        );
        assert_eq!(
            arr_12,
            Constant::Array(
                Arc::new(Type::Integer),
                vec![
                    Constant::Integer(IBig::from(1)),
                    Constant::Integer(IBig::from(2)),
                ],
            )
        );
        assert_ne!(
            arr_12,
            Constant::Array(
                Arc::new(Type::Integer),
                vec![
                    Constant::Integer(IBig::from(2)),
                    Constant::Integer(IBig::from(1)),
                ],
            )
        );
        assert_ne!(
            arr_12,
            Constant::Array(
                Arc::new(Type::Integer),
                vec![Constant::Integer(IBig::from(1))],
            )
        );
        assert_ne!(
            Constant::Array(Arc::new(Type::Integer), vec![]),
            Constant::Array(Arc::new(Type::Bool), vec![]),
        );

        // Cross-variant mismatch (including List vs Array with identical type and items).
        assert_ne!(list_12, arr_12);
        assert_ne!(Constant::Unit, Constant::Bool(false));
        assert_ne!(
            Constant::Integer(IBig::from(0)),
            Constant::ByteString(vec![])
        );
        assert_ne!(
            Constant::String(String::new()),
            Constant::ByteString(vec![])
        );

        // Pair equality and fst/snd inequality.
        let pair_12 = Constant::Pair(
            Arc::new(Constant::Integer(IBig::from(1))),
            Arc::new(Constant::Integer(IBig::from(2))),
        );
        assert_eq!(
            pair_12,
            Constant::Pair(
                Arc::new(Constant::Integer(IBig::from(1))),
                Arc::new(Constant::Integer(IBig::from(2))),
            )
        );
        assert_ne!(
            pair_12,
            Constant::Pair(
                Arc::new(Constant::Integer(IBig::from(9))),
                Arc::new(Constant::Integer(IBig::from(2))),
            )
        );
        assert_ne!(
            pair_12,
            Constant::Pair(
                Arc::new(Constant::Integer(IBig::from(1))),
                Arc::new(Constant::Integer(IBig::from(9))),
            )
        );

        // Leaf variants: equality and inequality.
        assert_eq!(Constant::Bool(true), Constant::Bool(true));
        assert_ne!(Constant::Bool(true), Constant::Bool(false));

        assert_eq!(
            Constant::String("abc".into()),
            Constant::String("abc".into())
        );
        assert_ne!(
            Constant::String("abc".into()),
            Constant::String("abd".into())
        );

        assert_eq!(
            Constant::Bls12_381G1Element(Bls12_381G1Element::from_compressed([1; 48])),
            Constant::Bls12_381G1Element(Bls12_381G1Element::from_compressed([1; 48])),
        );
        assert_ne!(
            Constant::Bls12_381G1Element(Bls12_381G1Element::from_compressed([1; 48])),
            Constant::Bls12_381G1Element(Bls12_381G1Element::from_compressed([2; 48])),
        );

        assert_eq!(
            Constant::Bls12_381G2Element(Bls12_381G2Element::from_compressed([1; 96])),
            Constant::Bls12_381G2Element(Bls12_381G2Element::from_compressed([1; 96])),
        );
        assert_ne!(
            Constant::Bls12_381G2Element(Bls12_381G2Element::from_compressed([1; 96])),
            Constant::Bls12_381G2Element(Bls12_381G2Element::from_compressed([2; 96])),
        );

        assert_eq!(
            Constant::Bls12_381MlResult(Bls12_381MlResult::from_bytes(vec![1, 2])),
            Constant::Bls12_381MlResult(Bls12_381MlResult::from_bytes(vec![1, 2])),
        );
        assert_ne!(
            Constant::Bls12_381MlResult(Bls12_381MlResult::from_bytes(vec![1, 2])),
            Constant::Bls12_381MlResult(Bls12_381MlResult::from_bytes(vec![1, 3])),
        );

        let mut tokens1 = BTreeMap::new();
        tokens1.insert(b"tok".to_vec(), 5);
        let mut map1 = BTreeMap::new();
        map1.insert(b"pol".to_vec(), tokens1);
        let val1 = Constant::Value(Value(map1.clone()));
        let val1_copy = Constant::Value(Value(map1));
        assert_eq!(val1, val1_copy);
        assert_ne!(val1, Constant::Value(Value::empty()));
    }

    #[test]
    fn constant_clone_preserves_multi_element_order_and_nesting() {
        let list = Constant::List(
            Arc::new(Type::Integer),
            vec![
                Constant::Integer(IBig::from(1)),
                Constant::Integer(IBig::from(2)),
                Constant::Integer(IBig::from(3)),
            ]
            .into(),
        );
        let cloned_list = list.clone();
        assert_eq!(cloned_list, list);
        match &cloned_list {
            Constant::List(_, items) => {
                assert_eq!(items.len(), 3);
                let items: Vec<&Constant> = items.iter().collect();
                assert_eq!(*items[0], Constant::Integer(IBig::from(1)));
                assert_eq!(*items[1], Constant::Integer(IBig::from(2)));
                assert_eq!(*items[2], Constant::Integer(IBig::from(3)));
            }
            other => panic!("expected Constant::List, got {other:?}"),
        }

        let arr = Constant::Array(
            Arc::new(Type::String),
            vec![
                Constant::String("a".into()),
                Constant::String("b".into()),
                Constant::String("c".into()),
            ],
        );
        let cloned_arr = arr.clone();
        assert_eq!(cloned_arr, arr);
        match &cloned_arr {
            Constant::Array(_, items) => {
                assert_eq!(items.len(), 3);
                assert_eq!(items[0], Constant::String("a".into()));
                assert_eq!(items[1], Constant::String("b".into()));
                assert_eq!(items[2], Constant::String("c".into()));
            }
            other => panic!("expected Constant::Array, got {other:?}"),
        }

        let nested = Constant::List(
            Arc::new(Type::Pair(
                Arc::new(Type::Integer),
                Arc::new(Type::Array(Arc::new(Type::ByteString))),
            )),
            (1u8..=3)
                .map(|k| {
                    Constant::Pair(
                        Arc::new(Constant::Integer(IBig::from(k))),
                        Arc::new(Constant::Array(
                            Arc::new(Type::ByteString),
                            vec![
                                Constant::ByteString(vec![k]),
                                Constant::ByteString(vec![k + 10]),
                            ],
                        )),
                    )
                })
                .collect(),
        );
        let cloned_nested = nested.clone();
        assert_eq!(cloned_nested, nested);
        match &cloned_nested {
            Constant::List(_, items) => {
                assert_eq!(items.len(), 3);
                for (idx, item) in items.iter().enumerate() {
                    let k = (idx + 1) as u8;
                    match item {
                        Constant::Pair(fst, snd) => {
                            assert_eq!(**fst, Constant::Integer(IBig::from(k)));
                            match snd.as_ref() {
                                Constant::Array(_, bytes) => {
                                    assert_eq!(bytes.len(), 2);
                                    assert_eq!(bytes[0], Constant::ByteString(vec![k]));
                                    assert_eq!(bytes[1], Constant::ByteString(vec![k + 10]));
                                }
                                other => panic!("expected Constant::Array, got {other:?}"),
                            }
                        }
                        other => panic!("expected Constant::Pair, got {other:?}"),
                    }
                }
            }
            other => panic!("expected Constant::List, got {other:?}"),
        }
    }

    #[test]
    fn constant_ty_preserves_asymmetric_nested_pair_structure() {
        let nested = Constant::Pair(
            Arc::new(Constant::Pair(
                Arc::new(Constant::Pair(
                    Arc::new(Constant::Integer(IBig::from(1))),
                    Arc::new(Constant::Unit),
                )),
                Arc::new(Constant::ByteString(vec![2])),
            )),
            Arc::new(Constant::Pair(
                Arc::new(Constant::Bool(true)),
                Arc::new(Constant::List(
                    Arc::new(Type::Data),
                    vec![Constant::Data(PlutusData::BigInt(BigInt::Int(Int::from(
                        3,
                    ))))]
                    .into(),
                )),
            )),
        );
        let expected = Type::Pair(
            Arc::new(Type::Pair(
                Arc::new(Type::Pair(Arc::new(Type::Integer), Arc::new(Type::Unit))),
                Arc::new(Type::ByteString),
            )),
            Arc::new(Type::Pair(
                Arc::new(Type::Bool),
                Arc::new(Type::List(Arc::new(Type::Data))),
            )),
        );
        assert_eq!(nested.ty(), expected);

        let left_assoc = Constant::Pair(
            Arc::new(Constant::Pair(
                Arc::new(Constant::Integer(IBig::from(1))),
                Arc::new(Constant::Bool(true)),
            )),
            Arc::new(Constant::Unit),
        );
        let right_assoc = Constant::Pair(
            Arc::new(Constant::Integer(IBig::from(1))),
            Arc::new(Constant::Pair(
                Arc::new(Constant::Bool(true)),
                Arc::new(Constant::Unit),
            )),
        );
        assert_eq!(
            left_assoc.ty(),
            Type::Pair(
                Arc::new(Type::Pair(Arc::new(Type::Integer), Arc::new(Type::Bool))),
                Arc::new(Type::Unit),
            )
        );
        assert_eq!(
            right_assoc.ty(),
            Type::Pair(
                Arc::new(Type::Integer),
                Arc::new(Type::Pair(Arc::new(Type::Bool), Arc::new(Type::Unit))),
            )
        );
        assert_ne!(left_assoc.ty(), right_assoc.ty());
    }

    #[test]
    fn debug_and_hash_match_structural_semantics() {
        let data = PlutusData::Constr(Constr {
            tag: 102,
            any_constructor: Some(9),
            fields: MaybeIndefArray::Indef(vec![
                PlutusData::Array(MaybeIndefArray::Def(vec![
                    PlutusData::BigInt(BigInt::Int(Int::from(-3))),
                    PlutusData::BoundedBytes(vec![0xab, 0xcd].into()),
                ])),
                PlutusData::Map(KeyValuePairs::Indef(vec![(
                    PlutusData::BigInt(BigInt::Int(Int::from(1))),
                    PlutusData::Array(MaybeIndefArray::Indef(vec![])),
                )])),
                PlutusData::Map(KeyValuePairs::Def(vec![(
                    PlutusData::BoundedBytes(vec![1].into()),
                    PlutusData::Constr(Constr {
                        tag: 121,
                        any_constructor: None,
                        fields: MaybeIndefArray::Def(vec![]),
                    }),
                )])),
            ]),
        });
        assert_eq!(
            format!("{:?}", Constant::Data(data.clone())),
            format!("Data({data:?})")
        );

        let t1 = Type::Pair(
            Arc::new(Type::List(Arc::new(Type::Integer))),
            Arc::new(Type::Array(Arc::new(Type::ByteString))),
        );
        let t2 = Type::Pair(
            Arc::new(Type::List(Arc::new(Type::Integer))),
            Arc::new(Type::Array(Arc::new(Type::ByteString))),
        );
        let t3 = Type::Pair(
            Arc::new(Type::List(Arc::new(Type::Integer))),
            Arc::new(Type::Array(Arc::new(Type::String))),
        );
        assert_eq!(t1, t2);
        assert_eq!(hash_of(&t1), hash_of(&t2));
        assert_ne!(t1, t3);
        assert_eq!(format!("{t1:?}"), "Pair(List(Integer), Array(ByteString))");

        let term = Term::Case {
            scrutinee: Arc::new(Term::Constr {
                tag: 2,
                fields: vec![
                    Arc::new(Term::Var(1)),
                    Arc::new(Term::Apply {
                        function: Arc::new(Term::Force(Arc::new(Term::Builtin(
                            DefaultFunction::HeadList,
                        )))),
                        argument: Arc::new(Term::Delay(Arc::new(Term::Lambda(Arc::new(
                            Term::Error,
                        ))))),
                    }),
                ],
            }),
            branches: vec![
                Arc::new(Term::Constant(Arc::new(Constant::Unit))),
                Arc::new(Term::Var(2)),
            ],
        };
        assert_eq!(
            format!("{term:?}"),
            "Case { scrutinee: Constr { tag: 2, fields: [Var(1), Apply { function: Force(Builtin(HeadList)), argument: Delay(Lambda(Error)) }] }, branches: [Constant(Unit), Var(2)] }"
        );
    }

    #[test]
    fn deep_terms_survive_2mib_stack() {
        run_on_2mib_stack(|| {
            fn build_mixed(depth: usize, leaf: Term) -> Term {
                let mut cur = leaf;
                for i in 0..depth {
                    let arc = Arc::new(cur);
                    cur = match i % 7 {
                        0 => Term::Delay(arc),
                        1 => Term::Lambda(arc),
                        2 => Term::Force(arc),
                        3 => Term::Apply {
                            function: arc,
                            argument: Arc::new(Term::Var(1)),
                        },
                        4 => Term::Apply {
                            function: Arc::new(Term::Builtin(DefaultFunction::AddInteger)),
                            argument: arc,
                        },
                        5 => Term::Constr {
                            tag: 0,
                            fields: vec![arc],
                        },
                        _ => Term::Case {
                            scrutinee: Arc::new(Term::Error),
                            branches: vec![arc],
                        },
                    };
                }
                cur
            }

            let depth = MAX_DECODE_DEPTH;
            let t1 = build_mixed(depth, Term::Var(1));
            let t2 = build_mixed(depth, Term::Var(1));
            let t3 = build_mixed(depth, Term::Var(2));
            let build_scrutinee_chain = |leaf: Term| {
                let mut chain = leaf;
                for _ in 0..depth {
                    chain = Term::Case {
                        scrutinee: Arc::new(chain),
                        branches: Vec::new(),
                    };
                }
                chain
            };
            let scrutinee_chain = build_scrutinee_chain(Term::Error);
            let scrutinee_chain2 = build_scrutinee_chain(Term::Error);
            let scrutinee_chain3 = build_scrutinee_chain(Term::Var(1));

            assert_eq!(t1, t2);
            assert_ne!(t1, t3);
            assert_eq!(t1, t1.clone());
            assert!(format!("{t1:?}").contains("Var(1)"));
            assert_eq!(scrutinee_chain, scrutinee_chain2);
            assert_ne!(scrutinee_chain, scrutinee_chain3);
            assert!(format!("{scrutinee_chain:?}").contains("Error"));

            drop(scrutinee_chain3);
            drop(scrutinee_chain2);
            drop(scrutinee_chain);
            drop(t3);
            drop(t2);
            drop(t1);
        });
    }

    #[test]
    fn deep_types_and_constants_survive_2mib_stack() {
        run_on_2mib_stack(|| {
            let depth = MAX_DECODE_DEPTH;

            // Deep Type::List / Type::Array / Type::Pair
            let build_type = |leaf: Type| {
                let mut ty = leaf;
                for i in 0..depth {
                    ty = match i % 3 {
                        0 => Type::List(Arc::new(ty)),
                        1 => Type::Array(Arc::new(ty)),
                        _ => Type::Pair(Arc::new(ty), Arc::new(Type::Unit)),
                    };
                }
                ty
            };
            let ty1 = build_type(Type::Integer);
            let ty2 = build_type(Type::Integer);
            let ty3 = build_type(Type::Bool);
            assert_eq!(ty1, ty2);
            assert_ne!(ty1, ty3);
            assert_eq!(hash_of(&ty1), hash_of(&ty2));
            assert_eq!(ty1, ty1.clone());
            assert!(format!("{ty1:?}").contains("Integer"));
            let ty1_arc = Arc::new(ty1);
            let ty2_arc = Arc::new(ty2);
            let ty3_arc = Arc::new(ty3);
            let ty_list1 = Constant::List(Arc::clone(&ty1_arc), Vec::new().into());
            let ty_list2 = Constant::List(Arc::clone(&ty2_arc), Vec::new().into());
            let ty_list3 = Constant::List(Arc::clone(&ty3_arc), Vec::new().into());
            assert_eq!(ty_list1, ty_list2);
            assert_ne!(ty_list1, ty_list3);
            let ty_arr1 = Constant::Array(Arc::clone(&ty1_arc), Vec::new());
            let ty_arr2 = Constant::Array(Arc::clone(&ty2_arc), Vec::new());
            let ty_arr3 = Constant::Array(Arc::clone(&ty3_arc), Vec::new());
            assert_eq!(ty_arr1, ty_arr2);
            assert_ne!(ty_arr1, ty_arr3);
            drop(ty_arr3);
            drop(ty_arr2);
            drop(ty_arr1);
            drop(ty_list3);
            drop(ty_list2);
            drop(ty_list1);
            drop(ty3_arc);
            drop(ty2_arc);
            drop(ty1_arc);

            // Deep right-nested Type::Pair (eq/hash/debug/drop + TypeEqCache on Constant)
            let build_right_pair_type = |leaf: Type| {
                let mut ty = leaf;
                for _ in 0..depth {
                    ty = Type::Pair(Arc::new(Type::Unit), Arc::new(ty));
                }
                ty
            };
            let rpair1 = build_right_pair_type(Type::Integer);
            let rpair2 = build_right_pair_type(Type::Integer);
            let rpair3 = build_right_pair_type(Type::Bool);
            assert_eq!(rpair1, rpair2);
            assert_ne!(rpair1, rpair3);
            assert_eq!(hash_of(&rpair1), hash_of(&rpair2));
            assert_ne!(hash_of(&rpair1), hash_of(&rpair3));
            assert!(format!("{rpair1:?}").contains("Integer"));
            let rpair1_arc = Arc::new(rpair1);
            let rpair2_arc = Arc::new(rpair2);
            let rpair3_arc = Arc::new(rpair3);
            let rpair_list1 = Constant::List(Arc::clone(&rpair1_arc), Vec::new().into());
            let rpair_list2 = Constant::List(Arc::clone(&rpair2_arc), Vec::new().into());
            let rpair_list3 = Constant::List(Arc::clone(&rpair3_arc), Vec::new().into());
            assert_eq!(rpair_list1, rpair_list2);
            assert_ne!(rpair_list1, rpair_list3);
            let rpair_arr1 = Constant::Array(Arc::clone(&rpair1_arc), Vec::new());
            let rpair_arr2 = Constant::Array(Arc::clone(&rpair2_arc), Vec::new());
            let rpair_arr3 = Constant::Array(Arc::clone(&rpair3_arc), Vec::new());
            assert_eq!(rpair_arr1, rpair_arr2);
            assert_ne!(rpair_arr1, rpair_arr3);
            let nested_rpair_list = Constant::List(
                Arc::new(Type::List(Arc::clone(&rpair1_arc))),
                vec![Constant::List(Arc::clone(&rpair2_arc), Vec::new().into())].into(),
            );
            assert!(format!("{nested_rpair_list:?}").ends_with(", [List([])])"));
            drop(nested_rpair_list);
            drop(rpair_arr3);
            drop(rpair_arr2);
            drop(rpair_arr1);
            drop(rpair_list3);
            drop(rpair_list2);
            drop(rpair_list1);
            drop(rpair3_arc);
            drop(rpair2_arc);
            drop(rpair1_arc);

            // Deep Constant::List (nested typed chain + debug/clone/eq/ty/drop)
            let build_typed_list = |leaf_ty: Type, leaf: Constant| {
                let mut list_ty = Arc::new(leaf_ty);
                let mut typed_list = leaf;
                for _ in 0..depth {
                    typed_list = Constant::List(Arc::clone(&list_ty), vec![typed_list].into());
                    list_ty = Arc::new(Type::List(list_ty));
                }
                (typed_list, list_ty)
            };
            let (typed_list, list_ty) =
                build_typed_list(Type::Integer, Constant::Integer(IBig::from(1)));
            let (typed_list2, list_ty2) =
                build_typed_list(Type::Integer, Constant::Integer(IBig::from(1)));
            let (typed_list3, list_ty3) =
                build_typed_list(Type::Integer, Constant::Integer(IBig::from(2)));
            let (typed_list_bool, list_ty_bool) =
                build_typed_list(Type::Bool, Constant::Bool(true));
            assert_eq!(typed_list.ty(), *list_ty);
            let typed_list_clone = typed_list.clone();
            assert_eq!(typed_list, typed_list_clone);
            assert_eq!(typed_list, typed_list2);
            assert_ne!(typed_list, typed_list3);
            assert_ne!(typed_list, typed_list_bool);
            let typed_list_debug = format!("{typed_list:?}");
            assert!(typed_list_debug.len() < 1024 * 1024);
            assert!(typed_list_debug.contains("Integer(1)"));
            drop(typed_list_clone);
            drop(typed_list_bool);
            drop(list_ty_bool);
            drop(typed_list3);
            drop(list_ty3);
            drop(typed_list2);
            drop(list_ty2);
            drop(typed_list);
            drop(list_ty);

            let elem_ty = Arc::new(Type::Integer);
            let mut list1 = Constant::Integer(IBig::from(7));
            let mut list2 = Constant::Integer(IBig::from(8));
            for _ in 0..depth {
                list1 = Constant::List(Arc::clone(&elem_ty), vec![list1].into());
                list2 = Constant::List(Arc::clone(&elem_ty), vec![list2].into());
            }
            assert_eq!(list1, list1.clone());
            assert_ne!(list1, list2);
            assert!(format!("{list1:?}").contains("Integer(7)"));
            drop(list2);
            drop(list1);

            // Deep Constant::Array
            let mut arr1 = Constant::ByteString(vec![1]);
            let mut arr2 = Constant::ByteString(vec![2]);
            let bs_ty = Arc::new(Type::ByteString);
            for _ in 0..depth {
                arr1 = Constant::Array(Arc::clone(&bs_ty), vec![arr1]);
                arr2 = Constant::Array(Arc::clone(&bs_ty), vec![arr2]);
            }
            assert_eq!(arr1.ty(), Type::Array(Arc::clone(&bs_ty)));
            assert_eq!(arr1, arr1.clone());
            assert_ne!(arr1, arr2);
            assert!(format!("{arr1:?}").contains("ByteString([1])"));
            drop(arr2);
            drop(arr1);

            // Deep Constant::Pair (alternating left/right spine)
            let build_pair = |leaf: Constant| {
                let mut pair = leaf;
                for i in 0..depth {
                    pair = if i % 2 == 0 {
                        Constant::Pair(Arc::new(pair), Arc::new(Constant::Unit))
                    } else {
                        Constant::Pair(Arc::new(Constant::Bool(true)), Arc::new(pair))
                    };
                }
                pair
            };
            let mut expected_pair_ty = Type::Integer;
            for i in 0..depth {
                expected_pair_ty = if i % 2 == 0 {
                    Type::Pair(Arc::new(expected_pair_ty), Arc::new(Type::Unit))
                } else {
                    Type::Pair(Arc::new(Type::Bool), Arc::new(expected_pair_ty))
                };
            }
            let pair1 = build_pair(Constant::Integer(IBig::from(1)));
            let pair2 = build_pair(Constant::Integer(IBig::from(2)));
            let pair_ty = pair1.ty();
            let pair2_ty = pair2.ty();
            assert_eq!(pair_ty, expected_pair_ty);
            assert_eq!(pair_ty, pair2_ty);
            assert_eq!(pair1, pair1.clone());
            assert_ne!(pair1, pair2);
            assert!(format!("{pair1:?}").contains("Integer(1)"));
            assert!(format!("{pair_ty:?}").contains("Integer"));
            drop(expected_pair_ty);
            drop(pair2_ty);
            drop(pair_ty);
            drop(pair2);
            drop(pair1);

            // Deep Constant::Data(PlutusData)
            let build_data = |leaf: PlutusData| {
                let mut data = leaf;
                for i in 0..depth {
                    data = match i % 3 {
                        0 => PlutusData::Array(MaybeIndefArray::Def(vec![data])),
                        1 => PlutusData::Map(KeyValuePairs::Def(vec![(
                            PlutusData::BigInt(BigInt::Int(Int::from(0))),
                            data,
                        )])),
                        _ => PlutusData::Constr(Constr {
                            tag: 121,
                            any_constructor: None,
                            fields: MaybeIndefArray::Indef(vec![data]),
                        }),
                    };
                }
                Constant::Data(data)
            };
            let data1 = build_data(PlutusData::BigInt(BigInt::Int(Int::from(1))));
            let data2 = build_data(PlutusData::BigInt(BigInt::Int(Int::from(2))));
            assert_eq!(data1.ty(), Type::Data);
            assert_eq!(data1, data1.clone());
            assert_ne!(data1, data2);
            assert!(format!("{data1:?}").contains("BigInt"));
            drop(data2);
            drop(data1);

            // Deep Constant::Data(PlutusData::Map) nested in key position
            let build_map_key_data = |leaf: PlutusData| {
                let mut data = leaf;
                for i in 0..depth {
                    let entry = vec![(data, PlutusData::BigInt(BigInt::Int(Int::from(0))))];
                    data = if i % 2 == 0 {
                        PlutusData::Map(KeyValuePairs::Def(entry))
                    } else {
                        PlutusData::Map(KeyValuePairs::Indef(entry))
                    };
                }
                Constant::Data(data)
            };
            let map_key1 = build_map_key_data(PlutusData::BigInt(BigInt::Int(Int::from(1))));
            let map_key2 = build_map_key_data(PlutusData::BigInt(BigInt::Int(Int::from(1))));
            let map_key3 = build_map_key_data(PlutusData::BigInt(BigInt::Int(Int::from(2))));
            assert_eq!(map_key1, map_key2);
            assert_eq!(map_key1, map_key1.clone());
            assert_ne!(map_key1, map_key3);
            assert!(format!("{map_key1:?}").contains("BigInt"));
            drop(map_key3);
            drop(map_key2);
            drop(map_key1);
        });
    }
}
