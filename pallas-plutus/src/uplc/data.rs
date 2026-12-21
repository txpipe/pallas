//! Runtime Plutus `Data` value with shared payloads and arbitrary-precision
//! constructor tags.
//!
//! Models `PlutusCore.Data.Data` (`Constr Integer [Data]`, `Map [(Data, Data)]`,
//! `List [Data]`, `I Integer`, `B ByteString`) backed by [`ConstantList`] and
//! [`Arc<Constant>`] so `constrData`, `unConstrData`, `mapData`, `unMapData`,
//! `listData`, `unListData`, `iData`, `unIData`, `bData`, `unBData`, and `case`
//! on `Data` share child payloads in constant time.

use std::collections::HashSet;
use std::fmt;
use std::iter::FusedIterator;
use std::sync::{Arc, LazyLock};

use dashu_int::{IBig, UBig};
use pallas_codec::minicbor::{
    self,
    data::{IanaTag, Tag},
};
use pallas_codec::utils::{Int, KeyValuePairs, MaybeIndefArray};
use pallas_primitives::{BigInt, BoundedBytes, Constr, PlutusData};

use super::list::ConstantListIter;
use super::{Constant, ConstantList};
use crate::uplc::cost::size::{bytestring_size, integer_size};

const CBOR_BYTES_CHUNK_SIZE: usize = 64;

/// Error returned when converting between [`PlutusData`] and [`Data`] fails.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct InvalidPlutusData(pub String);

/// Drains `PlutusData` children iteratively so dropping deep values never
/// recurses on the native stack.
pub(crate) fn drain_plutus_data(root: &mut PlutusData) {
    let mut pending = Vec::new();
    match root {
        PlutusData::Array(MaybeIndefArray::Def(xs) | MaybeIndefArray::Indef(xs)) => {
            pending.append(xs);
        }
        PlutusData::Map(KeyValuePairs::Def(kvs) | KeyValuePairs::Indef(kvs)) => {
            for (k, v) in std::mem::take(kvs) {
                pending.push(k);
                pending.push(v);
            }
        }
        PlutusData::Constr(c) => match &mut c.fields {
            MaybeIndefArray::Def(xs) | MaybeIndefArray::Indef(xs) => pending.append(xs),
        },
        PlutusData::BigInt(_) | PlutusData::BoundedBytes(_) => return,
    }
    while let Some(data) = pending.pop() {
        match data {
            PlutusData::Array(MaybeIndefArray::Def(xs) | MaybeIndefArray::Indef(xs)) => {
                pending.extend(xs);
            }
            PlutusData::Map(KeyValuePairs::Def(kvs) | KeyValuePairs::Indef(kvs)) => {
                for (k, v) in kvs {
                    pending.push(k);
                    pending.push(v);
                }
            }
            PlutusData::Constr(c) => match c.fields {
                MaybeIndefArray::Def(xs) | MaybeIndefArray::Indef(xs) => pending.extend(xs),
            },
            PlutusData::BigInt(_) | PlutusData::BoundedBytes(_) => {}
        }
    }
}

/// Drop guard releasing a [`PlutusData`] tree iteratively.
pub(crate) struct PlutusDataGuard(Option<PlutusData>);

impl PlutusDataGuard {
    pub(crate) fn new(data: PlutusData) -> Self {
        Self(Some(data))
    }

    pub(crate) fn into_inner(mut self) -> PlutusData {
        self.0.take().expect("taken once")
    }
}

impl Drop for PlutusDataGuard {
    fn drop(&mut self) {
        if let Some(mut data) = self.0.take() {
            drain_plutus_data(&mut data);
        }
    }
}

fn drain_plutus_data_vec(mut items: Vec<PlutusData>) {
    for item in &mut items {
        drain_plutus_data(item);
    }
}

/// Shared list of [`Data`] values backed by a [`ConstantList`].
#[derive(Clone, Default, PartialEq, Eq)]
pub struct DataList(ConstantList);

impl DataList {
    /// Creates an empty list of `Data`.
    pub const fn new() -> Self {
        Self(ConstantList::new())
    }

    /// Returns the number of elements.
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Returns `true` if the list is empty.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Returns an iterator over the elements, first to last.
    pub fn iter(&self) -> DataListIter<'_> {
        DataListIter {
            inner: self.0.iter(),
        }
    }

    /// Borrows the underlying [`ConstantList`].
    pub fn as_constant_list(&self) -> &ConstantList {
        &self.0
    }

    /// Unwraps the underlying [`ConstantList`].
    pub fn into_constant_list(self) -> ConstantList {
        self.0
    }

    pub(crate) fn from_constant_list(list: ConstantList) -> Option<Self> {
        list.all_data().then_some(Self(list))
    }

    pub(crate) fn detach_into(&mut self, pending: &mut Vec<Arc<Constant>>) {
        self.0.detach_into(pending);
    }
}

impl FromIterator<Data> for DataList {
    fn from_iter<I: IntoIterator<Item = Data>>(iter: I) -> Self {
        Self(iter.into_iter().map(Constant::Data).collect())
    }
}

impl From<Vec<Data>> for DataList {
    fn from(items: Vec<Data>) -> Self {
        Self(ConstantList::from_rev_iter(
            items.into_iter().rev().map(|d| Arc::new(Constant::Data(d))),
        ))
    }
}

impl<'a> IntoIterator for &'a DataList {
    type Item = &'a Data;
    type IntoIter = DataListIter<'a>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl fmt::Debug for DataList {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[")?;
        let mut stack = Vec::new();
        push_data_list_steps(&mut stack, &self.0);
        run_fmt_stack(f, stack)?;
        f.write_str("]")
    }
}

/// Iterator over the [`Data`] elements of a [`DataList`], first to last.
#[derive(Clone)]
pub struct DataListIter<'a> {
    inner: ConstantListIter<'a>,
}

impl<'a> Iterator for DataListIter<'a> {
    type Item = &'a Data;

    fn next(&mut self) -> Option<Self::Item> {
        match self.inner.next()? {
            Constant::Data(d) => Some(d),
            _ => unreachable!("DataList invariant: every element is Constant::Data"),
        }
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.inner.size_hint()
    }
}

impl ExactSizeIterator for DataListIter<'_> {}

impl FusedIterator for DataListIter<'_> {}

