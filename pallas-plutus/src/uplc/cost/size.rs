//! Memory-usage size measures for UPLC constants and builtin argument wrappers.
//!
//! Mirrors `PlutusCore.Evaluation.Machine.ExMemoryUsage` (Plutus tag `1.73.0.0`).
//! Recursive traversals over `PlutusData` are iterative so deeply nested inputs
//! never overflow the native call stack.

use std::fmt;
use std::iter::FusedIterator;
use std::slice;

use dashu_int::IBig;
use dashu_int::ops::BitTest;
use pallas_codec::utils::{KeyValuePairs, MaybeIndefArray};
use pallas_primitives::{BigInt, PlutusData};

use crate::uplc::{
    Bls12_381G1Element, Bls12_381G2Element, Bls12_381MlResult, Constant, ConstantList,
    ConstantListIter, Data, DataView, Value,
};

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
///
/// Traverses the full string eagerly. For bounded or lazy costing, see
/// [`string_size_bounded`] and [`ExMemoryUsage::memory_usage_stream`].
#[inline]
pub fn string_size(s: &str) -> i64 {
    usize_to_sat_i64(s.chars().count())
}

/// Bounded variant of [`string_size`] returning `string_size(s).min(limit)`.
///
/// Stops scanning `s` once `limit` Unicode scalar values have been counted.
pub fn string_size_bounded(s: &str, limit: i64) -> i64 {
    if limit <= 0 {
        return limit;
    }
    let mut count = 0i64;
    for _ in s.chars() {
        count += 1;
        if count >= limit {
            return limit;
        }
    }
    count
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

#[cfg(test)]
thread_local! {
    static DATA_NODES_VISITED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static STR_CHUNKS_VISITED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
pub(crate) fn reset_visit_counters() {
    DATA_NODES_VISITED.with(|c| c.set(0));
    STR_CHUNKS_VISITED.with(|c| c.set(0));
}

#[cfg(test)]
pub(crate) fn data_nodes_visited() -> usize {
    DATA_NODES_VISITED.with(std::cell::Cell::get)
}

#[cfg(test)]
pub(crate) fn str_chunks_visited() -> usize {
    STR_CHUNKS_VISITED.with(std::cell::Cell::get)
}

enum DataFrame<'a> {
    Slice(slice::Iter<'a, PlutusData>),
    Map {
        iter: slice::Iter<'a, (PlutusData, PlutusData)>,
        pending_value: Option<&'a PlutusData>,
    },
}

/// Iterative pre-order cursor over `PlutusData` using O(depth) stack and O(1) work per node.
struct DataCursor<'a> {
    next: Option<&'a PlutusData>,
    stack: Vec<DataFrame<'a>>,
}

impl<'a> DataCursor<'a> {
    #[inline]
    fn new(root: &'a PlutusData) -> Self {
        Self {
            next: Some(root),
            stack: Vec::new(),
        }
    }

    fn next_node(&mut self) -> Option<&'a PlutusData> {
        let node = match self.next.take() {
            Some(n) => n,
            None => self.pop_from_stack()?,
        };

        #[cfg(test)]
        DATA_NODES_VISITED.with(|c| c.set(c.get() + 1));

        match node {
            PlutusData::Constr(c) => {
                let slice = match &c.fields {
                    MaybeIndefArray::Def(xs) | MaybeIndefArray::Indef(xs) => xs.as_slice(),
                };
                if !slice.is_empty() {
                    self.stack.push(DataFrame::Slice(slice.iter()));
                }
            }
            PlutusData::Array(MaybeIndefArray::Def(xs) | MaybeIndefArray::Indef(xs)) => {
                if !xs.is_empty() {
                    self.stack.push(DataFrame::Slice(xs.as_slice().iter()));
                }
            }
            PlutusData::Map(KeyValuePairs::Def(kvs) | KeyValuePairs::Indef(kvs)) => {
                if !kvs.is_empty() {
                    self.stack.push(DataFrame::Map {
                        iter: kvs.as_slice().iter(),
                        pending_value: None,
                    });
                }
            }
            PlutusData::BigInt(_) | PlutusData::BoundedBytes(_) => {}
        }

        Some(node)
    }

    fn pop_from_stack(&mut self) -> Option<&'a PlutusData> {
        while let Some(frame) = self.stack.last_mut() {
            match frame {
                DataFrame::Slice(iter) => {
                    if let Some(child) = iter.next() {
                        if iter.len() == 0 {
                            self.stack.pop();
                        }
                        return Some(child);
                    }
                    self.stack.pop();
                }
                DataFrame::Map {
                    iter,
                    pending_value,
                } => {
                    if let Some(val) = pending_value.take() {
                        if iter.len() == 0 {
                            self.stack.pop();
                        }
                        return Some(val);
                    }
                    if let Some((k, v)) = iter.next() {
                        *pending_value = Some(v);
                        return Some(k);
                    }
                    self.stack.pop();
                }
            }
        }
        None
    }
}

enum UplcDataFrame<'a> {
    List(ConstantListIter<'a>),
    Map {
        iter: ConstantListIter<'a>,
        pending_value: Option<&'a Data>,
    },
}

/// Iterative pre-order cursor over runtime [`Data`] using O(depth) stack and O(1) work per node.
struct UplcDataCursor<'a> {
    next: Option<&'a Data>,
    stack: Vec<UplcDataFrame<'a>>,
}

impl<'a> UplcDataCursor<'a> {
    #[inline]
    fn new(root: &'a Data) -> Self {
        Self {
            next: Some(root),
            stack: Vec::new(),
        }
    }

    fn next_node(&mut self) -> Option<&'a Data> {
        let node = match self.next.take() {
            Some(n) => n,
            None => self.pop_from_stack()?,
        };

        #[cfg(test)]
        DATA_NODES_VISITED.with(|c| c.set(c.get() + 1));

