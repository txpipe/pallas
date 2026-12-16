//! Memory-usage size measures for UPLC constants and builtin argument wrappers.
//!
//! Mirrors `PlutusCore.Evaluation.Machine.ExMemoryUsage` (Plutus tag `1.73.0.0`).
//! Recursive traversals over `PlutusData` are iterative so deeply nested inputs
//! never overflow the native call stack.

use dashu_int::IBig;
use dashu_int::ops::BitTest;
use pallas_codec::utils::{KeyValuePairs, MaybeIndefArray};
use pallas_primitives::{BigInt, PlutusData};

use crate::uplc::{Bls12_381G1Element, Bls12_381G2Element, Bls12_381MlResult, Constant, Value};

/// Size of `()` (`ExMemoryUsage ()`).
pub const UNIT_SIZE: i64 = 1;

/// Size of `bool` (`ExMemoryUsage Bool`).
pub const BOOL_SIZE: i64 = 1;

/// Sentinel size of a pair (`ExMemoryUsage (a, b)`).
pub const PAIR_SIZE: i64 = i64::MAX;

/// Size of a BLS12-381 G1 curve element (`144 / 8` words).
pub const BLS12_381_G1_SIZE: i64 = 18;

/// Size of a BLS12-381 G2 curve element (`288 / 8` words).
pub const BLS12_381_G2_SIZE: i64 = 36;

/// Size of a BLS12-381 Miller-loop result (`576 / 8` words).
pub const BLS12_381_ML_RESULT_SIZE: i64 = 72;

#[inline]
fn usize_to_sat_i64(n: usize) -> i64 {
    i64::try_from(n).unwrap_or(i64::MAX)
}

#[inline]
fn log2_plus_one(n: usize) -> i64 {
    debug_assert!(n > 0);
    i64::from(usize::BITS - n.leading_zeros())
}

/// Memory usage of an arbitrary-precision integer in 64-bit words.
///
/// `0` has size `1`; any non-zero integer `i` has size `floor(log2(|i|) / 64) + 1`.
#[inline]
pub fn integer_size(i: &IBig) -> i64 {
    let bits = i.bit_len();
    if bits == 0 {
        1
    } else {
        usize_to_sat_i64((bits - 1) / 64 + 1)
    }
}

/// Memory usage of a `pallas_primitives::BigInt` inside `PlutusData`, in 64-bit words.
fn plutus_bigint_size(n: &BigInt) -> i64 {
    match n {
        BigInt::Int(v) => {
            let abs = i128::from(*v).unsigned_abs();
            if abs == 0 {
                1
            } else {
                let bits = u128::BITS - abs.leading_zeros();
                i64::from((bits - 1) / 64 + 1)
            }
        }
        BigInt::BigUInt(bs) => {
            let stripped = strip_leading_zeros(bs);
            if stripped.is_empty() {
                1
            } else {
                usize_to_sat_i64((stripped.len() - 1) / 8 + 1)
            }
        }
        // CBOR tag 3 encodes `-1 - u`, so `|-1 - u| = u + 1`.
        BigInt::BigNInt(bs) => {
            let stripped = strip_leading_zeros(bs);
            if stripped.is_empty() {
                return 1;
            }
            let base_words = (stripped.len() - 1) / 8 + 1;
            let carries_word =
                stripped.len().is_multiple_of(8) && stripped.iter().all(|&b| b == 0xff);
            usize_to_sat_i64(base_words.saturating_add(usize::from(carries_word)))
        }
    }
}

#[inline]
fn strip_leading_zeros(bytes: &[u8]) -> &[u8] {
    match bytes.iter().position(|&b| b != 0) {
        Some(pos) => &bytes[pos..],
        None => &[],
    }
}

/// Memory usage of a byte string in 8-byte words.
///
/// Empty byte strings and lengths `1..=8` measure `1`, lengths `9..=16` measure `2`, etc.
#[inline]
pub fn bytestring_size(bytes: &[u8]) -> i64 {
    match bytes.len() {
        0 => 1,
        n => usize_to_sat_i64((n - 1) / 8 + 1),
    }
}