/// Shared list of `(Data, Data)` entries backed by a [`ConstantList`].
#[derive(Clone, Default, PartialEq, Eq)]
pub struct DataPairList(ConstantList);

impl DataPairList {
    /// Creates an empty list of `Data` pairs.
    pub const fn new() -> Self {
        Self(ConstantList::new())
    }

    /// Returns the number of entries.
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Returns `true` if the list is empty.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Returns an iterator over the `(key, value)` entries, first to last.
    pub fn iter(&self) -> DataPairListIter<'_> {
        DataPairListIter {
            inner: self.0.iter(),
        }
    }

    /// Borrows the underlying [`ConstantList`].
    pub fn as_constant_list(&self) -> &ConstantList {
        &self.0
    }

    /// Unwraps the underlying [`ConstantList`].
    pub fn into_constant_list(self) -> ConstantList {
        self.0
    }

    pub(crate) fn from_constant_list(list: ConstantList) -> Option<Self> {
        list.all_data_pairs().then_some(Self(list))
    }

    pub(crate) fn detach_into(&mut self, pending: &mut Vec<Arc<Constant>>) {
        self.0.detach_into(pending);
    }
}

impl FromIterator<(Data, Data)> for DataPairList {
    fn from_iter<I: IntoIterator<Item = (Data, Data)>>(iter: I) -> Self {
        Self(
            iter.into_iter()
                .map(|(k, v)| {
                    Constant::Pair(Arc::new(Constant::Data(k)), Arc::new(Constant::Data(v)))
                })
                .collect(),
        )
    }
}

impl From<Vec<(Data, Data)>> for DataPairList {
    fn from(entries: Vec<(Data, Data)>) -> Self {
        Self(ConstantList::from_rev_iter(entries.into_iter().rev().map(
            |(k, v)| {
                Arc::new(Constant::Pair(
                    Arc::new(Constant::Data(k)),
                    Arc::new(Constant::Data(v)),
                ))
            },
        )))
    }
}

impl<'a> IntoIterator for &'a DataPairList {
    type Item = (&'a Data, &'a Data);
    type IntoIter = DataPairListIter<'a>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl fmt::Debug for DataPairList {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[")?;
        let mut stack = Vec::new();
        push_data_pair_list_steps(&mut stack, &self.0);
        run_fmt_stack(f, stack)?;
        f.write_str("]")
    }
}

/// Iterator over the `(&Data, &Data)` entries of a [`DataPairList`], first to last.
#[derive(Clone)]
pub struct DataPairListIter<'a> {
    inner: ConstantListIter<'a>,
}

impl<'a> Iterator for DataPairListIter<'a> {
    type Item = (&'a Data, &'a Data);

    fn next(&mut self) -> Option<Self::Item> {
        match self.inner.next()? {
            Constant::Pair(k, v) => match (k.as_ref(), v.as_ref()) {
                (Constant::Data(kd), Constant::Data(vd)) => Some((kd, vd)),
                _ => unreachable!("DataPairList invariant: pair holds Constant::Data"),
            },
            _ => unreachable!("DataPairList invariant: element is Constant::Pair"),
        }
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.inner.size_hint()
    }
}

impl ExactSizeIterator for DataPairListIter<'_> {}

impl FusedIterator for DataPairListIter<'_> {}

#[derive(Clone)]
enum DataRepr {
    Constr {
        tag: Arc<Constant>,
        fields: DataList,
    },
    Map(DataPairList),
    List(DataList),
    I(Arc<Constant>),
    B(Arc<Constant>),
}