        match node.view() {
            DataView::Constr(_, fields) => {
                if !fields.is_empty() {
                    self.stack
                        .push(UplcDataFrame::List(fields.as_constant_list().iter()));
                }
            }
            DataView::List(items) => {
                if !items.is_empty() {
                    self.stack
                        .push(UplcDataFrame::List(items.as_constant_list().iter()));
                }
            }
            DataView::Map(entries) => {
                if !entries.is_empty() {
                    self.stack.push(UplcDataFrame::Map {
                        iter: entries.as_constant_list().iter(),
                        pending_value: None,
                    });
                }
            }
            DataView::I(_) | DataView::B(_) => {}
        }

        Some(node)
    }

    fn pop_from_stack(&mut self) -> Option<&'a Data> {
        while let Some(frame) = self.stack.last_mut() {
            match frame {
                UplcDataFrame::List(iter) => {
                    if let Some(Constant::Data(child)) = iter.next() {
                        if iter.len() == 0 {
                            self.stack.pop();
                        }
                        return Some(child);
                    }
                    self.stack.pop();
                }
                UplcDataFrame::Map {
                    iter,
                    pending_value,
                } => {
                    if let Some(val) = pending_value.take() {
                        if iter.len() == 0 {
                            self.stack.pop();
                        }
                        return Some(val);
                    }
                    if let Some(Constant::Pair(k, v)) = iter.next() {
                        let (Constant::Data(kd), Constant::Data(vd)) = (k.as_ref(), v.as_ref())
                        else {
                            unreachable!("DataPairList invariant");
                        };
                        *pending_value = Some(vd);
                        return Some(kd);
                    }
                    self.stack.pop();
                }
            }
        }
        None
    }
}

/// Incremental stream of size chunks whose saturating sum equals [`ExMemoryUsage::memory_usage`].
///
/// Mirrors `CostStream` from the Plutus Core reference so costing shapes such as `MinSize` and
/// diagonal comparisons can interleave two arguments and stop once the smaller one is exhausted.
pub struct SizeStream<'a> {
    inner: SizeStreamInner<'a>,
}

enum SizeStreamInner<'a> {
    Single(Option<i64>),
    Data(DataCursor<'a>),
    DataNodes(DataCursor<'a>),
    UplcData(UplcDataCursor<'a>),
    UplcDataNodes(UplcDataCursor<'a>),
    Str { rest: &'a str, emitted_any: bool },
    List { remaining: usize, done: bool },
}

impl fmt::Debug for SizeStream<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.inner {
            SizeStreamInner::Single(v) => f.debug_tuple("SizeStream::Single").field(v).finish(),
            SizeStreamInner::Data(_) => f.write_str("SizeStream::Data(..)"),
            SizeStreamInner::DataNodes(_) => f.write_str("SizeStream::DataNodes(..)"),
            SizeStreamInner::UplcData(_) => f.write_str("SizeStream::UplcData(..)"),
            SizeStreamInner::UplcDataNodes(_) => f.write_str("SizeStream::UplcDataNodes(..)"),
            SizeStreamInner::Str { .. } => f.write_str("SizeStream::Str(..)"),
            SizeStreamInner::List { .. } => f.write_str("SizeStream::List(..)"),
        }
    }
}

impl<'a> SizeStream<'a> {
    /// Creates a stream yielding a single precomputed size.
    #[inline]
    pub fn single(size: i64) -> Self {
        Self {
            inner: SizeStreamInner::Single(Some(size)),
        }
    }

    /// Creates an incremental stream for [`data_size`].
    #[inline]
    pub fn data(data: &'a PlutusData) -> Self {
        Self {
            inner: SizeStreamInner::Data(DataCursor::new(data)),
        }
    }

    /// Creates an incremental stream for [`data_node_count`].
    #[inline]
    pub fn data_nodes(data: &'a PlutusData) -> Self {
        Self {
            inner: SizeStreamInner::DataNodes(DataCursor::new(data)),
        }
    }

    /// Creates an incremental stream for [`uplc_data_size`].
    #[inline]
    pub fn uplc_data(data: &'a Data) -> Self {
        Self {
            inner: SizeStreamInner::UplcData(UplcDataCursor::new(data)),
        }
    }

    /// Creates an incremental stream for [`uplc_data_node_count`].
    #[inline]
    pub fn uplc_data_nodes(data: &'a Data) -> Self {
        Self {
            inner: SizeStreamInner::UplcDataNodes(UplcDataCursor::new(data)),
        }
    }

    /// Creates an incremental stream for [`string_size`], yielding chunks of up to 100 scalars
    /// (and a single `0` chunk for the empty string), matching `ExMemoryUsage Text`.
    #[inline]
    pub fn str(s: &'a str) -> Self {
        Self {
            inner: SizeStreamInner::Str {
                rest: s,
                emitted_any: false,
            },
        }
    }

    /// Creates an incremental stream for [`list_size`], yielding chunks of 100 elements plus a
    /// final remainder chunk, matching `ExMemoryUsage [a]`.
    #[inline]
    pub fn list<T>(items: &[T]) -> Self {
        Self::list_of_len(items.len())
    }

    /// Creates the stream of [`SizeStream::list`] for a list of `len` elements.
    #[inline]
    pub fn list_of_len(len: usize) -> Self {
        if len < 100 {
            Self::single(usize_to_sat_i64(len))
        } else {
            Self {
                inner: SizeStreamInner::List {
                    remaining: len,
                    done: false,
                },
            }
        }
    }

    /// Creates a single-element stream for [`value_total_size`], matching
    /// `ExMemoryUsage ValueTotalSize`.
    #[inline]
    pub fn value_total(value: &'a Value) -> Self {
        Self::single(value_total_size(value))
    }

    #[inline]
    pub(crate) fn into_single(self) -> Result<i64, Self> {
        match self.inner {
            SizeStreamInner::Single(Some(size)) => Ok(size),
            SizeStreamInner::Single(None) => Ok(0),
            _ => Err(self),
        }
    }
}

impl Iterator for SizeStream<'_> {
    type Item = i64;

    fn next(&mut self) -> Option<i64> {
        match &mut self.inner {
            SizeStreamInner::Single(slot) => slot.take(),
            SizeStreamInner::Data(cursor) => cursor.next_node().map(|node| match node {
                PlutusData::BigInt(n) => 4i64.saturating_add(plutus_bigint_size(n)),
                PlutusData::BoundedBytes(bs) => 4i64.saturating_add(bytestring_size(bs)),
                _ => 4,
            }),
            SizeStreamInner::DataNodes(cursor) => cursor.next_node().map(|_| 1),
            SizeStreamInner::UplcData(cursor) => cursor.next_node().map(|node| match node.view() {
                DataView::I(n) => 4i64.saturating_add(integer_size(n)),
                DataView::B(bs) => 4i64.saturating_add(bytestring_size(bs)),
                _ => 4,
            }),
            SizeStreamInner::UplcDataNodes(cursor) => cursor.next_node().map(|_| 1),
            SizeStreamInner::Str { rest, emitted_any } => {
                if rest.is_empty() {
                    if *emitted_any {
                        return None;
                    }
                    *emitted_any = true;
                    return Some(0);
                }
                *emitted_any = true;
                #[cfg(test)]
                STR_CHUNKS_VISITED.with(|c| c.set(c.get() + 1));
                let mut count = 0i64;
                let mut chars = rest.chars();
                while count < 100 && chars.next().is_some() {
                    count += 1;
                }
                *rest = chars.as_str();
                Some(count)
            }
            SizeStreamInner::List { remaining, done } => {
                if *done {
                    return None;
                }
                if *remaining >= 100 {
                    *remaining -= 100;
                    Some(100)
                } else {
                    *done = true;
                    Some(usize_to_sat_i64(*remaining))
                }
            }
        }
    }
}

impl FusedIterator for SizeStream<'_> {}

#[cfg(test)]
struct RunningStream<'a> {
    stream: SizeStream<'a>,
    total: i64,
    done: bool,
}