/// Default memory usage of a Unicode string: number of Unicode scalar values (`0` for `""`).
#[inline]
pub fn string_size(s: &str) -> i64 {
    usize_to_sat_i64(s.chars().count())
}

/// UTF-8 byte-length measure (`TextCostedByByteLength`): `len_in_bytes / 4`.
#[inline]
pub fn text_byte_length_size(s: &str) -> i64 {
    usize_to_sat_i64(s.len() / 4)
}

/// Memory usage of a list: its element count (`0` for empty).
#[inline]
pub fn list_size<T>(items: &[T]) -> i64 {
    usize_to_sat_i64(items.len())
}

/// Memory usage of an array: its element count (`0` for empty).
#[inline]
pub fn array_size<T>(items: &[T]) -> i64 {
    usize_to_sat_i64(items.len())
}

/// Number of 8-byte words required to hold `|n|` bytes (`NumBytesCostedAsNumWords`).
///
/// Uses floor division `((|n| - 1) div 8) + 1`, so `0` measures `0`, `1..=8` measure `1`,
/// `9..=16` measure `2`, and values exceeding `i64::MAX` words saturate at `i64::MAX`.
#[inline]
pub fn num_bytes_as_words(n: &IBig) -> i64 {
    let bits = n.bit_len();
    if bits == 0 {
        return 0;
    }
    // `((|n| - 1) >> 3) + 1 >= 2^63` whenever `|n| >= 2^66 - 7`, which always holds for `bits > 66`.
    if bits > 66 {
        return i64::MAX;
    }
    let (_, mag) = n.clone().into_parts();
    let abs = u128::try_from(&mag).expect("magnitude fits in u128 when bit_len <= 66");
    let words = ((abs - 1) >> 3) + 1;
    i64::try_from(words).unwrap_or(i64::MAX)
}

/// Literal absolute value of an integer (`IntegerCostedLiterally`), saturating at `i64::MAX`.
#[inline]
pub fn integer_literally(n: &IBig) -> i64 {
    let bits = n.bit_len();
    if bits == 0 {
        return 0;
    }
    if bits >= 64 {
        return i64::MAX;
    }
    let (_, mag) = n.clone().into_parts();
    i64::try_from(&mag).unwrap_or(i64::MAX)
}

fn push_data_children<'a>(node: &'a PlutusData, stack: &mut Vec<&'a PlutusData>) {
    match node {
        PlutusData::Constr(c) => match &c.fields {
            MaybeIndefArray::Def(xs) | MaybeIndefArray::Indef(xs) => stack.extend(xs.iter()),
        },
        PlutusData::Map(KeyValuePairs::Def(kvs) | KeyValuePairs::Indef(kvs)) => {
            for (k, v) in kvs {
                stack.push(k);
                stack.push(v);
            }
        }
        PlutusData::Array(MaybeIndefArray::Def(xs) | MaybeIndefArray::Indef(xs)) => {
            stack.extend(xs.iter());
        }
        PlutusData::BigInt(_) | PlutusData::BoundedBytes(_) => {}
    }
}

/// Default memory usage of a `PlutusData` tree (`ExMemoryUsage Data`).
///
/// Charges `4` per node plus the integer or byte-string payload size for `I` and `B` leaves.
/// Constructor tags are not counted.
pub fn data_size(data: &PlutusData) -> i64 {
    let mut total: i64 = 0;
    let mut stack = vec![data];
    while let Some(node) = stack.pop() {
        total = total.saturating_add(4);
        match node {
            PlutusData::BigInt(n) => total = total.saturating_add(plutus_bigint_size(n)),
            PlutusData::BoundedBytes(bs) => total = total.saturating_add(bytestring_size(bs)),
            _ => push_data_children(node, &mut stack),
        }
    }
    total
}