/// Borrowed view of a [`Data`] value.
#[derive(Debug, Clone, Copy)]
pub enum DataView<'a> {
    /// Constructor index and fields.
    Constr(&'a IBig, &'a DataList),
    /// Ordered association list of key/value pairs.
    Map(&'a DataPairList),
    /// List of child `Data` values.
    List(&'a DataList),
    /// Arbitrary-precision signed integer.
    I(&'a IBig),
    /// Byte string payload.
    B(&'a [u8]),
}

/// Runtime Plutus `Data` value with shared child payloads and arbitrary-precision
/// constructor tags.
///
/// Cloning is constant-time and copies no descendants. `Drop`, `Clone`,
/// `PartialEq`, `Debug`, and [`Data::encode_canonical`] never recurse per
/// nesting level.
#[derive(Clone)]
pub struct Data(DataRepr);

impl Eq for Data {}

fn small_int_constant_arc(idx: usize) -> Arc<Constant> {
    static SMALL_INTS: LazyLock<[Arc<Constant>; 7]> =
        LazyLock::new(|| std::array::from_fn(|i| Arc::new(Constant::Integer(IBig::from(i)))));
    Arc::clone(&SMALL_INTS[idx])
}

fn integer_constant_arc(value: IBig) -> Arc<Constant> {
    if let Ok(idx) = usize::try_from(&value)
        && idx < 7
    {
        return small_int_constant_arc(idx);
    }
    Arc::new(Constant::Integer(value))
}

fn integer_constant_arc_u64(value: u64) -> Arc<Constant> {
    if value < 7 {
        return small_int_constant_arc(value as usize);
    }
    Arc::new(Constant::Integer(IBig::from(value)))
}

fn empty_bytes_constant_arc() -> Arc<Constant> {
    static EMPTY: LazyLock<Arc<Constant>> =
        LazyLock::new(|| Arc::new(Constant::ByteString(Vec::new())));
    Arc::clone(&EMPTY)
}

impl Data {
    /// Creates a `Constr` value with an arbitrary-precision signed index and fields.
    pub fn constr(index: impl Into<IBig>, fields: impl Into<DataList>) -> Self {
        Self(DataRepr::Constr {
            tag: integer_constant_arc(index.into()),
            fields: fields.into(),
        })
    }

    /// Creates a `Map` value from an ordered list of key/value entries.
    pub fn map(entries: impl Into<DataPairList>) -> Self {
        Self(DataRepr::Map(entries.into()))
    }

    /// Creates a `List` value from a list of `Data` items.
    pub fn list(items: impl Into<DataList>) -> Self {
        Self(DataRepr::List(items.into()))
    }

    /// Creates an `I` value from an arbitrary-precision signed integer.
    pub fn integer(value: impl Into<IBig>) -> Self {
        Self(DataRepr::I(integer_constant_arc(value.into())))
    }

    /// Creates a `B` value from a byte vector.
    pub fn bytes(bytes: impl Into<Vec<u8>>) -> Self {
        let bs = bytes.into();
        let arc = if bs.is_empty() {
            empty_bytes_constant_arc()
        } else {
            Arc::new(Constant::ByteString(bs))
        };
        Self(DataRepr::B(arc))
    }

    /// Returns a borrowed view of this value.
    pub fn view(&self) -> DataView<'_> {
        match &self.0 {
            DataRepr::Constr { tag, fields } => DataView::Constr(expect_int(tag), fields),
            DataRepr::Map(entries) => DataView::Map(entries),
            DataRepr::List(items) => DataView::List(items),
            DataRepr::I(int) => DataView::I(expect_int(int)),
            DataRepr::B(bs) => DataView::B(expect_bs(bs)),
        }
    }

    pub(crate) fn from_constr_parts(tag: Arc<Constant>, fields: DataList) -> Self {
        debug_assert!(matches!(tag.as_ref(), Constant::Integer(_)));
        Self(DataRepr::Constr { tag, fields })
    }

    pub(crate) fn from_int_constant(int: Arc<Constant>) -> Self {
        debug_assert!(matches!(int.as_ref(), Constant::Integer(_)));
        Self(DataRepr::I(int))
    }

    pub(crate) fn from_bs_constant(bs: Arc<Constant>) -> Self {
        debug_assert!(matches!(bs.as_ref(), Constant::ByteString(_)));
        Self(DataRepr::B(bs))
    }

    pub(crate) fn constr_parts(&self) -> Option<(&Arc<Constant>, &DataList)> {
        match &self.0 {
            DataRepr::Constr { tag, fields } => Some((tag, fields)),
            _ => None,
        }
    }

    pub(crate) fn int_constant(&self) -> Option<&Arc<Constant>> {
        match &self.0 {
            DataRepr::I(int) => Some(int),
            _ => None,
        }
    }

    pub(crate) fn bs_constant(&self) -> Option<&Arc<Constant>> {
        match &self.0 {
            DataRepr::B(bs) => Some(bs),
            _ => None,
        }
    }

    pub(crate) fn is_leaf(&self) -> bool {
        matches!(self.0, DataRepr::I(_) | DataRepr::B(_))
    }

    pub(crate) fn cached_memory_usage(&self) -> i64 {
        match &self.0 {
            DataRepr::Constr { fields, .. } => {
                4i64.saturating_add(fields.as_constant_list().data_size())
            }
            DataRepr::Map(entries) => 4i64.saturating_add(entries.as_constant_list().data_size()),
            DataRepr::List(items) => 4i64.saturating_add(items.as_constant_list().data_size()),
            DataRepr::I(int) => 4i64.saturating_add(integer_size(expect_int(int))),
            DataRepr::B(bs) => 4i64.saturating_add(bytestring_size(expect_bs(bs))),
        }
    }

    pub(crate) fn cached_node_count(&self) -> i64 {
        match &self.0 {
            DataRepr::Constr { fields, .. } => {
                1i64.saturating_add(fields.as_constant_list().data_nodes())
            }
            DataRepr::Map(entries) => 1i64.saturating_add(entries.as_constant_list().data_nodes()),
            DataRepr::List(items) => 1i64.saturating_add(items.as_constant_list().data_nodes()),
            DataRepr::I(_) | DataRepr::B(_) => 1,
        }
    }

    pub(crate) fn detach_into(&mut self, pending: &mut Vec<Arc<Constant>>) {
        match &mut self.0 {
            DataRepr::Constr { fields, .. } => fields.detach_into(pending),
            DataRepr::Map(entries) => entries.detach_into(pending),
            DataRepr::List(items) => items.detach_into(pending),
            DataRepr::I(_) | DataRepr::B(_) => {}
        }
    }

    /// Encodes this value into the canonical Plutus Core CBOR representation
    /// (`PlutusCore.Data.encodeData` / `serialiseData`) using a heap-backed stack.
    pub fn encode_canonical<W: minicbor::encode::Write>(
        &self,
        e: &mut minicbor::Encoder<W>,
    ) -> Result<(), minicbor::encode::Error<W::Error>> {
        enum EncodeStep<'a> {
            Data(&'a Data),
            List(ConstantListIter<'a>),
            Map {
                iter: ConstantListIter<'a>,
                pending_val: Option<&'a Data>,
            },
            EndIndef,
        }

        let mut stack = vec![EncodeStep::Data(self)];
        while let Some(step) = stack.pop() {
            match step {
                EncodeStep::EndIndef => {
                    e.end()?;
                }
                EncodeStep::List(mut iter) => {
                    if let Some(Constant::Data(item)) = iter.next() {
                        stack.push(EncodeStep::List(iter));
                        stack.push(EncodeStep::Data(item));
                    }
                }
                EncodeStep::Map {
                    mut iter,
                    pending_val,
                } => {
                    if let Some(val) = pending_val {
                        stack.push(EncodeStep::Map {
                            iter,
                            pending_val: None,
                        });
                        stack.push(EncodeStep::Data(val));
                    } else if let Some(Constant::Pair(k, v)) = iter.next() {
                        let (Constant::Data(kd), Constant::Data(vd)) = (k.as_ref(), v.as_ref())
                        else {
                            unreachable!("DataPairList invariant");
                        };
                        stack.push(EncodeStep::Map {
                            iter,
                            pending_val: Some(vd),
                        });
                        stack.push(EncodeStep::Data(kd));
                    }
                }
                EncodeStep::Data(data) => match data.view() {
                    DataView::Constr(index, fields) => {
                        encode_constr_tag(index, e)?;
                        if fields.is_empty() {
                            e.array(0)?;
                        } else {
                            e.begin_array()?;
                            stack.push(EncodeStep::EndIndef);
                            stack.push(EncodeStep::List(fields.as_constant_list().iter()));
                        }
                    }
                    DataView::List(items) => {
                        if items.is_empty() {
                            e.array(0)?;
                        } else {
                            e.begin_array()?;
                            stack.push(EncodeStep::EndIndef);
                            stack.push(EncodeStep::List(items.as_constant_list().iter()));
                        }
                    }
                    DataView::Map(entries) => {
                        e.map(entries.len() as u64)?;
                        stack.push(EncodeStep::Map {
                            iter: entries.as_constant_list().iter(),
                            pending_val: None,
                        });
                    }
                    DataView::I(n) => encode_canonical_bigint(n, e)?,
                    DataView::B(bs) => encode_chunked_bytes(bs, e)?,
                },
            }
        }
        Ok(())
    }

    /// Converts this value into a [`PlutusData`] iteratively.
    ///
    /// Fails with [`InvalidPlutusData`] if any `Constr` tag is outside `0..=u64::MAX`.
    pub fn to_plutus_data(&self) -> Result<PlutusData, InvalidPlutusData> {
        enum Frame<'a> {
            List {
                iter: ConstantListIter<'a>,
                out: Vec<PlutusData>,
            },
            Constr {
                tag: u64,
                any_constructor: Option<u64>,
                iter: ConstantListIter<'a>,
                out: Vec<PlutusData>,
            },
            Map {
                iter: ConstantListIter<'a>,
                pending_key: Option<PlutusData>,
                next_val: Option<&'a Data>,
                out: Vec<(PlutusData, PlutusData)>,
            },
        }

        impl Drop for Frame<'_> {
            fn drop(&mut self) {
                match self {
                    Frame::List { out, .. } | Frame::Constr { out, .. } => {
                        for item in out {
                            drain_plutus_data(item);
                        }
                    }
                    Frame::Map {
                        pending_key, out, ..
                    } => {
                        if let Some(mut k) = pending_key.take() {
                            drain_plutus_data(&mut k);
                        }
                        for (k, v) in out {
                            drain_plutus_data(k);
                            drain_plutus_data(v);
                        }
                    }
                }
            }
        }

        let mut frames: Vec<Frame<'_>> = Vec::new();
        let mut cursor = self;
        loop {
            let mut val = match cursor.view() {
                DataView::I(n) => PlutusData::BigInt(ibig_to_plutus_bigint(n)),
                DataView::B(bs) => PlutusData::BoundedBytes(BoundedBytes::from(bs.to_vec())),
                DataView::List(items) => {
                    let mut iter = items.as_constant_list().iter();
                    if let Some(Constant::Data(first)) = iter.next() {
                        frames.push(Frame::List {
                            iter,
                            out: Vec::with_capacity(items.len()),
                        });
                        cursor = first;
                        continue;
                    }
                    PlutusData::Array(MaybeIndefArray::Def(Vec::new()))
                }
                DataView::Constr(index, fields) => {
                    let idx = u64::try_from(index).map_err(|_| {
                        InvalidPlutusData(format!("constructor index {index} outside u64 range"))
                    })?;
                    let (tag, any_constructor) = match idx {
                        0..=6 => (121 + idx, None),
                        7..=127 => (1280 + (idx - 7), None),
                        _ => (102, Some(idx)),
                    };
                    let mut iter = fields.as_constant_list().iter();
                    if let Some(Constant::Data(first)) = iter.next() {
                        frames.push(Frame::Constr {
                            tag,
                            any_constructor,
                            iter,
                            out: Vec::with_capacity(fields.len()),
                        });
                        cursor = first;
                        continue;
                    }
                    PlutusData::Constr(Constr {
                        tag,
                        any_constructor,
                        fields: MaybeIndefArray::Def(Vec::new()),
                    })
                }
                DataView::Map(entries) => {
                    let mut iter = entries.as_constant_list().iter();
                    if let Some(Constant::Pair(k, v)) = iter.next() {
                        let (Constant::Data(kd), Constant::Data(vd)) = (k.as_ref(), v.as_ref())
                        else {
                            unreachable!("DataPairList invariant");
                        };
                        frames.push(Frame::Map {
                            iter,
                            pending_key: None,
                            next_val: Some(vd),
                            out: Vec::with_capacity(entries.len()),
                        });
                        cursor = kd;
                        continue;
                    }
                    PlutusData::Map(KeyValuePairs::Def(Vec::new()))
                }
            };

            loop {
                match frames.last_mut() {
                    None => return Ok(val),
                    Some(Frame::List { iter, out }) => {
                        out.push(val);
                        if let Some(Constant::Data(next)) = iter.next() {
                            cursor = next;
                            break;
                        }
                        let Some(Frame::List { ref mut out, .. }) = frames.pop() else {
                            unreachable!()
                        };
                        let items = std::mem::take(out);
                        val = PlutusData::Array(MaybeIndefArray::Indef(items));
                    }
                    Some(Frame::Constr { iter, out, .. }) => {
                        out.push(val);
                        if let Some(Constant::Data(next)) = iter.next() {
                            cursor = next;
                            break;
                        }
                        let Some(Frame::Constr {
                            tag,
                            any_constructor,
                            ref mut out,
                            ..
                        }) = frames.pop()
                        else {
                            unreachable!()
                        };
                        let fields = std::mem::take(out);
                        val = PlutusData::Constr(Constr {
                            tag,
                            any_constructor,
                            fields: MaybeIndefArray::Indef(fields),
                        });
                    }
                    Some(Frame::Map {
                        iter,
                        pending_key,
                        next_val,
                        out,
                    }) => {
                        if let Some(nv) = next_val.take() {
                            *pending_key = Some(val);
                            cursor = nv;
                            break;
                        }
                        let key = pending_key.take().expect("key stored before value");
                        out.push((key, val));
                        if let Some(Constant::Pair(k, v)) = iter.next() {
                            let (Constant::Data(kd), Constant::Data(vd)) = (k.as_ref(), v.as_ref())
                            else {
                                unreachable!("DataPairList invariant");
                            };
                            *next_val = Some(vd);
                            cursor = kd;
                            break;
                        }
                        let Some(Frame::Map { ref mut out, .. }) = frames.pop() else {
                            unreachable!()
                        };
                        let kvs = std::mem::take(out);
                        val = PlutusData::Map(KeyValuePairs::Def(kvs));
                    }
                }
            }
        }
    }
}

impl Drop for Data {
    fn drop(&mut self) {
        if self.is_leaf() {
            return;
        }
        let mut pending = Vec::new();
        self.detach_into(&mut pending);
        super::traits::drop_constants(pending);
    }
}

impl PartialEq for Data {
    fn eq(&self, other: &Self) -> bool {
        let mut pending = vec![(self, other)];
        let mut seen_pairs: Option<HashSet<(*const Data, *const Data)>> = None;
        while let Some((left, right)) = pending.pop() {
            if std::ptr::eq(left, right) {
                continue;
            }
            match (&left.0, &right.0) {
                (
                    DataRepr::Constr {
                        tag: lt,
                        fields: lf,
                    },
                    DataRepr::Constr {
                        tag: rt,
                        fields: rf,
                    },
                ) => {
                    if !Arc::ptr_eq(lt, rt) && expect_int(lt) != expect_int(rt) {
                        return false;
                    }
                    if !push_matching_data_lists(
                        lf.as_constant_list(),
                        rf.as_constant_list(),
                        &mut pending,
                        &mut seen_pairs,
                    ) {
                        return false;
                    }
                }
                (DataRepr::List(la), DataRepr::List(ra)) => {
                    if !push_matching_data_lists(
                        la.as_constant_list(),
                        ra.as_constant_list(),
                        &mut pending,
                        &mut seen_pairs,
                    ) {
                        return false;
                    }
                }
                (DataRepr::Map(lm), DataRepr::Map(rm)) => {
                    if !push_matching_data_pair_lists(
                        lm.as_constant_list(),
                        rm.as_constant_list(),
                        &mut pending,
                        &mut seen_pairs,
                    ) {
                        return false;
                    }
                }
                (DataRepr::I(li), DataRepr::I(ri)) => {
                    if !Arc::ptr_eq(li, ri) && expect_int(li) != expect_int(ri) {
                        return false;
                    }
                }
                (DataRepr::B(lb), DataRepr::B(rb)) => {
                    if !Arc::ptr_eq(lb, rb) && expect_bs(lb) != expect_bs(rb) {
                        return false;
                    }
                }
                _ => return false,
            }
        }
        true
    }
}

fn push_matching_data_lists<'a>(
    left: &'a ConstantList,
    right: &'a ConstantList,
    pending: &mut Vec<(&'a Data, &'a Data)>,
    seen_pairs: &mut Option<HashSet<(*const Data, *const Data)>>,
) -> bool {
    if left.len() != right.len() {
        return false;
    }
    let (mut l, mut r) = (left, right);
    while let (Some((lc, lt)), Some((rc, rt))) = (l.split_first(), r.split_first()) {
        if l.ptr_eq(r) {
            break;
        }
        if !Arc::ptr_eq(lc, rc) {
            let (Constant::Data(ld), Constant::Data(rd)) = (lc.as_ref(), rc.as_ref()) else {
                unreachable!("DataList invariant");
            };
            if should_visit_data_pair(ld, rd, seen_pairs) {
                pending.push((ld, rd));
            }
        }
        (l, r) = (lt, rt);
    }
    true
}