#[cfg(test)]
impl<'a> RunningStream<'a> {
    #[inline]
    fn new(mut stream: SizeStream<'a>) -> Self {
        if let SizeStreamInner::Single(slot) = &mut stream.inner {
            let total = slot.take().unwrap_or(0);
            return Self {
                stream,
                total,
                done: true,
            };
        }
        Self {
            stream,
            total: 0,
            done: false,
        }
    }

    #[inline]
    fn step(&mut self) {
        if self.done {
            return;
        }
        match self.stream.next() {
            Some(chunk) => {
                debug_assert!(chunk >= 0);
                self.total = self.total.saturating_add(chunk);
                if self.total == i64::MAX {
                    self.done = true;
                }
            }
            None => {
                self.done = true;
            }
        }
    }

    #[inline]
    fn advance_to(&mut self, target: i64) {
        while !self.done && self.total < target {
            self.step();
        }
    }

    #[inline]
    fn advance_past(&mut self, target: i64) {
        while !self.done && self.total <= target {
            self.step();
        }
    }
}

/// Computes `min(sum(a), sum(b))`, stopping as soon as the smaller stream is exhausted and the
/// larger stream has reached at least that total. Returns `(min, exact_a, exact_b)`.
#[cfg(test)]
pub(crate) fn min_streams(a: SizeStream<'_>, b: SizeStream<'_>) -> (i64, Option<i64>, Option<i64>) {
    let mut sa = RunningStream::new(a);
    let mut sb = RunningStream::new(b);

    loop {
        if sa.done {
            sb.advance_to(sa.total);
            return (
                sa.total.min(sb.total),
                Some(sa.total),
                sb.done.then_some(sb.total),
            );
        }
        if sb.done {
            sa.advance_to(sb.total);
            return (
                sa.total.min(sb.total),
                sa.done.then_some(sa.total),
                Some(sb.total),
            );
        }
        if sa.total <= sb.total {
            sa.step();
        } else {
            sb.step();
        }
    }
}

#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StreamCmp {
    Less { a: i64, b: Option<i64> },
    Equal(i64),
    Greater { a: Option<i64>, b: i64 },
}

/// Compares `sum(a)` against `sum(b)`, stopping once the smaller stream finishes and the larger
/// strictly exceeds it.
#[cfg(test)]
pub(crate) fn compare_streams(a: SizeStream<'_>, b: SizeStream<'_>) -> StreamCmp {
    let mut sa = RunningStream::new(a);
    let mut sb = RunningStream::new(b);

    loop {
        if sa.done {
            sb.advance_past(sa.total);
            return match sa.total.cmp(&sb.total) {
                std::cmp::Ordering::Less => StreamCmp::Less {
                    a: sa.total,
                    b: sb.done.then_some(sb.total),
                },
                std::cmp::Ordering::Equal => {
                    debug_assert!(sb.done);
                    StreamCmp::Equal(sa.total)
                }
                std::cmp::Ordering::Greater => {
                    debug_assert!(sb.done);
                    StreamCmp::Greater {
                        a: Some(sa.total),
                        b: sb.total,
                    }
                }
            };
        }
        if sb.done {
            sa.advance_past(sb.total);
            return match sa.total.cmp(&sb.total) {
                std::cmp::Ordering::Less => {
                    debug_assert!(sa.done);
                    StreamCmp::Less {
                        a: sa.total,
                        b: Some(sb.total),
                    }
                }
                std::cmp::Ordering::Equal => {
                    debug_assert!(sa.done);
                    StreamCmp::Equal(sa.total)
                }
                std::cmp::Ordering::Greater => StreamCmp::Greater {
                    a: sa.done.then_some(sa.total),
                    b: sb.total,
                },
            };
        }
        if sa.total <= sb.total {
            sa.step();
        } else {
            sb.step();
        }
    }
}

/// Default memory usage of a `PlutusData` tree (`ExMemoryUsage Data`).
///
/// Charges `4` per node plus the integer or byte-string payload size for `I` and `B` leaves.
/// Constructor tags are not counted. Traverses the full tree eagerly; for bounded or lazy
/// costing, see [`data_size_bounded`] and [`ExMemoryUsage::memory_usage_stream`].
pub fn data_size(data: &PlutusData) -> i64 {
    SizeStream::data(data).fold(0i64, i64::saturating_add)
}

