use std::fmt;
use std::str::FromStr;

/// Returned when converting a raw flat tag that does not correspond to a known
/// [`DefaultFunction`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("unknown built-in function tag: {0}")]
pub struct UnknownBuiltinTag(pub u8);

/// Returned when parsing a string that does not match a known
/// [`DefaultFunction`] name.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("unknown built-in function name: {0}")]
pub struct UnknownBuiltinName(pub String);

macro_rules! define_default_functions {
    (
        $(
            $variant:ident = $tag:literal => ($name:literal, forces: $forces:literal, arity: $arity:literal)
        ),* $(,)?
    ) => {
        /// Default built-in functions of Plutus Core (`PlutusCore.Default.Builtins`,
        /// tag `1.73.0.0`).
        ///
        /// Each variant's discriminant is its 7-bit flat serialisation tag from
        /// `instance Flat DefaultFun` in `PlutusCore.Default.Builtins`.
        #[repr(u8)]
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub enum DefaultFunction {
            $(
                #[doc = concat!("`", $name, "` (flat tag ", stringify!($tag), ").")]
                $variant = $tag,
            )*
        }

        impl DefaultFunction {
            /// All built-in functions in flat tag order.
            pub const ALL: &'static [Self] = &[
                $( Self::$variant, )*
            ];

            /// Returns the 7-bit flat serialisation tag for this built-in function.
            pub const fn tag(self) -> u8 {
                self as u8
            }

            /// Returns the number of value arguments this built-in function takes.
            pub const fn arity(self) -> usize {
                match self {
                    $( Self::$variant => $arity, )*
                }
            }

            /// Returns the number of type-level `force` operations required before
            /// applying value arguments.
            pub const fn force_count(self) -> usize {
                match self {
                    $( Self::$variant => $forces, )*
                }
            }

            /// Returns the canonical Plutus Core textual name of this built-in function.
            pub const fn name(self) -> &'static str {
                match self {
                    $( Self::$variant => $name, )*
                }
            }
        }

        impl From<DefaultFunction> for u8 {
            fn from(fun: DefaultFunction) -> Self {
                fun.tag()
            }
        }

        impl TryFrom<u8> for DefaultFunction {
            type Error = UnknownBuiltinTag;

            fn try_from(tag: u8) -> Result<Self, Self::Error> {
                match tag {
                    $( $tag => Ok(Self::$variant), )*
                    other => Err(UnknownBuiltinTag(other)),
                }
            }
        }

        impl fmt::Display for DefaultFunction {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(self.name())
            }
        }

        impl FromStr for DefaultFunction {
            type Err = UnknownBuiltinName;

            fn from_str(s: &str) -> Result<Self, Self::Err> {
                match s {
                    $( $name => Ok(Self::$variant), )*
                    other => Err(UnknownBuiltinName(other.to_owned())),
                }
            }
        }
    };
}