fn push_matching_data_pair_lists<'a>(
    left: &'a ConstantList,
    right: &'a ConstantList,
    pending: &mut Vec<(&'a Data, &'a Data)>,
    seen_pairs: &mut Option<HashSet<(*const Data, *const Data)>>,
) -> bool {
    if left.len() != right.len() {
        return false;
    }
    let (mut l, mut r) = (left, right);
    while let (Some((lc, lt)), Some((rc, rt))) = (l.split_first(), r.split_first()) {
        if l.ptr_eq(r) {
            break;
        }
        if !Arc::ptr_eq(lc, rc) {
            let (Constant::Pair(lk, lv), Constant::Pair(rk, rv)) = (lc.as_ref(), rc.as_ref())
            else {
                unreachable!("DataPairList invariant");
            };
            for (la, ra) in [(lv, rv), (lk, rk)] {
                if Arc::ptr_eq(la, ra) {
                    continue;
                }
                let (Constant::Data(ld), Constant::Data(rd)) = (la.as_ref(), ra.as_ref()) else {
                    unreachable!("DataPairList invariant");
                };
                if should_visit_data_pair(ld, rd, seen_pairs) {
                    pending.push((ld, rd));
                }
            }
        }
        (l, r) = (lt, rt);
    }
    true
}

fn should_visit_data_pair(
    left: &Data,
    right: &Data,
    seen_pairs: &mut Option<HashSet<(*const Data, *const Data)>>,
) -> bool {
    if std::ptr::eq(left, right) {
        return false;
    }
    if left.is_leaf() || right.is_leaf() {
        return true;
    }
    seen_pairs
        .get_or_insert_with(HashSet::new)
        .insert((left as *const Data, right as *const Data))
}