/// Bounded variant of [`data_size`] returning `data_size(data).min(limit)`.
///
/// Stops traversing `data` as soon as the accumulated size reaches `limit`.
pub fn data_size_bounded(data: &PlutusData, limit: i64) -> i64 {
    if limit <= 0 {
        return limit;
    }
    let mut total = 0i64;
    for chunk in SizeStream::data(data) {
        total = total.saturating_add(chunk);
        if total >= limit {
            return limit;
        }
    }
    total
}

/// Node count of a `PlutusData` tree (`DataNodeCount`), counting `1` per node.
///
/// Traverses the full tree eagerly; for bounded or lazy costing, see [`data_node_count_bounded`]
/// and [`ExMemoryUsage::memory_usage_stream`].
pub fn data_node_count(data: &PlutusData) -> i64 {
    SizeStream::data_nodes(data).fold(0i64, i64::saturating_add)
}

/// Bounded variant of [`data_node_count`] returning `data_node_count(data).min(limit)`.
///
/// Stops traversing `data` as soon as `limit` nodes have been visited.
pub fn data_node_count_bounded(data: &PlutusData, limit: i64) -> i64 {
    if limit <= 0 {
        return limit;
    }
    let mut count = 0i64;
    for chunk in SizeStream::data_nodes(data) {
        count = count.saturating_add(chunk);
        if count >= limit {
            return limit;
        }
    }
    count
}

/// Total number of `(currency, token)` entries in a `Value` (`ValueTotalSize`).
#[inline]
pub fn value_total_size(value: &Value) -> i64 {
    usize_to_sat_i64(value.total_size())
}

/// Number of currency policies in a `Value` (`ValueOuterSize`).
#[inline]
pub fn value_outer_size(value: &Value) -> i64 {
    usize_to_sat_i64(value.outer_size())
}

/// Depth of the outer policy map of a `Value` (`ValueOuterDepth`).
///
/// Empty values measure `1`, non-empty values measure `floor(log2(outer_size)) + 1`.
#[inline]
pub fn value_outer_depth(value: &Value) -> i64 {
    let outer = value.outer_size();
    if outer > 0 { log2_plus_one(outer) } else { 1 }
}

/// Sum of outer map depth and largest inner map depth of a `Value` (`ValueMaxDepth`).
///
/// Empty values measure `0`; otherwise `log(outer) + log(max_inner)` where
/// `log(n) = floor(log2(n)) + 1` for `n > 0` and `0` for `n == 0`.
#[inline]
pub fn value_max_depth(value: &Value) -> i64 {
    let outer = value.outer_size();
    let max_inner = value.max_inner_size();
    let log_outer = if outer > 0 { log2_plus_one(outer) } else { 0 };
    let log_inner = if max_inner > 0 {
        log2_plus_one(max_inner)
    } else {
        0
    };
    log_outer.saturating_add(log_inner)
}

/// Default memory usage of a runtime [`Data`] tree (`ExMemoryUsage Data`).
///
/// Charges `4` per node plus the integer or byte-string payload size for `I` and `B` leaves.
/// Constructor tags are not counted.
pub fn uplc_data_size(data: &Data) -> i64 {
    data.cached_memory_usage()
}

/// Node count of a runtime [`Data`] tree (`DataNodeCount`), counting `1` per node.
pub fn uplc_data_node_count(data: &Data) -> i64 {
    data.cached_node_count()
}

/// Default memory-usage size measure of any UPLC [`Constant`].
pub fn constant_size(constant: &Constant) -> i64 {
    match constant {
        Constant::Integer(i) => integer_size(i),
        Constant::ByteString(bs) => bytestring_size(bs),
        Constant::String(s) => string_size(s),
        Constant::Unit => UNIT_SIZE,
        Constant::Bool(_) => BOOL_SIZE,
        Constant::List(_, items) => usize_to_sat_i64(items.len()),
        Constant::Pair(_, _) => PAIR_SIZE,
        Constant::Array(_, items) => usize_to_sat_i64(items.len()),
        Constant::Data(d) => uplc_data_size(d),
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

    /// Returns the exact saturating total size in O(1) when available without traversal.
    #[inline]
    fn known_memory_usage(&self) -> Option<i64> {
        None
    }

    /// Returns an incremental stream of size chunks whose saturating sum equals
    /// [`Self::memory_usage`].
    ///
    /// Types whose size requires a traversal override this so lazy `MinSize` and diagonal
    /// costing paths can stop once the smaller argument finishes.
    #[inline]
    fn memory_usage_stream(&self) -> SizeStream<'_> {
        SizeStream::single(self.memory_usage())
    }
}

impl<T: ExMemoryUsage + ?Sized> ExMemoryUsage for &T {
    #[inline]
    fn memory_usage(&self) -> i64 {
        (**self).memory_usage()
    }

    #[inline]
    fn known_memory_usage(&self) -> Option<i64> {
        (**self).known_memory_usage()
    }

    #[inline]
    fn memory_usage_stream(&self) -> SizeStream<'_> {
        (**self).memory_usage_stream()
    }
}

/// Wraps a zero-argument closure as a lazily evaluated [`ExMemoryUsage`] measure.
///
/// Useful for callers that hold an unlifted slice or custom value and want costing shapes to
/// evaluate the size only if the shape depends on that argument.
#[derive(Debug, Clone, Copy)]
pub struct LazySize<F>(pub F);

impl<F: Fn() -> i64> ExMemoryUsage for LazySize<F> {
    #[inline]
    fn memory_usage(&self) -> i64 {
        (self.0)()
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

                #[inline]
                fn known_memory_usage(&self) -> Option<i64> {
                    Some(self.memory_usage())
                }
            }
        )*
    };
}

impl_memory_usage! {
    IBig => |v| integer_size(v),
    [u8] => |v| bytestring_size(v),
    Vec<u8> => |v| bytestring_size(v),
    () => |_v| UNIT_SIZE,
    bool => |_v| BOOL_SIZE,
    u8 => |_v| 1,
    u64 => |_v| 1,
    char => |_v| 1,
    Bls12_381G1Element => |_v| BLS12_381_G1_SIZE,
    Bls12_381G2Element => |_v| BLS12_381_G2_SIZE,
    Bls12_381MlResult => |_v| BLS12_381_ML_RESULT_SIZE,
}