/// Node count of a `PlutusData` tree (`DataNodeCount`), counting `1` per node.
pub fn data_node_count(data: &PlutusData) -> i64 {
    let mut count: i64 = 0;
    let mut stack = vec![data];
    while let Some(node) = stack.pop() {
        count = count.saturating_add(1);
        push_data_children(node, &mut stack);
    }
    count
}

/// Total number of `(currency, token)` entries in a `Value` (`ValueTotalSize`).
pub fn value_total_size(value: &Value) -> i64 {
    value.as_map().values().fold(0i64, |acc, inner| {
        acc.saturating_add(usize_to_sat_i64(inner.len()))
    })
}

/// Number of currency policies in a `Value` (`ValueOuterSize`).
#[inline]
pub fn value_outer_size(value: &Value) -> i64 {
    usize_to_sat_i64(value.as_map().len())
}

/// Depth of the outer policy map of a `Value` (`ValueOuterDepth`).
///
/// Empty values measure `1`, non-empty values measure `floor(log2(outer_size)) + 1`.
#[inline]
pub fn value_outer_depth(value: &Value) -> i64 {
    let outer = value.as_map().len();
    if outer > 0 { log2_plus_one(outer) } else { 1 }
}

/// Sum of outer map depth and largest inner map depth of a `Value` (`ValueMaxDepth`).
///
/// Empty values measure `0`; otherwise `log(outer) + log(max_inner)` where
/// `log(n) = floor(log2(n)) + 1` for `n > 0` and `0` for `n == 0`.
pub fn value_max_depth(value: &Value) -> i64 {
    let outer = value.as_map().len();
    let max_inner = value.as_map().values().map(|m| m.len()).max().unwrap_or(0);
    let log_outer = if outer > 0 { log2_plus_one(outer) } else { 0 };
    let log_inner = if max_inner > 0 {
        log2_plus_one(max_inner)
    } else {
        0
    };
    log_outer.saturating_add(log_inner)
}

/// Default memory-usage size measure of any UPLC [`Constant`].
pub fn constant_size(constant: &Constant) -> i64 {
    match constant {
        Constant::Integer(i) => integer_size(i),
        Constant::ByteString(bs) => bytestring_size(bs),
        Constant::String(s) => string_size(s),
        Constant::Unit => UNIT_SIZE,
        Constant::Bool(_) => BOOL_SIZE,
        Constant::List(_, items) => list_size(items),
        Constant::Pair(_, _) => PAIR_SIZE,
        Constant::Array(_, items) => array_size(items),
        Constant::Data(d) => data_size(d),
        Constant::Bls12_381G1Element(_) => BLS12_381_G1_SIZE,
        Constant::Bls12_381G2Element(_) => BLS12_381_G2_SIZE,
        Constant::Bls12_381MlResult(_) => BLS12_381_ML_RESULT_SIZE,
        Constant::Value(v) => value_total_size(v),
    }
}

/// Costing size measure of a value (`ExMemoryUsage`).
pub trait ExMemoryUsage {
    /// Returns this value's costing size as a saturating `i64`.
    fn memory_usage(&self) -> i64;
}

impl<T: ExMemoryUsage + ?Sized> ExMemoryUsage for &T {
    #[inline]
    fn memory_usage(&self) -> i64 {
        (**self).memory_usage()
    }
}

macro_rules! impl_memory_usage {
    ($( $ty:ty => |$v:ident| $body:expr ),* $(,)?) => {
        $(
            impl ExMemoryUsage for $ty {
                #[inline]
                fn memory_usage(&self) -> i64 {
                    let $v = self;
                    $body
                }
            }
        )*
    };
}

impl_memory_usage! {
    IBig => |v| integer_size(v),
    [u8] => |v| bytestring_size(v),
    Vec<u8> => |v| bytestring_size(v),
    str => |v| string_size(v),
    String => |v| string_size(v),
    () => |_v| UNIT_SIZE,
    bool => |_v| BOOL_SIZE,
    u8 => |_v| 1,
    u64 => |_v| 1,
    char => |_v| 1,
    PlutusData => |v| data_size(v),
    Bls12_381G1Element => |_v| BLS12_381_G1_SIZE,
    Bls12_381G2Element => |_v| BLS12_381_G2_SIZE,
    Bls12_381MlResult => |_v| BLS12_381_ML_RESULT_SIZE,
    Value => |v| value_total_size(v),
    Constant => |v| constant_size(v),
}