enum FmtStep<'a> {
    Data(&'a Data),
    Str(&'static str),
}

fn push_data_list_steps<'a>(stack: &mut Vec<FmtStep<'a>>, list: &'a ConstantList) {
    let first = stack.len();
    for (idx, item) in list.iter().enumerate() {
        if idx > 0 {
            stack.push(FmtStep::Str(", "));
        }
        let Constant::Data(d) = item else {
            unreachable!("DataList invariant");
        };
        stack.push(FmtStep::Data(d));
    }
    stack[first..].reverse();
}

fn push_data_pair_list_steps<'a>(stack: &mut Vec<FmtStep<'a>>, list: &'a ConstantList) {
    let first = stack.len();
    for (idx, item) in list.iter().enumerate() {
        if idx > 0 {
            stack.push(FmtStep::Str(", "));
        }
        let Constant::Pair(k, v) = item else {
            unreachable!("DataPairList invariant");
        };
        let (Constant::Data(kd), Constant::Data(vd)) = (k.as_ref(), v.as_ref()) else {
            unreachable!("DataPairList invariant");
        };
        stack.push(FmtStep::Str("("));
        stack.push(FmtStep::Data(kd));
        stack.push(FmtStep::Str(", "));
        stack.push(FmtStep::Data(vd));
        stack.push(FmtStep::Str(")"));
    }
    stack[first..].reverse();
}

fn run_fmt_stack(f: &mut fmt::Formatter<'_>, mut stack: Vec<FmtStep<'_>>) -> fmt::Result {
    while let Some(step) = stack.pop() {
        match step {
            FmtStep::Str(s) => f.write_str(s)?,
            FmtStep::Data(data) => match data.view() {
                DataView::I(n) => write!(f, "I({n:?})")?,
                DataView::B(bs) => write!(f, "B({bs:?})")?,
                DataView::List(items) => {
                    f.write_str("List([")?;
                    stack.push(FmtStep::Str("])"));
                    push_data_list_steps(&mut stack, items.as_constant_list());
                }
                DataView::Map(entries) => {
                    f.write_str("Map([")?;
                    stack.push(FmtStep::Str("])"));
                    push_data_pair_list_steps(&mut stack, entries.as_constant_list());
                }
                DataView::Constr(tag, fields) => {
                    write!(f, "Constr({tag:?}, [")?;
                    stack.push(FmtStep::Str("])"));
                    push_data_list_steps(&mut stack, fields.as_constant_list());
                }
            },
        }
    }
    Ok(())
}