impl ExMemoryUsage for str {
    #[inline]
    fn memory_usage(&self) -> i64 {
        string_size(self)
    }

    #[inline]
    fn memory_usage_stream(&self) -> SizeStream<'_> {
        SizeStream::str(self)
    }
}

impl ExMemoryUsage for String {
    #[inline]
    fn memory_usage(&self) -> i64 {
        string_size(self)
    }

    #[inline]
    fn memory_usage_stream(&self) -> SizeStream<'_> {
        SizeStream::str(self.as_str())
    }
}

impl ExMemoryUsage for PlutusData {
    #[inline]
    fn memory_usage(&self) -> i64 {
        data_size(self)
    }

    #[inline]
    fn memory_usage_stream(&self) -> SizeStream<'_> {
        SizeStream::data(self)
    }
}

impl ExMemoryUsage for ConstantList {
    #[inline]
    fn memory_usage(&self) -> i64 {
        usize_to_sat_i64(self.len())
    }

    #[inline]
    fn known_memory_usage(&self) -> Option<i64> {
        Some(self.memory_usage())
    }

    #[inline]
    fn memory_usage_stream(&self) -> SizeStream<'_> {
        SizeStream::list_of_len(self.len())
    }
}

impl ExMemoryUsage for Data {
    #[inline]
    fn memory_usage(&self) -> i64 {
        uplc_data_size(self)
    }

    #[inline]
    fn known_memory_usage(&self) -> Option<i64> {
        Some(self.cached_memory_usage())
    }

    #[inline]
    fn memory_usage_stream(&self) -> SizeStream<'_> {
        SizeStream::uplc_data(self)
    }
}

impl ExMemoryUsage for Value {
    #[inline]
    fn memory_usage(&self) -> i64 {
        value_total_size(self)
    }

    #[inline]
    fn memory_usage_stream(&self) -> SizeStream<'_> {
        SizeStream::value_total(self)
    }
}

impl ExMemoryUsage for Constant {
    #[inline]
    fn memory_usage(&self) -> i64 {
        constant_size(self)
    }

    #[inline]
    fn known_memory_usage(&self) -> Option<i64> {
        match self {
            Constant::Data(d) => Some(d.cached_memory_usage()),
            Constant::List(_, items) => Some(usize_to_sat_i64(items.len())),
            Constant::String(_) | Constant::Value(_) => None,
            other => Some(constant_size(other)),
        }
    }

    #[inline]
    fn memory_usage_stream(&self) -> SizeStream<'_> {
        match self {
            Constant::Data(d) => SizeStream::uplc_data(d),
            Constant::String(s) => SizeStream::str(s),
            Constant::List(_, items) => SizeStream::list_of_len(items.len()),
            Constant::Value(v) => SizeStream::value_total(v),
            other => SizeStream::single(constant_size(other)),
        }
    }
}

macro_rules! define_size_wrapper {
    ($( #[doc = $doc:expr] $name:ident($inner:ty) => $func:ident $(, $tag:ident $(=> $stream:ident)? )? ),* $(,)?) => {
        $(
            #[doc = $doc]
            #[derive(Debug, Clone, Copy)]
            pub struct $name<'a>(pub &'a $inner);

            impl ExMemoryUsage for $name<'_> {
                #[inline]
                fn memory_usage(&self) -> i64 {
                    $func(self.0)
                }

                $(
                    define_size_wrapper!(@extra $tag $(=> $stream)?);
                )?
            }
        )*
    };
    (@extra known) => {
        #[inline]
        fn known_memory_usage(&self) -> Option<i64> {
            Some(self.memory_usage())
        }
    };
    (@extra stream => $stream:ident) => {
        #[inline]
        fn memory_usage_stream(&self) -> SizeStream<'_> {
            SizeStream::$stream(self.0)
        }
    };
}

define_size_wrapper! {
    /// Wrapper costing an integer byte count as 8-byte words (`NumBytesCostedAsNumWords`).
    NumBytesCostedAsNumWords(IBig) => num_bytes_as_words, known,
    /// Wrapper costing an integer by its literal absolute value (`IntegerCostedLiterally`).
    IntegerCostedLiterally(IBig) => integer_literally, known,
    /// Wrapper costing a UTF-8 string by `byte_len / 4` (`TextCostedByByteLength`).
    TextCostedByByteLength(str) => text_byte_length_size, known,
    /// Wrapper costing `PlutusData` by its node count (`DataNodeCount`).
    DataNodeCount(PlutusData) => data_node_count, stream => data_nodes,
    /// Wrapper costing a `Value` by its total `(currency, token)` count (`ValueTotalSize`).
    ValueTotalSize(Value) => value_total_size, stream => value_total,
    /// Wrapper costing a `Value` by its policy count (`ValueOuterSize`).
    ValueOuterSize(Value) => value_outer_size, known,
    /// Wrapper costing a `Value` by its outer map depth (`ValueOuterDepth`).
    ValueOuterDepth(Value) => value_outer_depth, known,
    /// Wrapper costing a `Value` by `log(outer) + log(max_inner)` (`ValueMaxDepth`).
    ValueMaxDepth(Value) => value_max_depth,
}

/// Wrapper costing a runtime [`Data`] tree by its node count (`DataNodeCount`).
#[derive(Debug, Clone, Copy)]
pub struct UplcDataNodeCount<'a>(pub &'a Data);

