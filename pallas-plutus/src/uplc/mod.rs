//! Syntax of Untyped Plutus Core (UPLC) and ledger version types.
//!
//! Models the abstract syntax in `untyped-grammar.tex`, the default constant
//! universe in `PlutusCore.Default.Universe`, and the built-in functions in
//! `PlutusCore.Default.Builtins` (Plutus tag `1.73.0.0`).

mod builtin;
mod traits;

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
    List(Arc<Type>, Vec<Constant>),
    /// Heterogeneous pair of constants.
    Pair(Box<Constant>, Box<Constant>),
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
            Constant::List(Arc::new(Type::Integer), vec![]).ty(),
            Type::List(Arc::new(Type::Integer))
        );
        assert_eq!(
            Constant::Array(Arc::new(Type::ByteString), vec![]).ty(),
            Type::Array(Arc::new(Type::ByteString))
        );
        assert_eq!(
            Constant::Pair(Box::new(Constant::Bool(false)), Box::new(Constant::Unit)).ty(),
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
                .map(|_| Constant::List(Arc::clone(&tree), Vec::new()))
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
            let mut scrutinee_chain = Term::Error;
            for _ in 0..depth {
                scrutinee_chain = Term::Case {
                    scrutinee: Arc::new(scrutinee_chain),
                    branches: Vec::new(),
                };
            }

            assert_eq!(t1, t2);
            assert_ne!(t1, t3);
            assert_eq!(t1, t1.clone());
            assert!(format!("{t1:?}").contains("Var(1)"));
            assert!(format!("{scrutinee_chain:?}").contains("Error"));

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
            drop(ty3);
            drop(ty2);
            drop(ty1);

            // Deep Constant::List (nested typed chain + debug/clone/eq/ty/drop)
            let mut list_ty = Arc::new(Type::Integer);
            let mut typed_list = Constant::Integer(IBig::from(1));
            for _ in 0..depth {
                typed_list = Constant::List(Arc::clone(&list_ty), vec![typed_list]);
                list_ty = Arc::new(Type::List(list_ty));
            }
            assert_eq!(typed_list.ty(), *list_ty);
            let typed_list_clone = typed_list.clone();
            assert_eq!(typed_list, typed_list_clone);
            drop(typed_list_clone);
            drop(typed_list);
            drop(list_ty);

            let elem_ty = Arc::new(Type::Integer);
            let mut list1 = Constant::Integer(IBig::from(7));
            let mut list2 = Constant::Integer(IBig::from(8));
            for _ in 0..depth {
                list1 = Constant::List(Arc::clone(&elem_ty), vec![list1]);
                list2 = Constant::List(Arc::clone(&elem_ty), vec![list2]);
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
                        Constant::Pair(Box::new(pair), Box::new(Constant::Unit))
                    } else {
                        Constant::Pair(Box::new(Constant::Bool(true)), Box::new(pair))
                    };
                }
                pair
            };
            let pair1 = build_pair(Constant::Integer(IBig::from(1)));
            let pair2 = build_pair(Constant::Integer(IBig::from(2)));
            let pair_ty = pair1.ty();
            let pair2_ty = pair2.ty();
            assert_eq!(pair_ty, pair2_ty);
            assert_eq!(pair1, pair1.clone());
            assert_ne!(pair1, pair2);
            assert!(format!("{pair1:?}").contains("Integer(1)"));
            assert!(format!("{pair_ty:?}").contains("Integer"));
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
        });
    }
}