impl fmt::Debug for Data {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        run_fmt_stack(f, vec![FmtStep::Data(self)])
    }
}

impl TryFrom<PlutusData> for Data {
    type Error = InvalidPlutusData;

    fn try_from(root: PlutusData) -> Result<Self, Self::Error> {
        enum Frame {
            List {
                rest: std::iter::Rev<std::vec::IntoIter<PlutusData>>,
                out: ConstantList,
            },
            Constr {
                index: u64,
                rest: std::iter::Rev<std::vec::IntoIter<PlutusData>>,
                out: ConstantList,
            },
            Map {
                rest: std::iter::Rev<std::vec::IntoIter<(PlutusData, PlutusData)>>,
                pending_key: Option<Data>,
                next_val: Option<PlutusData>,
                out: ConstantList,
            },
        }

        impl Drop for Frame {
            fn drop(&mut self) {
                match self {
                    Frame::List { rest, .. } | Frame::Constr { rest, .. } => {
                        for mut item in rest.by_ref() {
                            drain_plutus_data(&mut item);
                        }
                    }
                    Frame::Map { rest, next_val, .. } => {
                        if let Some(mut v) = next_val.take() {
                            drain_plutus_data(&mut v);
                        }
                        for (mut k, mut v) in rest.by_ref() {
                            drain_plutus_data(&mut k);
                            drain_plutus_data(&mut v);
                        }
                    }
                }
            }
        }

        let mut frames: Vec<Frame> = Vec::with_capacity(16);
        let mut cursor = PlutusDataGuard::new(root);
        loop {
            let mut val = match cursor.into_inner() {
                PlutusData::BigInt(n) => Data::integer(plutus_bigint_to_ibig(&n)),
                PlutusData::BoundedBytes(bs) => Data::bytes(Vec::from(bs)),
                PlutusData::Array(MaybeIndefArray::Def(xs) | MaybeIndefArray::Indef(xs)) => {
                    let mut rest = xs.into_iter().rev();
                    if let Some(last) = rest.next() {
                        frames.push(Frame::List {
                            rest,
                            out: ConstantList::new(),
                        });
                        cursor = PlutusDataGuard::new(last);
                        continue;
                    }
                    Data::list(DataList::new())
                }
                PlutusData::Constr(c) => {
                    let index = match constr_index(&c) {
                        Ok(idx) => idx,
                        Err(err) => {
                            let mut fields = match c.fields {
                                MaybeIndefArray::Def(xs) | MaybeIndefArray::Indef(xs) => xs,
                            };
                            drain_plutus_data_vec(std::mem::take(&mut fields));
                            return Err(err);
                        }
                    };
                    let xs = match c.fields {
                        MaybeIndefArray::Def(xs) | MaybeIndefArray::Indef(xs) => xs,
                    };
                    let mut rest = xs.into_iter().rev();
                    if let Some(last) = rest.next() {
                        frames.push(Frame::Constr {
                            index,
                            rest,
                            out: ConstantList::new(),
                        });
                        cursor = PlutusDataGuard::new(last);
                        continue;
                    }
                    Data(DataRepr::Constr {
                        tag: integer_constant_arc_u64(index),
                        fields: DataList::new(),
                    })
                }
                PlutusData::Map(KeyValuePairs::Def(kvs) | KeyValuePairs::Indef(kvs)) => {
                    let mut rest = kvs.into_iter().rev();
                    if let Some((k, v)) = rest.next() {
                        frames.push(Frame::Map {
                            rest,
                            pending_key: None,
                            next_val: Some(v),
                            out: ConstantList::new(),
                        });
                        cursor = PlutusDataGuard::new(k);
                        continue;
                    }
                    Data::map(DataPairList::new())
                }
            };

            loop {
                match frames.last_mut() {
                    None => return Ok(val),
                    Some(Frame::List { rest, out }) => {
                        *out = std::mem::take(out).into_cons(Arc::new(Constant::Data(val)));
                        if let Some(next) = rest.next() {
                            cursor = PlutusDataGuard::new(next);
                            break;
                        }
                        let Some(Frame::List { ref mut out, .. }) = frames.pop() else {
                            unreachable!()
                        };
                        val = Data(DataRepr::List(DataList(std::mem::take(out))));
                    }
                    Some(Frame::Constr { rest, out, .. }) => {
                        *out = std::mem::take(out).into_cons(Arc::new(Constant::Data(val)));
                        if let Some(next) = rest.next() {
                            cursor = PlutusDataGuard::new(next);
                            break;
                        }
                        let Some(Frame::Constr {
                            index, ref mut out, ..
                        }) = frames.pop()
                        else {
                            unreachable!()
                        };
                        val = Data(DataRepr::Constr {
                            tag: integer_constant_arc_u64(index),
                            fields: DataList(std::mem::take(out)),
                        });
                    }
                    Some(Frame::Map {
                        rest,
                        pending_key,
                        next_val,
                        out,
                    }) => {
                        if let Some(nv) = next_val.take() {
                            *pending_key = Some(val);
                            cursor = PlutusDataGuard::new(nv);
                            break;
                        }
                        let key = pending_key.take().expect("key stored before value");
                        let pair = Arc::new(Constant::Pair(
                            Arc::new(Constant::Data(key)),
                            Arc::new(Constant::Data(val)),
                        ));
                        *out = std::mem::take(out).into_cons(pair);
                        if let Some((k, v)) = rest.next() {
                            *next_val = Some(v);
                            cursor = PlutusDataGuard::new(k);
                            break;
                        }
                        let Some(Frame::Map { ref mut out, .. }) = frames.pop() else {
                            unreachable!()
                        };
                        val = Data(DataRepr::Map(DataPairList(std::mem::take(out))));
                    }
                }
            }
        }
    }
}

impl TryFrom<&PlutusData> for Data {
    type Error = InvalidPlutusData;