impl ExMemoryUsage for UplcDataNodeCount<'_> {
    #[inline]
    fn memory_usage(&self) -> i64 {
        uplc_data_node_count(self.0)
    }

    #[inline]
    fn known_memory_usage(&self) -> Option<i64> {
        Some(self.0.cached_node_count())
    }

    #[inline]
    fn memory_usage_stream(&self) -> SizeStream<'_> {
        SizeStream::uplc_data_nodes(self.0)
    }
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
        Value::from_validated_map(outer)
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
                crate::uplc::data::drain_plutus_data(&mut cur);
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
            Constant::List(Arc::new(Type::Integer), vec![].into()).memory_usage(),
            0
        );
        assert_eq!(
            Constant::List(
                Arc::new(Type::Integer),
                vec![Constant::Integer(IBig::from(1)); 3].into()
            )
            .memory_usage(),
            3
        );
        assert_eq!(
            Constant::Array(Arc::new(Type::Bool), crate::uplc::ConstantArray::new()).memory_usage(),
            0
        );
        assert_eq!(
            Constant::Array(Arc::new(Type::Bool), vec![Constant::Bool(false); 4].into())
                .memory_usage(),
            4
        );
        assert_eq!(
            Constant::Pair(Arc::new(Constant::Unit), Arc::new(Constant::Unit)).memory_usage(),
            i64::MAX
        );
        assert_eq!(Constant::Data(Data::integer(7)).memory_usage(), 5);
        let ml = pallas_crypto::bls12_381::miller_loop(
            &pallas_crypto::bls12_381::G1::zero(),
            &pallas_crypto::bls12_381::G2::zero(),
        );
        assert_eq!(
            Constant::Bls12_381G1Element(Bls12_381G1Element::zero()).memory_usage(),
            18
        );
        assert_eq!(
            Constant::Bls12_381G2Element(Bls12_381G2Element::zero()).memory_usage(),
            36
        );
        assert_eq!(
            Constant::Bls12_381MlResult(Bls12_381MlResult::from(ml)).memory_usage(),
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
        let ml = pallas_crypto::bls12_381::miller_loop(
            &pallas_crypto::bls12_381::G1::zero(),
            &pallas_crypto::bls12_381::G2::zero(),
        );
        assert_eq!(Bls12_381G1Element::zero().memory_usage(), 18);
        assert_eq!(Bls12_381G2Element::zero().memory_usage(), 36);
        assert_eq!(Bls12_381MlResult::from(ml).memory_usage(), 72);
    }

    #[test]
    fn size_stream_sums_match_eager_measures_for_all_types() {
        let i0 = PlutusData::BigInt(BigInt::Int(Int::from(0)));
        let b9 = PlutusData::BoundedBytes(BoundedBytes::from(vec![0u8; 9]));
        let nested_map = PlutusData::Map(KeyValuePairs::Def(vec![
            (
                PlutusData::Array(MaybeIndefArray::Def(vec![i0.clone()])),
                PlutusData::Constr(Constr {
                    tag: 121,
                    any_constructor: None,
                    fields: MaybeIndefArray::Def(vec![b9.clone(), i0.clone()]),
                }),
            ),
            (b9.clone(), i0.clone()),
        ]));

        assert_eq!(
            nested_map
                .memory_usage_stream()
                .fold(0i64, i64::saturating_add),
            nested_map.memory_usage()
        );
        assert_eq!(
            DataNodeCount(&nested_map)
                .memory_usage_stream()
                .fold(0i64, i64::saturating_add),
            DataNodeCount(&nested_map).memory_usage()
        );
        let const_data = Constant::Data(Data::try_from(nested_map).expect("valid PlutusData"));
        assert_eq!(
            const_data
                .memory_usage_stream()
                .fold(0i64, i64::saturating_add),
            const_data.memory_usage()
        );

        for s in ["", "abc", &"a".repeat(100), &"🦀".repeat(250)] {
            assert_eq!(
                s.memory_usage_stream().fold(0i64, i64::saturating_add),
                s.memory_usage()
            );
            let owned = s.to_owned();
            assert_eq!(
                owned.memory_usage_stream().fold(0i64, i64::saturating_add),
                owned.memory_usage()
            );
            let cs = Constant::String(owned);
            assert_eq!(
                cs.memory_usage_stream().fold(0i64, i64::saturating_add),
                cs.memory_usage()
            );
        }

        let empty_val = Value::empty();
        let multi_val = make_value(&[(b"p1", &[(b"a", 1), (b"b", 2)]), (b"p2", &[(b"c", 3)])]);
        for v in [&empty_val, &multi_val] {
            assert_eq!(
                v.memory_usage_stream().fold(0i64, i64::saturating_add),
                v.memory_usage()
            );
            assert_eq!(
                ValueTotalSize(v)
                    .memory_usage_stream()
                    .fold(0i64, i64::saturating_add),
                ValueTotalSize(v).memory_usage()
            );
        }
    }

    #[test]
    fn bounded_measures_stop_early_on_large_inputs() {
        let small = PlutusData::BigInt(BigInt::Int(Int::from(0))); // size 5, 1 node
        let flat_big = PlutusData::Array(MaybeIndefArray::Def(vec![small.clone(); 50_000]));
        let flat_size = 4 + 50_000 * 5;

        for limit in [-5, 0, 1, 4, 5, 9, 100] {
            reset_visit_counters();
            assert_eq!(data_size_bounded(&flat_big, limit), flat_size.min(limit));
            let visited = data_nodes_visited();
            assert!(
                visited <= (limit.max(0) as usize) / 4 + 2,
                "limit={limit}, visited={visited}"
            );

            reset_visit_counters();
            assert_eq!(
                data_node_count_bounded(&flat_big, limit),
                50_001i64.min(limit)
            );
            let visited_nodes = data_nodes_visited();
            assert!(
                visited_nodes <= (limit.max(0) as usize) + 1,
                "limit={limit}, visited={visited_nodes}"
            );
        }

        // Exact boundary checks on small data.
        assert_eq!(data_size_bounded(&small, 5), 5);
        assert_eq!(data_size_bounded(&small, 10), 5);
        assert_eq!(data_node_count_bounded(&small, 1), 1);
        assert_eq!(data_node_count_bounded(&small, 10), 1);

        // String bounded scan.
        let long_str = "🦀".repeat(50_000);
        assert_eq!(string_size_bounded(&long_str, -1), -1);
        assert_eq!(string_size_bounded(&long_str, 0), 0);
        assert_eq!(string_size_bounded(&long_str, 7), 7);
        assert_eq!(string_size_bounded("hi", 10), 2);
        assert_eq!(string_size_bounded("", 0), 0);
        assert_eq!(string_size_bounded("", -3), -3);
    }

    #[test]
    fn min_and_compare_streams_bound_traversal_in_either_order() {
        let small = PlutusData::BigInt(BigInt::Int(Int::from(0))); // size 5
        let flat_big = PlutusData::Array(MaybeIndefArray::Def(vec![small.clone(); 50_000]));

        // min_streams: (big, small) and (small, big) both visit <= 4 nodes.
        reset_visit_counters();
        let (m1, ea1, eb1) =
            min_streams(flat_big.memory_usage_stream(), small.memory_usage_stream());
        assert_eq!(m1, 5);
        assert_eq!(ea1, None);
        assert_eq!(eb1, Some(5));
        assert!(
            data_nodes_visited() <= 4,
            "visited={}",
            data_nodes_visited()
        );

        reset_visit_counters();
        let (m2, ea2, eb2) =
            min_streams(small.memory_usage_stream(), flat_big.memory_usage_stream());
        assert_eq!(m2, 5);
        assert_eq!(ea2, Some(5));
        assert_eq!(eb2, None);
        assert!(
            data_nodes_visited() <= 4,
            "visited={}",
            data_nodes_visited()
        );

        // compare_streams: (big, small) -> Greater, (small, big) -> Less, both bounded.
        reset_visit_counters();
        assert_eq!(
            compare_streams(flat_big.memory_usage_stream(), small.memory_usage_stream()),
            StreamCmp::Greater { a: None, b: 5 }
        );
        assert!(
            data_nodes_visited() <= 4,
            "visited={}",
            data_nodes_visited()
        );

        reset_visit_counters();
        assert_eq!(
            compare_streams(small.memory_usage_stream(), flat_big.memory_usage_stream()),
            StreamCmp::Less { a: 5, b: None }
        );
        assert!(
            data_nodes_visited() <= 4,
            "visited={}",
            data_nodes_visited()
        );

        // Equal streams return Equal(exact).
        assert_eq!(
            compare_streams(small.memory_usage_stream(), small.memory_usage_stream()),
            StreamCmp::Equal(5)
        );

        // Strings: bounded chunks in both orders.
        let long_str = "a".repeat(50_000);
        reset_visit_counters();
        let (sm1, _, _) = min_streams(long_str.memory_usage_stream(), "hi".memory_usage_stream());
        assert_eq!(sm1, 2);
        assert!(str_chunks_visited() <= 2, "chunks={}", str_chunks_visited());

        reset_visit_counters();
        assert_eq!(
            compare_streams("hi".memory_usage_stream(), long_str.memory_usage_stream()),
            StreamCmp::Less { a: 2, b: None }
        );
        assert!(str_chunks_visited() <= 2, "chunks={}", str_chunks_visited());

        // Negative Single values and i64::MAX saturation.
        assert_eq!(
            min_streams(SizeStream::single(-5), small.memory_usage_stream()).0,
            -5
        );
        assert_eq!(
            compare_streams(SizeStream::single(-5), "".memory_usage_stream()),
            StreamCmp::Less { a: -5, b: None }
        );
        assert_eq!(
            compare_streams(SizeStream::single(i64::MAX), SizeStream::single(i64::MAX)),
            StreamCmp::Equal(i64::MAX)
        );
        assert_eq!(
            compare_streams(SizeStream::single(0), "".memory_usage_stream()),
            StreamCmp::Equal(0)
        );
    }

    #[test]
    fn deep_branching_data_cursor_runs_on_2mib_stack() {
        std::thread::Builder::new()
            .stack_size(2 * 1024 * 1024)
            .spawn(|| {
                let depth = 5_000usize;
                let leaf = PlutusData::BigInt(BigInt::Int(Int::from(1)));
                let mut cur = leaf.clone();
                for _ in 0..depth {
                    // Two children per level keeps active frames on the cursor stack.
                    cur = PlutusData::Array(MaybeIndefArray::Def(vec![leaf.clone(), cur]));
                }
                assert_eq!(data_size(&cur), (depth as i64) * 9 + 5);
                assert_eq!(data_node_count(&cur), (depth as i64) * 2 + 1);
                crate::uplc::data::drain_plutus_data(&mut cur);
            })
            .expect("spawn 2 MiB thread")
            .join()
            .expect("2 MiB thread panicked");
    }

    #[test]
    fn lazy_size_wrapper_invokes_closure_only_when_measured() {
        let calls = std::cell::Cell::new(0usize);
        let lazy = LazySize(|| {
            calls.set(calls.get() + 1);
            42
        });
        assert_eq!(calls.get(), 0);
        assert_eq!(lazy.memory_usage(), 42);
        assert_eq!(calls.get(), 1);
    }

    #[test]
    fn multi_chunk_streams_have_hand_computed_sizes() {
        let i0 = PlutusData::BigInt(BigInt::Int(Int::from(0))); // size 5, 1 node
        let b9 = PlutusData::BoundedBytes(BoundedBytes::from(vec![0u8; 9])); // size 6, 1 node
        let list = |xs| PlutusData::Array(MaybeIndefArray::Def(xs));
        let constr = |xs| {
            PlutusData::Constr(Constr {
                tag: 121,
                any_constructor: None,
                fields: MaybeIndefArray::Def(xs),
            })
        };
        let map = |kvs| PlutusData::Map(KeyValuePairs::Def(kvs));

        // A container followed by a sibling, and maps with several entries.
        let nested_list = list(vec![list(vec![i0.clone()]), i0.clone()]);
        let nested_constr = constr(vec![constr(vec![i0.clone()]), i0.clone()]);
        let pairs = map(vec![(i0.clone(), i0.clone()), (i0.clone(), i0.clone())]);
        let mixed = map(vec![
            (list(vec![i0.clone()]), constr(vec![b9.clone(), i0.clone()])),
            (map(vec![]), b9.clone()),
            (b9, i0),
        ]);
        for (data, size, nodes) in [
            (&nested_list, 18, 4),
            (&nested_constr, 18, 4),
            (&pairs, 24, 5),
            (&mixed, 49, 10),
        ] {
            assert_eq!(data_size(data), size, "{data:?}");
            assert_eq!(data_node_count(data), nodes, "{data:?}");
        }

        // Two streams of several chunks each.
        let (small, large) = (
            || SizeStream::data(&nested_list),
            || SizeStream::data(&pairs),
        );
        assert_eq!(min_streams(small(), large()).0, 18);
        assert_eq!(min_streams(large(), small()).0, 18);
        assert_eq!(compare_streams(small(), small()), StreamCmp::Equal(18));
        let text = "a".repeat(250);
        assert_eq!(
            compare_streams(SizeStream::str(&text), SizeStream::str(&text)),
            StreamCmp::Equal(250)
        );

        // Several chunks against one precomputed size.
        let one = SizeStream::single;
        assert_eq!(min_streams(large(), one(18)).0, 18);
        assert_eq!(min_streams(one(18), large()).0, 18);
        assert_eq!(compare_streams(small(), one(18)), StreamCmp::Equal(18));
        assert_eq!(compare_streams(one(18), small()), StreamCmp::Equal(18));
        assert_eq!(
            compare_streams(one(19), small()),
            StreamCmp::Greater { a: Some(19), b: 18 }
        );
        assert_eq!(
            compare_streams(small(), one(19)),
            StreamCmp::Less { a: 18, b: Some(19) }
        );
    }

    #[test]
    fn constant_streams_match_the_wrapped_measure() {
        let value = make_value(&[(b"p", &[(b"t", 1), (b"u", 2)]), (b"q", &[(b"t", 3)])]);
        for (constant, size) in [
            (Constant::Integer(IBig::from(1u8) << 6400), 101),
            (Constant::ByteString(vec![0; 1000]), 125),
            (Constant::Value(value), 3),
        ] {
            assert_eq!(
                constant
                    .memory_usage_stream()
                    .fold(0i64, i64::saturating_add),
                size,
                "{constant:?}"
            );
        }

        // A string held in a constant or a `String` is scanned only as far as needed.
        let long = "a".repeat(50_000);
        let long_constant = Constant::String(long.clone());
        for stream in [
            long_constant.memory_usage_stream(),
            long.memory_usage_stream(),
        ] {
            reset_visit_counters();
            assert_eq!(
                compare_streams(stream, SizeStream::str("a")),
                StreamCmp::Greater { a: None, b: 1 }
            );
            assert!(str_chunks_visited() <= 2);
        }
    }

    #[test]
    fn size_stream_chunk_boundaries_match_reference() {
        // ExMemoryUsage Text: empty -> [0], 1..=100 -> [len], >100 -> chunks of 100.
        assert_eq!(SizeStream::str("").collect::<Vec<_>>(), vec![0]);
        assert_eq!(SizeStream::str("abc").collect::<Vec<_>>(), vec![3]);
        assert_eq!(
            SizeStream::str(&"a".repeat(100)).collect::<Vec<_>>(),
            vec![100]
        );
        assert_eq!(
            SizeStream::str(&"a".repeat(101)).collect::<Vec<_>>(),
            vec![100, 1]
        );
        assert_eq!(
            SizeStream::str(&"a".repeat(200)).collect::<Vec<_>>(),
            vec![100, 100]
        );
        assert_eq!(
            SizeStream::str(&"a".repeat(201)).collect::<Vec<_>>(),
            vec![100, 100, 1]
        );

        // ExMemoryUsage [a]: dropN @100 yields [len] for <100, [100, ..., rem] (trailing 0 on multiples of 100).
        let mk_list =
            |n: usize| Constant::List(Arc::new(Type::Unit), vec![Constant::Unit; n].into());
        assert_eq!(
            mk_list(0).memory_usage_stream().collect::<Vec<_>>(),
            vec![0]
        );
        assert_eq!(
            mk_list(99).memory_usage_stream().collect::<Vec<_>>(),
            vec![99]
        );
        assert_eq!(
            mk_list(100).memory_usage_stream().collect::<Vec<_>>(),
            vec![100, 0]
        );
        assert_eq!(
            mk_list(101).memory_usage_stream().collect::<Vec<_>>(),
            vec![100, 1]
        );
        assert_eq!(
            mk_list(200).memory_usage_stream().collect::<Vec<_>>(),
            vec![100, 100, 0]
        );

        // ExMemoryUsage Value / ValueTotalSize: singletonRose (one chunk regardless of policy count).
        let empty = Value::empty();
        let multi = make_value(&[(b"p1", &[(b"a", 1), (b"b", 2)]), (b"p2", &[(b"c", 3)])]);
        assert_eq!(empty.memory_usage_stream().collect::<Vec<_>>(), vec![0]);
        assert_eq!(multi.memory_usage_stream().collect::<Vec<_>>(), vec![3]);
        assert_eq!(
            ValueTotalSize(&multi)
                .memory_usage_stream()
                .collect::<Vec<_>>(),
            vec![3]
        );
        assert_eq!(
            Constant::Value(multi)
                .memory_usage_stream()
                .collect::<Vec<_>>(),
            vec![3]
        );

        // ExMemoryUsage Data / DataNodeCount: exact pre-order chunks.
        let i0 = PlutusData::BigInt(BigInt::Int(Int::from(0))); // 5
        let b9 = PlutusData::BoundedBytes(BoundedBytes::from(vec![0u8; 9])); // 6
        let tree = PlutusData::Map(KeyValuePairs::Def(vec![(
            PlutusData::Array(MaybeIndefArray::Def(vec![i0.clone()])),
            b9,
        )]));
        assert_eq!(
            tree.memory_usage_stream().collect::<Vec<_>>(),
            vec![4, 4, 5, 6]
        );
        assert_eq!(
            DataNodeCount(&tree)
                .memory_usage_stream()
                .collect::<Vec<_>>(),
            vec![1, 1, 1, 1]
        );
    }
}