macro_rules! define_size_wrapper {
    ($( #[doc = $doc:expr] $name:ident($inner:ty) => $func:ident ),* $(,)?) => {
        $(
            #[doc = $doc]
            #[derive(Debug, Clone, Copy)]
            pub struct $name<'a>(pub &'a $inner);

            impl ExMemoryUsage for $name<'_> {
                #[inline]
                fn memory_usage(&self) -> i64 {
                    $func(self.0)
                }
            }
        )*
    };
}

define_size_wrapper! {
    /// Wrapper costing an integer byte count as 8-byte words (`NumBytesCostedAsNumWords`).
    NumBytesCostedAsNumWords(IBig) => num_bytes_as_words,
    /// Wrapper costing an integer by its literal absolute value (`IntegerCostedLiterally`).
    IntegerCostedLiterally(IBig) => integer_literally,
    /// Wrapper costing a UTF-8 string by `byte_len / 4` (`TextCostedByByteLength`).
    TextCostedByByteLength(str) => text_byte_length_size,
    /// Wrapper costing `PlutusData` by its node count (`DataNodeCount`).
    DataNodeCount(PlutusData) => data_node_count,
    /// Wrapper costing a `Value` by its total `(currency, token)` count (`ValueTotalSize`).
    ValueTotalSize(Value) => value_total_size,
    /// Wrapper costing a `Value` by its policy count (`ValueOuterSize`).
    ValueOuterSize(Value) => value_outer_size,
    /// Wrapper costing a `Value` by its outer map depth (`ValueOuterDepth`).
    ValueOuterDepth(Value) => value_outer_depth,
    /// Wrapper costing a `Value` by `log(outer) + log(max_inner)` (`ValueMaxDepth`).
    ValueMaxDepth(Value) => value_max_depth,
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::sync::Arc;

    use pallas_codec::minicbor;
    use pallas_primitives::{BoundedBytes, Constr, Int};

    use crate::uplc::Type;

    use super::*;

    type ValueEntry<'a> = (&'a [u8], &'a [(&'a [u8], i128)]);

    fn make_value(entries: &[ValueEntry<'_>]) -> Value {
        let mut outer = BTreeMap::new();
        for &(policy, tokens) in entries {
            let mut inner = BTreeMap::new();
            for &(token, qty) in tokens {
                inner.insert(token.to_vec(), qty);
            }
            outer.insert(policy.to_vec(), inner);
        }
        Value(outer)
    }

    #[test]
    fn integer_and_wrapper_sizes_match_reference_boundaries() {
        let pow64 = IBig::from(1u8) << 64;
        let pow128 = IBig::from(1u8) << 128;

        // Default Integer size: 0 -> 1, 1..2^64-1 -> 1, 2^64..2^128-1 -> 2, 2^128 -> 3.
        assert_eq!(integer_size(&IBig::from(0)), 1);
        assert_eq!(integer_size(&IBig::from(1)), 1);
        assert_eq!(integer_size(&IBig::from(-1)), 1);
        assert_eq!(integer_size(&(&pow64 - 1u8)), 1);
        assert_eq!(integer_size(&(-(&pow64 - 1u8))), 1);
        assert_eq!(integer_size(&pow64), 2);
        assert_eq!(integer_size(&(-&pow64)), 2);
        assert_eq!(integer_size(&(&pow128 - 1u8)), 2);
        assert_eq!(integer_size(&(-(&pow128 - 1u8))), 2);
        assert_eq!(integer_size(&pow128), 3);
        assert_eq!(integer_size(&(-&pow128)), 3);

        // NumBytesCostedAsNumWords: floor((|n| - 1) / 8) + 1; note 0 -> 0!
        assert_eq!(NumBytesCostedAsNumWords(&IBig::from(0)).memory_usage(), 0);
        assert_eq!(NumBytesCostedAsNumWords(&IBig::from(1)).memory_usage(), 1);
        assert_eq!(NumBytesCostedAsNumWords(&IBig::from(-1)).memory_usage(), 1);
        assert_eq!(NumBytesCostedAsNumWords(&IBig::from(8)).memory_usage(), 1);
        assert_eq!(NumBytesCostedAsNumWords(&IBig::from(-8)).memory_usage(), 1);
        assert_eq!(NumBytesCostedAsNumWords(&IBig::from(9)).memory_usage(), 2);
        assert_eq!(NumBytesCostedAsNumWords(&IBig::from(-9)).memory_usage(), 2);
        assert_eq!(NumBytesCostedAsNumWords(&IBig::from(16)).memory_usage(), 2);
        assert_eq!(NumBytesCostedAsNumWords(&IBig::from(17)).memory_usage(), 3);
        let max_exact_bytes = IBig::from(i64::MAX) * 8u8;
        assert_eq!(
            NumBytesCostedAsNumWords(&max_exact_bytes).memory_usage(),
            i64::MAX
        );
        assert_eq!(
            NumBytesCostedAsNumWords(&(&max_exact_bytes + 1u8)).memory_usage(),
            i64::MAX
        );
        assert_eq!(
            NumBytesCostedAsNumWords(&(-(IBig::from(1u8) << 100))).memory_usage(),
            i64::MAX
        );

        // IntegerCostedLiterally: |n| saturating at i64::MAX.
        assert_eq!(IntegerCostedLiterally(&IBig::from(0)).memory_usage(), 0);
        assert_eq!(IntegerCostedLiterally(&IBig::from(42)).memory_usage(), 42);
        assert_eq!(IntegerCostedLiterally(&IBig::from(-42)).memory_usage(), 42);
        assert_eq!(
            IntegerCostedLiterally(&IBig::from(i64::MAX)).memory_usage(),
            i64::MAX
        );
        assert_eq!(
            IntegerCostedLiterally(&IBig::from(-i64::MAX)).memory_usage(),
            i64::MAX
        );
        assert_eq!(
            IntegerCostedLiterally(&IBig::from(i64::MIN)).memory_usage(),
            i64::MAX
        );
        assert_eq!(
            IntegerCostedLiterally(&(IBig::from(1u8) << 63)).memory_usage(),
            i64::MAX
        );
        assert_eq!(
            IntegerCostedLiterally(&(-(IBig::from(1u8) << 200))).memory_usage(),
            i64::MAX
        );
    }

    #[test]
    fn bytestring_string_and_text_byte_length_sizes() {
        // ExMemoryUsage.hs comment: empty and 1-8 -> 1, 9-16 -> 2, 17-24 -> 3.
        assert_eq!(bytestring_size(&[]), 1);
        assert_eq!(bytestring_size(&[0; 1]), 1);
        assert_eq!(bytestring_size(&[0; 8]), 1);
        assert_eq!(bytestring_size(&[0; 9]), 2);
        assert_eq!(bytestring_size(&[0; 16]), 2);
        assert_eq!(bytestring_size(&[0; 17]), 3);

        // Default Text measure: Unicode scalar count (empty -> 0).
        assert_eq!(string_size(""), 0);
        assert_eq!(string_size("abc"), 3);
        assert_eq!(string_size("é"), 1);
        assert_eq!(string_size("🦀"), 1);
        let long = "a".repeat(250);
        assert_eq!(string_size(&long), 250);

        // TextCostedByByteLength: UTF-8 byte length `quot` 4.
        assert_eq!(TextCostedByByteLength("").memory_usage(), 0);
        assert_eq!(TextCostedByByteLength("abc").memory_usage(), 0);
        assert_eq!(TextCostedByByteLength("abcd").memory_usage(), 1);
        assert_eq!(TextCostedByByteLength("abcde").memory_usage(), 1);
        assert_eq!(TextCostedByByteLength("🦀").memory_usage(), 1);
        assert_eq!(TextCostedByByteLength("éé").memory_usage(), 1);
        assert_eq!(TextCostedByByteLength("0123456789a").memory_usage(), 2);
    }

    #[test]
    fn data_size_and_node_count_cover_all_variants_and_cbor_bignints() {
        let i0 = PlutusData::BigInt(BigInt::Int(Int::from(0)));
        assert_eq!(data_size(&i0), 5);
        assert_eq!(data_node_count(&i0), 1);

        // BigInt::Int(-2^64): abs = 2^64 (2 words) -> 4 + 2 = 6.
        let neg_pow64 = PlutusData::BigInt(BigInt::Int(Int(minicbor::data::Int::try_from(
            -(1i128 << 64),
        )
        .unwrap())));
        assert_eq!(data_size(&neg_pow64), 6);

        // BigInt::BigUInt with leading zeros and 64-bit / 65-bit boundaries.
        assert_eq!(
            data_size(&PlutusData::BigInt(BigInt::BigUInt(BoundedBytes::from(
                vec![0, 0]
            )))),
            5
        );
        assert_eq!(
            data_size(&PlutusData::BigInt(BigInt::BigUInt(BoundedBytes::from(
                vec![0xff; 8]
            )))),
            5
        );
        assert_eq!(
            data_size(&PlutusData::BigInt(BigInt::BigUInt(BoundedBytes::from(
                vec![1, 0, 0, 0, 0, 0, 0, 0, 0]
            )))),
            6
        );

        // BigInt::BigNInt encodes `-1 - u`:
        // u = 0 -> -1 (1 word -> 5)
        assert_eq!(
            data_size(&PlutusData::BigInt(BigInt::BigNInt(BoundedBytes::from(
                vec![]
            )))),
            5
        );
        // u = 2^64 - 1 ([0xff; 8]) -> -2^64 (abs = 2^64, 2 words -> 6)
        assert_eq!(
            data_size(&PlutusData::BigInt(BigInt::BigNInt(BoundedBytes::from(
                vec![0xff; 8]
            )))),
            6
        );
        // Leading zeros before [0xff; 8] must still carry into 2 words.
        assert_eq!(
            data_size(&PlutusData::BigInt(BigInt::BigNInt(BoundedBytes::from(
                vec![0, 0, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff]
            )))),
            6
        );
        // u = 2^63 - 1 -> -2^63 (abs = 2^63, 1 word -> 5)
        assert_eq!(
            data_size(&PlutusData::BigInt(BigInt::BigNInt(BoundedBytes::from(
                vec![0x7f, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff]
            )))),
            5
        );

        // Multi-word and all-0xff payloads: -2^100 (2 words), -2^72 (2), -2^128 (3), 1000 bytes (125).
        let mut pow100_minus_1 = vec![0xff; 13];
        pow100_minus_1[0] = 0x0f;
        for (payload, words) in [
            (pow100_minus_1, 2),
            (vec![0xff; 9], 2),
            (vec![0xff; 16], 3),
            (vec![0x01; 1000], 125),
        ] {
            let n = PlutusData::BigInt(BigInt::BigNInt(BoundedBytes::from(payload)));
            assert_eq!(data_size(&n), 4 + words);
        }

        // BoundedBytes: empty -> 4 + 1 = 5, 9 bytes -> 4 + 2 = 6.
        let b_empty = PlutusData::BoundedBytes(BoundedBytes::from(vec![]));
        let b_9 = PlutusData::BoundedBytes(BoundedBytes::from(vec![0u8; 9]));
        assert_eq!(data_size(&b_empty), 5);
        assert_eq!(data_size(&b_9), 6);

        // Empty list -> 4, 1 node.
        let empty_list = PlutusData::Array(MaybeIndefArray::Def(vec![]));
        assert_eq!(data_size(&empty_list), 4);
        assert_eq!(DataNodeCount(&empty_list).memory_usage(), 1);

        // Constr ignores tag: 4 + 5 + 6 = 15, 3 nodes.
        let constr = PlutusData::Constr(Constr {
            tag: 121,
            any_constructor: Some(999_999),
            fields: MaybeIndefArray::Indef(vec![i0.clone(), b_9.clone()]),
        });
        assert_eq!(data_size(&constr), 15);
        assert_eq!(DataNodeCount(&constr).memory_usage(), 3);

        // Map: 4 + (5 + 6) = 15, 3 nodes.
        let map = PlutusData::Map(KeyValuePairs::Indef(vec![(i0, b_9)]));
        assert_eq!(data_size(&map), 15);
        assert_eq!(DataNodeCount(&map).memory_usage(), 3);
    }

    #[test]
    fn data_size_and_node_count_handle_deep_nesting_on_2mib_stack() {
        std::thread::Builder::new()
            .stack_size(2 * 1024 * 1024)
            .spawn(|| {
                let depth = 10_000usize;
                let mut cur = PlutusData::BigInt(BigInt::Int(Int::from(1)));
                for _ in 0..depth {
                    cur = PlutusData::Array(MaybeIndefArray::Def(vec![cur]));
                }
                assert_eq!(data_size(&cur), (depth as i64) * 4 + 5);
                assert_eq!(data_node_count(&cur), (depth as i64) + 1);
                // Drop iteratively via Constant::Data to avoid recursive PlutusData::drop.
                drop(Constant::Data(cur));
            })
            .expect("spawn 2 MiB thread")
            .join()
            .expect("2 MiB thread panicked");
    }

    #[test]
    fn value_measures_match_reference_notes() {
        // Empty value: ValueOuterDepth is 1 (not 0!), ValueMaxDepth is 0.
        let empty = Value::empty();
        assert_eq!(empty.memory_usage(), 0);
        assert_eq!(ValueTotalSize(&empty).memory_usage(), 0);
        assert_eq!(ValueOuterSize(&empty).memory_usage(), 0);
        assert_eq!(ValueOuterDepth(&empty).memory_usage(), 1);
        assert_eq!(ValueMaxDepth(&empty).memory_usage(), 0);

        // 1 policy with 1 token: outer=1 (log=1), max_inner=1 (log=1) -> max_depth=2.
        let v1 = make_value(&[(b"p1", &[(b"t1", 10)])]);
        assert_eq!(ValueTotalSize(&v1).memory_usage(), 1);
        assert_eq!(ValueOuterSize(&v1).memory_usage(), 1);
        assert_eq!(ValueOuterDepth(&v1).memory_usage(), 1);
        assert_eq!(ValueMaxDepth(&v1).memory_usage(), 2);

        // 3 policies with 2, 5, 3 tokens:
        // total=10, outer=3 (log2(3)+1 = 2), max_inner=5 (log2(5)+1 = 3) -> max_depth=5.
        let v3 = make_value(&[
            (b"p1", &[(b"a", 1), (b"b", 2)]),
            (
                b"p2",
                &[(b"a", 1), (b"b", 2), (b"c", 3), (b"d", 4), (b"e", 5)],
            ),
            (b"p3", &[(b"a", 1), (b"b", 2), (b"c", 3)]),
        ]);
        assert_eq!(v3.memory_usage(), 10);
        assert_eq!(ValueTotalSize(&v3).memory_usage(), 10);
        assert_eq!(ValueOuterSize(&v3).memory_usage(), 3);
        assert_eq!(ValueOuterDepth(&v3).memory_usage(), 2);
        assert_eq!(ValueMaxDepth(&v3).memory_usage(), 5);

        // 4 policies with max inner size 8: log(4)=3, log(8)=4 -> max_depth=7.
        let v4 = make_value(&[
            (b"p1", &[(b"t", 1)]),
            (b"p2", &[(b"t", 1)]),
            (b"p3", &[(b"t", 1)]),
            (
                b"p4",
                &[
                    (b"1", 1),
                    (b"2", 1),
                    (b"3", 1),
                    (b"4", 1),
                    (b"5", 1),
                    (b"6", 1),
                    (b"7", 1),
                    (b"8", 1),
                ],
            ),
        ]);
        assert_eq!(ValueTotalSize(&v4).memory_usage(), 11);
        assert_eq!(ValueOuterSize(&v4).memory_usage(), 4);
        assert_eq!(ValueOuterDepth(&v4).memory_usage(), 3);
        assert_eq!(ValueMaxDepth(&v4).memory_usage(), 7);
    }

    #[test]
    fn constant_size_covers_every_constant_variant() {
        assert_eq!(Constant::Integer(IBig::from(0)).memory_usage(), 1);
        assert_eq!(
            Constant::Integer(IBig::from(1u8) << 6400).memory_usage(),
            101
        );
        assert_eq!(Constant::ByteString(vec![]).memory_usage(), 1);
        assert_eq!(Constant::ByteString(vec![0; 1000]).memory_usage(), 125);
        assert_eq!(Constant::String("hello".into()).memory_usage(), 5);
        assert_eq!(Constant::String("éé".into()).memory_usage(), 2);
        assert_eq!(Constant::Unit.memory_usage(), 1);
        assert_eq!(Constant::Bool(true).memory_usage(), 1);
        assert_eq!(
            Constant::List(Arc::new(Type::Integer), vec![]).memory_usage(),
            0
        );
        assert_eq!(
            Constant::List(
                Arc::new(Type::Integer),
                vec![Constant::Integer(IBig::from(1)); 3]
            )
            .memory_usage(),
            3
        );
        assert_eq!(
            Constant::Array(Arc::new(Type::Bool), vec![]).memory_usage(),
            0
        );
        assert_eq!(
            Constant::Array(Arc::new(Type::Bool), vec![Constant::Bool(false); 4]).memory_usage(),
            4
        );
        assert_eq!(
            Constant::Pair(Box::new(Constant::Unit), Box::new(Constant::Unit)).memory_usage(),
            i64::MAX
        );
        assert_eq!(
            Constant::Data(PlutusData::BigInt(BigInt::Int(Int::from(7)))).memory_usage(),
            5
        );
        assert_eq!(
            Constant::Bls12_381G1Element(Bls12_381G1Element::from_compressed([0; 48]))
                .memory_usage(),
            18
        );
        assert_eq!(
            Constant::Bls12_381G2Element(Bls12_381G2Element::from_compressed([0; 96]))
                .memory_usage(),
            36
        );
        assert_eq!(
            Constant::Bls12_381MlResult(Bls12_381MlResult::from_bytes(vec![])).memory_usage(),
            72
        );
        assert_eq!(
            Constant::Value(make_value(&[(b"p", &[(b"t", 1), (b"u", 2)])])).memory_usage(),
            2
        );
    }

    #[test]
    fn unwrapped_types_use_their_default_measure() {
        assert_eq!((IBig::from(1u8) << 64).memory_usage(), 2);
        assert_eq!([0u8; 9].as_slice().memory_usage(), 2);
        assert_eq!(vec![0u8; 17].memory_usage(), 3);
        assert_eq!("ééééé".memory_usage(), 5);
        assert_eq!(String::from("ééééé").memory_usage(), 5);
        assert_eq!(().memory_usage(), 1);
        assert_eq!(true.memory_usage(), 1);
        assert_eq!(200u8.memory_usage(), 1);
        assert_eq!(u64::MAX.memory_usage(), 1);
        assert_eq!('é'.memory_usage(), 1);
        let data = PlutusData::Array(MaybeIndefArray::Def(vec![PlutusData::BoundedBytes(
            BoundedBytes::from(vec![0u8; 9]),
        )]));
        assert_eq!(data.memory_usage(), 10);
        assert_eq!(
            Bls12_381G1Element::from_compressed([0; 48]).memory_usage(),
            18
        );
        assert_eq!(
            Bls12_381G2Element::from_compressed([0; 96]).memory_usage(),
            36
        );
        assert_eq!(Bls12_381MlResult::from_bytes(vec![]).memory_usage(), 72);
    }
}