    fn try_from(root: &PlutusData) -> Result<Self, Self::Error> {
        enum Frame<'a> {
            List {
                rest: std::iter::Rev<std::slice::Iter<'a, PlutusData>>,
                out: ConstantList,
            },
            Constr {
                index: u64,
                rest: std::iter::Rev<std::slice::Iter<'a, PlutusData>>,
                out: ConstantList,
            },
            Map {
                rest: std::iter::Rev<std::slice::Iter<'a, (PlutusData, PlutusData)>>,
                pending_key: Option<Data>,
                next_val: Option<&'a PlutusData>,
                out: ConstantList,
            },
        }

        let mut frames: Vec<Frame<'_>> = Vec::with_capacity(16);
        let mut cursor = root;
        loop {
            let mut val = match cursor {
                PlutusData::BigInt(n) => Data::integer(plutus_bigint_to_ibig(n)),
                PlutusData::BoundedBytes(bs) => Data::bytes(bs.as_slice().to_vec()),
                PlutusData::Array(MaybeIndefArray::Def(xs) | MaybeIndefArray::Indef(xs)) => {
                    let mut rest = xs.iter().rev();
                    if let Some(last) = rest.next() {
                        frames.push(Frame::List {
                            rest,
                            out: ConstantList::new(),
                        });
                        cursor = last;
                        continue;
                    }
                    Data::list(DataList::new())
                }
                PlutusData::Constr(c) => {
                    let index = constr_index(c)?;
                    let xs = match &c.fields {
                        MaybeIndefArray::Def(xs) | MaybeIndefArray::Indef(xs) => xs,
                    };
                    let mut rest = xs.iter().rev();
                    if let Some(last) = rest.next() {
                        frames.push(Frame::Constr {
                            index,
                            rest,
                            out: ConstantList::new(),
                        });
                        cursor = last;
                        continue;
                    }
                    Data(DataRepr::Constr {
                        tag: integer_constant_arc_u64(index),
                        fields: DataList::new(),
                    })
                }
                PlutusData::Map(KeyValuePairs::Def(kvs) | KeyValuePairs::Indef(kvs)) => {
                    let mut rest = kvs.iter().rev();
                    if let Some((k, v)) = rest.next() {
                        frames.push(Frame::Map {
                            rest,
                            pending_key: None,
                            next_val: Some(v),
                            out: ConstantList::new(),
                        });
                        cursor = k;
                        continue;
                    }
                    Data::map(DataPairList::new())
                }
            };

            loop {
                match frames.last_mut() {
                    None => return Ok(val),
                    Some(Frame::List { rest, out }) => {
                        *out = std::mem::take(out).into_cons(Arc::new(Constant::Data(val)));
                        if let Some(next) = rest.next() {
                            cursor = next;
                            break;
                        }
                        let Some(Frame::List { out, .. }) = frames.pop() else {
                            unreachable!()
                        };
                        val = Data(DataRepr::List(DataList(out)));
                    }
                    Some(Frame::Constr { rest, out, .. }) => {
                        *out = std::mem::take(out).into_cons(Arc::new(Constant::Data(val)));
                        if let Some(next) = rest.next() {
                            cursor = next;
                            break;
                        }
                        let Some(Frame::Constr { index, out, .. }) = frames.pop() else {
                            unreachable!()
                        };
                        val = Data(DataRepr::Constr {
                            tag: integer_constant_arc_u64(index),
                            fields: DataList(out),
                        });
                    }
                    Some(Frame::Map {
                        rest,
                        pending_key,
                        next_val,
                        out,
                    }) => {
                        if let Some(nv) = next_val.take() {
                            *pending_key = Some(val);
                            cursor = nv;
                            break;
                        }
                        let key = pending_key.take().expect("key stored before value");
                        let pair = Arc::new(Constant::Pair(
                            Arc::new(Constant::Data(key)),
                            Arc::new(Constant::Data(val)),
                        ));
                        *out = std::mem::take(out).into_cons(pair);
                        if let Some((k, v)) = rest.next() {
                            *next_val = Some(v);
                            cursor = k;
                            break;
                        }
                        let Some(Frame::Map { out, .. }) = frames.pop() else {
                            unreachable!()
                        };
                        val = Data(DataRepr::Map(DataPairList(out)));
                    }
                }
            }
        }
    }
}

fn expect_int(c: &Constant) -> &IBig {
    match c {
        Constant::Integer(n) => n,
        _ => unreachable!("Data invariant: expected Constant::Integer"),
    }
}

fn expect_bs(c: &Constant) -> &[u8] {
    match c {
        Constant::ByteString(bs) => bs,
        _ => unreachable!("Data invariant: expected Constant::ByteString"),
    }
}

fn constr_index(c: &Constr<PlutusData>) -> Result<u64, InvalidPlutusData> {
    match c.tag {
        121..=127 => Ok(c.tag - 121),
        1280..=1400 => Ok(c.tag - 1280 + 7),
        102 => c
            .any_constructor
            .ok_or_else(|| InvalidPlutusData("malformed Constr: missing any_constructor".into())),
        other => Err(InvalidPlutusData(format!(
            "malformed Constr: invalid tag {other}"
        ))),
    }
}

fn ibig_to_plutus_bigint(n: &IBig) -> BigInt {
    if let Some(ci) = i128::try_from(n)
        .ok()
        .and_then(|v| minicbor::data::Int::try_from(v).ok())
    {
        return BigInt::Int(Int(ci));
    }
    if n > &IBig::from(0) {
        let (_, mag) = n.clone().into_parts();
        BigInt::BigUInt(BoundedBytes::from(mag.to_be_bytes().into_vec()))
    } else {
        let (_, mag) = (IBig::from(-1) - n).into_parts();
        BigInt::BigNInt(BoundedBytes::from(mag.to_be_bytes().into_vec()))
    }
}

fn plutus_bigint_to_ibig(n: &BigInt) -> IBig {
    match n {
        BigInt::Int(v) => IBig::from(i128::from(*v)),
        BigInt::BigUInt(bs) => IBig::from(UBig::from_be_bytes(bs)),
        BigInt::BigNInt(bs) => IBig::from(-1) - IBig::from(UBig::from_be_bytes(bs)),
    }
}

fn encode_chunked_bytes<W: minicbor::encode::Write>(
    bs: &[u8],
    e: &mut minicbor::Encoder<W>,
) -> Result<(), minicbor::encode::Error<W::Error>> {
    if bs.len() <= CBOR_BYTES_CHUNK_SIZE {
        e.bytes(bs)?;
    } else {
        e.begin_bytes()?;
        for chunk in bs.chunks(CBOR_BYTES_CHUNK_SIZE) {
            e.bytes(chunk)?;
        }
        e.end()?;
    }
    Ok(())
}