// Flat tags follow `instance Flat DefaultFun` in `PlutusCore.Default.Builtins`
// (tag 1.73.0.0); note that tags 58-60 and 65-67 place compress/uncompress
// before hashToGroup (unlike the swapped rows in `flat-serialisation.tex`).
define_default_functions! {
    // Batch 1: Integers
    AddInteger = 0 => ("addInteger", forces: 0, arity: 2),
    SubtractInteger = 1 => ("subtractInteger", forces: 0, arity: 2),
    MultiplyInteger = 2 => ("multiplyInteger", forces: 0, arity: 2),
    DivideInteger = 3 => ("divideInteger", forces: 0, arity: 2),
    QuotientInteger = 4 => ("quotientInteger", forces: 0, arity: 2),
    RemainderInteger = 5 => ("remainderInteger", forces: 0, arity: 2),
    ModInteger = 6 => ("modInteger", forces: 0, arity: 2),
    EqualsInteger = 7 => ("equalsInteger", forces: 0, arity: 2),
    LessThanInteger = 8 => ("lessThanInteger", forces: 0, arity: 2),
    LessThanEqualsInteger = 9 => ("lessThanEqualsInteger", forces: 0, arity: 2),
    // Batch 1: Bytestrings
    AppendByteString = 10 => ("appendByteString", forces: 0, arity: 2),
    ConsByteString = 11 => ("consByteString", forces: 0, arity: 2),
    SliceByteString = 12 => ("sliceByteString", forces: 0, arity: 3),
    LengthOfByteString = 13 => ("lengthOfByteString", forces: 0, arity: 1),
    IndexByteString = 14 => ("indexByteString", forces: 0, arity: 2),
    EqualsByteString = 15 => ("equalsByteString", forces: 0, arity: 2),
    LessThanByteString = 16 => ("lessThanByteString", forces: 0, arity: 2),
    LessThanEqualsByteString = 17 => ("lessThanEqualsByteString", forces: 0, arity: 2),
    // Batch 1: Cryptography and hashes
    Sha2_256 = 18 => ("sha2_256", forces: 0, arity: 1),
    Sha3_256 = 19 => ("sha3_256", forces: 0, arity: 1),
    Blake2b256 = 20 => ("blake2b_256", forces: 0, arity: 1),
    VerifyEd25519Signature = 21 => ("verifyEd25519Signature", forces: 0, arity: 3),
    // Batch 1: Strings
    AppendString = 22 => ("appendString", forces: 0, arity: 2),
    EqualsString = 23 => ("equalsString", forces: 0, arity: 2),
    EncodeUtf8 = 24 => ("encodeUtf8", forces: 0, arity: 1),
    DecodeUtf8 = 25 => ("decodeUtf8", forces: 0, arity: 1),
    // Batch 1: Bool, Unit, Tracing
    IfThenElse = 26 => ("ifThenElse", forces: 1, arity: 3),
    ChooseUnit = 27 => ("chooseUnit", forces: 1, arity: 2),
    Trace = 28 => ("trace", forces: 1, arity: 2),
    // Batch 1: Pairs
    FstPair = 29 => ("fstPair", forces: 2, arity: 1),
    SndPair = 30 => ("sndPair", forces: 2, arity: 1),
    // Batch 1: Lists
    ChooseList = 31 => ("chooseList", forces: 2, arity: 3),
    MkCons = 32 => ("mkCons", forces: 1, arity: 2),
    HeadList = 33 => ("headList", forces: 1, arity: 1),
    TailList = 34 => ("tailList", forces: 1, arity: 1),
    NullList = 35 => ("nullList", forces: 1, arity: 1),
    // Batch 1: Data
    ChooseData = 36 => ("chooseData", forces: 1, arity: 6),
    ConstrData = 37 => ("constrData", forces: 0, arity: 2),
    MapData = 38 => ("mapData", forces: 0, arity: 1),
    ListData = 39 => ("listData", forces: 0, arity: 1),
    IData = 40 => ("iData", forces: 0, arity: 1),
    BData = 41 => ("bData", forces: 0, arity: 1),
    UnConstrData = 42 => ("unConstrData", forces: 0, arity: 1),
    UnMapData = 43 => ("unMapData", forces: 0, arity: 1),
    UnListData = 44 => ("unListData", forces: 0, arity: 1),
    UnIData = 45 => ("unIData", forces: 0, arity: 1),
    UnBData = 46 => ("unBData", forces: 0, arity: 1),
    EqualsData = 47 => ("equalsData", forces: 0, arity: 2),
    MkPairData = 48 => ("mkPairData", forces: 0, arity: 2),
    MkNilData = 49 => ("mkNilData", forces: 0, arity: 1),
    MkNilPairData = 50 => ("mkNilPairData", forces: 0, arity: 1),
    // Batch 2
    SerialiseData = 51 => ("serialiseData", forces: 0, arity: 1),
    // Batch 3: Secp256k1
    VerifyEcdsaSecp256k1Signature = 52 => ("verifyEcdsaSecp256k1Signature", forces: 0, arity: 3),
    VerifySchnorrSecp256k1Signature = 53 => ("verifySchnorrSecp256k1Signature", forces: 0, arity: 3),
    // Batch 4: BLS12-381 G1
    Bls12_381G1Add = 54 => ("bls12_381_G1_add", forces: 0, arity: 2),
    Bls12_381G1Neg = 55 => ("bls12_381_G1_neg", forces: 0, arity: 1),
    Bls12_381G1ScalarMul = 56 => ("bls12_381_G1_scalarMul", forces: 0, arity: 2),
    Bls12_381G1Equal = 57 => ("bls12_381_G1_equal", forces: 0, arity: 2),
    Bls12_381G1Compress = 58 => ("bls12_381_G1_compress", forces: 0, arity: 1),
    Bls12_381G1Uncompress = 59 => ("bls12_381_G1_uncompress", forces: 0, arity: 1),
    Bls12_381G1HashToGroup = 60 => ("bls12_381_G1_hashToGroup", forces: 0, arity: 2),
    // Batch 4: BLS12-381 G2
    Bls12_381G2Add = 61 => ("bls12_381_G2_add", forces: 0, arity: 2),
    Bls12_381G2Neg = 62 => ("bls12_381_G2_neg", forces: 0, arity: 1),
    Bls12_381G2ScalarMul = 63 => ("bls12_381_G2_scalarMul", forces: 0, arity: 2),
    Bls12_381G2Equal = 64 => ("bls12_381_G2_equal", forces: 0, arity: 2),
    Bls12_381G2Compress = 65 => ("bls12_381_G2_compress", forces: 0, arity: 1),
    Bls12_381G2Uncompress = 66 => ("bls12_381_G2_uncompress", forces: 0, arity: 1),
    Bls12_381G2HashToGroup = 67 => ("bls12_381_G2_hashToGroup", forces: 0, arity: 2),
    // Batch 4: BLS12-381 Pairing
    Bls12_381MillerLoop = 68 => ("bls12_381_millerLoop", forces: 0, arity: 2),
    Bls12_381MulMlResult = 69 => ("bls12_381_mulMlResult", forces: 0, arity: 2),
    Bls12_381FinalVerify = 70 => ("bls12_381_finalVerify", forces: 0, arity: 2),
    // Batch 4: Additional hashes and integer/bytestring conversions
    Keccak256 = 71 => ("keccak_256", forces: 0, arity: 1),
    Blake2b224 = 72 => ("blake2b_224", forces: 0, arity: 1),
    IntegerToByteString = 73 => ("integerToByteString", forces: 0, arity: 3),
    ByteStringToInteger = 74 => ("byteStringToInteger", forces: 0, arity: 2),
    // Batch 5: Logical, bitwise, and RIPEMD-160
    AndByteString = 75 => ("andByteString", forces: 0, arity: 3),
    OrByteString = 76 => ("orByteString", forces: 0, arity: 3),
    XorByteString = 77 => ("xorByteString", forces: 0, arity: 3),
    ComplementByteString = 78 => ("complementByteString", forces: 0, arity: 1),
    ReadBit = 79 => ("readBit", forces: 0, arity: 2),
    WriteBits = 80 => ("writeBits", forces: 0, arity: 3),
    ReplicateByte = 81 => ("replicateByte", forces: 0, arity: 2),
    ShiftByteString = 82 => ("shiftByteString", forces: 0, arity: 2),
    RotateByteString = 83 => ("rotateByteString", forces: 0, arity: 2),
    CountSetBits = 84 => ("countSetBits", forces: 0, arity: 1),
    FindFirstSetBit = 85 => ("findFirstSetBit", forces: 0, arity: 1),
    Ripemd160 = 86 => ("ripemd_160", forces: 0, arity: 1),
    // Batch 6: ExpMod, DropList, Arrays, BLS MSM, Values
    ExpModInteger = 87 => ("expModInteger", forces: 0, arity: 3),
    DropList = 88 => ("dropList", forces: 1, arity: 2),
    LengthOfArray = 89 => ("lengthOfArray", forces: 1, arity: 1),
    ListToArray = 90 => ("listToArray", forces: 1, arity: 1),
    IndexArray = 91 => ("indexArray", forces: 1, arity: 2),
    Bls12_381G1MultiScalarMul = 92 => ("bls12_381_G1_multiScalarMul", forces: 0, arity: 2),
    Bls12_381G2MultiScalarMul = 93 => ("bls12_381_G2_multiScalarMul", forces: 0, arity: 2),
    InsertCoin = 94 => ("insertCoin", forces: 0, arity: 4),
    LookupCoin = 95 => ("lookupCoin", forces: 0, arity: 3),
    UnionValue = 96 => ("unionValue", forces: 0, arity: 2),
    ValueContains = 97 => ("valueContains", forces: 0, arity: 2),
    ValueData = 98 => ("valueData", forces: 0, arity: 1),
    UnValueData = 99 => ("unValueData", forces: 0, arity: 1),
    ScaleValue = 100 => ("scaleValue", forces: 0, arity: 2),
    // Batch 7: MultiIndexArray and Value policy operations
    MultiIndexArray = 101 => ("multiIndexArray", forces: 1, arity: 2),
    Policies = 102 => ("policies", forces: 0, arity: 1),
    AssetCount = 103 => ("assetCount", forces: 0, arity: 1),
    KeepPolicies = 104 => ("keepPolicies", forces: 0, arity: 2),
    DropPolicies = 105 => ("dropPolicies", forces: 0, arity: 2),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_builtins_roundtrip_tags_and_names() {
        for (expected_tag, &fun) in DefaultFunction::ALL.iter().enumerate() {
            let tag = u8::try_from(expected_tag).unwrap();
            assert_eq!(fun.tag(), tag);
            assert_eq!(u8::from(fun), tag);
            assert_eq!(DefaultFunction::try_from(tag), Ok(fun));
            assert_eq!(fun.to_string().parse::<DefaultFunction>(), Ok(fun));
            assert!(fun.arity() >= 1, "{fun} must take at least one value arg");
        }
    }

    #[test]
    fn unknown_tags_and_names_fail() {
        let first_invalid = u8::try_from(DefaultFunction::ALL.len()).unwrap();
        for tag in first_invalid..=u8::MAX {
            assert_eq!(DefaultFunction::try_from(tag), Err(UnknownBuiltinTag(tag)));
        }
        assert_eq!(
            "notABuiltin".parse::<DefaultFunction>(),
            Err(UnknownBuiltinName("notABuiltin".to_owned()))
        );
    }

    #[test]
    fn bls_compress_uncompress_hash_tags_match_reference() {
        assert_eq!(
            DefaultFunction::try_from(58),
            Ok(DefaultFunction::Bls12_381G1Compress)
        );
        assert_eq!(
            DefaultFunction::try_from(59),
            Ok(DefaultFunction::Bls12_381G1Uncompress)
        );
        assert_eq!(
            DefaultFunction::try_from(60),
            Ok(DefaultFunction::Bls12_381G1HashToGroup)
        );
        assert_eq!(
            DefaultFunction::try_from(65),
            Ok(DefaultFunction::Bls12_381G2Compress)
        );
        assert_eq!(
            DefaultFunction::try_from(66),
            Ok(DefaultFunction::Bls12_381G2Uncompress)
        );
        assert_eq!(
            DefaultFunction::try_from(67),
            Ok(DefaultFunction::Bls12_381G2HashToGroup)
        );
    }

    #[test]
    fn polymorphic_builtins_have_expected_forces_and_arities() {
        let expected: &[(DefaultFunction, usize, usize)] = &[
            (DefaultFunction::IfThenElse, 1, 3),
            (DefaultFunction::ChooseUnit, 1, 2),
            (DefaultFunction::Trace, 1, 2),
            (DefaultFunction::FstPair, 2, 1),
            (DefaultFunction::SndPair, 2, 1),
            (DefaultFunction::ChooseList, 2, 3),
            (DefaultFunction::MkCons, 1, 2),
            (DefaultFunction::HeadList, 1, 1),
            (DefaultFunction::TailList, 1, 1),
            (DefaultFunction::NullList, 1, 1),
            (DefaultFunction::ChooseData, 1, 6),
            (DefaultFunction::DropList, 1, 2),
            (DefaultFunction::LengthOfArray, 1, 1),
            (DefaultFunction::ListToArray, 1, 1),
            (DefaultFunction::IndexArray, 1, 2),
            (DefaultFunction::MultiIndexArray, 1, 2),
        ];

        for &(fun, forces, arity) in expected {
            assert_eq!(fun.force_count(), forces, "{fun} force_count");
            assert_eq!(fun.arity(), arity, "{fun} arity");
        }

        let poly_count = DefaultFunction::ALL
            .iter()
            .filter(|f| f.force_count() > 0)
            .count();
        assert_eq!(poly_count, expected.len());
    }

    #[test]
    fn reference_table_pins_all_106_builtins_tags_forces_and_arities() {
        use DefaultFunction::*;

        // Independent table from PlutusCore.Default.Builtins (tag 1.73.0.0):
        // (flat_tag, variant, force_count, value_arity).
        let reference: &[(u8, DefaultFunction, usize, usize)] = &[
            (0, AddInteger, 0, 2),
            (1, SubtractInteger, 0, 2),
            (2, MultiplyInteger, 0, 2),
            (3, DivideInteger, 0, 2),
            (4, QuotientInteger, 0, 2),
            (5, RemainderInteger, 0, 2),
            (6, ModInteger, 0, 2),
            (7, EqualsInteger, 0, 2),
            (8, LessThanInteger, 0, 2),
            (9, LessThanEqualsInteger, 0, 2),
            (10, AppendByteString, 0, 2),
            (11, ConsByteString, 0, 2),
            (12, SliceByteString, 0, 3),
            (13, LengthOfByteString, 0, 1),
            (14, IndexByteString, 0, 2),
            (15, EqualsByteString, 0, 2),
            (16, LessThanByteString, 0, 2),
            (17, LessThanEqualsByteString, 0, 2),
            (18, Sha2_256, 0, 1),
            (19, Sha3_256, 0, 1),
            (20, Blake2b256, 0, 1),
            (21, VerifyEd25519Signature, 0, 3),
            (22, AppendString, 0, 2),
            (23, EqualsString, 0, 2),
            (24, EncodeUtf8, 0, 1),
            (25, DecodeUtf8, 0, 1),
            (26, IfThenElse, 1, 3),
            (27, ChooseUnit, 1, 2),
            (28, Trace, 1, 2),
            (29, FstPair, 2, 1),
            (30, SndPair, 2, 1),
            (31, ChooseList, 2, 3),
            (32, MkCons, 1, 2),
            (33, HeadList, 1, 1),
            (34, TailList, 1, 1),
            (35, NullList, 1, 1),
            (36, ChooseData, 1, 6),
            (37, ConstrData, 0, 2),
            (38, MapData, 0, 1),
            (39, ListData, 0, 1),
            (40, IData, 0, 1),
            (41, BData, 0, 1),
            (42, UnConstrData, 0, 1),
            (43, UnMapData, 0, 1),
            (44, UnListData, 0, 1),
            (45, UnIData, 0, 1),
            (46, UnBData, 0, 1),
            (47, EqualsData, 0, 2),
            (48, MkPairData, 0, 2),
            (49, MkNilData, 0, 1),
            (50, MkNilPairData, 0, 1),
            (51, SerialiseData, 0, 1),
            (52, VerifyEcdsaSecp256k1Signature, 0, 3),
            (53, VerifySchnorrSecp256k1Signature, 0, 3),
            (54, Bls12_381G1Add, 0, 2),
            (55, Bls12_381G1Neg, 0, 1),
            (56, Bls12_381G1ScalarMul, 0, 2),
            (57, Bls12_381G1Equal, 0, 2),
            (58, Bls12_381G1Compress, 0, 1),
            (59, Bls12_381G1Uncompress, 0, 1),
            (60, Bls12_381G1HashToGroup, 0, 2),
            (61, Bls12_381G2Add, 0, 2),
            (62, Bls12_381G2Neg, 0, 1),
            (63, Bls12_381G2ScalarMul, 0, 2),
            (64, Bls12_381G2Equal, 0, 2),
            (65, Bls12_381G2Compress, 0, 1),
            (66, Bls12_381G2Uncompress, 0, 1),
            (67, Bls12_381G2HashToGroup, 0, 2),
            (68, Bls12_381MillerLoop, 0, 2),
            (69, Bls12_381MulMlResult, 0, 2),
            (70, Bls12_381FinalVerify, 0, 2),
            (71, Keccak256, 0, 1),
            (72, Blake2b224, 0, 1),
            (73, IntegerToByteString, 0, 3),
            (74, ByteStringToInteger, 0, 2),
            (75, AndByteString, 0, 3),
            (76, OrByteString, 0, 3),
            (77, XorByteString, 0, 3),
            (78, ComplementByteString, 0, 1),
            (79, ReadBit, 0, 2),
            (80, WriteBits, 0, 3),
            (81, ReplicateByte, 0, 2),
            (82, ShiftByteString, 0, 2),
            (83, RotateByteString, 0, 2),
            (84, CountSetBits, 0, 1),
            (85, FindFirstSetBit, 0, 1),
            (86, Ripemd160, 0, 1),
            (87, ExpModInteger, 0, 3),
            (88, DropList, 1, 2),
            (89, LengthOfArray, 1, 1),
            (90, ListToArray, 1, 1),
            (91, IndexArray, 1, 2),
            (92, Bls12_381G1MultiScalarMul, 0, 2),
            (93, Bls12_381G2MultiScalarMul, 0, 2),
            (94, InsertCoin, 0, 4),
            (95, LookupCoin, 0, 3),
            (96, UnionValue, 0, 2),
            (97, ValueContains, 0, 2),
            (98, ValueData, 0, 1),
            (99, UnValueData, 0, 1),
            (100, ScaleValue, 0, 2),
            (101, MultiIndexArray, 1, 2),
            (102, Policies, 0, 1),
            (103, AssetCount, 0, 1),
            (104, KeepPolicies, 0, 2),
            (105, DropPolicies, 0, 2),
        ];

        assert_eq!(DefaultFunction::ALL.len(), 106);
        assert_eq!(reference.len(), 106);

        for (index, &(tag, fun, forces, arity)) in reference.iter().enumerate() {
            assert_eq!(usize::from(tag), index);
            assert_eq!(DefaultFunction::ALL[index], fun);
            assert_eq!(fun.tag(), tag, "{fun} tag");
            assert_eq!(DefaultFunction::try_from(tag), Ok(fun), "tag {tag}");
            assert_eq!(fun.force_count(), forces, "{fun} force_count");
            assert_eq!(fun.arity(), arity, "{fun} arity");
        }

        assert_eq!(DefaultFunction::try_from(106), Err(UnknownBuiltinTag(106)));
    }
}