fn encode_canonical_bigint<W: minicbor::encode::Write>(
    n: &IBig,
    e: &mut minicbor::Encoder<W>,
) -> Result<(), minicbor::encode::Error<W::Error>> {
    encode_bigint_bytes(n, e, true)
}

fn encode_bigint_bytes<W: minicbor::encode::Write>(
    n: &IBig,
    e: &mut minicbor::Encoder<W>,
    chunked: bool,
) -> Result<(), minicbor::encode::Error<W::Error>> {
    if let Ok(u) = u64::try_from(n) {
        e.u64(u)?;
    } else if let Some(ci) = i128::try_from(n)
        .ok()
        .and_then(|v| minicbor::data::Int::try_from(v).ok())
    {
        e.int(ci)?;
    } else if n > &IBig::from(0) {
        let (_, mag) = n.clone().into_parts();
        let bytes = mag.to_be_bytes();
        e.tag(IanaTag::PosBignum)?;
        if chunked {
            encode_chunked_bytes(&bytes, e)?;
        } else {
            e.bytes(&bytes)?;
        }
    } else {
        let (_, mag) = (IBig::from(-1) - n).into_parts();
        let bytes = mag.to_be_bytes();
        e.tag(IanaTag::NegBignum)?;
        if chunked {
            encode_chunked_bytes(&bytes, e)?;
        } else {
            e.bytes(&bytes)?;
        }
    }
    Ok(())
}

fn encode_constr_tag<W: minicbor::encode::Write>(
    index: &IBig,
    e: &mut minicbor::Encoder<W>,
) -> Result<(), minicbor::encode::Error<W::Error>> {
    if let Ok(idx) = u64::try_from(index) {
        match idx {
            0..=6 => {
                e.tag(Tag::new(121 + idx))?;
                return Ok(());
            }
            7..=127 => {
                e.tag(Tag::new(1280 + (idx - 7)))?;
                return Ok(());
            }
            _ => {
                e.tag(Tag::new(102))?;
                e.array(2)?;
                e.u64(idx)?;
                return Ok(());
            }
        }
    }
    // `PlutusCore.Data.encodeData` falls back to `CBOR.encodeInteger` (un-chunked)
    // for runtime constructor indices outside `Word64`.
    e.tag(Tag::new(102))?;
    e.array(2)?;
    encode_bigint_bytes(index, e, false)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run_on_2mib_stack(f: impl FnOnce() + Send + 'static) {
        std::thread::Builder::new()
            .stack_size(2 * 1024 * 1024)
            .spawn(f)
            .expect("spawn 2 MiB test thread")
            .join()
            .expect("2 MiB stack test panicked");
    }

    fn encode_hex(d: &Data) -> String {
        let mut buf = Vec::new();
        let mut enc = minicbor::Encoder::new(&mut buf);
        d.encode_canonical(&mut enc).expect("encode_canonical");
        hex::encode(buf)
    }

    #[test]
    fn rejects_malformed_plutus_data_constr_tags() {
        let missing = PlutusData::Constr(Constr {
            tag: 102,
            any_constructor: None,
            fields: MaybeIndefArray::Def(vec![]),
        });
        assert!(Data::try_from(missing.clone()).is_err());
        assert!(Data::try_from(&missing).is_err());

        let invalid = PlutusData::Constr(Constr {
            tag: 999,
            any_constructor: None,
            fields: MaybeIndefArray::Def(vec![]),
        });
        assert!(Data::try_from(invalid.clone()).is_err());
        assert!(Data::try_from(&invalid).is_err());
    }

    #[test]
    fn encodes_arbitrary_constr_indices_like_reference() {
        assert_eq!(encode_hex(&Data::constr(-1, vec![])), "d866822080");
        assert_eq!(
            encode_hex(&Data::constr(1u128 << 64, vec![])),
            "d86682c24901000000000000000080"
        );
        assert_eq!(
            encode_hex(&Data::constr(-(1i128 << 64), vec![])),
            "d866823bffffffffffffffff80"
        );
        assert_eq!(
            encode_hex(&Data::constr(-(1i128 << 64) - 1, vec![])),
            "d86682c34901000000000000000080"
        );

        // Runtime constructor index > 64 bytes uses definite bytes per CBOR.encodeInteger.
        let huge = IBig::from(1) << (65 * 8);
        let encoded = encode_hex(&Data::constr(huge, vec![]));
        let mut expected = String::from("d86682c2584201");
        expected.push_str(&"00".repeat(65));
        expected.push_str("80");
        assert_eq!(encoded, expected);

        assert!(Data::constr(-1, vec![]).to_plutus_data().is_err());
        assert!(Data::constr(1u128 << 64, vec![]).to_plutus_data().is_err());
    }

    #[test]
    fn deep_data_converts_compares_encodes_and_drops_on_2mib_stack() {
        run_on_2mib_stack(|| {
            let depth = 10_000usize;
            let mut d = Data::integer(7);
            for i in 0..depth {
                d = match i % 3 {
                    0 => Data::list(vec![d]),
                    1 => Data::map(vec![(Data::integer(0), d)]),
                    _ => Data::constr(0, vec![d]),
                };
            }
            let clone = d.clone();
            assert_eq!(d, clone);
            let mut buf = Vec::new();
            let mut enc = minicbor::Encoder::new(&mut buf);
            d.encode_canonical(&mut enc).expect("encode deep data");
            assert!(!buf.is_empty());

            let pd = PlutusDataGuard::new(d.to_plutus_data().expect("to_plutus_data"));
            let roundtrip = Data::try_from(pd.into_inner()).expect("try_from owned");
            assert_eq!(roundtrip, clone);

            // Error path with deep nested data drains without overflowing stack.
            let mut bad = PlutusData::Constr(Constr {
                tag: 102,
                any_constructor: None,
                fields: MaybeIndefArray::Def(vec![]),
            });
            for _ in 0..depth {
                bad = PlutusData::Array(MaybeIndefArray::Def(vec![bad]));
            }
            assert!(Data::try_from(bad).is_err());

            drop(roundtrip);
            drop(clone);
            drop(d);
        });
    }
}
